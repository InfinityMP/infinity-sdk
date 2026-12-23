// SPDX-License-Identifier: MIT
//! The session at the Identity Provider: signed in with the shared account, once, and again only when the Identity
//! Provider says the session is over or the player changed the account in the Launcher.
//!
//! Manners: a refused sign-in is not repeated for a minute (a wrong PIN for fifteen: tries are counted), a service that
//! does not answer is asked again after 5 s, doubling to 2 minutes, and `Retry-After` is honoured.

use crate::account::{self, Account, Lookup};
use crate::http::{Http, Method, QUICK, Reply};
use crate::{Log, code};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const API: &str = "/identity/v1";
/// The longest `Retry-After` followed.
const MAX_WAIT: Duration = Duration::from_secs(900);

/// Why a call did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Nobody is signed in on this device.
    SignedOut,
    /// The Identity Provider could not be reached.
    Unreachable { retry: Duration },
    /// It said no: its code, and how long to leave it alone.
    Refused { code: String, retry: Duration },
}

impl Trouble {
    /// For the player.
    pub fn words(&self) -> String {
        match self {
            Trouble::SignedOut => "Sign in to Infinity first.".into(),
            Trouble::Unreachable { .. } => "Infinity cannot be reached right now.".into(),
            Trouble::Refused { code, .. } => match code.as_str() {
                "PIN_WRONG" | "PROFILE_NOT_FOUND" | "PRESENCE_NOT_FOUND" => {
                    "Your Infinity sign-in is no longer valid. Sign in again.".into()
                }
                "BANNED" => "This Infinity account is banned.".into(),
                "DISCORD_REQUIRED" => {
                    "Your gamertag must be tied to Discord to play online. The Infinity Launcher shows how.".into()
                }
                "PRIVACY_REQUIRED" => "Accept the Infinity privacy policy first.".into(),
                "RATE_LIMITED" => "Too many tries. Wait a little and try again.".into(),
                "ACCOUNT_UNREADABLE" => "The Infinity sign-in on this device cannot be read. Sign in again.".into(),
                other => format!("Infinity said no ({other})."),
            },
        }
    }

    /// As in `infinity.h`.
    pub fn error(&self) -> i32 {
        match self {
            Trouble::SignedOut => code::SIGNED_OUT,
            Trouble::Unreachable { .. } => code::OFFLINE,
            Trouble::Refused { .. } => code::REFUSED,
        }
    }

    /// It is worth asking again: the service is away, or busy.
    pub fn passes(&self) -> bool {
        match self {
            Trouble::SignedOut => false,
            Trouble::Unreachable { .. } => true,
            Trouble::Refused { code, .. } => ["RATE_LIMITED", "BUSY", "STORE"].contains(&code.as_str()),
        }
    }

    /// How long to wait before asking again.
    pub fn retry(&self) -> Duration {
        match self {
            Trouble::SignedOut => Duration::from_secs(3),
            Trouble::Unreachable { retry } | Trouble::Refused { retry, .. } => *retry,
        }
    }
}

/// How long a pass for one of the network's services is used. It is good for ten minutes.
const PASS_FOR: Duration = Duration::from_secs(300);

/// A session: `number` grows with every sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Signed {
    token: String,
    pub name: String,
    pub number: u64,
    /// The service makes passes out to one game when asked to. One from before that takes no question that names a game.
    for_a_game: bool,
}

#[derive(Default)]
struct Inner {
    signed: Option<Signed>,
    /// The account `signed` or `hold` is about.
    account: Option<Account>,
    /// No sign-in before this, and why.
    hold: Option<(Instant, Trouble)>,
    count: u64,
    /// Failed tries to reach the service in a row.
    misses: u32,
    /// The game ends: nobody signs in again.
    over: bool,
    /// By the service they are for: the sign-in they are of, the pass, and since when.
    passes: HashMap<String, (u64, String, Instant)>,
}

pub struct Session {
    log: Log,
    http: Http,
    base: String,
    /// What its passes are good for.
    game: String,
    /// Reads the shared store.
    read: Box<dyn Fn() -> Lookup + Send + Sync>,
    /// Where that is.
    file: Option<PathBuf>,
    inner: Mutex<Inner>,
}

/// What a refusal asks for: `Retry-After`, else a minute (a quarter of an hour for a wrong PIN).
fn refused(r: &Reply) -> Trouble {
    let code = r.code();
    let usual = Duration::from_secs(if code == "PIN_WRONG" { 900 } else { 60 });
    Trouble::Refused { retry: r.retry_after.unwrap_or(usual).clamp(Duration::from_secs(1), MAX_WAIT), code }
}

impl Session {
    /// `folder`: where the shared account file is, when it is not in its usual place.
    pub fn new(log: Log, http: Http, identity: &str, game: &str, folder: Option<PathBuf>) -> Session {
        let base = crate::base(identity);
        let file = folder.map(|d| d.join(account::FILE)).or_else(account::path);
        let (at, from) = (base.clone(), file.clone());
        let read = move || from.as_ref().map_or(Lookup::SignedOut, |f| account::load_from(f, &at));
        Session { file, game: game.into(), ..Session::with_reader(log, http, &base, Box::new(read)) }
    }

    fn with_reader(log: Log, http: Http, base: &str, read: Box<dyn Fn() -> Lookup + Send + Sync>) -> Session {
        Session { log, http, base: base.into(), game: String::new(), read, file: None, inner: Mutex::default() }
    }

    /// Signs this account in, in every Infinity game on this computer. Err: why not.
    pub fn keep(&self, a: &Account) -> Result<(), String> {
        account::put(self.file.as_ref().ok_or("no folder for the account file")?, &self.base, a, true)
    }

    /// Signs the player out of every Infinity game on this computer.
    pub fn sign_out(&self) -> Result<(), String> {
        match ((self.read)(), &self.file) {
            (Lookup::SignedIn(a), Some(f)) => account::remove(f, &self.base, &a.name)?,
            (Lookup::Unreadable(why), _) => return Err(why),
            _ => {}
        }
        // Offline at once, and not when the service notices.
        let _ = self.signed();
        Ok(())
    }

    pub fn http(&self) -> &Http {
        &self.http
    }

    pub fn identity(&self) -> &str {
        &self.base
    }

    /// The account on this device, whether or not the service answers.
    pub fn on_device(&self) -> Option<String> {
        match (self.read)() {
            Lookup::SignedIn(a) => Some(a.name),
            _ => None,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn url(&self, path: &str) -> String {
        format!("{}{API}{path}", self.base)
    }

    fn end_token(&self, s: &Signed) {
        let auth = format!("Bearer {}", s.token);
        let _ = self.http.send(
            Method::Delete,
            &self.url("/presence"),
            &[("Authorization", &auth)],
            None,
            Duration::from_secs(2),
        );
    }

    /// The name of the account on this computer, without asking anybody.
    pub fn name(&self) -> Option<String> {
        match (self.read)() {
            Lookup::SignedIn(a) => Some(crate::clean(&a.name, 31)),
            _ => None,
        }
    }

    /// The session, signed in now when there is none.
    pub fn signed(&self) -> Result<Signed, Trouble> {
        let mut i = self.lock();
        if i.over {
            return Err(Trouble::SignedOut);
        }
        let account = match (self.read)() {
            Lookup::SignedIn(a) => a,
            Lookup::SignedOut => {
                i.account = None;
                i.hold = None;
                if let Some(old) = i.signed.take() {
                    self.end_token(&old);
                }
                return Err(Trouble::SignedOut);
            }
            Lookup::Unreadable(why) => {
                self.log.line(&format!("the Infinity account cannot be read: {why}"));
                return Err(Trouble::Refused { code: "ACCOUNT_UNREADABLE".into(), retry: Duration::from_secs(10) });
            }
        };
        if i.account.as_ref() != Some(&account) {
            // Another player, or a new key for the same one.
            i.hold = None;
            if let Some(old) = i.signed.take() {
                self.end_token(&old);
            }
            i.account = Some(account.clone());
        }
        if let Some(s) = &i.signed {
            return Ok(s.clone());
        }
        if let Some((until, why)) = &i.hold
            && Instant::now() < *until
        {
            return Err(why.clone());
        }
        let body = json!({"name": account.name, "pin": account.secret.expose()}).to_string();
        let answer = match self.http.send(Method::Post, &self.url("/presence"), &[], Some(body.as_bytes()), QUICK) {
            Ok(r) if r.ok() && r.body["token"].is_string() => r.body,
            Ok(r) => {
                let t = refused(&r);
                self.log.line(&format!("Infinity refused the sign-in: {}", r.code()));
                i.hold = Some((Instant::now() + t.retry(), t.clone()));
                return Err(t);
            }
            Err(e) => {
                let t = self.miss(&mut i, &e);
                i.hold = Some((Instant::now() + t.retry(), t.clone()));
                return Err(t);
            }
        };
        i.misses = 0;
        i.hold = None;
        i.count += 1;
        let s = Signed {
            token: answer["token"].as_str().unwrap_or_default().into(),
            name: answer["name"].as_str().unwrap_or(&account.name).into(),
            number: i.count,
            for_a_game: answer["uid"].is_string(),
        };
        self.log.line(&format!("signed in to Infinity as {}", s.name));
        if s.name != account.name && account::name_ok(&s.name) {
            // Renamed. The old name serves for a while only, so the file gets the new one.
            if let Some(Err(why)) = self.file.as_ref().map(|f| account::renamed(f, &self.base, &account, &s.name)) {
                self.log.line(&format!("the new gamertag could not be kept: {why}"));
            } else if self.file.is_some() {
                i.account = Some(Account { name: s.name.clone(), ..account });
            }
        }
        i.signed = Some(s.clone());
        Ok(s)
    }

    fn miss(&self, i: &mut Inner, why: &str) -> Trouble {
        self.log.line(&format!("the Identity Provider does not answer: {why}"));
        let retry = Duration::from_secs((5u64 << i.misses.min(5)).min(120));
        i.misses += 1;
        Trouble::Unreachable { retry }
    }

    /// A request of the signed-in player; signs in (again) when needed. The answer, when it worked.
    pub fn call(&self, method: Method, path: &str, body: Option<&Value>, wait: Duration) -> Result<Value, Trouble> {
        let bytes = body.map(Value::to_string);
        let mut again = true;
        loop {
            let s = self.signed()?;
            let auth = format!("Bearer {}", s.token);
            let headers = [("Authorization", auth.as_str())];
            let r = match self.http.send(method, &self.url(path), &headers, bytes.as_deref().map(str::as_bytes), wait) {
                Ok(r) => r,
                Err(e) => return Err(self.miss(&mut self.lock(), &e)),
            };
            if r.ok() {
                self.lock().misses = 0;
                return Ok(r.body);
            }
            if r.status == 401 {
                // The session is over: one new sign-in, unless another thread made it already.
                let mut i = self.lock();
                if i.signed.as_ref() == Some(&s) {
                    i.signed = None;
                    if !again {
                        let t = refused(&r);
                        i.hold = Some((Instant::now() + t.retry(), t.clone()));
                        return Err(t);
                    }
                }
                if again {
                    again = false;
                    continue;
                }
            }
            return Err(refused(&r));
        }
    }

    /// A token that tells the room at `audience` who this player is, good in this game alone.
    pub fn token_for(&self, audience: &str) -> Result<String, Trouble> {
        let mut what = json!({"aud": audience});
        if self.signed()?.for_a_game {
            what["game"] = self.game.as_str().into();
        }
        let a = self.call(Method::Post, "/tokens", Some(&what), QUICK)?;
        match a["token"].as_str() {
            Some(t) if t.len() <= crate::line::TOKEN => Ok(t.into()),
            _ => Err(Trouble::Refused { code: "NO_TOKEN".into(), retry: Duration::from_secs(60) }),
        }
    }

    /// A request to another service, or of one, with a pass made out to `place`.
    pub fn call_with_pass(
        &self,
        place: &str,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Value, Trouble> {
        let body = body.map(Value::to_string);
        loop {
            let number = self.signed()?.number;
            let good = |p: &&(u64, String, Instant)| p.0 == number && p.2.elapsed() < PASS_FOR;
            let kept = self.lock().passes.get(place).filter(good).map(|p| p.1.clone());
            let (pass, is_new) = match kept {
                Some(p) => (p, false),
                None => (self.token_for(place)?, true),
            };
            let auth = format!("Bearer {pass}");
            if is_new {
                self.lock().passes.insert(place.into(), (number, pass, Instant::now()));
            }
            let bytes = body.as_ref().map(|b| b.as_bytes());
            match self.http.send(method, url, &[("Authorization", &auth)], bytes, QUICK) {
                Ok(r) if r.ok() => return Ok(r.body),
                Ok(r) => {
                    if r.status == 401 {
                        self.lock().passes.remove(place);
                        if !is_new {
                            continue;
                        }
                    }
                    return Err(refused(&r));
                }
                Err(e) => {
                    self.log.line(&format!("{} does not answer: {e}", url.split('?').next().unwrap_or(url)));
                    return Err(Trouble::Unreachable { retry: Duration::from_secs(5) });
                }
            }
        }
    }

    /// The friends and their accounts: `{"friendAccounts": [{"name", "uid"}]}`. For a service whose list of friends does
    /// not say them.
    pub fn friend_accounts(&self) -> Result<Value, Trouble> {
        self.call_with_pass(crate::token::SELF, Method::Get, &self.url("/friends/names"), None)
    }

    /// The Identity Provider's public keys (no sign-in needed).
    pub fn keys(&self) -> Result<Value, String> {
        let r = self.http.send(Method::Get, &self.url("/keys"), &[], None, QUICK)?;
        if r.ok() { Ok(r.body) } else { Err(r.code()) }
    }

    /// The game ends: offline at once, instead of when the session runs out.
    pub fn end(&self) {
        let old = {
            let mut i = self.lock();
            i.over = true;
            i.signed.take()
        };
        if let Some(s) = old {
            self.end_token(&s);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::account::Secret;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;

    /// What a made-up service saw: the method and path, the headers, the body.
    #[derive(Clone, Debug)]
    pub(crate) struct Seen {
        pub line: String,
        pub head: String,
        pub body: Vec<u8>,
    }

    pub(crate) type Answer = dyn Fn(&Seen) -> (u16, Value, &'static str) + Send + Sync;

    /// A made-up service on this computer: `answer` gives the status, the JSON and more header lines.
    pub(crate) fn serve(answer: Arc<Answer>) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let (answer, log) = (answer.clone(), log.clone());
                std::thread::spawn(move || {
                    let mut r = BufReader::new(c.try_clone().unwrap());
                    let mut c = c;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut head = String::new();
                        loop {
                            let mut h = String::new();
                            if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                                break;
                            }
                            head.push_str(&h);
                        }
                        let len = head
                            .lines()
                            .filter_map(|h| h.split_once(':'))
                            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                            .map_or(0, |(_, v)| v.trim().parse().unwrap());
                        let mut body = vec![0; len];
                        r.read_exact(&mut body).unwrap();
                        let s = Seen { line: line.trim().trim_end_matches(" HTTP/1.1").into(), head, body };
                        let (status, json, more) = answer(&s);
                        log.lock().unwrap().push(s);
                        let body = if status == 204 { String::new() } else { json.to_string() };
                        let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n{more}\r\n{body}", body.len());
                    }
                });
            }
        });
        (url, seen)
    }

    pub(crate) fn ann() -> Lookup {
        Lookup::SignedIn(Account { name: "ann".into(), secret: Secret::new("123456") })
    }

    fn count(seen: &Mutex<Vec<Seen>>, line: &str) -> usize {
        seen.lock().unwrap().iter().filter(|s| s.line == line).count()
    }

    #[test]
    fn one_sign_in_serves_every_call_until_a_401() {
        let expired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gone = expired.clone();
        let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
            "POST /identity/v1/presence" => (200, json!({"token": "t", "name": "Ann"}), ""),
            _ if gone.swap(false, std::sync::atomic::Ordering::SeqCst) => {
                (401, json!({"error": {"code": "PRESENCE_NOT_FOUND"}}), "")
            }
            _ => (200, json!({"token": "nplnid1.a.b", "name": "Ann"}), ""),
        }));
        let s = Session::with_reader(Log::default(), Http::default(), &url, Box::new(ann));
        assert_eq!(s.token_for("https://x.room.infinity.invalid").unwrap(), "nplnid1.a.b");
        s.token_for("https://x.room.infinity.invalid").unwrap();
        assert_eq!(count(&seen, "POST /identity/v1/presence"), 1);
        expired.store(true, std::sync::atomic::Ordering::SeqCst);
        s.token_for("https://x.room.infinity.invalid").unwrap();
        assert_eq!(count(&seen, "POST /identity/v1/presence"), 2, "signed in again once");
        assert_eq!(s.signed().unwrap().number, 2);
        let asked = seen.lock().unwrap().iter().find(|x| x.line == "POST /identity/v1/tokens").cloned().unwrap();
        assert!(asked.head.contains("Bearer t") && String::from_utf8_lossy(&asked.body).contains(".invalid"));
        s.end();
        assert_eq!(count(&seen, "DELETE /identity/v1/presence"), 1);
    }

    /// The service knows a renamed player by the old name for a while, and says the new one: it is what the file has next.
    #[test]
    fn a_rename_is_followed() {
        let (url, seen) = serve(Arc::new(|s| match s.line.as_str() {
            "POST /identity/v1/presence" => (200, json!({"token": "t", "name": "Anna"}), ""),
            _ => (200, json!({"token": "nplnid1.a.b"}), ""),
        }));
        let dir = std::env::temp_dir().join(format!("infinity-sdk-renamed-{}", std::process::id()));
        account::write_test_store(&dir, &url, "ann", "123456");
        let file = dir.join(account::FILE);
        let s = Session::new(Log::default(), Http::default(), &url, "testgame", Some(dir.clone()));
        assert_eq!(s.signed().unwrap().name, "Anna");
        let kept = Account { name: "Anna".into(), secret: Secret::new("123456") };
        assert_eq!(account::load_from(&file, &url), Lookup::SignedIn(kept));
        assert_eq!(s.signed().unwrap().number, 1, "it is the same player: not signed in again");
        assert_eq!(count(&seen, "POST /identity/v1/presence"), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A service that signs a player in with their account's id makes passes for one game. An older one refuses a question
    /// that names a game, so it is asked as ever.
    #[test]
    fn a_pass_is_asked_for_this_game() {
        for (answer, wanted) in [
            (json!({"token": "t", "uid": "u"}), json!({"aud": "a", "game": "testgame"})),
            (json!({"token": "t"}), json!({"aud": "a"})),
        ] {
            let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
                "POST /identity/v1/presence" => (200, answer.clone(), ""),
                _ => (200, json!({"token": "nplnid1.a.b"}), ""),
            }));
            let s = Session {
                game: "testgame".into(),
                ..Session::with_reader(Log::default(), Http::default(), &url, Box::new(ann))
            };
            s.token_for("a").unwrap();
            let asked = seen.lock().unwrap().iter().find(|x| x.line == "POST /identity/v1/tokens").cloned().unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&asked.body).unwrap(), wanted);
        }
    }

    #[test]
    fn one_pass_serves_a_service_until_it_is_refused() {
        let refuse = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let left = refuse.clone();
        let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
            "GET /scores" if left.load(SeqCst) > 0 => {
                left.fetch_sub(1, SeqCst);
                (401, json!({"error": {"code": "TOKEN_INVALID"}}), "")
            }
            _ => (200, json!({"token": "nplnid1.a.b", "name": "Ann"}), ""),
        }));
        let s = Session::with_reader(Log::default(), Http::default(), &url, Box::new(ann));
        let ask = || s.call_with_pass("https://scores.example.net", Method::Get, &format!("{url}/scores"), None);
        let passes = || count(&seen, "POST /identity/v1/tokens");
        assert!((0..3).all(|_| ask().is_ok()) && passes() == 1);
        refuse.store(1, SeqCst);
        assert!(ask().is_ok() && passes() == 2, "with a new one it works");
        refuse.store(2, SeqCst);
        assert!(ask().is_err() && passes() == 3, "a new one that is refused is not tried again");
    }

    #[test]
    fn a_refused_sign_in_is_left_alone_until_the_account_changes() {
        let (url, seen) = serve(Arc::new(|_| (401, json!({"error": {"code": "PIN_WRONG"}}), "")));
        let who = Arc::new(Mutex::new(ann()));
        let reader = who.clone();
        let s = Session::with_reader(
            Log::default(),
            Http::default(),
            &url,
            Box::new(move || reader.lock().unwrap().clone()),
        );
        for _ in 0..3 {
            let t = s.signed().err().unwrap();
            assert_eq!(t, Trouble::Refused { code: "PIN_WRONG".into(), retry: Duration::from_secs(900) });
            assert!(t.words().contains("Sign in again"));
        }
        assert_eq!(seen.lock().unwrap().len(), 1, "asked once");
        *who.lock().unwrap() = Lookup::SignedIn(Account { name: "ann".into(), secret: Secret::new("654321") });
        let _ = s.signed();
        assert_eq!(seen.lock().unwrap().len(), 2, "a new PIN is tried");
        *who.lock().unwrap() = Lookup::SignedOut;
        assert_eq!(s.signed().err(), Some(Trouble::SignedOut));
    }

    #[test]
    fn waits_are_honoured() {
        let (url, _) = serve(Arc::new(|_| (429, json!({"error": {"code": "RATE_LIMITED"}}), "Retry-After: 7\r\n")));
        let s = Session::with_reader(Log::default(), Http::default(), &url, Box::new(ann));
        assert_eq!(s.signed().err().unwrap().retry(), Duration::from_secs(7));
        // Nobody listens: 5 s, then longer.
        let s = Session::with_reader(Log::default(), Http::default(), "http://127.0.0.1:9", Box::new(ann));
        assert_eq!(s.signed().err(), Some(Trouble::Unreachable { retry: Duration::from_secs(5) }));
        let waits: Vec<u64> = (0..7).map(|_| s.miss(&mut s.lock(), "x").retry().as_secs()).collect();
        assert_eq!(waits, [10, 20, 40, 80, 120, 120, 120]);
    }
}
