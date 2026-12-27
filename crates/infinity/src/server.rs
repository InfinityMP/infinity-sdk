// SPDX-License-Identifier: MIT
//! A game's own server: who its players are, whether they still may play, and its place in the list. Behind
//! `include/infinity_server.h`, and for servers in Rust.
//!
//! A pass is checked here, with the network's public keys and nobody asked. One thread does the rest when it is due:
//! the keys, the question who may no longer play, and the listing. The keys are kept beside the server's own key, so a
//! server that starts while the network is down lets players in too.

use crate::app::{id_ok, shown};
use crate::flood::Flood;
use crate::http::{Http, Method, QUICK, Reply};
use crate::listing::DATA;
use crate::own::{self, Accounts, No};
use crate::scores::{LINES, Line, board_ok, once};
use crate::token::{Bad, Keyring, Player};
use crate::{Log, base, canonical, clean, code};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use beholder_proto::{
    Announce, default_version_ok, listing_id, meta_ok, public_key_b64, region_ok, sign, valid_endpoint,
};
pub use beholder_proto::{Meta, MetaValue};
use ed25519_dalek::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Pace {
    /// The network is asked who may no longer play, and the listing is renewed.
    every: Duration,
    /// A listing that changed is renewed sooner, but not more often than this.
    soon: Duration,
    /// The keys are fetched again after this, and no sooner than `every` when a pass names one that is not there.
    keys: Duration,
    /// What did not work is tried again after this, and then less and less often.
    again: Duration,
}
const PACE: Pace = Pace {
    every: Duration::from_secs(30),
    soon: Duration::from_secs(10),
    keys: Duration::from_secs(3600),
    again: Duration::from_secs(5),
};
/// The most passes in one question, and questions at a time: the network takes 30 a minute.
const PASSES: usize = 32;
const QUESTIONS: usize = 12;
/// The most players whose friends are asked for in a row, and the most who may be them in one question.
const ASKED: usize = 16;
const AMONG: usize = 400;
/// The most friends of one, at a network that names them all.
const FRIENDS: usize = 500;
/// Passes made before the network said no to a player are worth nothing. None is good for longer than this.
const REMEMBER: u64 = 24 * 3600;
const GOODBYE: Duration = Duration::from_secs(2);
/// The most names remembered, and results waiting.
const NAMES: usize = 100_000;
const RESULTS: usize = 10_000;

#[derive(Clone, Default)]
pub struct Config {
    /// The app's secret, from its page: the same on all of its developer's servers, which it makes official. Empty: the server
    /// makes a key of its own, as one that a player runs.
    pub secret_key: String,
    /// The game's id. A secret says it too.
    pub game: String,
    pub version: String,
    /// The address players connect to: passes are made out to it.
    pub address: String,
    /// Where the server's own key is, made on the first start when it has no secret. What else it keeps is beside it.
    pub key_file: PathBuf,
    pub identity: String,
    pub beholder: String,
    /// The address of a records server that takes this server's results. Empty: there is none, as for a server that keeps
    /// its leaderboards itself.
    pub records: String,
    /// The server also keeps name-and-PIN accounts of its own, beside its key.
    pub own_accounts: bool,
    pub log: Log,
}

/// What the list says of the server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub name: String,
    pub region: String,
    pub players: u32,
    pub max: u32,
    /// What else players and pages should know.
    pub details: Meta,
}

struct Seated {
    player: Player,
    pass: String,
    /// When the network was last asked about them.
    asked: Option<Instant>,
    /// Proves who they are for as long as they are here.
    ticket: String,
    /// The accounts of their friends, and when the network said so.
    friends: Option<(Instant, Vec<String>)>,
    /// The friends are to be asked for with this pass.
    ask: bool,
}

/// A match's result on its way to the leaderboards.
struct Reported {
    board: String,
    body: Value,
}

#[derive(Default)]
struct State {
    seated: HashMap<String, Seated>,
    /// Whose a ticket is, by account.
    tickets: HashMap<String, String>,
    /// Those whose passes were good, by account: results name them.
    names: HashMap<String, String>,
    results: VecDeque<Reported>,
    gone: VecDeque<Player>,
    /// The accounts of those, and when (Unix seconds).
    refused: HashMap<String, u64>,
    /// When the keys last came.
    keys: Option<Instant>,
    shown: Option<Info>,
    /// The list does not say what [`State::shown`] says.
    changed: bool,
    stop: bool,
}

impl State {
    fn sit(&mut self, player: Player, pass: String) {
        let before = self.seated.remove(&player.id);
        // One who comes in again keeps the ticket, which another part of their game may have.
        let (ticket, friends) = match before {
            Some(b) => (b.ticket, b.friends),
            None => (URL_SAFE_NO_PAD.encode(crate::line::random::<24>()), None),
        };
        self.tickets.insert(ticket.clone(), player.id.clone());
        let ask = !player.own();
        self.seated.insert(player.id.clone(), Seated { player, pass, asked: None, ticket, friends, ask });
    }

    fn rise(&mut self, id: &str) -> Option<Player> {
        let s = self.seated.remove(id)?;
        self.tickets.remove(&s.ticket);
        Some(s.player)
    }
}

struct Shared {
    config: Config,
    pace: Pace,
    key: SigningKey,
    /// The key is the app's secret.
    official: bool,
    ring: Mutex<Keyring>,
    /// The server's own accounts, when it keeps any.
    own: Option<Mutex<Accounts>>,
    flood: Mutex<Flood>,
    state: Mutex<State>,
    wake: Condvar,
}

pub struct Server {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

fn unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Windows' word for a file somebody else has open.
const SHARED: i32 = if cfg!(windows) { 32 } else { i32::MIN };

/// A key's 32 bytes as base64, in either alphabet, padded or not: what other servers of the network keep is read too.
fn seed_in(text: &[u8]) -> Option<[u8; 32]> {
    let text = text.iter().map(|b| match b {
        b'-' => b'+',
        b'_' => b'/',
        b => *b,
    });
    let text: Vec<u8> = text.collect();
    let end = text.iter().rposition(|b| *b != b'=')? + 1;
    STANDARD_NO_PAD.decode(&text[..end]).ok()?.try_into().ok()
}

/// The server's key: the one it was given, else that in the file, made when there is none. The file stays locked while the
/// server runs: two with one key would take each other's place in the list.
fn own_key(path: &Path, given: Option<SigningKey>) -> Result<(SigningKey, File), String> {
    let mut open = File::options();
    open.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    // Others may read it, for a copy, but no second server may open it.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut open, 1);
    let wrong = |e: std::io::Error| format!("{}: {e}", path.display());
    let taken = || format!("{}: another server is running with this file", path.display());
    let mut file = open.open(path).map_err(|e| if e.raw_os_error() == Some(SHARED) { taken() } else { wrong(e) })?;
    #[cfg(unix)]
    if !crate::lock_file(&file) {
        return Err(taken());
    }
    if let Some(key) = given {
        return Ok((key, file));
    }
    let mut kept = Vec::new();
    file.read_to_end(&mut kept).map_err(wrong)?;
    if kept.trim_ascii().is_empty() {
        let key = SigningKey::from_bytes(&crate::line::random());
        file.rewind().and_then(|()| writeln!(file, "{}", B64.encode(key.to_bytes()))).map_err(wrong)?;
        return Ok((key, file));
    }
    // Never written over: it may be the one the network knows as official.
    // Servers from before the SDK kept the bare 32 bytes.
    let bare = <[u8; 32]>::try_from(kept.as_slice()).ok();
    let seed = bare.or_else(|| seed_in(kept.trim_ascii()));
    let seed = seed.ok_or_else(|| format!("{}: this is not a server's key", path.display()))?;
    Ok((SigningKey::from_bytes(&seed), file))
}

/// What is wrong with the server at `address` with this key, by the network's list of apps, for whoever runs it. `secret`: the key
/// was given to it as the app's secret. None: nothing.
fn unknown_there(apps: &Value, game: &str, address: &str, key: &SigningKey, secret: bool) -> Option<String> {
    let Some(app) = apps["apps"].as_array()?.iter().find(|a| a["id"].as_str() == Some(game)) else {
        return Some(format!("Infinity has no app {game}, so nobody gets a pass: its developer makes one on the site"));
    };
    let public = key.verifying_key().to_bytes();
    let ours =
        |s: &&Value| s["publicKey"].as_str().and_then(|k| URL_SAFE_NO_PAD.decode(k).ok()).is_some_and(|k| k == public);
    let keys = app["serverKeys"].as_array().map_or(&[][..], Vec::as_slice);
    let known = keys.iter().find(ours);
    match (app["state"].as_str()?, app["servers"].as_str()?) {
        (state @ ("paused" | "banned"), _) => Some(format!("the app {game} is {state}, so nobody gets a pass")),
        // A server for leaderboards alone.
        (_, "none") if app["records"].as_str().is_some_and(|r| !r.is_empty()) => app["records"]
            .as_str()
            .filter(|a| !a.eq_ignore_ascii_case(address))
            .map(|a| format!("the records server of the app {game} is {a}, and this one runs as {address}: nobody gets a pass for it")),
        // The list says which records server a public app has, and not that of one in test.
        ("test", "none") => Some(format!(
            "the app {game} has no servers: nobody gets a pass, unless this is the records server on the app's page"
        )),
        (_, "none") => Some(format!(
            "the app {game} has no servers, so nobody gets a pass: its developer changes that on the app's page"
        )),
        (_, servers) if known.is_none() && secret => Some(format!(
            "the secret this server has is not one of the app {game}'s (mistyped, or ended), so {}: see the app's page",
            match servers {
                "anyone" => "it is listed as anybody's server",
                _ if keys.is_empty() => "it is not in the list, and nobody gets a pass",
                _ => "it is not in the list",
            }
        )),
        (_, "listed") if known.is_none() => Some(format!(
            "this server does not have the secret of the app {game}, so it is not in the list: its developer finds that on \
             the app's page"
        )),
        // One that was there before the apps, where no other address counts. While an app is in test, that is not told.
        (_, "listed") if !keys.iter().any(|k| k["shared"] == true) => known?["address"]
            .as_str()
            .filter(|a| !a.eq_ignore_ascii_case(address))
            .map(|a| format!("this server is known as {a}, and runs as {address}: nobody gets a pass for the second")),
        _ => None,
    }
}
/// So many gone at once, or everybody, is a fault of the network and not a wave of bans.
fn believable(gone: usize, asked: usize) -> bool {
    asked < 3 || gone < asked && (asked < 8 || gone * 2 <= asked)
}

fn beside(key_file: &Path, more: &str) -> PathBuf {
    let mut name = key_file.as_os_str().to_owned();
    name.push(more);
    name.into()
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ring(&self) -> MutexGuard<'_, Keyring> {
        self.ring.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keys_file(&self) -> PathBuf {
        beside(&self.config.key_file, ".network")
    }

    /// The network's keys as they were when the server last ran.
    fn remember_keys(&self) {
        let kept = std::fs::read(self.keys_file()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(kept) = kept.filter(|k| k["identity"].as_str() == Some(&canonical(&self.config.identity))) {
            self.ring().fill(&kept);
        }
    }

    fn fetch_keys(&self, http: &Http) -> Result<(), String> {
        let url = format!("{}/identity/v1/keys", base(&self.config.identity));
        let r = http.send(Method::Get, &url, &[], None, QUICK)?;
        if !r.ok() || !self.ring().fill(&r.body) {
            return Err(r.why());
        }
        self.lock().keys = Some(Instant::now());
        let keep = json!({"identity": canonical(&self.config.identity), "keys": r.body["keys"], "gameAliases": r.body["gameAliases"]});
        let _ = std::fs::write(self.keys_file(), keep.to_string());
        Ok(())
    }

    /// Asks whether the network knows this server. A network without apps knows none, and takes them all.
    fn check_app(&self, http: &Http, said: &mut Option<String>) -> Result<(), String> {
        let c = &self.config;
        let r = http.send(Method::Get, &format!("{}/identity/v1/apps", base(&c.identity)), &[], None, QUICK)?;
        if !r.ok() && r.status != 404 {
            return Err(r.why());
        }
        let game = self.ring().kept(&c.game).to_string();
        let now = unknown_there(&r.body, &game, &c.address, &self.key, self.official);
        if *said != now {
            c.log.line(now.as_deref().unwrap_or("Infinity knows this server now"));
            *said = now;
        }
        Ok(())
    }

    /// Asks which of those who play here no longer may.
    fn check_seated(&self, http: &Http) -> Result<(), String> {
        // Those who waited longest first, so that a full server gets round to everybody.
        let s = self.lock();
        let network = s.seated.iter().filter(|(_, s)| !s.player.own());
        let mut all: Vec<_> = network.map(|(id, s)| (s.asked, id.clone(), s.pass.clone())).collect();
        drop(s);
        all.sort_unstable();
        let url = format!("{}/identity/v1/seats/check", base(&self.config.identity));
        for some in all.chunks(PASSES).take(QUESTIONS) {
            let passes: Vec<&str> = some.iter().map(|s| s.2.as_str()).collect();
            let body = json!({"aud": self.config.address, "tokens": passes}).to_string();
            let r = http.send(Method::Post, &url, &[], Some(body.as_bytes()), QUICK)?;
            if !r.ok() {
                return Err(r.why());
            }
            let mut s = self.lock();
            for (_, id, _) in some {
                s.seated.get_mut(id).into_iter().for_each(|p| p.asked = Some(Instant::now()));
            }
            let gone = r.body["gone"].as_array().map_or(&[][..], Vec::as_slice);
            if !believable(gone.len(), some.len()) {
                return Err(format!("{} of {} players are gone at once: nobody is put out", gone.len(), some.len()));
            }
            for g in gone {
                let Some((_, id, pass)) = g["index"].as_u64().and_then(|n| some.get(n as usize)) else { continue };
                // Not one who left, or came in anew, while we asked.
                if s.seated.get(id).is_some_and(|p| p.pass == *pass)
                    && let Some(p) = s.rise(id)
                {
                    let reason = clean(g["reason"].as_str().unwrap_or("no reason"), 40);
                    self.config.log.line(&format!("{} may no longer play: {reason}", p.name));
                    let now = unix();
                    s.refused.retain(|_, at| *at + REMEMBER > now);
                    s.refused.insert(id.clone(), now);
                    s.gone.push_back(p);
                }
            }
        }
        Ok(())
    }

    /// Asks who the friends are of those who came in since the last time.
    fn ask_friends(&self, http: &Http) -> Result<(), String> {
        let s = self.lock();
        let new = s.seated.values().filter(|p| p.ask).take(ASKED);
        let new: Vec<_> = new.map(|p| (p.player.id.clone(), p.pass.clone())).collect();
        let here = s.seated.values().filter(|p| !p.player.own());
        let here: Vec<_> = here.map(|p| p.player.id.clone()).collect();
        drop(s);
        for (id, pass) in new {
            let friends = self.friends_among(http, &pass, &here)?;
            // Not for one who came in anew while we asked: their new pass is asked with next.
            if let Some(p) = self.lock().seated.get_mut(&id).filter(|p| p.pass == pass) {
                p.ask = false;
                // A pass that ran out before the network answered says nothing.
                if let Some(friends) = friends {
                    p.friends = Some((Instant::now(), friends));
                }
            }
        }
        Ok(())
    }

    /// Which of those here are friends of the one who brought this pass. Who comes in later is asked about then, and theirs
    /// is the later word. None: the network does not say.
    fn friends_among(&self, http: &Http, pass: &str, here: &[String]) -> Result<Option<Vec<String>>, String> {
        let at = |what: &str| format!("{}/identity/v1/{what}", base(&self.config.identity));
        let read = |r: Reply, list: &str, id: fn(&Value) -> Option<&str>| {
            if r.status == 429 || r.status >= 500 {
                return Err(r.why());
            }
            let all = r.body[list].as_array().map_or(&[][..], Vec::as_slice).iter().take(FRIENDS);
            Ok(r.ok().then(|| all.filter_map(|f| Some(clean(id(f)?, 63))).collect::<Vec<_>>()))
        };
        let mut friends = Vec::new();
        for some in here.chunks(AMONG) {
            let body = json!({"token": pass, "among": some}).to_string();
            let r = http.send(Method::Post, &at("seats/friends"), &[], Some(body.as_bytes()), QUICK)?;
            if r.status == 404 {
                // A network from before that question names all of them.
                let r = http.send(
                    Method::Get,
                    &at("friends/names"),
                    &[("Authorization", &format!("Bearer {pass}"))],
                    None,
                    QUICK,
                )?;
                return read(r, "friendAccounts", |f| f["uid"].as_str());
            }
            match read(r, "friends", Value::as_str)? {
                Some(them) => friends.extend(them),
                None => return Ok(None),
            }
        }
        Ok(Some(friends))
    }
    fn ask_beholder(&self, http: &Http, what: &str, body: &[u8], wait: Duration) -> Result<(), String> {
        let game = &self.config.game;
        let url = format!("{}/v2/{game}/{what}", self.config.beholder.trim_end_matches('/'));
        let signature = sign(&self.key, what, game, "", body);
        let r = http.send(Method::Post, &url, &[("Beholder-Signature", &signature)], Some(body), wait)?;
        if r.ok() { Ok(()) } else { Err(r.why()) }
    }

    fn announce(&self, http: &Http, s: &Info) -> Result<(), String> {
        let c = &self.config;
        let a = Announce {
            public_key: public_key_b64(&self.key),
            issued_at: unix(),
            name: s.name.clone(),
            region: s.region.clone(),
            version: c.version.clone(),
            players: s.players.min(s.max),
            capacity: s.max,
            meta: s.details.clone(),
            endpoint: Some(c.address.clone()),
            // The list takes only public addresses: a network on this computer has none.
            identity: Some(base(&c.identity)).filter(|i| valid_endpoint(i)),
            candidates: Vec::new(),
            nat: None,
        };
        self.ask_beholder(http, "announce", &serde_json::to_vec(&a).map_err(|e| e.to_string())?, QUICK)
    }

    /// Sends the results that wait. One the service will never take is dropped.
    fn send_results(&self, http: &Http) -> Result<(), String> {
        let (game, records) = (&self.config.game, base(&self.config.records));
        loop {
            let Some((board, mut body)) = self.lock().results.front().map(|r| (r.board.clone(), r.body.clone())) else {
                return Ok(());
            };
            body["to"] = records.clone().into();
            body["publicKey"] = public_key_b64(&self.key).into();
            body["issuedAt"] = unix().into();
            let body = body.to_string();
            let signature = sign(&self.key, "result", game, &board, body.as_bytes());
            let url = format!("{records}/v1/boards/{board}/server-results");
            let head = [("Infinity-Signature", signature.as_str())];
            let r = http.send(Method::Post, &url, &head, Some(body.as_bytes()), QUICK)?;
            if r.status == 429 || r.status >= 500 {
                return Err(r.why());
            }
            if !r.ok() {
                self.config.log.line(&format!("a result for {board} was not taken: {}", r.why()));
            }
            self.lock().results.pop_front();
        }
    }

    fn withdraw(&self, http: &Http) {
        let mut w = json!({"publicKey": public_key_b64(&self.key), "issuedAt": unix()});
        // The other servers with the secret stay.
        if self.official {
            w["endpoint"] = self.config.address.clone().into();
        }
        let _ = self.ask_beholder(http, "withdraw", w.to_string().as_bytes(), GOODBYE);
    }

    /// The server's thread.
    fn run(&self) {
        let http = Http::default();
        let now = Instant::now();
        let mut keys = Work { due: now, what: "the network's keys", ..Work::default() };
        let mut seats = Work { due: now, what: "the question who may still play", ..Work::default() };
        let mut friends = Work { due: now, what: "the question who is friends", ..Work::default() };
        let mut list = Work { due: now, what: "the listing", ..Work::default() };
        let mut results = Work { due: now, what: "the results for the leaderboards", ..Work::default() };
        let mut app = Work { due: now, what: "the network's list of apps", ..Work::default() };
        let (mut listed, mut unknown) = (false, None);
        let Pace { every, soon, keys: refresh, again } = self.pace;
        loop {
            let (shown, seated, new, reported, a_game_s) = {
                let s = self.lock();
                if s.stop {
                    break;
                }
                // One that is in no list, that nobody plays on and that has no app's secret may be anything.
                let a_game_s = self.official || s.shown.is_some() || !s.seated.is_empty();
                // What changed is told soon; nobody to ask about, and nothing to list, is no work.
                let missed = self.ring().missed;
                let new = s.seated.values().any(|p| p.ask);
                let next = [
                    if missed { keys.due.min(keys.done + every) } else { keys.due },
                    if s.seated.is_empty() { keys.due } else { seats.due },
                    if new { friends.due } else { keys.due },
                    if s.results.is_empty() { keys.due } else { results.due },
                    match (&s.shown, s.changed) {
                        (None, _) => keys.due,
                        // One that could not be told waits its turn.
                        (_, true) if list.wrong.is_none() => list.due.min(list.done + soon),
                        _ => list.due,
                    },
                    if a_game_s { app.due } else { keys.due },
                ];
                let now = Instant::now();
                if missed && now >= next[0] {
                    keys.due = now;
                }
                if s.shown.is_some() && now >= next[4] {
                    list.due = now;
                }
                let wait = next.iter().min().expect("six").saturating_duration_since(now);
                if !wait.is_zero() {
                    let _ = self.wake.wait_timeout(s, wait);
                    continue;
                }
                (s.shown.clone(), !s.seated.is_empty(), new, !s.results.is_empty(), a_game_s)
            };
            let log = &self.config.log;
            if Instant::now() >= keys.due {
                let r = self.fetch_keys(&http);
                keys.did(r, refresh, again, log);
            }
            if seated && Instant::now() >= seats.due {
                let r = self.check_seated(&http);
                seats.did(r, every, again, log);
            }
            if new && Instant::now() >= friends.due {
                let r = self.ask_friends(&http);
                friends.did(r, Duration::ZERO, again, log);
            }
            if reported && Instant::now() >= results.due {
                let r = self.send_results(&http);
                results.did(r, Duration::ZERO, again, log);
            }
            if let Some(shown) = shown
                && Instant::now() >= list.due
            {
                let r = self.announce(&http, &shown);
                if r.is_ok() {
                    listed = true;
                    let mut s = self.lock();
                    s.changed = s.shown.as_ref() != Some(&shown);
                }
                list.did(r, every, again, log);
            }
            if a_game_s && Instant::now() >= app.due {
                let r = self.check_app(&http, &mut unknown);
                app.did(r, refresh, again, log);
            }
        }
        if listed {
            self.withdraw(&http);
        }
    }
}

/// Something the thread does now and then.
struct Work {
    due: Instant,
    done: Instant,
    what: &'static str,
    /// Said once, not each time.
    wrong: Option<String>,
    misses: u32,
}

impl Default for Work {
    fn default() -> Work {
        let now = Instant::now();
        Work { due: now, done: now, what: "", wrong: None, misses: 0 }
    }
}

impl Work {
    fn did(&mut self, r: Result<(), String>, every: Duration, again: Duration, log: &Log) {
        self.done = Instant::now();
        match r {
            Ok(()) => {
                if self.wrong.take().is_some() {
                    log.line(&format!("{}: works again", self.what));
                }
                (self.misses, self.due) = (0, self.done + every);
            }
            Err(e) => {
                if self.wrong.as_ref() != Some(&e) {
                    log.line(&format!("{}: {e}", self.what));
                    self.wrong = Some(e);
                }
                self.due = self.done + (again * (1 << self.misses.min(4))).min(Duration::from_secs(60));
                self.misses += 1;
            }
        }
    }
}

impl Server {
    /// Err: why not, in plain words.
    pub fn open(config: Config) -> Result<Server, String> {
        Server::start(config, PACE)
    }

    fn start(config: Config, pace: Pace) -> Result<Server, String> {
        let mut config = Config { address: config.address.trim().trim_end_matches('/').into(), ..config };
        let key = match std::mem::take(&mut config.secret_key) {
            none if none.trim().is_empty() => None,
            text => {
                let (id, key) = crate::app::server_key(&text)?;
                if config.game.is_empty() {
                    config.game = id;
                } else if config.game != id {
                    return Err(format!("the secret is of the game {id}, and not of {}", shown(&config.game)));
                }
                Some(key)
            }
        };
        if !id_ok(&config.game) {
            return Err(format!("{} is not a game's id: 3 to 24 of a-z and 0-9", shown(&config.game)));
        }
        if !default_version_ok(&config.version) {
            return Err(format!("{} is not a version", shown(&config.version)));
        }
        let at = config.address.split_once("://").filter(|(scheme, _)| matches!(*scheme, "https" | "http"));
        // What the network makes passes out to.
        let host_ok = |h: &str| {
            !h.is_empty()
                && !h.starts_with(':')
                && h.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b))
        };
        if !at.is_some_and(|(_, host)| host_ok(host)) || config.address.len() > 200 {
            return Err(format!("{} is not a server's address: https://host:port", shown(&config.address)));
        }
        let official = key.is_some();
        let (key, lock) = own_key(&config.key_file, key)?;
        // What a records server's boards name it by, and an operator who makes it official.
        let id = listing_id(&public_key_b64(&key)).expect("a key's id");
        let has = if official {
            format!("this server has the secret of {}", config.game)
        } else {
            "this server has a key of its own".into()
        };
        config.log.line(&format!("{has}, with the public key {id}"));
        let own = match config.own_accounts {
            true => Some(Mutex::new(Accounts::open(&beside(&config.key_file, ".accounts"))?)),
            false => None,
        };
        let shared = Arc::new(Shared {
            own,
            ring: Mutex::new(Keyring::new(&config.identity)),
            config,
            pace,
            key,
            official,
            flood: Mutex::default(),
            state: Mutex::default(),
            wake: Condvar::new(),
        });
        shared.remember_keys();
        let its = shared.clone();
        let run = move || {
            // The key's file is ours until the thread is done.
            let _lock = lock;
            its.run();
        };
        let thread = std::thread::Builder::new().name("infinity-server".into()).spawn(run);
        Ok(Server { shared, thread: Some(thread.map_err(|e| e.to_string())?) })
    }

    /// Who brings this pass. Err: [`code::REFUSED`], or [`code::WAIT`] while the network's keys are on their way. For an
    /// account of the server's own, which is made here when its player asked for that, also [`code::GONE`]: there is none
    /// of this name; and [`code::FULL`]: too many wrong PINs, or new accounts.
    pub fn check(&self, pass: &str) -> Result<Player, i32> {
        if own::is_own(pass) {
            self.own(|a, at| a.check(pass, at, unix(), Instant::now()))
        } else {
            self.read(pass, &self.shared.config.game, unix())
        }
    }

    /// Asks the server's own accounts something, with the server's address.
    fn own<R>(&self, what: impl FnOnce(&mut Accounts, &str) -> Result<R, No>) -> Result<R, i32> {
        let Some(own) = &self.shared.own else { return Err(code::REFUSED) };
        let r = what(&mut own.lock().unwrap_or_else(|e| e.into_inner()), &self.shared.config.address);
        r.map_err(|no| match no {
            No::Bad | No::Wrong => code::REFUSED,
            No::Nobody => code::GONE,
            No::TooMany => code::FULL,
            No::Disk => {
                self.shared.config.log.line("the server's own accounts cannot be written down: is the disk full?");
                code::REFUSED
            }
        })
    }

    /// The next one who makes an account of this name has this account, with a PIN they choose: for a player who forgot
    /// theirs, or whose account somebody else uses. Whoever plays with it now is gone.
    pub fn own_reset(&self, id: &str) -> i32 {
        self.own_end(id, Accounts::reset)
    }

    /// Forgets an account of the server's own.
    pub fn own_remove(&self, id: &str) -> i32 {
        self.own_end(id, Accounts::remove)
    }

    fn own_end(&self, id: &str, what: fn(&mut Accounts, &str) -> Result<(), No>) -> i32 {
        if let Err(e) = self.own(|a, _| what(a, id)) {
            return e;
        }
        let mut s = self.shared.lock();
        if let Some(p) = s.rise(id) {
            s.gone.push_back(p);
        }
        code::OK
    }

    fn read(&self, pass: &str, game: &str, now: u64) -> Result<Player, i32> {
        let mut ring = self.shared.ring();
        let first = !ring.missed;
        let r = ring.check(pass, &self.shared.config.address, game, now);
        let wake = first && ring.missed;
        drop(ring);
        let mut s = self.shared.lock();
        // With the lock: the thread looks for a missing key under it, and would sleep through a call that comes in between.
        if wake {
            self.shared.wake.notify_all();
        }
        match r {
            Ok(p) if s.refused.get(&p.id).is_some_and(|at| p.since <= *at) => Err(code::REFUSED),
            Ok(p) => {
                if s.names.len() >= NAMES {
                    s.names.clear();
                }
                s.names.insert(p.id.clone(), p.name.clone());
                Ok(p)
            }
            // It names a key that is not among those that came just now: there is no such key.
            Err(Bad::UnknownKey) if !s.keys.is_some_and(|at| at.elapsed() < self.shared.pace.every) => Err(code::WAIT),
            Err(_) => Err(code::REFUSED),
        }
    }

    /// The player who brought this pass plays here now.
    pub fn entered(&self, pass: &str) -> i32 {
        // It was good a moment ago, when it was checked: it may be out of date by now.
        let player = match own::is_own(pass) {
            true => self.own(|a, at| a.whose(pass, at).ok_or(No::Bad)).ok(),
            false => {
                let c = &self.shared.config;
                self.shared.ring().signed(pass, &c.address, &c.game).ok()
            }
        };
        let Some(player) = player else { return code::REFUSED };
        self.shared.lock().sit(player, pass.into());
        self.shared.wake.notify_all();
        code::OK
    }

    pub fn left(&self, id: &str) -> i32 {
        match self.shared.lock().rise(id) {
            Some(_) => code::OK,
            None => code::GONE,
        }
    }

    /// A short text that proves who this player is while they are here, also when their pass is long out of date.
    pub fn ticket(&self, id: &str) -> Option<String> {
        self.shared.lock().seated.get(id).map(|p| p.ticket.clone())
    }

    /// Who brings this ticket, if they are still here.
    pub fn ticket_check(&self, ticket: &str) -> Option<Player> {
        let s = self.shared.lock();
        s.tickets.get(ticket).and_then(|id| s.seated.get(id)).map(|p| p.player.clone())
    }

    /// Those who play here and are friends of this one, who has to be here too. Of two lists, the one that came later is
    /// believed: a friendship may have ended.
    pub fn friends(&self, id: &str) -> Option<Vec<Player>> {
        let s = self.shared.lock();
        let me = s.seated.get(id)?;
        let has = |p: &Seated, id: &str| p.friends.as_ref().map(|(at, all)| (*at, all.iter().any(|f| f == id)));
        let friend = |p: &&Seated| [has(me, &p.player.id), has(p, id)].into_iter().flatten().max().is_some_and(|l| l.1);
        let mut all: Vec<Player> = s.seated.values().filter(friend).map(|p| p.player.clone()).collect();
        all.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Some(all)
    }

    /// Whether `who` (an address or anything else that names them) may do `what` once more: `burst` times at once, and
    /// then `per_minute` a minute.
    pub fn allow(&self, what: &str, who: &str, burst: u32, per_minute: u32) -> bool {
        let mut flood = self.shared.flood.lock().unwrap_or_else(|e| e.into_inner());
        flood.allow(what, who, burst, per_minute, Instant::now())
    }

    /// The next player who may no longer play.
    pub fn gone(&self) -> Option<Player> {
        self.shared.lock().gone.pop_front()
    }

    /// A match's result, for a board that takes this server's word. `the_match`: another text for each match. The names in
    /// the lines are not looked at: the passes said who they are, and one who brought none is left out.
    pub fn report(&self, board: &str, the_match: &str, lines: Vec<Line>) -> i32 {
        if !board_ok(board) || board.contains(':') || the_match.is_empty() || lines.len() > LINES {
            return code::ARGUMENT;
        }
        if self.shared.config.records.is_empty() {
            self.shared.config.log.line("no leaderboards: this server names no records server");
            return code::REFUSED;
        }
        let mut s = self.shared.lock();
        let known = |l: Line| s.names.get(&l.id).map(|name| Line { name: name.clone(), ..l });
        let lines = once(lines.into_iter().filter_map(known).collect());
        if lines.is_empty() || !lines.iter().all(Line::good) {
            return code::ARGUMENT;
        }
        if s.results.len() >= RESULTS {
            return code::REFUSED;
        }
        // Whatever the game calls its matches: the service wants an id.
        let id: String = Sha256::digest(the_match)[..16].iter().map(|b| format!("{b:02x}")).collect();
        let body = json!({"match": id, "lines": lines.iter().map(Line::json).collect::<Vec<_>>()});
        s.results.push_back(Reported { board: board.into(), body });
        drop(s);
        self.shared.wake.notify_all();
        code::WAIT
    }

    pub fn announce(&self, info: Info) -> i32 {
        let info = Info { name: clean(&info.name, 48), ..info };
        let fits = serde_json::to_string(&info.details).is_ok_and(|t| t.len() <= DATA);
        if info.name.is_empty()
            || !region_ok(&info.region)
            || info.max == 0
            || !(meta_ok(&info.details) && fits)
            || !valid_endpoint(&self.shared.config.address)
        {
            return code::ARGUMENT;
        }
        let shown = Some(info);
        let mut s = self.shared.lock();
        if s.shown != shown {
            (s.shown, s.changed) = (shown, true);
            drop(s);
            self.shared.wake.notify_all();
        }
        code::OK
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests;
