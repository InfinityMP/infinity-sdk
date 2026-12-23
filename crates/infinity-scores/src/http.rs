// SPDX-License-Identifier: AGPL-3.0-or-later
//! The requests. Everybody may read, as `docs/records.md` says. Who asks about themselves or reports brings a pass made
//! out to this service; a game's server signs with the key it has in the list of rooms and servers.
//!
//! | | |
//! | --- | --- |
//! | `GET /v1/boards` | the boards; with `top=1`, each with its first line |
//! | `GET /v1/boards/<board>?period=month&first=1&count=10` | lines from this one on; with `around=me`, those around the player |
//! | `POST /v1/boards/<board>/among` `{"ids"}` | the same of the lines of those of these accounts who are the player's friends |
//! | `GET /v1/players/<gamertag>` | a player's places |
//! | `POST /v1/boards/<board>/results` `{"match","lines"}` | how a match ended, from a player |
//! | `GET /v1/boards/<board>/results/<match>` | what became of it |
//! | `POST /v1/boards/<board>/server-results` | the same from a server, signed |
//!
//! A line of a result is `{"id","name","value","also":[…],"info":"<base64>"}`. Only a server's word is taken for a name: players
//! are called what their own passes say.

use crate::boards::{Board, Boards, Missing, Word};
use crate::friends::{Ask, Friends};
use crate::matches::{Busy, Key, Line, MOST_LINES, Matches, Told, Verdict};
use crate::store::{At, Row, Store};
use crate::{ALSO, INFO, MOST, Score, unix};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn};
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
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How often it is seen whether a match can be decided.
const DECIDE_EVERY: Duration = Duration::from_millis(500);
/// The most rows, and accounts, in one request.
const MOST_ROWS: u32 = 100;
const MOST_IDS: usize = 500;
/// How many read at the same time.
const READERS: usize = 4;
/// What a server's signature is for, beside Beholder's.
const SIGNED_FOR: &str = "result";

/// What one account may ask, or one address without a pass: so many at once, and one more each time this has passed.
#[derive(Clone, Copy)]
struct Limit(&'static str, f64, Duration);
const RESULTS: Limit = Limit("results", 10.0, Duration::from_secs(5));
const READS: Limit = Limit("reads", 60.0, Duration::from_secs(1));

/// How much of a [Limit] is left, and as of when.
type Left = (f64, Instant);

/// Who brings this pass, or [`code::WAIT`] while that cannot be told yet.
pub type Check = Box<dyn Fn(&str) -> Result<Player, i32> + Send + Sync>;

pub struct Service {
    boards: Boards,
    store: Mutex<Store>,
    /// The same store for those who only read, a few times over, so that they wait neither for a match that ends nor for one
    /// long career. None: it is in memory, and there is one.
    reads: Vec<Mutex<Store>>,
    check: Check,
    /// Who asks whose friends these are, and what is known of it.
    pub(crate) who_are: Ask,
    pub(crate) friends: Mutex<HashMap<String, Friends>>,
    /// This service's address: what the passes and signatures are for.
    address: String,
    matches: Mutex<Matches>,
    asked: Mutex<HashMap<(&'static str, String), Left>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why not: a code for the program, and seconds to wait before it asks again.
pub(crate) struct No(StatusCode, &'static str, u32);

impl No {
    fn bad(code: &'static str) -> No {
        No(StatusCode::BAD_REQUEST, code, 0)
    }

    pub(crate) fn busy() -> No {
        No(StatusCode::SERVICE_UNAVAILABLE, "BUSY", 5)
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
    pub fn new(boards: Boards, store: Store, address: &str, check: Check, who_are: Ask) -> Arc<Service> {
        let reader = |_| store.reader().inspect_err(|e| eprintln!("infinity-scores: store: {e}")).ok().flatten();
        Arc::new(Service {
            boards,
            reads: (0..READERS).map_while(reader).map(Mutex::new).collect(),
            store: Mutex::new(store),
            check,
            who_are,
            friends: Mutex::default(),
            address: address.trim_end_matches('/').into(),
            matches: Mutex::default(),
            asked: Mutex::default(),
        })
    }

    pub fn game(&self) -> &str {
        &self.boards.game
    }

    fn within(&self, Limit(what, most, every): Limit, who: &str) -> Result<(), No> {
        let (mut all, now) = (lock(&self.asked), Instant::now());
        let grown = |(left, at): Left| left + (now - at).as_secs_f64() / every.as_secs_f64();
        if all.len() > 50_000 {
            all.retain(|_, v| now - v.1 < Duration::from_secs(60));
            // Still so many: they all begin anew, or each question would look through them.
            if all.len() > 25_000 {
                all.clear();
            }
        }
        let left = all.entry((what, who.into())).or_insert((most, now));
        *left = (grown(*left).min(most), now);
        if left.0 < 1.0 {
            return Err(No(StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED", every.as_secs() as u32));
        }
        left.0 -= 1.0;
        Ok(())
    }

    /// The player who asks. The name is theirs by now.
    async fn who(self: &Arc<Service>, h: &HeaderMap, limit: Limit) -> Result<Player, No> {
        let player = (self.check)(pass(h)).map_err(|e| match e {
            code::WAIT => No::busy(),
            _ => No(StatusCode::UNAUTHORIZED, "TOKEN_INVALID", 0),
        })?;
        self.within(limit, &player.id)?;
        // Mostly there is nothing to write, and then nobody waits for those who do.
        let (id, name) = (player.id.clone(), player.name.clone());
        if !self.read(move |s| s.is_named(&id, &name)).await? {
            let (id, name) = (player.id.clone(), player.name.clone());
            self.stored(move |s| s.named(&id, &name, unix())).await?;
        }
        Ok(player)
    }

    /// Whoever reads: with a pass its player, else anybody.
    async fn reader(self: &Arc<Service>, h: &HeaderMap, from: SocketAddr) -> Result<Option<Player>, No> {
        if h.contains_key(header::AUTHORIZATION) {
            return self.who(h, READS).await.map(Some);
        }
        self.within(READS, &network(from, h)).map(|()| None)
    }

    /// Reads in the store, as [`Service::stored`].
    async fn read<T: Send + 'static>(
        self: &Arc<Service>,
        work: impl FnOnce(&Store) -> crate::store::Result<T> + Send + 'static,
    ) -> Result<T, No> {
        let its = self.clone();
        let reading = move || match (its.reads.iter().find_map(|s| s.try_lock().ok()), its.reads.first()) {
            (Some(free), _) => work(&free),
            (None, first) => work(&lock(first.unwrap_or(&its.store))),
        };
        worked(tokio::task::spawn_blocking(reading)).await
    }

    /// The store's work, away from the threads that serve everybody.
    pub(crate) async fn stored<T: Send + 'static>(
        self: &Arc<Service>,
        work: impl FnOnce(&mut Store) -> crate::store::Result<T> + Send + 'static,
    ) -> Result<T, No> {
        let its = self.clone();
        worked(tokio::task::spawn_blocking(move || work(&mut lock(&its.store)))).await
    }

    /// The board that takes this result, whose word it takes, and what it says.
    fn result(&self, board: &str, body: &[u8]) -> Result<(&Board, Given), No> {
        let b = self.boards.get(board).ok_or(Missing::Board)?;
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
            if !id_ok(&l.id, 63) || (b.word == Word::Server && !name_ok(&l.name)) || l.also.len() > ALSO {
                return Err(No::bad("LINES"));
            }
            let possible = |n: &i64| (-MOST..=MOST).contains(n);
            let allowed = l.value >= b.least.unwrap_or(-MOST) && l.value <= b.most.unwrap_or(MOST);
            if !allowed || !l.also.iter().all(possible) {
                return Err(No::bad("TOO_MUCH"));
            }
            let mut score = Score { score: l.value, info, ..Score::default() };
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
            let at = At { board: &b.id, period: &period };
            let place = |who: &String| Ok(s.row(at, who)?.map(|r| (who.clone(), r.place)));
            lines.keys().filter_map(|who| place(who).transpose()).collect()
        })
        .await
    }

    pub fn router(self: Arc<Service>) -> Router {
        Router::new()
            .route("/health", get(|| async { Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})) }))
            .route("/v1/boards", get(boards))
            .route("/v1/boards/:board", get(rows))
            .route("/v1/boards/:board/among", post(among))
            .route("/v1/boards/:board/results", post(result))
            .route("/v1/boards/:board/results/:id", get(verdict))
            .route("/v1/boards/:board/server-results", post(server_result))
            .route("/v1/players/:name", get(player))
            .layer(DefaultBodyLimit::max(64 * 1024))
            .layer(from_fn(open))
            .with_state(self)
    }

    /// Decides the matches whose time has come, for as long as the service runs.
    pub async fn decide(self: Arc<Service>) {
        let mut every = tokio::time::interval(DECIDE_EVERY);
        loop {
            every.tick().await;
            let due = lock(&self.matches).due(Instant::now());
            for (key, lines) in due {
                let counted = match self.boards.get(&key.0) {
                    Some(b) if !lines.is_empty() => self.count(b, &key.1, lines).await.unwrap_or_default(),
                    _ => HashMap::new(),
                };
                lock(&self.matches).decided(&key, counted, Instant::now());
            }
        }
    }
}

/// Any web page may read what everybody gets, a refusal too. With a pass the answer is another one.
async fn open(asked: Request, next: Next) -> Response {
    let everybody = !asked.headers().contains_key(header::AUTHORIZATION);
    let mut r = next.run(asked).await;
    r.headers_mut().insert(header::VARY, HeaderValue::from_static("Authorization"));
    if everybody {
        r.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    }
    r
}

/// The pass somebody brought, or nothing.
fn pass(h: &HeaderMap) -> &str {
    let said = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    said.and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default()
}

/// What became of the store's work.
async fn worked<T>(work: tokio::task::JoinHandle<crate::store::Result<T>>) -> Result<T, No> {
    match work.await {
        Ok(Ok(done)) => return Ok(done),
        Ok(Err(e)) => eprintln!("infinity-scores: store: {e}"),
        Err(e) => eprintln!("infinity-scores: store: {e}"),
    }
    Err(No(StatusCode::INTERNAL_SERVER_ERROR, "STORE", 30))
}

impl From<Missing> for No {
    fn from(m: Missing) -> No {
        match m {
            Missing::Board => No(StatusCode::NOT_FOUND, "NO_BOARD", 0),
            Missing::Period => No::bad("PERIOD"),
        }
    }
}

/// Where somebody asks from, as far as one household goes. The TLS proxy on this machine, or beside it, says it for others:
/// it puts the address it sees at the end of what they claim.
fn network(from: SocketAddr, h: &HeaderMap) -> String {
    let said =
        || h.get_all("X-Forwarded-For").iter().next_back()?.to_str().ok()?.rsplit(',').next()?.trim().parse().ok();
    let near = match from.ip().to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    };
    let ip: IpAddr = if near { said().unwrap_or(from.ip()) } else { from.ip() };
    match ip.to_canonical() {
        IpAddr::V6(v6) => format!("{:x?}", &v6.segments()[..4]),
        v4 => v4.to_string(),
    }
}

#[derive(Deserialize)]
struct LineBody {
    id: String,
    #[serde(default)]
    name: String,
    value: i64,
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

async fn result(State(s): State<Arc<Service>>, Path(board): Path<String>, h: HeaderMap, body: Bytes) -> Answer {
    let me = s.who(&h, RESULTS).await?;
    let (b, mut told) = s.result(&board, &body)?;
    if !told.lines.contains_key(&me.id) {
        return Err(No::bad("NOT_IN_MATCH"));
    }
    for (who, line) in &mut told.lines {
        line.name = if *who == me.id { me.name.clone() } else { String::new() };
    }
    match b.word {
        Word::Server => Err(No(StatusCode::FORBIDDEN, "SERVER_ONLY", 0)),
        Word::Players if told.lines.len() < 2 => Err(No::bad("ALONE")),
        Word::Players => {
            let key: Key = (board, told.id);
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

async fn verdict(State(s): State<Arc<Service>>, Path(key): Path<Key>, h: HeaderMap) -> Answer {
    let me = s.who(&h, READS).await?;
    let v = lock(&s.matches).verdict(&key, &me.id);
    v.map(answer).ok_or(No(StatusCode::NOT_FOUND, "NO_MATCH", 0))
}

async fn server_result(State(s): State<Arc<Service>>, Path(board): Path<String>, h: HeaderMap, body: Bytes) -> Answer {
    let (b, told) = s.result(&board, &body)?;
    if b.word != Word::Server {
        return Err(No(StatusCode::FORBIDDEN, "NOT_THE_SERVERS", 0));
    }
    let refused = |code| No(StatusCode::UNAUTHORIZED, code, 0);
    let signature = h.get("Infinity-Signature").and_then(|v| v.to_str().ok()).unwrap_or_default();
    beholder_proto::verify(&told.key, signature, SIGNED_FOR, &s.boards.game, &board, &body)
        .map_err(|_| refused("SIGNATURE"))?;
    if told.to != s.address || beholder_proto::fresh(told.issued_at, unix()).is_err() {
        return Err(refused("STALE"));
    }
    let id = beholder_proto::listing_id(&told.key).ok_or(refused("SIGNATURE"))?;
    if !b.servers.iter().any(|known| *known == id || known == "*") {
        return Err(No(StatusCode::FORBIDDEN, "UNKNOWN_SERVER", 0));
    }
    // It has the names from their passes. Two servers may count their matches alike.
    s.count(b, &format!("{id}/{}", told.id), told.lines).await?;
    Ok(Json(json!({"state": "counts"})))
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    top: u8,
    #[serde(default)]
    period: String,
    #[serde(default)]
    first: u32,
    #[serde(default)]
    count: u32,
    #[serde(default)]
    around: String,
}

impl Which {
    /// How many lines to leave out, and how many to give.
    fn part(&self) -> (u32, u32) {
        (self.first.max(1) - 1, if self.count == 0 { 10 } else { self.count.min(MOST_ROWS) })
    }
}

/// An answer to somebody who reads. What everybody gets may be a minute old.
fn told(v: Value, reader: &Option<Player>) -> Response {
    let kept = if reader.is_some() { "private, no-store" } else { "public, max-age=60" };
    ([(header::CACHE_CONTROL, kept)], Json(v)).into_response()
}

fn lines(rows: &[Row], total: u32, reader: &Option<Player>) -> Response {
    let me = reader.as_ref().map(|p| p.id.as_str());
    told(json!({"lines": rows.iter().map(|r| r.json(me)).collect::<Vec<_>>(), "total": total}), reader)
}

async fn boards(
    State(s): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Query(q): Query<Which>,
    h: HeaderMap,
) -> Result<Response, No> {
    let reader = s.reader(&h, from).await?;
    let all = s.boards.all.clone();
    if q.top == 0 {
        return Ok(told(json!({"boards": all.iter().map(Board::json).collect::<Vec<_>>()}), &reader));
    }
    let with_top = move |s: &Store| {
        let one = |b: &Board| {
            let period = b.periods[0].name(unix());
            let first = s.rows(At { board: &b.id, period: &period }, 0, 1)?;
            let mut v = b.json();
            first.iter().for_each(|r| v["top"] = r.json(None));
            Ok(v)
        };
        all.iter().map(one).collect::<crate::store::Result<Vec<Value>>>()
    };
    Ok(told(json!({"boards": s.read(with_top).await?}), &reader))
}

async fn rows(
    State(s): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Path(board): Path<String>,
    Query(q): Query<Which>,
    h: HeaderMap,
) -> Result<Response, No> {
    // Only with a pass is there a "me".
    let reader = if q.around.is_empty() { s.reader(&h, from).await? } else { Some(s.who(&h, READS).await?) };
    let (b, period) = s.boards.find(&board, &q.period, unix())?;
    let (id, (skip, count)) = (b.id.clone(), q.part());
    let around = reader.as_ref().filter(|_| !q.around.is_empty()).map(|p| p.id.clone());
    let some = move |s: &Store| {
        let at = At { board: &id, period: &period };
        let rows = match around {
            Some(me) => s.around(at, &me, count)?.unwrap_or_default(),
            None => s.rows(at, skip, count)?,
        };
        Ok((rows, s.total(at)?))
    };
    let (rows, total) = s.read(some).await?;
    Ok(lines(&rows, total, &reader))
}

#[derive(Deserialize)]
struct Among {
    ids: Vec<String>,
}

async fn among(
    State(s): State<Arc<Service>>,
    Path(board): Path<String>,
    Query(q): Query<Which>,
    h: HeaderMap,
    body: Bytes,
) -> Result<Response, No> {
    let me = s.who(&h, READS).await?;
    let (b, period) = s.boards.find(&board, &q.period, unix())?;
    let a: Among = serde_json::from_slice(&body).map_err(|_| No::bad("BODY"))?;
    if a.ids.len() > MOST_IDS {
        return Err(No::bad("TOO_MANY"));
    }
    let (id, (skip, count)) = (b.id.clone(), q.part());
    let ids = s.theirs(&me.id, pass(&h), a.ids).await?;
    let some = move |s: &Store| s.among(At { board: &id, period: &period }, &ids, skip, count);
    let (rows, total) = s.read(some).await?;
    Ok(lines(&rows, total, &Some(me)))
}

async fn player(
    State(s): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Path(name): Path<String>,
    h: HeaderMap,
) -> Result<Response, No> {
    let reader = s.reader(&h, from).await?;
    let all = s.boards.all.clone();
    let career = move |s: &Store| {
        let Some((id, name)) = s.who_is(&name)? else { return Ok(None) };
        let (mut places, now) = (Vec::new(), unix());
        for (b, p) in all.iter().flat_map(|b| b.periods.iter().map(move |p| (b, p))) {
            let period = p.name(now);
            let at = At { board: &b.id, period: &period };
            if let Some(r) = s.row(at, &id)? {
                places.push(json!({"board": b.id, "period": p, "place": r.place, "of": s.total(at)?,
                    "value": r.score.score, "also": r.score.also}));
            }
        }
        Ok(Some(json!({"name": name, "places": places})))
    };
    let career = s.read(career).await?.ok_or(No(StatusCode::NOT_FOUND, "NO_PLAYER", 0))?;
    Ok(told(career, &reader))
}
