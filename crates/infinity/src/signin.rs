// SPDX-License-Identifier: MIT
//! A sign-in from inside the game: it shows an address and a code. The player opens the network's site there, signs in with
//! Discord, sees the same code and which game asks for what, and says yes. What comes of it is a key that plays this game
//! and nothing else. On a network without apps the page is the Identity service's own, and a new player may be asked for a
//! gamertag in the game.

use crate::account::{Account, Secret, name_ok};
use crate::http::{Http, Method, QUICK, Reply};
use crate::{base, clean};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// The service that is asked, and how.
const API: &str = "/identity/v1/discord/oauth";
const LATE: &str = "The sign-in took too long. Start it again.";
const NAME_RULE: &str = "A gamertag has 3 to 16 letters, digits, - or _.";

pub struct SignIn {
    base: String,
    token: String,
    /// What the player compares: "K7Q2-M9XD".
    pub code: String,
    /// What the player opens.
    pub url: String,
    /// A new player is to choose a name: this one is free.
    pub suggested: Option<String>,
    /// Why the name they chose is not theirs.
    pub message: String,
    pub next: Instant,
    every: Duration,
    until: Instant,
}

/// What a question changed.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Same,
    Changed,
    Done(Account),
    /// It is over; why, for the player.
    Over(String),
}

/// How the player's list of devices names this one.
fn device() -> &'static str {
    let deck = || std::fs::read_to_string("/etc/os-release").is_ok_and(|t| t.contains("ID=steamos"));
    match () {
        _ if cfg!(windows) => "Windows PC",
        _ if cfg!(target_vendor = "sie") => "PlayStation 5",
        _ if deck() => "Steam Deck",
        _ => "Linux PC",
    }
}

fn words(r: &Reply) -> String {
    let code = r.code();
    if let Some(usual) = crate::app::refused(&code) {
        // The service knows the app's name.
        let its = clean(r.body["error"]["message"].as_str().unwrap_or_default(), 200);
        return if its.is_empty() { usual.into() } else { its };
    }
    match code.as_str() {
        "NAME_INVALID" => NAME_RULE.into(),
        "NAME_REGISTERED" => "That gamertag is taken.".into(),
        "NAME_RESERVED" => "That gamertag cannot be used.".into(),
        "CREATE_WAIT" => "A new gamertag can be made half an hour after the last one was deleted or untied.".into(),
        "BANNED" => "This player may not play here.".into(),
        "RATE_LIMITED" => "Too many tries. Wait a little and try again.".into(),
        "BUSY" => "Too many players are signing in at once. Try again in a minute.".into(),
        // It offers no sign-in of this kind.
        _ if r.status == 404 => "Sign in with the Infinity Launcher.".into(),
        other => format!("Infinity said no ({other})."),
    }
}

impl SignIn {
    /// Starts one for the game with this App ID. Err: why not, for the player.
    pub fn begin(http: &Http, identity: &str, app_key: &str) -> Result<SignIn, String> {
        let base = base(identity);
        let body = json!({"device": device(), "appKey": app_key}).to_string();
        let r = http
            .send(Method::Post, &format!("{base}{API}/begin"), &[], Some(body.as_bytes()), QUICK)
            .map_err(|_| "Infinity cannot be reached right now.")?;
        if !r.ok() {
            return Err(words(&r));
        }
        let text = |k: &str, max| r.body[k].as_str().filter(|t| !t.is_empty() && t.len() <= max).map(String::from);
        let (Some(token), Some(code), Some(url)) = (text("pollToken", 200), text("shownCode", 15), text("url", 255))
        else {
            return Err("Infinity gave a sign-in that cannot be read.".into());
        };
        // The network's site has an address of its own. It is a page, and no less safe a way than the service itself.
        let page = url.starts_with("https://") || (base.starts_with("http://") && url.starts_with("http://"));
        // Some games hand it to a command line.
        if !page || !url.bytes().all(|b| b.is_ascii_graphic() && !b"\"'\\`|^<>".contains(&b)) {
            return Err("Infinity gave a sign-in page that cannot be opened.".into());
        }
        let secs = |k: &str, usual: u64, most| Duration::from_secs(r.body[k].as_u64().unwrap_or(usual).clamp(1, most));
        let (now, every) = (Instant::now(), secs("interval", 2, 30));
        let until = now + secs("expiresIn", 600, 3600);
        let (suggested, message) = (None, String::new());
        Ok(SignIn { base, token, code, url, suggested, message, next: now + every, every, until })
    }

    fn ask(&self, http: &Http, what: &str, body: Value) -> Result<Reply, String> {
        http.send(Method::Post, &format!("{}{API}/{what}", self.base), &[], Some(body.to_string().as_bytes()), QUICK)
    }

    /// Asks how far the player is. Not before [`Self::next`].
    pub fn poll(&mut self, http: &Http) -> Step {
        self.next = Instant::now() + self.every;
        if Instant::now() > self.until {
            return Step::Over(LATE.into());
        }
        let r = match self.ask(http, "poll", json!({"pollToken": self.token})) {
            Ok(r) if r.ok() => r.body,
            Ok(r) if r.status == 404 => return Step::Over(LATE.into()),
            // It answers again, or the time runs out.
            Ok(r) => {
                self.next += r.retry_after.unwrap_or_default().min(Duration::from_secs(60));
                return Step::Same;
            }
            Err(_) => return Step::Same,
        };
        match r["state"].as_str() {
            Some("done") => done(&r),
            Some("failed") => {
                let why = clean(r["message"].as_str().unwrap_or_default(), 200);
                Step::Over(if why.is_empty() { "The sign-in did not work. Start it again.".into() } else { why })
            }
            Some("choose") if self.suggested.is_none() => {
                self.suggested = Some(r["suggested"].as_str().filter(|n| name_ok(n)).unwrap_or_default().into());
                Step::Changed
            }
            _ => Step::Same,
        }
    }

    /// The new player wants this name.
    pub fn name(&mut self, http: &Http, name: &str) -> Step {
        if self.suggested.is_none() {
            return Step::Same;
        }
        self.message = if !name_ok(name) {
            NAME_RULE.into()
        } else {
            match self.ask(http, "finish", json!({"pollToken": self.token, "name": name})) {
                Ok(r) if r.ok() => return done(&r.body),
                Ok(r) if r.status == 404 => return Step::Over(LATE.into()),
                Ok(r) => words(&r),
                Err(_) => "Infinity cannot be reached right now.".into(),
            }
        };
        Step::Changed
    }
}

fn done(r: &Value) -> Step {
    let secret = ["playKey", "deviceKey", "pin"].iter().find_map(|k| r[k].as_str());
    match (r["name"].as_str().filter(|n| name_ok(n)), secret) {
        (Some(name), Some(secret)) => Step::Done(Account { name: name.into(), secret: Secret::new(secret) }),
        _ => Step::Over("Infinity gave an account that cannot be read.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::serve;
    use std::sync::{Arc, Mutex};

    #[test]
    fn what_the_service_says_is_not_taken_on_trust() {
        let answer: Arc<Mutex<(u16, Value)>> = Arc::new(Mutex::new((404, Value::Null)));
        let its = answer.clone();
        let (url, seen) = serve(Arc::new(move |_| {
            let (status, body) = its.lock().unwrap().clone();
            (status, body, "")
        }));
        let http = Http::default();
        let begin = |status, body| {
            *answer.lock().unwrap() = (status, body);
            SignIn::begin(&http, &url, "app_testgame_01")
        };
        let good = json!({"pollToken": "t", "shownCode": "K7Q2-M9XD", "url": format!("{url}/link?code=K7Q2M9XD"), "interval": 1});
        assert!(begin(404, Value::Null).err().unwrap().contains("Launcher"), "it has no sign-in from a game");
        let asked: Value = serde_json::from_slice(&seen.lock().unwrap()[0].body).unwrap();
        assert_eq!(asked["appKey"], "app_testgame_01");
        let no = json!({"error": {"code": "APP_PAUSED", "message": "Test Game is paused."}});
        assert_eq!(begin(403, no).err().unwrap(), "Test Game is paused.");
        let no = json!({"error": {"code": "APP_UNKNOWN"}});
        assert!(begin(403, no).err().unwrap().contains("isn't registered"));
        for (field, bad) in [
            ("url", json!("file:///c:/windows/system32/calc.exe")),
            ("url", json!("https://play.example.net/authorize?code=K7Q2M9XD\" & calc")),
            ("url", json!("https://play.example.net/authorize?code=K7Q2M9XD\"&calc")),
            ("url", json!("https://play.example.net/authorize?code=K7Q2M9XD|calc")),
            ("url", json!(format!("https://play.example.net/{}", "a".repeat(255)))),
            ("url", json!(7)),
            ("pollToken", json!("")),
        ] {
            let mut b = good.clone();
            b[field] = bad;
            assert!(begin(200, b).is_err(), "{field}");
        }
        let mut sites = good.clone();
        sites["url"] = json!("https://play.example.net/authorize?code=K7Q2M9XD");
        assert_eq!(
            begin(200, sites).unwrap().url,
            "https://play.example.net/authorize?code=K7Q2M9XD",
            "the network's site"
        );
        let mut s = begin(200, good).unwrap();
        assert_eq!(s.code, "K7Q2-M9XD");
        let mut poll = |status, body| {
            *answer.lock().unwrap() = (status, body);
            s.poll(&http)
        };
        assert_eq!(poll(200, json!({"state": "waiting"})), Step::Same);
        assert_eq!(poll(500, Value::Null), Step::Same, "it may answer again");
        assert_eq!(poll(200, json!({"state": "failed", "message": "Too new."})), Step::Over("Too new.".into()));
        assert!(matches!(poll(200, json!({"state": "done", "name": "a b", "pin": "123456"})), Step::Over(_)));
        let key = format!("d.{}.{}", "0a".repeat(4), "1b".repeat(16));
        let ann = Account { name: "ann".into(), secret: Secret::new(key.clone()) };
        assert_eq!(poll(200, json!({"state": "done", "name": "ann", "playKey": key})), Step::Done(ann));
        assert_eq!(poll(404, Value::Null), Step::Over(LATE.into()));
        assert_eq!(poll(200, json!({"state": "choose", "suggested": "ann"})), Step::Changed);
        assert_eq!(poll(200, json!({"state": "choose", "suggested": "ann"})), Step::Same);
        let asked = seen.lock().unwrap().len();
        assert_eq!(s.name(&http, "a b"), Step::Changed);
        assert_eq!((s.message.as_str(), seen.lock().unwrap().len()), (NAME_RULE, asked), "nobody has to be asked");
        *answer.lock().unwrap() = (409, json!({"error": {"code": "NAME_REGISTERED"}}));
        assert_eq!(s.name(&http, "ann"), Step::Changed);
        assert_eq!(s.message, "That gamertag is taken.");
        *answer.lock().unwrap() = (200, json!({"state": "done", "name": "ann2", "pin": "123456"}));
        let ann = Account { name: "ann2".into(), secret: Secret::new("123456") };
        assert_eq!(s.name(&http, "ann2"), Step::Done(ann));
    }
}
