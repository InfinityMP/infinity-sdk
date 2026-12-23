// SPDX-License-Identifier: AGPL-3.0-or-later
//! The requests. Everybody brings a pass made out to this service, to read too; a game's server signs with the key it
//! has in the list of rooms and servers.
//!
//! | | |
//! | --- | --- |
//! | `GET /v1/<game>` | the game's boards |
//! | `GET /v1/<game>/<board>?first=1&count=10` | rows from this one on; with `around=me`, those around the player |
//! | `POST /v1/<game>/<board>/among` `{"ids"}` | the same of the rows of these accounts |
//! | `POST /v1/<game>/<board>/results` `{"match","lines"}` | how a match ended, from a player |
//! | `GET /v1/<game>/<board>/results/<match>` | what became of it |
//! | `POST /v1/<game>/<board>/server-results` | the same from a server, signed |
//!
//! A line is `{"id","name","score","also":[…],"info":"<base64>"}`. Where a board is read, its time may follow its id:
//! `kills:month`.

use crate::boards::{Board, Boards, Word};
use crate::matches::{Busy, Key, Line, MOST_LINES, Matches, Told, Verdict};
use crate::store::{At, Row, Store};
use crate::{ALSO, INFO, MOST, Score, unix};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use infinity::account::name_ok;
use infinity::code;
use infinity::token::Player;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How often it is seen whether a match can be decided.
const DECIDE_EVERY: Duration = Duration::from_millis(500);
/// The most rows, and accounts, in one request.
const MOST_ROWS: u32 = 100;
const MOST_IDS: usize = 500;
/// What a server's signature is for, beside Beholder's.
const SIGNED_FOR: &str = "result";

/// What one account may ask: so many at once, and one more each time this has passed.
#[derive(Clone, Copy)]
struct Limit(&'static str, f64, Duration);
const RESULTS: Limit = Limit("results", 10.0, Duration::from_secs(5));
const READS: Limit = Limit("reads", 60.0, Duration::from_secs(1));

/// How much of a [Limit] is left, and as of when.
type Left = (f64, Instant);

/// Who brings this pass for this game, or [`code::WAIT`] while that cannot be told yet.
pub type Check = Box<dyn Fn(&str, &str) -> Result<Player, i32> + Send + Sync>;

pub struct Service {
    boards: Boards,
    store: Mutex<Store>,
    check: Check,
    /// This service's address: what the passes and signatures are for.
    address: String,
    matches: Mutex<Matches>,
    asked: Mutex<HashMap<(&'static str, String), Left>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why not: a code for the program, and seconds to wait before it asks again.
pub(crate) struct No(StatusCode, &'static str, u32);

impl No {
    fn bad(code: &'static str) -> No {
        No(StatusCode::BAD_REQUEST, code, 0)
    }
}

impl IntoResponse for No {
    fn into_response(self) -> Response {
        let No(status, code, wait) = self;
        let mut r = (status, Json(json!({"error": {"code": code}}))).into_response();
        if wait > 0 {
            r.headers_mut().insert(header::RETRY_AFTER, wait.into());
        }
        r
    }
}

type Answer = Result<Json<Value>, No>;

impl Service {
    pub fn new(boards: Boards, store: Store, address: &str, check: Check) -> Arc<Service> {
        Arc::new(Service {
            boards,
            store: Mutex::new(store),
            check,
            address: address.trim_end_matches('/').into(),
            matches: Mutex::default(),
            asked: Mutex::default(),
        })
    }

    fn within(&self, Limit(what, most, every): Limit, who: &str) -> Result<(), No> {
        let (mut all, now) = (lock(&self.asked), Instant::now());
        let grown = |(left, at): Left| left + (now - at).as_secs_f64() / every.as_secs_f64();
        if all.len() > 50_000 {
            all.retain(|_, v| now - v.1 < Duration::from_secs(60));
        }
        let left = all.entry((what, who.into())).or_insert((most, now));
        *left = (grown(*left).min(most), now);
        if left.0 < 1.0 {
            return Err(No(StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED", every.as_secs() as u32));
        }
        left.0 -= 1.0;
        Ok(())
    }

    /// The player who asks about this game. The name is theirs by now.
    async fn who(self: &Arc<Service>, h: &HeaderMap, game: &str, limit: Limit) -> Result<Player, No> {
        let pass = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
        let player = (self.check)(pass.unwrap_or_default(), game).map_err(|e| match e {
            code::WAIT => No(StatusCode::SERVICE_UNAVAILABLE, "BUSY", 5),
            _ => No(StatusCode::UNAUTHORIZED, "TOKEN_INVALID", 0),
        })?;
        self.within(limit, &player.id)?;
        let (id, name) = (player.id.clone(), player.name.clone());
        self.stored(move |s| s.named(&id, &name, unix())).await?;
        Ok(player)
    }

    /// The store's work, away from the threads that serve everybody.
    pub(crate) async fn stored<T: Send + 'static>(
        self: &Arc<Service>,
        work: impl FnOnce(&mut Store) -> crate::store::Result<T> + Send + 'static,
    ) -> Result<T, No> {
        let its = self.clone();
        match tokio::task::spawn_blocking(move || work(&mut lock(&its.store))).await {
            Ok(Ok(done)) => Ok(done),
            Ok(Err(e)) => {
                eprintln!("infinity-scores: store: {e}");
                Err(No(StatusCode::INTERNAL_SERVER_ERROR, "STORE", 30))
            }
            Err(_) => Err(No(StatusCode::INTERNAL_SERVER_ERROR, "STORE", 30)),
        }
    }

    /// The board that takes this result, whose word it takes, and what it says.
    fn result(&self, game: &str, board: &str, body: &[u8]) -> Result<(&Board, Given), No> {
        let b = self.boards.get(game, board).ok_or(NO_BOARD)?;
        let r: ResultBody = serde_json::from_slice(body).map_err(|_| No::bad("BODY"))?;
        let id_ok = |id: &str, most: usize| {
            (1..=most).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        };
        if !(id_ok(&r.id, 64) && r.id.len() >= 16) {
            return Err(No::bad("MATCH"));
        }
        if r.lines.is_empty() || r.lines.len() > MOST_LINES {
            return Err(No::bad("LINES"));
        }
        let mut lines = Told::new();
        for l in r.lines {
            let info = B64.decode(&l.info).ok().filter(|i| i.len() <= INFO).ok_or(No::bad("INFO"))?;
            if !id_ok(&l.id, 63) || !name_ok(&l.name) || l.also.len() > ALSO {
                return Err(No::bad("LINES"));
            }
            let possible = |n: &i64| (-MOST..=MOST).contains(n);
            let allowed = l.score >= b.least.unwrap_or(-MOST) && l.score <= b.most.unwrap_or(MOST);
            if !allowed || !l.also.iter().all(possible) {
                return Err(No::bad("TOO_MUCH"));
            }
            let mut score = Score { score: l.score, info, ..Score::default() };
            score.also[..l.also.len()].copy_from_slice(&l.also);
            if lines.insert(l.id, Line { name: l.name, score }).is_some() {
                return Err(No::bad("LINES"));
            }
        }
        Ok((b, Given { id: r.id, lines, to: r.to, key: r.key, issued_at: r.issued_at }))
    }

    /// Writes down what counts, and says who has which place by then.
    async fn count(self: &Arc<Service>, b: &Board, id: &str, lines: Told) -> Result<HashMap<String, u32>, No> {
        let (b, id) = (b.clone(), id.to_string());
        self.stored(move |s| {
            let now = unix();
            // Counted before: the answer to that did not arrive.
            s.count(&b, &id, &lines, now)?;
            let period = b.periods[0].name(now);
            let at = At { game: &b.game, board: &b.id, period: &period };
            let place = |who: &String| Ok(s.place(at, who)?.map(|p| (who.clone(), p)));
            lines.keys().filter_map(|who| place(who).transpose()).collect()
        })
        .await
    }

    pub fn router(self: Arc<Service>) -> Router {
        Router::new()
            .route("/health", get(|| async { Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})) }))
            .route("/v1/:game", get(boards))
            .route("/v1/:game/:board", get(rows))
            .route("/v1/:game/:board/among", post(among))
            .route("/v1/:game/:board/results", post(result))
            .route("/v1/:game/:board/results/:id", get(verdict))
            .route("/v1/:game/:board/server-results", post(server_result))
            .layer(DefaultBodyLimit::max(64 * 1024))
            .with_state(self)
    }

    /// Decides the matches whose time has come, for as long as the service runs.
    pub async fn decide(self: Arc<Service>) {
        let mut every = tokio::time::interval(DECIDE_EVERY);
        loop {
            every.tick().await;
            let due = lock(&self.matches).due(Instant::now());
            for (key, lines) in due {
                let counted = match self.boards.get(&key.0, &key.1) {
                    Some(b) if !lines.is_empty() => self.count(b, &key.2, lines).await.unwrap_or_default(),
                    _ => HashMap::new(),
                };
                lock(&self.matches).decided(&key, counted, Instant::now());
            }
        }
    }
}

const NO_BOARD: No = No(StatusCode::NOT_FOUND, "NO_BOARD", 0);

#[derive(Deserialize)]
struct LineBody {
    id: String,
    #[serde(default)]
    name: String,
    score: i64,
    #[serde(default)]
    also: Vec<i64>,
    #[serde(default)]
    info: String,
}

#[derive(Deserialize)]
struct ResultBody {
    #[serde(rename = "match")]
    id: String,
    lines: Vec<LineBody>,
    // A server's: the service it is for, its key and when it was signed.
    #[serde(default)]
    to: String,
    #[serde(default, rename = "publicKey")]
    key: String,
    #[serde(default, rename = "issuedAt")]
    issued_at: u64,
}

/// A result that can be read.
struct Given {
    id: String,
    lines: Told,
    to: String,
    key: String,
    issued_at: u64,
}

fn answer(v: Verdict) -> Json<Value> {
    Json(match v {
        Verdict::Waiting => json!({"state": "waiting"}),
        Verdict::Counts(place) => json!({"state": "counts", "place": place}),
        Verdict::Refused => json!({"state": "refused"}),
    })
}

async fn result(
    State(s): State<Arc<Service>>,
    Path((game, board)): Path<(String, String)>,
    h: HeaderMap,
    body: Bytes,
) -> Answer {
    let me = s.who(&h, &game, RESULTS).await?;
    let (b, mut told) = s.result(&game, &board, &body)?;
    let Some(mine) = told.lines.get_mut(&me.id) else { return Err(No::bad("NOT_IN_MATCH")) };
    // Nobody else knows better.
    mine.name = me.name;
    match b.word {
        Word::Server => Err(No(StatusCode::FORBIDDEN, "SERVER_ONLY", 0)),
        Word::Players if told.lines.len() < 2 => Err(No::bad("ALONE")),
        Word::Players => {
            let key: Key = (game, board, told.id);
            let v = lock(&s.matches).tell(&key, &me.id, told.lines, Instant::now());
            v.map(answer).map_err(|Busy| No(StatusCode::SERVICE_UNAVAILABLE, "BUSY", 30))
        }
        Word::Player => {
            told.lines.retain(|who, _| *who == me.id);
            // Two players may have given theirs the same id.
            let places = s.count(b, &format!("{}/{}", me.id, told.id), told.lines).await?;
            Ok(answer(places.get(&me.id).map_or(Verdict::Refused, |p| Verdict::Counts(*p))))
        }
    }
}

async fn verdict(
    State(s): State<Arc<Service>>,
    Path((game, board, id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Answer {
    let me = s.who(&h, &game, READS).await?;
    let v = lock(&s.matches).verdict(&(game, board, id), &me.id);
    v.map(answer).ok_or(No(StatusCode::NOT_FOUND, "NO_MATCH", 0))
}

async fn server_result(
    State(s): State<Arc<Service>>,
    Path((game, board)): Path<(String, String)>,
    h: HeaderMap,
    body: Bytes,
) -> Answer {
    let (b, told) = s.result(&game, &board, &body)?;
    if b.word != Word::Server {
        return Err(No(StatusCode::FORBIDDEN, "NOT_THE_SERVERS", 0));
    }
    let refused = |code| No(StatusCode::UNAUTHORIZED, code, 0);
    let signature = h.get("Infinity-Signature").and_then(|v| v.to_str().ok()).unwrap_or_default();
    beholder_proto::verify(&told.key, signature, SIGNED_FOR, &game, &board, &body).map_err(|_| refused("SIGNATURE"))?;
    if told.to != s.address || beholder_proto::fresh(told.issued_at, unix()).is_err() {
        return Err(refused("STALE"));
    }
    let id = beholder_proto::listing_id(&told.key).ok_or(refused("SIGNATURE"))?;
    if !b.servers.iter().any(|known| *known == id || known == "*") {
        return Err(No(StatusCode::FORBIDDEN, "UNKNOWN_SERVER", 0));
    }
    // Two servers may count their matches alike.
    s.count(b, &format!("{id}/{}", told.id), told.lines).await?;
    Ok(Json(json!({"state": "counts"})))
}

async fn boards(State(s): State<Arc<Service>>, Path(game): Path<String>, h: HeaderMap) -> Answer {
    s.who(&h, &game, READS).await?;
    let one = |b: &Board| json!({"id": b.id, "title": b.title, "word": b.word, "better": b.better, "keep": b.keep, "periods": b.periods});
    Ok(Json(json!({"boards": s.boards.of(&game).map(one).collect::<Vec<_>>()})))
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    first: u32,
    #[serde(default)]
    count: u32,
    #[serde(default)]
    around: String,
}

fn shown(rows: &[Row], total: u32) -> Json<Value> {
    Json(json!({"rows": rows.iter().map(Row::json).collect::<Vec<_>>(), "total": total}))
}

async fn rows(
    State(s): State<Arc<Service>>,
    Path((game, board)): Path<(String, String)>,
    Query(q): Query<Which>,
    h: HeaderMap,
) -> Answer {
    let me = s.who(&h, &game, READS).await?;
    let (b, period) = s.boards.find(&game, &board, unix()).ok_or(NO_BOARD)?;
    let (id, count) = (b.id.clone(), if q.count == 0 { 10 } else { q.count.min(MOST_ROWS) });
    let (rows, total) = s
        .stored(move |s| {
            let at = At { game: &game, board: &id, period: &period };
            let rows = match q.around.as_str() {
                "me" => s.around(at, &me.id, count)?.unwrap_or_default(),
                _ => s.rows(at, q.first.max(1) - 1, count)?,
            };
            Ok((rows, s.total(at)?))
        })
        .await?;
    Ok(shown(&rows, total))
}

#[derive(Deserialize)]
struct Among {
    ids: Vec<String>,
}

async fn among(
    State(s): State<Arc<Service>>,
    Path((game, board)): Path<(String, String)>,
    Query(q): Query<Which>,
    h: HeaderMap,
    body: Bytes,
) -> Answer {
    s.who(&h, &game, READS).await?;
    let (b, period) = s.boards.find(&game, &board, unix()).ok_or(NO_BOARD)?;
    let a: Among = serde_json::from_slice(&body).map_err(|_| No::bad("BODY"))?;
    if a.ids.len() > MOST_IDS {
        return Err(No::bad("TOO_MANY"));
    }
    let id = b.id.clone();
    let (skip, count) = (q.first.max(1) - 1, if q.count == 0 { 10 } else { q.count.min(MOST_ROWS) });
    let some = move |s: &mut Store| s.among(At { game: &game, board: &id, period: &period }, &a.ids, skip, count);
    let (rows, total) = s.stored(some).await?;
    Ok(shown(&rows, total))
}
