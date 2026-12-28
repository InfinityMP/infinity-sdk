// SPDX-License-Identifier: MIT
//! The session at the Identity Provider: signed in with this game's account, once, and again only when the Identity
//! Provider says the session is over or the player changed the account, here or in a launcher.
//!
//! Manners: a refused sign-in is not repeated for a minute (a wrong PIN for fifteen: tries are counted), a service that
//! does not answer is asked again after 5 s, doubling to 2 minutes, and `Retry-After` is honoured.

use crate::account::{self, Account, Lookup};
use crate::app::AppKey;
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
                other => crate::app::refused(other).map_or_else(|| format!("Infinity said no ({other})."), Into::into),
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
    /// It knows games as apps, and is told the App ID of the copy that asks.
    apps: bool,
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
    /// The game: what its passes are good for, and its sign-ins ask for.
    app: AppKey,
    /// Reads the shared store.
    read: Box<dyn Fn() -> Lookup + Send + Sync>,
    /// Where that is.
    file: Option<PathBuf>,
    inner: Mutex<Inner>,
}

/// What a refusal asks for: `Retry-After`, else a minute. A quarter of an hour for a wrong PIN, whose tries are counted, and
/// for a game that will hear the same for long.
fn refused(r: &Reply) -> Trouble {
    let code = r.code();
    let long = ["PIN_WRONG", "APP_BANNED", "APP_UNKNOWN", "APP_KEY_ENDED"].contains(&code.as_str());
    let usual = Duration::from_secs(if long { 900 } else { 60 });
    Trouble::Refused { retry: r.retry_after.unwrap_or(usual).clamp(Duration::from_secs(1), MAX_WAIT), code }
}

impl Session {
    /// `folder`: where the shared account file is, when it is not in its usual place.
    pub fn new(log: Log, http: Http, identity: &str, app: AppKey, folder: Option<PathBuf>) -> Session {
        let base = crate::base(identity);
        let file = folder.map(|d| d.join(account::FILE)).or_else(account::path);
        let (at, from, game) = (base.clone(), file.clone(), app.id().to_string());
        let read = move || from.as_ref().map_or(Lookup::SignedOut, |f| account::load_for(f, &at, &game));
        Session { file, ..Session::with_reader(log, http, &base, app, Box::new(read)) }
    }

    fn with_reader(
        log: Log,
        http: Http,
        base: &str,
        app: AppKey,
        read: Box<dyn Fn() -> Lookup + Send + Sync>,
    ) -> Session {
        Session { log, http, base: base.into(), app, read, file: None, inner: Mutex::default() }
    }

    /// The game's App ID.
    pub fn app_key(&self) -> &str {
        self.app.text()
    }

    /// Signs this account in, in this game. Err: why not.
    pub fn keep(&self, a: &Account) -> Result<(), String> {
        account::put_for(self.file.as_ref().ok_or("no folder for the account file")?, &self.base, self.app.id(), a)
    }

    /// Signs the player out of this game. The key it got them ends, so nobody finds one that still plays; the account a
    /// launcher signed in for every game stays as it is.
    pub fn sign_out(&self) -> Result<(), String> {
        let own = self.file.as_ref().and_then(|f| account::load_own(f, &self.base, self.app.id()));
        match ((self.read)(), &self.file) {
            (Lookup::SignedIn(a), Some(f)) => account::remove_for(f, &self.base, self.app.id(), &a.name)?,
            (Lookup::Unreadable(why), _) => return Err(why),
            _ => {}
        }
        let signed = self.lock().signed.clone();
        if let (Some(number), Some(s)) = (own.as_ref().and_then(Account::key_number), signed) {
            let auth = format!("Bearer {}", s.token);
            let url = self.url(&format!("/play-keys/{number}"));
            // Without an answer it is among the player's sign-ins on the site, where they can end it.
            let _ = self.http.send(Method::Delete, &url, &[("Authorization", &auth)], None, Duration::from_secs(5));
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
        self.name_and_mark().map(|(name, _)| name)
    }

    /// Also what it is known by when the player is renamed ([`account::mark`]).
    pub(crate) fn name_and_mark(&self) -> Option<(String, String)> {
        match (self.read)() {
            Lookup::SignedIn(a) => Some((a.name.clone(), account::mark(Some(&a)))),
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
            // A sign-in of this game's own that a launcher's took the place of is over for good.
            if let Some(Err(why)) = self.file.as_ref().map(|f| account::settle(f, &self.base, self.app.id())) {
                self.log.line(&format!("the account file cannot be written to: {why}"));
            }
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
            apps: answer["apps"] == true,
        };
        self.log.line(&format!("signed in to Infinity as {}", s.name));
        if s.name != account.name && account::name_ok(&s.name) {
            // Renamed. The old name serves for a while only, so the file gets the new one.
            let keep = |f: &PathBuf| account::renamed(f, &self.base, self.app.id(), &account, &s.name);
            if let Some(Err(why)) = self.file.as_ref().map(keep) {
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
        self.call_with(method, path, None, body, wait)
    }

    /// The same, with one more header.
    fn call_with(
        &self,
        method: Method,
        path: &str,
        more: Option<(&str, &str)>,
        body: Option<&Value>,
        wait: Duration,
    ) -> Result<Value, Trouble> {
        let bytes = body.map(Value::to_string);
        let mut again = true;
        loop {
            let s = self.signed()?;
            let auth = format!("Bearer {}", s.token);
            let headers: Vec<_> = [("Authorization", auth.as_str())].into_iter().chain(more).collect();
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
        let s = self.signed()?;
        if s.for_a_game {
            what["game"] = self.app.id().into();
        }
        if s.apps {
            what["appKey"] = self.app.text().into();
        }
        // The pass then says what it is played on. A header: an older service passes over it, where it would refuse a
        // question with a word in it that it does not know.
        let here = crate::token::HERE.to_string();
        let here = Some(("Infinity-Platform", here.as_str()));
        let a = self.call_with(Method::Post, "/tokens", here, Some(&what), QUICK).inspect_err(|t| {
            if let Trouble::Refused { code, .. } = t {
                // For whoever develops the game: the player reads it in words.
                self.log.line(&format!("Infinity makes out no pass for {} to {audience}: {code}", self.app.id()));
            }
        })?;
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

    fn app() -> AppKey {
        AppKey::read("app_testgame_01").unwrap()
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
        let s = Session::with_reader(Log::default(), Http::default(), &url, app(), Box::new(ann));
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
        let s = Session::new(Log::default(), Http::default(), &url, app(), Some(dir.clone()));
        assert_eq!(s.signed().unwrap().name, "Anna");
        let kept = Account { name: "Anna".into(), secret: Secret::new("123456") };
        assert_eq!(account::load_from(&file, &url), Lookup::SignedIn(kept));
        assert_eq!(s.signed().unwrap().number, 1, "it is the same player: not signed in again");
        assert_eq!(count(&seen, "POST /identity/v1/presence"), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A service that signs a player in with their account's id makes passes for one game. An older one refuses a question
    /// that names a game, so it is asked as ever. One with apps hears which copy of the game asks.
    #[test]
    fn a_pass_is_asked_for_this_game() {
        for (answer, wanted) in [
            (
                json!({"token": "t", "uid": "u", "apps": true}),
                json!({"aud": "a", "game": "testgame", "appKey": "app_testgame_01"}),
            ),
            (json!({"token": "t", "uid": "u"}), json!({"aud": "a", "game": "testgame"})),
            (json!({"token": "t"}), json!({"aud": "a"})),
        ] {
            let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
                "POST /identity/v1/presence" => (200, answer.clone(), ""),
                _ => (200, json!({"token": "nplnid1.a.b"}), ""),
            }));
            let s = Session::with_reader(Log::default(), Http::default(), &url, app(), Box::new(ann));
            s.token_for("a").unwrap();
            let asked = seen.lock().unwrap().iter().find(|x| x.line == "POST /identity/v1/tokens").cloned().unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&asked.body).unwrap(), wanted);
            assert!(asked.head.to_ascii_lowercase().contains("infinity-platform: 1\r\n"), "{}", asked.head);
        }
    }

    /// Out of this game alone: its own key ends at the service, a launcher's does not.
    #[test]
    fn a_game_s_own_key_ends_with_its_sign_out() {
        let (url, seen) = serve(Arc::new(|s| match s.line.as_str() {
            "POST /identity/v1/presence" => (200, json!({"token": "t", "name": "Ann", "uid": "u"}), ""),
            _ => (204, Value::Null, ""),
        }));
        let dir = std::env::temp_dir().join(format!("infinity-sdk-signout-{}", std::process::id()));
        let key = |n: &str| format!("d.{}.{}", n.repeat(4), "1b".repeat(16));
        let ann = |n: &str| Account { name: "Ann".into(), secret: Secret::new(key(n)) };
        let _ = std::fs::remove_dir_all(&dir);
        let open = || Session::new(Log::default(), Http::default(), &url, app(), Some(dir.clone()));
        let ended = |n: &str| count(&seen, &format!("DELETE /identity/v1/play-keys/{}", n.repeat(4)));
        let s = open();
        s.keep(&ann("0a")).unwrap();
        s.signed().unwrap();
        s.sign_out().unwrap();
        assert_eq!((s.on_device(), ended("0a")), (None, 1));
        account::put(&dir.join(account::FILE), &url, &ann("0b"), true).unwrap();
        s.signed().unwrap();
        s.sign_out().unwrap();
        assert_eq!((s.on_device(), ended("0b")), (None, 0));
        assert!(matches!(account::load_from(&dir.join(account::FILE), &url), Lookup::SignedIn(_)));
        std::fs::remove_dir_all(&dir).unwrap();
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
        let s = Session::with_reader(Log::default(), Http::default(), &url, app(), Box::new(ann));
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
            app(),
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
        let s = Session::with_reader(Log::default(), Http::default(), &url, app(), Box::new(ann));
        assert_eq!(s.signed().err().unwrap().retry(), Duration::from_secs(7));
        // Nobody listens: 5 s, then longer.
        let s = Session::with_reader(Log::default(), Http::default(), "http://127.0.0.1:9", app(), Box::new(ann));
        assert_eq!(s.signed().err(), Some(Trouble::Unreachable { retry: Duration::from_secs(5) }));
        let waits: Vec<u64> = (0..7).map(|_| s.miss(&mut s.lock(), "x").retry().as_secs()).collect();
        assert_eq!(waits, [10, 20, 40, 80, 120, 120, 120]);
    }
}
