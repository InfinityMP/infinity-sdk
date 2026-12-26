// SPDX-License-Identifier: AGPL-3.0-or-later
//! A network with apps: a game signs its players in through the site, which this test plays, and hears why when it may not;
//! servers with its secret take them in, and the directory lists them as official.

use beholder_core::http::AppState;
use identity::apps::Apps;
use identity::discord::DiscordLinks;
use identity::http::{Accounts, NoSeats};
use identity::oauth::{BoxFut, DiscordApi, DiscordUser, OAuth};
use identity::provider::{Provider, router};
use identity::registry::Registry;
use identity::token::Issuer;
use infinity::account::{FILE, Lookup, load_for, load_from};
use infinity::code;
use infinity::http::{Http, Method, QUICK};
use infinity::run::{Infinity, Settings, Sign};
use infinity::server::{Config, Info, Server};
use infinity::token::Got;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SITE_TOKEN: &str = "a-long-random-token-for-the-site-0123456789";
const DEV: &str = "175928847299117063";
const PLAYER: &str = "175928847299117064";
const BOSS: &str = "175928847299117065";
const AT: &str = "https://play.example.net:7000";

struct Discord;

impl DiscordApi for Discord {
    fn exchange(&self, _: &str, _: &str) -> BoxFut<Result<String, String>> {
        Box::pin(async { Err("not asked here".into()) })
    }
    fn me(&self, access: &str) -> BoxFut<Result<DiscordUser, String>> {
        let id = access.strip_prefix("access-").unwrap_or_default().to_string();
        Box::pin(async move { Ok(DiscordUser { id, username: "someone".into(), ..DiscordUser::default() }) })
    }
    fn join(&self, _: &str, _: &str, _: &str, _: &[String]) -> BoxFut<Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

struct Net {
    at: String,
    beholder: String,
    _run: tokio::runtime::Runtime,
}

impl Net {
    fn start() -> Net {
        let run = tokio::runtime::Runtime::new().unwrap();
        let listener = run.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let registry = Registry::open(None, &[], 365).unwrap();
        let clock = identity::http::system_clock();
        for (name, id) in [("Dev", DEV), ("Ann", PLAYER), ("Boss", BOSS)] {
            registry.register_discord(name, id, clock() / 1000).unwrap();
        }
        let mut apps = Apps::default();
        (apps.token, apps.site, apps.operators) = (SITE_TOKEN.into(), format!("{at}/site"), vec![BOSS.into()]);
        (apps.testers, apps.per_developer) = (5, 5);
        let links = DiscordLinks { token: "nobody-asks-for-links-on-this-computer".into(), ..DiscordLinks::default() };
        let oauth = OAuth::new("100000000000000001", &at, None, Vec::new(), Vec::new(), Arc::new(Discord));
        let accounts = Accounts::new(registry, None, clock, Arc::new(NoSeats))
            .with_discord(Some(Arc::new(links)))
            .with_oauth(Some(Arc::new(oauth)))
            .with_apps(Some(Arc::new(apps)));
        let issuer = Issuer::new(at.clone(), "dev", ed25519_dalek::SigningKey::from_bytes(&[7; 32]), 600);
        let app = router(Provider::new(accounts, issuer, "test"))
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        run.spawn(async move { axum::serve(listener, app).await });
        // The directory has no game of its own: all it knows is the list of apps.
        let state = AppState::new(Vec::new(), false, beholder_core::http::system_clock());
        let (every, file) = (Duration::from_millis(100), folder("beholder").join("apps.json"));
        beholder::apps::follow(beholder::apps::Source { identity: at.clone(), file, every }, state.clone());
        let listener = run.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let beholder = format!("http://{}", listener.local_addr().unwrap());
        let app = beholder_core::http::router(state).into_make_service_with_connect_info::<std::net::SocketAddr>();
        run.spawn(async move { axum::serve(listener, app).await });
        Net { at, beholder, _run: run }
    }

    /// What the site asks for this Discord account.
    fn site(&self, who: &str, method: Method, path: &str, body: Value) -> Value {
        let mut body = body;
        body["discordId"] = json!(who);
        // They signed in there with Discord a moment ago; a test link takes no such proof.
        if !path.starts_with("test/") {
            body["accessToken"] = json!(format!("access-{who}"));
        }
        let (query, body) = match method {
            Method::Get => (format!("{}discordId={who}", if path.contains('?') { '&' } else { '?' }), None),
            _ => (String::new(), Some(body.to_string())),
        };
        let url = format!("{}/identity/v1/site/{path}{query}", self.at);
        let auth = format!("Bearer {SITE_TOKEN}");
        let r = Http::default()
            .send(method, &url, &[("Authorization", &auth)], body.as_deref().map(str::as_bytes), QUICK)
            .unwrap();
        assert!(r.ok(), "{path}: {} {}", r.status, r.body);
        r.body
    }

    fn act(&self, who: &str, role: &str, what: &str) {
        self.site(who, Method::Post, "apps/testgame/act", json!({"as": role, "what": what, "reason": "a test"}));
    }

    /// The servers in the list: where each is, and whether it is official.
    fn listed(&self) -> Vec<(String, bool)> {
        let r = Http::default()
            .send(Method::Get, &format!("{}/v2/testgame/listings", self.beholder), &[], None, QUICK)
            .unwrap();
        let mut all: Vec<_> = r.body["items"].as_array().into_iter().flatten().collect();
        all.sort_by_key(|i| i["endpoint"].to_string());
        all.iter().map(|i| (i["endpoint"].as_str().unwrap().to_string(), i["official"] == true)).collect()
    }

    /// The app: its App ID and its secret.
    fn app(&self) -> (String, String) {
        let fields = json!({"name": "Test Game", "contact": "dev@example.net", "description": "A game.", "servers": "listed",
            "gameSource": "https://git.example.net/game", "serverSource": "https://git.example.net/server"});
        let made = self.site(DEV, Method::Post, "apps", json!({"id": "testgame", "fields": fields}));
        (made["appKey"].as_str().unwrap().into(), made["secretKey"].as_str().unwrap().into())
    }
}

type Lines = Arc<Mutex<Vec<String>>>;

struct Game {
    inf: Infinity,
    log: Lines,
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("apps").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn logger() -> (infinity::Log, Lines) {
    let lines = Lines::default();
    let to = lines.clone();
    (infinity::Log::new(move |l| to.lock().unwrap().push(l.into())), lines)
}

impl Game {
    fn open(net: &Net, app_key: &str, dir: &PathBuf) -> Game {
        let (log, lines) = logger();
        let s = Settings {
            app_key: app_key.into(),
            version: "1.0.0".into(),
            folder: dir.clone(),
            identity: net.at.clone(),
            beholder: "http://127.0.0.1:9".into(),
            records: "http://127.0.0.1:9".into(),
            accounts: Some(dir.clone()),
            log,
            ..Settings::default()
        };
        Game { inf: Infinity::open(s).unwrap(), log: lines }
    }

    fn until(&self, what: &str, done: impl Fn(&Infinity) -> bool) {
        let start = Instant::now();
        while !done(&self.inf) {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "waited too long: {what}: {:?} {:#?}",
                self.inf.me(),
                self.log.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Asks for a sign-in: its code on the site's page.
    fn page(&self, net: &Net) -> String {
        assert_eq!(self.inf.sign_in(), code::WAIT);
        self.until("a page to open", |i| i.me().sign == Sign::Open);
        let me = self.inf.me();
        let code = me.url.strip_prefix(&format!("{}/site/authorize?code=", net.at)).expect(&me.url).to_string();
        assert_eq!(me.code.replace('-', ""), code);
        code
    }

    fn sign_in(&self, net: &Net, who: &str) {
        let code = self.page(net);
        assert_eq!(
            net.site(who, Method::Get, &format!("authorize?code={code}"), json!({}))["app"]["name"],
            "Test Game"
        );
        net.site(who, Method::Post, "authorize", json!({"code": code, "allow": true}));
        self.until("signed in", |i| i.me().sign == Sign::In && i.me().online);
    }
}

#[test]
fn a_game_and_its_server_on_a_network_with_apps() {
    let net = Net::start();
    let (app_key, secret_key) = net.app();
    let dir = folder("dev");
    let dev = Game::open(&net, &app_key, &dir);
    dev.sign_in(&net, DEV);
    assert_eq!(dev.inf.me().name, "Dev");
    // What the game has is a key of its own, in no other game's way.
    assert!(matches!(load_for(&dir.join(FILE), &net.at, "testgame"), Lookup::SignedIn(a) if a.name == "Dev"));
    assert_eq!(load_from(&dir.join(FILE), &net.at), Lookup::SignedOut);
    let seen = net.site(DEV, Method::Get, "connected", json!({}));
    assert_eq!((seen["apps"].as_array().unwrap().len(), &seen["apps"][0]["app"]), (1, &json!("testgame")));

    // Its servers, all with the app's secret, are official, wherever they say they are. Nobody entered that anywhere.
    let (log, said) = logger();
    let open = |secret_key: &str, name: &str, at: &str| {
        let config = Config {
            secret_key: secret_key.into(),
            game: "testgame".into(),
            version: "1.0.0".into(),
            address: at.into(),
            key_file: folder(name).join("server.key"),
            identity: net.at.clone(),
            beholder: net.beholder.clone(),
            log: log.clone(),
            ..Config::default()
        };
        let server = Server::open(config).unwrap();
        server.announce(Info { name: name.into(), max: 8, ..Info::default() });
        server
    };
    const SECOND: &str = "https://two.example.net:7000";
    let listed = |want: &[(&str, bool)]| {
        let want: Vec<_> = want.iter().map(|(at, official)| (at.to_string(), *official)).collect();
        dev.until("the list", |_| net.listed() == want);
    };
    let server = open(&secret_key, "Europe", AT);
    let second = open(&secret_key, "Asia", SECOND);
    listed(&[(AT, true), (SECOND, true)]);
    drop(second);
    listed(&[(AT, true)]);
    // A player's own is in the list once the app takes those, and no official one.
    let anyones = open("", "Mine", SECOND);
    dev.until("why it is not", |_| {
        said.lock().unwrap().iter().any(|l| l.contains("does not have the secret of the app testgame"))
    });
    drop(anyones);
    net.site(DEV, Method::Post, "apps/testgame", json!({"fields": {"servers": "anyone"}}));
    std::thread::sleep(Duration::from_millis(400));
    let anyones = open("", "Mine", SECOND);
    listed(&[(AT, true), (SECOND, false)]);
    drop(anyones);
    net.site(DEV, Method::Post, "apps/testgame", json!({"fields": {"servers": "listed"}}));
    dev.until("a pass", |i| matches!(i.server_pass(AT), Got::Pass(_)));
    let Got::Pass(pass) = dev.inf.server_pass(AT) else { unreachable!() };
    dev.until("the server's keys", |_| server.check(&pass) != Err(code::WAIT));
    assert_eq!(server.check(&pass).unwrap().name, "Dev");
    // Not at what is no server of a game's, such as the network itself.
    dev.until("a no", |i| matches!(i.server_pass(&net.at), Got::Failed(..)));
    let Got::Failed(error, why) = dev.inf.server_pass(&net.at) else { unreachable!() };
    assert_eq!(error, code::REFUSED);
    assert!(why.contains("isn't one of the game's own"), "{why}");
    assert!(dev.log.lock().unwrap().iter().any(|l| l.contains("SERVER_NOT_REGISTERED")));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!said.lock().unwrap().iter().any(|l| l.contains("nobody gets a pass")), "{:?}", said.lock().unwrap());

    // The secret got out: there is a new one, and what has the old one is nobody's.
    let next =
        net.site(DEV, Method::Post, "apps/testgame/secrets", json!({}))["secretKey"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(400));
    let second = open(&next, "Asia", SECOND);
    listed(&[(AT, true), (SECOND, true)]);
    let old = net.site(DEV, Method::Get, "apps/testgame", json!({}))["serverKeys"][0]["id"].clone();
    net.site(DEV, Method::Post, "apps/testgame/secrets/end", json!({"id": old}));
    listed(&[(SECOND, true)]);
    drop((server, second));

    // Somebody who is no tester: the site says no, and the game says why.
    let ann = Game::open(&net, &app_key, &folder("ann"));
    let code = ann.page(&net);
    let url = format!("{}/identity/v1/site/authorize", net.at);
    let body = json!({"code": code, "allow": true, "discordId": PLAYER, "accessToken": format!("access-{PLAYER}")})
        .to_string();
    let auth = format!("Bearer {SITE_TOKEN}");
    let r =
        Http::default().send(Method::Post, &url, &[("Authorization", &auth)], Some(body.as_bytes()), QUICK).unwrap();
    assert_eq!(r.code(), "APP_TEST_ONLY");
    ann.until("told why", |i| i.me().sign == Sign::Out && !i.me().message.is_empty());
    let test =
        net.site(DEV, Method::Post, "apps/testgame/test-link", json!({}))["testCode"].as_str().unwrap().to_string();
    net.site(PLAYER, Method::Post, &format!("test/{test}"), json!({}));
    ann.sign_in(&net, PLAYER);

    // Out of the game: its key is no longer among the player's.
    let mine = || net.site(DEV, Method::Get, "connected", json!({}))["apps"].as_array().unwrap().len();
    assert_eq!(mine(), 1);
    dev.inf.sign_out();
    dev.until("signed out", |i| i.me().sign == Sign::Out);
    dev.until("its key ended", |_| mine() == 0);

    // A new App ID, and the first one ends: a copy with that one plays no more, and says to update.
    let new = net.site(DEV, Method::Post, "apps/testgame/keys", json!({}))["appKey"].as_str().unwrap().to_string();
    net.site(DEV, Method::Post, "apps/testgame/keys/end", json!({"key": app_key}));
    let at = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("apps").join("ann");
    drop(ann);
    let old = Game::open(&net, &app_key, &at);
    old.until("held", |i| i.me().sign == Sign::Held);
    assert!(old.inf.me().message.contains("Update it"), "{:?}", old.inf.me());
    drop(old);
    let app_key = new;
    let ann = Game::open(&net, &app_key, &at);
    ann.until("signed in still", |i| i.me().sign == Sign::In && i.me().online);

    // The app is paused: a game that starts now is told, and one that signs in too.
    net.act(DEV, "developer", "pause");
    drop(ann);
    let ann = Game::open(&net, &app_key, &at);
    ann.until("held", |i| i.me().sign == Sign::Held);
    assert!(ann.inf.me().message.contains("paused"), "{:?}", ann.inf.me());
    let bob = Game::open(&net, &app_key, &folder("bob"));
    bob.inf.sign_in();
    bob.until("told why", |i| i.me().message.contains("paused"));

    // Keys that are no app's.
    for key in ["app_testgame_000000000000000000000000", "testgame"] {
        let g = Game::open(&net, key, &folder("nokey"));
        g.inf.sign_in();
        g.until("told why", |i| i.me().message.contains("isn't registered"));
    }
}
