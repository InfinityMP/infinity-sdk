// SPDX-License-Identifier: MIT
use super::*;
use crate::session::tests::{Seen, serve};
use crate::token::tests::{ISS, sign as pass_of, sign_for};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as URL;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

const AT: &str = "https://play.example.net:7000";
const GAME: &str = "examplegame";
const FAST: Pace = Pace {
    every: Duration::from_millis(60),
    soon: Duration::from_millis(20),
    keys: Duration::from_secs(3600),
    again: Duration::from_millis(30),
};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-server-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn config(&self, services: &str) -> Config {
        Config {
            secret_key: String::new(),
            game: GAME.into(),
            version: "1.0.0".into(),
            address: format!("{AT}/"),
            key_file: self.0.join("server.key"),
            identity: services.into(),
            beholder: services.into(),
            records: services.into(),
            own_accounts: false,
            log: Log::default(),
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn network_key() -> SigningKey {
    SigningKey::from_bytes(&[3; 32])
}

fn keys(kid: &str) -> Value {
    json!({"keys": [{"kid": kid, "publicKey": URL.encode(network_key().verifying_key().to_bytes())}]})
}

fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The passes of the tests are made by a network at [`ISS`], which is not where the made-up service listens.
fn server(config: Config) -> Server {
    let file = beside(&config.key_file, ".network");
    let kept = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap_or_default()).ok();
    let s = Server::start(config, FAST).unwrap();
    until("the keys", || kept().is_some());
    // What a server knows when it starts while the network is down.
    let mut ring = Keyring::new(ISS);
    assert!(ring.fill(&kept().unwrap()));
    *s.shared.ring() = ring;
    s
}

fn ask(s: &Seen) -> Value {
    serde_json::from_slice(&s.body).unwrap_or_default()
}

#[test]
fn the_key_is_made_once_and_never_shared_or_lost() {
    let f = Folder::new("key");
    let path = f.0.join("server.key");
    let (key, lock) = own_key(&path, None).unwrap();
    let copy = std::fs::read(&path).expect("a copy can be made while the server runs");
    assert!(own_key(&path, None).unwrap_err().contains("another server is running with this file"));
    drop(lock);
    assert_eq!(own_key(&path, None).unwrap().0.to_bytes(), key.to_bytes());
    std::fs::write(&path, "not a key").unwrap();
    assert!(own_key(&path, None).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"not a key", "what is there is never written over");
    for kept in [copy, key.to_bytes().to_vec()] {
        std::fs::write(&path, kept).unwrap();
        assert_eq!(own_key(&path, None).unwrap().0.to_bytes(), key.to_bytes());
    }
    // As other servers of the network write theirs. This one has letters that the two alphabets write differently.
    let seed = [0xfb; 32];
    for kept in ["-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_s", "+/v7+/v7+/v7+/v7+/v7+/v7+/v7+/v7+/v7+/v7+/s="] {
        std::fs::write(&path, format!("{kept}\n")).unwrap();
        assert_eq!(own_key(&path, None).unwrap().0.to_bytes(), seed, "{kept}");
    }
}

/// The key from the app's page: it says the game, and nothing of it is kept or told.
#[test]
fn a_secret_key_is_the_server_s_key() {
    let (f, seed) = (Folder::new("secret"), [9; 32]);
    let secret_key = format!("secret_{GAME}_{}", URL.encode(seed));
    let config =
        |game: &str| Config { secret_key: secret_key.clone(), game: game.into(), ..f.config("http://127.0.0.1:9") };
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let to = said.clone();
    let log = Log::new(move |l| to.lock().unwrap().push(l.into()));
    let s = Server::open(Config { log, ..config("") }).unwrap();
    assert_eq!((s.shared.key.to_bytes(), s.shared.config.game.as_str()), (seed, GAME));
    assert!(s.shared.config.secret_key.is_empty());
    assert!(Server::open(config(GAME)).err().unwrap().contains("another server is running"), "from the same place");
    let elsewhere = Folder::new("secret-too");
    drop(
        Server::open(Config { secret_key: secret_key.clone(), ..elsewhere.config("http://127.0.0.1:9") })
            .expect("as many as there are"),
    );
    drop(s);
    assert_eq!(std::fs::read(f.0.join("server.key")).unwrap(), b"", "it is not written down");
    assert!(!said.lock().unwrap().join("\n").contains(&secret_key[18..]));
    let no = Server::open(config("othergame")).err().unwrap();
    assert!(no.contains("of the game examplegame, and not of \"othergame\""), "{no}");
    let no = Server::open(Config { secret_key: secret_key[..50].into(), ..config(GAME) }).err().unwrap();
    assert!(no.contains("no app's secret") && !no.contains(&secret_key[18..50]), "{no}");
    // Nor when it stands in another's place.
    for change in [
        (|c, k| c.game = k) as fn(&mut Config, String),
        |c, k| c.version = k + " ",
        |c, k| c.address = k,
        |c, k| c.secret_key = k + " again",
    ] {
        let mut c = f.config("http://127.0.0.1:9");
        change(&mut c, secret_key.clone());
        let no = Server::open(c).err().unwrap();
        assert!(no.contains("secret") && !no.contains(&secret_key[18..50]), "{no}");
    }
}

/// Whoever runs a server hears why its players get no pass.
#[test]
fn a_server_the_network_does_not_know_is_told() {
    let key = SigningKey::from_bytes(&[9; 32]);
    let id = URL.encode(key.verifying_key().to_bytes());
    let app = |state: &str, servers: &str, keys: Value| json!({"apps": [{"id": "other"}, {"id": GAME, "state": state, "servers": servers, "serverKeys": keys}]});
    let told = |apps: &Value, secret: bool| unknown_there(apps, GAME, AT, &key, secret).unwrap_or_default();
    let why = |apps: &Value| told(apps, false);
    let ours = json!([{"publicKey": "AAAA"}, {"publicKey": id, "shared": true}]);
    for good in [
        app("public", "listed", ours.clone()),
        app("test", "listed", json!([{"publicKey": id}])),
        app("public", "listed", json!([{"publicKey": id, "address": AT.to_uppercase()}])),
        app(
            "public",
            "listed",
            json!([{"publicKey": id, "address": "https://old.example.net"}, {"publicKey": "AAAA", "shared": true}]),
        ),
        app("public", "anyone", json!([])),
        Value::Null,
    ] {
        assert_eq!(why(&good), "", "{good}");
    }
    assert!(why(&json!({"apps": []})).contains("has no app examplegame"));
    for state in ["paused", "banned"] {
        assert!(why(&app(state, "listed", ours.clone())).contains(state));
    }
    assert!(why(&app("public", "none", json!([]))).contains("has no servers"));
    let records = |at: &str| json!({"apps": [{"id": GAME, "state": "public", "servers": "none", "serverKeys": [], "records": at}]});
    assert_eq!(why(&records(&AT.to_uppercase())), "", "its players get passes for the leaderboards");
    assert!(why(&records("")).contains("has no servers"));
    assert!(why(&app("test", "none", json!([]))).contains("unless this is the records server"));
    let no = why(&records("https://old.example.net"));
    assert!(no.contains("is https://old.example.net") && no.contains(AT), "{no}");
    let others = json!([{"publicKey": "AAAA", "shared": true}]);
    let no = why(&app("public", "listed", others.clone()));
    assert!(no.contains("does not have the secret of the app examplegame") && no.contains("not in the list"), "{no}");
    let no = why(&app("public", "listed", json!([{"publicKey": id, "address": "https://old.example.net"}])));
    assert!(no.contains("known as https://old.example.net"), "{no}");
    // A secret that was ended does no more than none. Whoever runs the server believes that it is official.
    for (servers, what) in [("listed", "not in the list"), ("anyone", "listed as anybody's server")] {
        assert_eq!(told(&app("public", servers, ours.clone()), true), "");
        let no = told(&app("public", servers, others.clone()), true);
        assert!(no.contains("not one of the app examplegame's") && no.contains(what), "{no}");
        assert!(!no.contains("nobody gets a pass"), "the app has another secret: {no}");
    }
    let no = told(&app("public", "listed", json!([])), true);
    assert!(no.contains("not in the list") && no.contains("nobody gets a pass"), "{no}");
}

#[test]
fn it_asks_whether_the_network_knows_it() {
    let known = Arc::new(AtomicBool::new(false));
    let its = known.clone();
    let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
        "GET /identity/v1/keys" => (200, keys("k1"), ""),
        "GET /identity/v1/apps" if its.load(SeqCst) => {
            (200, json!({"apps": [{"id": GAME, "state": "public", "servers": "anyone"}]}), "")
        }
        "GET /identity/v1/apps" => (200, json!({"apps": []}), ""),
        _ => (200, json!({}), ""),
    }));
    let f = Folder::new("app");
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let to = said.clone();
    let log = Log::new(move |l| to.lock().unwrap().push(l.into()));
    let s = Server::start(Config { log, ..f.config(&url) }, Pace { keys: Duration::from_millis(80), ..FAST }).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(!seen.lock().unwrap().iter().any(|x| x.line.ends_with("/apps")), "one that is in no list may be anything");
    assert_eq!(s.announce(Info { name: "x".into(), max: 4, ..Info::default() }), code::OK);
    let count = |what: &str| said.lock().unwrap().iter().filter(|l| l.contains(what)).count();
    until("the server's log says it", || count("has no app examplegame") == 1);
    known.store(true, SeqCst);
    until("and when it is put right", || count("knows this server now") == 1);
    assert_eq!(count("has no app"), 1, "once, however often it is asked");
    drop(s);
    // One with a key from the app's page is a game's, listed or not.
    known.store(false, SeqCst);
    said.lock().unwrap().clear();
    let to = said.clone();
    let log = Log::new(move |l| to.lock().unwrap().push(l.into()));
    let secret_key = format!("secret_{GAME}_{}", URL.encode([9; 32]));
    let _s = Server::start(Config { log, secret_key, ..f.config(&url) }, FAST).unwrap();
    until("it is asked for that one too", || count("has no app examplegame") == 1);
}

#[test]
fn what_cannot_work_is_said_at_once() {
    let f = Folder::new("config");
    let bad = |change: &dyn Fn(&mut Config)| {
        let mut c = f.config("http://127.0.0.1:9");
        change(&mut c);
        Server::open(c).err().unwrap()
    };
    assert!(bad(&|c| c.game = "Example Game".into()).contains("not a game's id"));
    assert!(bad(&|c| c.version = "one two".into()).contains("not a version"));
    for address in ["", "play.example.net", "https://", "https://a/b", "https://a b", "ftp://a", "https://me@a"] {
        assert!(bad(&|c| c.address = address.into()).contains("not a server's address"), "{address}");
    }
}

#[test]
fn a_pass_is_checked_here_and_for_this_server_alone() {
    let f = Folder::new("check");
    let (url, _) = serve(Arc::new(|_| (200, keys("k1"), "")));
    let s = server(f.config(&url));
    let now = 5000;
    let ann = s.read(&pass_of(&network_key(), "Ann", AT, now), GAME, now + 10).unwrap();
    assert_eq!((ann.name.as_str(), ann.id.as_str(), ann.until), ("Ann", "uid-Ann", now + 600));
    let other = pass_of(&network_key(), "Ann", "https://other.example.net", now);
    assert_eq!(s.read(&other, GAME, now), Err(code::REFUSED));
    assert_eq!(s.entered(&other), code::REFUSED);
    let theirs = pass_of(&SigningKey::from_bytes(&[4; 32]), "Ann", AT, now);
    assert_eq!(s.read(&theirs, GAME, now), Err(code::REFUSED));
    assert_eq!(s.read(&pass_of(&network_key(), "Ann", AT, now), GAME, now + 700), Err(code::REFUSED), "out of date");
    assert_eq!(s.read("nonsense", GAME, now), Err(code::REFUSED));
}

#[test]
fn a_new_key_of_the_network_is_fetched_and_a_made_up_one_refused() {
    let f = Folder::new("newkey");
    let changed = Arc::new(AtomicBool::new(false));
    let its = changed.clone();
    let (url, seen) = serve(Arc::new(move |_| (200, keys(if its.load(SeqCst) { "k1" } else { "k0" }), "")));
    let s = Server::start(f.config(&url), FAST).unwrap();
    until("the keys", || !s.shared.ring().is_empty());
    // Who made the pass is not the question here: which key it names is.
    let pass = pass_of(&network_key(), "Ann", AT, 5000);
    let r = s.read(&pass, GAME, 5000);
    assert_eq!(r, Err(code::REFUSED), "the keys came just now, and it is not among them");
    until("a question for it", || seen.lock().unwrap().len() >= 2);
    changed.store(true, SeqCst);
    until("the new key", || {
        let _ = s.read(&pass, GAME, 5000);
        s.shared.ring().signed(&pass, AT, GAME) != Err(Bad::UnknownKey)
    });
    let asked = seen.lock().unwrap().len();
    std::thread::sleep(FAST.every * 3);
    assert_eq!(seen.lock().unwrap().len(), asked, "nothing is missing any more");
}

#[test]
fn players_get_in_while_the_network_is_down() {
    let f = Folder::new("down");
    let up = Arc::new(AtomicBool::new(true));
    let its = up.clone();
    let answer = move |_: &Seen| if its.load(SeqCst) { (200, keys("k1"), "") } else { (503, json!({}), "") };
    let (url, _) = serve(Arc::new(answer));
    let pass = pass_of(&network_key(), "Ann", AT, 5000);
    let fresh = Server::start(f.config("http://127.0.0.1:9"), FAST).unwrap();
    assert_eq!(fresh.read(&pass, GAME, 5000), Err(code::WAIT), "no keys yet: ask again");
    drop(fresh);
    drop(server(f.config(&url)));
    up.store(false, SeqCst);
    let s = Server::start(f.config(&url), FAST).unwrap();
    assert!(!s.shared.ring().is_empty(), "the keys of last time, before anybody answered");
    drop(s);
    // Another network's keys are not this one's.
    let s = Server::start(f.config("http://127.0.0.1:9"), FAST).unwrap();
    assert!(s.shared.ring().is_empty());
}

#[test]
fn one_who_may_no_longer_play_is_told_and_does_not_come_back() {
    let f = Folder::new("gone");
    let banned = Arc::new(AtomicBool::new(false));
    let its = banned.clone();
    let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
        "GET /identity/v1/keys" => (200, keys("k1"), ""),
        _ if its.load(SeqCst) => {
            let tokens = ask(s)["tokens"].as_array().cloned().unwrap_or_default();
            let bob = tokens.iter().position(|t| t.as_str().is_some_and(|t| t.contains(&bobs_middle())));
            let gone: Vec<Value> =
                bob.into_iter().map(|n| json!({"index": n, "name": "Bob", "reason": "BANNED"})).collect();
            (200, json!({"gone": gone, "unread": []}), "")
        }
        _ => (503, json!({"error": {"code": "DOWN", "message": "for a while"}}), ""),
    }));
    fn bobs_middle() -> String {
        pass_of(&network_key(), "Bob", AT, 5000).split('.').nth(1).unwrap().into()
    }
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let to = log.clone();
    let s = server(Config { log: Log::new(move |l| to.lock().unwrap().push(l.into())), ..f.config(&url) });
    let of = |name: &str, at| pass_of(&network_key(), name, AT, at);
    for name in ["Ann", "Bob"] {
        assert_eq!(s.entered(&of(name, 5000)), code::OK);
    }
    let questions = || seen.lock().unwrap().iter().filter(|x| x.line.ends_with("/seats/check")).count();
    let lines = || log.lock().unwrap().join("\n");
    // (each question's answer is in the log before the next one is asked)
    until("three questions", || questions() >= 3);
    assert_eq!(s.gone(), None, "nobody leaves because the network does not answer");
    for what in ["the question who may still play", "the question who is friends"] {
        assert_eq!(lines().matches(&format!("{what}: DOWN: for a while")).count(), 1, "said once: {}", lines());
    }
    banned.store(true, SeqCst);
    until("Bob is gone", || !s.shared.lock().gone.is_empty());
    assert_eq!(s.gone().map(|p| (p.name, p.id)), Some(("Bob".into(), "uid-Bob".into())));
    assert_eq!(s.gone(), None, "told once");
    assert_eq!(s.read(&of("Bob", 5000), GAME, 5000), Err(code::REFUSED), "not with a pass from before");
    let later = unix() + 5;
    assert!(s.read(&of("Bob", later), GAME, later).is_ok(), "one the network gave after that is good");
    assert!(s.read(&of("Ann", 5000), GAME, 5000).is_ok());
    assert_eq!((s.left("uid-Ann"), s.left("uid-Ann")), (code::OK, code::GONE));
    std::thread::sleep(FAST.every);
    let asked = questions();
    std::thread::sleep(FAST.every * 3);
    assert_eq!(questions(), asked, "nobody is here");
}

#[test]
fn a_fault_of_the_network_puts_nobody_out() {
    for (gone, asked) in [(1, 1), (2, 2), (2, 3), (6, 7), (16, 32)] {
        assert!(believable(gone, asked), "{gone} of {asked}");
    }
    for (gone, asked) in [(3, 3), (7, 7), (5, 8), (17, 32)] {
        assert!(!believable(gone, asked), "{gone} of {asked}");
    }
}

#[test]
fn a_full_server_asks_about_everybody() {
    let f = Folder::new("full");
    let (url, seen) = serve(Arc::new(|s| match s.line.as_str() {
        "GET /identity/v1/keys" => (200, keys("k1"), ""),
        _ => (200, json!({"gone": [], "unread": []}), ""),
    }));
    let s = server(f.config(&url));
    let players = PASSES * QUESTIONS + 5;
    let mut state = s.shared.lock();
    for n in 0..players {
        state
            .sit(Player { name: "x".into(), id: format!("{n}"), since: 0, until: 0, platform: 0 }, format!("pass-{n}"));
    }
    drop(state);
    s.shared.wake.notify_all();
    let asked = || {
        let all: Vec<Vec<String>> = (seen.lock().unwrap().iter().filter(|x| x.line.ends_with("/seats/check")))
            .map(|x| ask(x)["tokens"].as_array().unwrap().iter().map(|t| t.to_string()).collect())
            .collect();
        assert!(all.iter().all(|q| q.len() <= PASSES));
        all.into_iter().flatten().collect::<std::collections::HashSet<_>>().len()
    };
    until("everybody", || asked() == players);
}

#[test]
fn friends_who_play_here_are_known() {
    // A network from before the question who of these are friends names all of them instead.
    for older in [false, true] {
        let f = Folder::new(if older { "friends-older" } else { "friends" });
        let of = |name: &str, at| pass_of(&network_key(), name, AT, at);
        // Ann's friends are Bob and Eve; Bob ends it before he comes in again. Cid's pass ran out on the way.
        let passes = [of("Ann", 5000), of("Bob", 5000), of("Bob", 5001)];
        let theirs: [&[&str]; 3] = [&["uid-Bob", "uid-Eve"], &["uid-Ann"], &[]];
        let friends = move |pass: &str| passes.iter().position(|p| p == pass).map(|n| theirs[n]);
        let late = || (401, json!({"error": {"code": "TOKEN_INVALID", "message": "late"}}), "");
        let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
            "GET /identity/v1/keys" => (200, keys("k1"), ""),
            "POST /identity/v1/seats/friends" if !older => {
                let Some(friends) = friends(ask(s)["token"].as_str().unwrap()) else { return late() };
                let among = ask(s)["among"].as_array().unwrap().clone();
                assert!(!among.contains(&json!("uid-Eve")), "she never came: nobody is asked about her");
                let both: Vec<_> = among.into_iter().filter(|a| friends.iter().any(|f| a == f)).collect();
                (200, json!({"friends": both}), "")
            }
            "GET /identity/v1/friends/names" if older => {
                let pass = s.head.lines().find_map(|l| l.split_once("Bearer ")).unwrap().1.trim().to_string();
                let Some(friends) = friends(&pass) else { return late() };
                let all: Vec<Value> = friends.iter().map(|id| json!({"name": "x", "uid": id})).collect();
                (200, json!({"friendAccounts": all}), "")
            }
            "POST /identity/v1/seats/check" => (200, json!({"gone": [], "unread": []}), ""),
            _ => (404, json!({}), ""),
        }));
        let s = server(f.config(&url));
        let names = |id: &str| s.friends(id).map(|l| l.into_iter().map(|p| p.name).collect::<Vec<_>>());
        let answered = || !s.shared.lock().seated.values().any(|p| p.ask);
        assert_eq!(names("uid-Ann"), None, "she is not here");
        for name in ["Ann", "Cid"] {
            assert_eq!(s.entered(&of(name, 5000)), code::OK);
        }
        until("her friends", answered);
        assert_eq!(names("uid-Ann"), Some(vec![]), "none of them plays here");
        assert_eq!(s.entered(&of("Bob", 5000)), code::OK);
        until("his friends", answered);
        assert_eq!(names("uid-Ann"), Some(vec!["Bob".into()]));
        assert_eq!((names("uid-Bob"), names("uid-Cid")), (Some(vec!["Ann".into()]), Some(vec![])));
        assert_eq!(s.entered(&of("Bob", 5001)), code::OK);
        until("his new list", answered);
        assert_eq!((names("uid-Ann"), names("uid-Bob")), (Some(vec![]), Some(vec![])), "the later list is believed");
        let line = if older { "/friends/names" } else { "/seats/friends" };
        let asked = || seen.lock().unwrap().iter().filter(|x| x.line.ends_with(line)).count();
        std::thread::sleep(FAST.every * 3);
        assert_eq!(asked(), 4, "once for each who came in");
    }
}

#[test]
fn only_this_games_passes_are_good() {
    let f = Folder::new("one-game");
    let (url, _) = serve(Arc::new(|s| match s.line.as_str() {
        "GET /identity/v1/keys" => {
            let mut keys = keys("k1");
            keys["gameAliases"] = json!({GAME: "keptgame"});
            (200, keys, "")
        }
        _ => (200, json!({}), ""),
    }));
    let of = |game| sign_for(&network_key(), "Ann", AT, Some(game), 5000);
    let s = server(f.config(&url));
    assert!([GAME, "keptgame"].iter().all(|g| s.read(&of(g), GAME, 5000).is_ok()));
    assert_eq!(s.read(&of("othergame"), GAME, 5000), Err(code::REFUSED));
    assert_eq!((s.entered(&of("othergame")), s.entered(&of("keptgame"))), (code::REFUSED, code::OK));
    // A service of many games says which one it means.
    assert!(s.read(&of("othergame"), "othergame", 5000).is_ok());
}
#[test]
fn a_ticket_is_good_while_its_player_is_here() {
    let f = Folder::new("ticket");
    let (url, _) = serve(Arc::new(|s| match s.line.as_str() {
        "GET /identity/v1/keys" => (200, keys("k1"), ""),
        _ => (200, json!({"gone": [], "unread": []}), ""),
    }));
    let s = server(f.config(&url));
    let enter = |name: &str, at| assert_eq!(s.entered(&pass_of(&network_key(), name, AT, at)), code::OK);
    assert_eq!(s.ticket("uid-Ann"), None);
    enter("Ann", 5000);
    enter("Bob", 5000);
    let (ann, bob) = (s.ticket("uid-Ann").unwrap(), s.ticket("uid-Bob").unwrap());
    assert!(ann != bob && ann.len() == 32);
    assert_eq!(s.ticket_check(&ann).unwrap().id, "uid-Ann", "her pass is long out of date");
    enter("Ann", 5001);
    assert_eq!(s.ticket("uid-Ann").as_ref(), Some(&ann), "she came in again");
    assert_eq!(s.left("uid-Ann"), code::OK);
    assert_eq!((s.ticket_check(&ann), s.ticket_check(""), s.ticket_check("nonsense")), (None, None, None));
    enter("Ann", 5002);
    assert!(s.ticket_check(&ann).is_none() && s.ticket("uid-Ann").unwrap() != ann, "another visit, another ticket");
    assert_eq!(s.ticket_check(&bob).unwrap().name, "Bob");
    assert_eq!(s.shared.lock().tickets.len(), 2);
}

#[test]
fn the_server_is_listed_while_it_is_open() {
    let f = Folder::new("list");
    let (url, seen) = serve(Arc::new(|s| match s.line.as_str() {
        "GET /identity/v1/keys" => (200, keys("k1"), ""),
        _ => (200, json!({}), ""),
    }));
    let s = server(f.config(&url));
    let info = |name: &str, region: &str, players| Info {
        name: name.into(),
        region: region.into(),
        players,
        max: 64,
        details: Meta::from([("rooms".into(), MetaValue::Int(2))]),
    };
    assert_eq!(s.announce(info("", "", 0)), code::ARGUMENT);
    assert_eq!(s.announce(info("Test", "eu west", 0)), code::ARGUMENT);
    let long = (0..8).map(|n| (format!("name{n}"), MetaValue::Str("x".repeat(48)))).collect();
    assert_eq!(s.announce(Info { details: long, ..info("Test", "", 0) }), code::ARGUMENT, "no game could read it");
    let told = |what: &str| -> Vec<Seen> {
        let line = format!("POST /v2/examplegame/{what}");
        seen.lock().unwrap().iter().filter(|x| x.line == line).cloned().collect()
    };
    assert_eq!(s.announce(info(" Example\nserver ", "eu-west", 3)), code::OK);
    until("the listing", || told("announce").len() >= 3);
    let last = told("announce").pop().unwrap();
    let a: Announce = serde_json::from_slice(&last.body).unwrap();
    assert_eq!((a.name.as_str(), a.region.as_str(), a.players, a.capacity), ("Exampleserver", "eu-west", 3, 64));
    assert_eq!((a.endpoint.as_deref(), a.identity), (Some(AT), None), "this computer's network has no public address");
    assert_eq!(a.meta, info("", "", 0).details);
    let signed = |x: &Seen, what: &str, key: &str| {
        let head = x.head.lines().find(|h| h.to_ascii_lowercase().starts_with("beholder-signature:"));
        let signature = head.unwrap().split_once(':').unwrap().1.trim();
        assert_eq!(beholder_proto::verify(key, signature, what, "examplegame", "", &x.body), Ok(()));
    };
    signed(&last, "announce", &a.public_key);
    assert_eq!(s.announce(info("Example server", "eu-west", 70)), code::OK);
    let players = |x: &Seen| ask(x)["players"].as_u64();
    until("the change", || told("announce").iter().any(|x| players(x) == Some(64)));
    assert!(told("withdraw").is_empty());
    drop(s);
    let bye = told("withdraw");
    assert_eq!(bye.len(), 1);
    signed(&bye[0], "withdraw", &a.public_key);
    assert!(ask(&bye[0])["endpoint"].is_null(), "its key says which it is");
    // The secret is on others too: this one says which it is.
    let secret_key = format!("secret_{GAME}_{}", URL.encode([9; 32]));
    let s = server(Config { secret_key, ..f.config(&url) });
    assert_eq!(s.announce(info("Example server", "eu-west", 3)), code::OK);
    let n = told("announce").len();
    until("the listing of that one", || told("announce").len() > n);
    drop(s);
    assert_eq!(ask(told("withdraw").last().unwrap())["endpoint"], AT);
}

#[test]
fn results_are_signed_and_wait_while_the_leaderboards_are_away() {
    let f = Folder::new("results");
    let up = Arc::new(AtomicBool::new(false));
    let its = up.clone();
    let (url, seen) = serve(Arc::new(move |s| match s.line.as_str() {
        "GET /identity/v1/keys" => (200, keys("k1"), ""),
        _ if its.load(SeqCst) => (200, json!({"state": "counts"}), ""),
        _ => (503, json!({"error": {"code": "BUSY"}}), ""),
    }));
    let s = server(f.config(&url));
    let line = |id: &str, score| Line { id: id.into(), name: String::new(), score, also: [2, 0, 0, 0], info: vec![] };
    assert_eq!(s.report("kills", "1", vec![line("uid-Ann", 5)]), code::ARGUMENT, "nobody brought a pass");
    for name in ["Ann", "Bob"] {
        s.read(&pass_of(&network_key(), name, AT, 5000), GAME, 5000).unwrap();
    }
    for (board, the_match) in [("Kills", "1"), ("kills:month", "1"), ("kills", "")] {
        assert_eq!(s.report(board, the_match, vec![line("uid-Ann", 5)]), code::ARGUMENT);
    }
    let lines = vec![line("uid-Ann", 1), line("uid-Bob", 7), line("made-up", 99), line("uid-Ann", 5)];
    assert_eq!(s.report("kills", "round 1", lines), code::WAIT);
    let told = || -> Vec<Seen> {
        let line = "POST /v1/boards/kills/server-results";
        seen.lock().unwrap().iter().filter(|x| x.line == line).cloned().collect()
    };
    until("it is sent again", || told().len() >= 2);
    up.store(true, SeqCst);
    until("it is taken", || s.shared.lock().results.is_empty());
    let last = told().pop().unwrap();
    let body = ask(&last);
    let key = body["publicKey"].as_str().unwrap();
    let head = last.head.lines().find(|h| h.to_ascii_lowercase().starts_with("infinity-signature:")).unwrap();
    let signature = head.split_once(':').unwrap().1.trim();
    assert_eq!(beholder_proto::verify(key, signature, "result", "examplegame", "kills", &last.body), Ok(()));
    assert_eq!(body["to"], url.as_str());
    let of = |n: usize| (body["lines"][n]["name"].as_str().unwrap(), body["lines"][n]["value"].as_i64().unwrap());
    assert_eq!((of(0), of(1), body["lines"].as_array().unwrap().len()), (("Bob", 7), ("Ann", 5), 2));
    let ids: Vec<_> = told().iter().map(|x| ask(x)["match"].clone()).collect();
    assert!(ids.iter().all(|id| *id == ids[0] && id.as_str().unwrap().len() == 32), "the same each time: {ids:?}");
    // One that keeps its leaderboards itself names nobody to send them to.
    let f = Folder::new("no-results");
    let s = server(Config { records: String::new(), ..f.config(&url) });
    assert_eq!(s.report("kills", "1", vec![line("uid-Ann", 5)]), code::REFUSED);
}

#[test]
fn a_server_keeps_accounts_of_its_own_when_it_wants_to() {
    let f = Folder::new("own");
    let of = |k: u8, name: &str, create| own::pass(&SigningKey::from_bytes(&[k; 32]), name, AT, create, unix());
    // The network is down, and never asked about them.
    let (url, seen) = serve(Arc::new(|_| (503, json!({}), "")));
    let s = Server::start(f.config(&url), FAST).unwrap();
    assert_eq!(s.check(&of(1, "Ann", true)), Err(code::REFUSED), "this server keeps none");
    drop(s);
    let open = || Server::start(Config { own_accounts: true, ..f.config(&url) }, FAST).unwrap();
    let s = open();
    assert_eq!(s.check(&of(1, "Ann", false)), Err(code::GONE));
    let ann = s.check(&of(1, "Ann", true)).unwrap();
    assert!(ann.own());
    assert_eq!((s.check(&of(2, "ann", true)), s.entered(&of(2, "Ann", false))), (Err(code::REFUSED), code::REFUSED));
    drop(s);
    let s = open();
    assert_eq!(s.check(&of(1, "Ann", false)).unwrap().id, ann.id, "the server started again");
    assert_eq!(s.entered(&of(1, "Ann", false)), code::OK);
    std::thread::sleep(FAST.every * 3);
    assert!(!seen.lock().unwrap().iter().any(|x| x.line.ends_with("/seats/check")));
    let line = Line { id: ann.id.clone(), name: String::new(), score: 1, also: [0; 4], info: vec![] };
    assert_eq!(s.report("kills", "1", vec![line]), code::ARGUMENT, "the leaderboards know nobody of that id");
    // The keeper lets them choose another PIN: whoever plays with the old one is out.
    assert_eq!((s.own_reset(&ann.id), s.own_reset("nobody")), (code::OK, code::GONE));
    assert_eq!(s.gone().map(|p| p.id), Some(ann.id.clone()));
    assert_eq!(s.check(&of(1, "Ann", false)), Err(code::GONE));
    assert_eq!(s.check(&of(3, "Ann", true)).unwrap().id, ann.id);
    assert_eq!((s.own_remove(&ann.id), s.gone()), (code::OK, None), "nobody was here");
    assert_ne!(s.check(&of(3, "Ann", true)).unwrap().id, ann.id, "another account");
}
