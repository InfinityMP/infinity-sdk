// SPDX-License-Identifier: AGPL-3.0-or-later
//! The service over HTTP. A pass here is the player's name: that real ones are checked is tried in infinity-dev.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use beholder_proto::{public_key_b64, sign};
use ed25519_dalek::SigningKey;
use infinity::code;
use infinity::http::{Http, Method, QUICK};
use infinity::token::Player;
use infinity_scores::boards::Boards;
use infinity_scores::http::Service;
use infinity_scores::store::Store;
use infinity_scores::unix;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const ADDRESS: &str = "https://scores.example.net";
const SERVER: [u8; 32] = [7; 32];

fn boards() -> String {
    let id = beholder_proto::listing_id(&public_key_b64(&SigningKey::from_bytes(&SERVER))).unwrap();
    format!(
        "game = \"g\"\n
         [[board]]\nid = \"kills\"\ntitle = \"Kills\"\ncolumns = [{{ title = \"Kills\" }}, {{ title = \"Deaths\" }}]\nword = \"players\"\nkeep = \"sum\"\nmost = 500\nperiods = [\"ever\", \"month\"]\n
         [[board]]\nid = \"lap\"\ngroup = \"Best laps\"\ncolumns = [{{ title = \"Time\", unit = \"ms\" }}]\nword = \"player\"\nbetter = \"less\"\nleast = 1\n
         [[board]]\nid = \"ranked\"\nword = \"server\"\nservers = [\"{id}\"]\n"
    )
}

/// Runs the service; its address on this computer.
fn start() -> String {
    let check = |pass: &str| match pass {
        "" => Err(code::REFUSED),
        "early" => Err(code::WAIT),
        name => Ok(Player { name: name.into(), id: format!("id-{}", name.to_lowercase()), since: 0, until: u64::MAX }),
    };
    let service = Service::new(Boards::read(&boards()).unwrap(), Store::in_memory().unwrap(), ADDRESS, Box::new(check));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/boards", l.local_addr().unwrap());
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            l.set_nonblocking(true).unwrap();
            tokio::spawn(service.clone().decide());
            let app = service.router().into_make_service_with_connect_info::<std::net::SocketAddr>();
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
        });
    });
    url
}

fn ask(who: &str, method: Method, url: &str, body: Option<Value>) -> (u16, Value) {
    let (auth, body) = (format!("Bearer {who}"), body.map(|b| b.to_string()));
    let body = body.as_ref().map(|b| b.as_bytes());
    let r = Http::default().send(method, url, &[("Authorization", &auth)], body, QUICK).unwrap();
    (r.status, r.body)
}

/// Somebody without a pass, for whom a proxy on this computer says where they are.
fn anybody(from: &str, url: &str) -> (u16, Value) {
    let r = Http::default().send(Method::Get, url, &[("X-Forwarded-For", from)], None, QUICK).unwrap();
    (r.status, r.body)
}

fn get(who: &str, url: &str) -> Value {
    let (status, body) = ask(who, Method::Get, url, None);
    assert_eq!(status, 200, "{url}: {body}");
    body
}

fn line(name: &str, score: i64) -> Value {
    json!({"id": format!("id-{}", name.to_lowercase()), "name": name, "value": score, "also": [1], "info": B64.encode("map")})
}

fn refused(r: (u16, Value)) -> (u16, String) {
    (r.0, r.1["error"]["code"].as_str().unwrap_or_default().into())
}

const MATCH: &str = "0123456789abcdef";

#[test]
fn a_match_counts_when_its_players_agree() {
    let url = start();
    let results = format!("{url}/kills/results");
    let tell = |who: &str, id: &str, lines: Value| {
        ask(who, Method::Post, &results, Some(json!({"match": id, "lines": lines})))
    };
    let lines = json!([line("Ann", 12), line("Bob", 20)]);
    for (who, id, lines, no) in [
        ("", MATCH, lines.clone(), (401, "TOKEN_INVALID")),
        ("early", MATCH, lines.clone(), (503, "BUSY")),
        ("Cid", MATCH, lines.clone(), (400, "NOT_IN_MATCH")),
        ("Ann", "short", lines.clone(), (400, "MATCH")),
        ("Ann", MATCH, json!([line("Ann", 1)]), (400, "ALONE")),
        ("Ann", MATCH, json!([line("Ann", 501), line("Bob", 1)]), (400, "TOO_MUCH")),
        ("Ann", MATCH, json!([line("Ann", 1), line("Ann", 2)]), (400, "LINES")),
    ] {
        assert_eq!(refused(tell(who, id, lines)), (no.0, no.1.to_string()));
    }
    assert_eq!(tell("Ann", MATCH, lines.clone()), (200, json!({"state": "waiting"})));
    assert_eq!(tell("Bob", MATCH, lines).0, 200);
    let start = Instant::now();
    while get("Ann", &format!("{results}/{MATCH}"))["state"] == "waiting" {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(get("Ann", &format!("{results}/{MATCH}")), json!({"state": "counts", "place": 2}));
    // Everybody may read, and nobody is told an account.
    for asked in ["kills", "kills?period=month", "kills?period=ever&first=1&count=5"] {
        let (status, b) = anybody("192.0.2.1", &format!("{url}/{asked}"));
        assert_eq!((status, &b["total"], &b["lines"][0]["name"]), (200, &json!(2), &json!("Bob")), "{asked}");
        assert_eq!((&b["lines"][1]["place"], &b["lines"][1]["value"]), (&json!(2), &json!(12)));
        assert_eq!((&b["lines"][0]["also"][0], &b["lines"][0]["info"]), (&json!(1), &json!(B64.encode("map"))));
        assert!(!b.to_string().contains("id-") && !b.to_string().contains("\"me\""), "{b}");
    }
    let (_, career) = anybody("192.0.2.1", &url.replace("/boards", "/players/aNN"));
    let place = |period: &str| json!({"board": "kills", "period": period, "place": 2, "of": 2, "value": 12, "also": [1, 0, 0, 0]});
    assert_eq!(career, json!({"name": "Ann", "places": [place("ever"), place("month")]}));
    let (_, all) = anybody("192.0.2.1", &format!("{url}?top=1"));
    assert_eq!(
        (&all["boards"][0]["title"], &all["boards"][0]["columns"][1]["title"]),
        (&json!("Kills"), &json!("Deaths"))
    );
    assert_eq!((&all["boards"][0]["top"]["name"], &all["boards"][1].get("top")), (&json!("Bob"), &None));
    assert_eq!((&all["boards"][1]["checked"], &all["boards"][1]["columns"][0]["unit"]), (&json!(false), &json!("ms")));

    // Who brings a pass is shown themselves, those near them, and those they name.
    let near = get("Ann", &format!("{url}/kills?around=me&count=1"));
    assert_eq!((&near["lines"][0]["me"], &near["lines"][0]["place"]), (&json!(true), &json!(2)));
    assert_eq!(get("Ann", &format!("{url}/kills"))["lines"][0].get("me"), None, "that is Bob");
    let (_, some) = ask("Ann", Method::Post, &format!("{url}/kills/among"), Some(json!({"ids": ["id-ann", "id-cid"]})));
    assert_eq!((&some["total"], &some["lines"][0]["place"]), (&json!(1), &json!(2)), "her place on the whole board");
    assert_eq!(
        refused(ask("", Method::Get, &format!("{url}/kills"), None)).1,
        "TOKEN_INVALID",
        "a bad pass is not none"
    );
    for (what, no) in [
        ("boards/kills?period=week", (400, "PERIOD")),
        ("boards/deaths", (404, "NO_BOARD")),
        ("boards/kills?around=me", (401, "TOKEN_INVALID")),
        ("players/Cid", (404, "NO_PLAYER")),
        ("players/id-ann", (404, "NO_PLAYER")),
    ] {
        let r = anybody("192.0.2.1", &url.replace("boards", what));
        assert_eq!(refused(r), (no.0, no.1.to_string()), "{what}");
    }
}

#[test]
fn one_who_reads_without_end_waits_and_others_do_not() {
    let url = start();
    // What they say themselves of where they are counts for nothing, and a household is one however many addresses it has.
    let from = |n: usize| format!("198.51.100.{n}, 2001:db8:1:2::{n:x}");
    let all: Vec<u16> = (0..70).map(|n| anybody(&from(n), &url).0).collect();
    assert_eq!((all[0], all[59], all[69]), (200, 200, 429));
    assert_eq!(anybody("2001:db8:1:3::1", &url).0, 200);
}

#[test]
fn a_player_alone_counts_at_once_and_only_once() {
    let url = start();
    let results = format!("{url}/lap/results");
    let tell = |id: &str, ms: i64| {
        // Whatever is said of others is left out.
        let lines = json!([line("Ann", ms), line("Bob", 5)]);
        ask("Ann", Method::Post, &results, Some(json!({"match": id, "lines": lines})))
    };
    for (id, ms) in [(MATCH, 900), (MATCH, 100), ("fedcba9876543210", 800)] {
        assert_eq!(tell(id, ms), (200, json!({"state": "counts", "place": 1})));
    }
    let b = get("Ann", &format!("{url}/lap"));
    assert_eq!((&b["total"], &b["lines"][0]["value"]), (&json!(1), &json!(800)));
    assert_eq!(refused(tell("another-match-id-", 0)).1, "TOO_MUCH");
    // Somebody who sends without end waits.
    let all: Vec<u16> = (0..12).map(|n| tell(&format!("match-number-{n:08}"), 850).0).collect();
    assert_eq!((all[0], all[11]), (200, 429));
}

#[test]
fn a_servers_word_is_signed() {
    let url = start();
    let send = |key: [u8; 32], to: &str, at: u64, signed_for: &str| {
        let key = SigningKey::from_bytes(&key);
        let body = json!({"to": to, "publicKey": public_key_b64(&key), "issuedAt": at, "match": MATCH, "lines": [line("Ann", 7)]});
        let body = body.to_string();
        let signature = sign(&key, "result", "g", signed_for, body.as_bytes());
        let url = format!("{url}/ranked/server-results");
        let r = Http::default()
            .send(Method::Post, &url, &[("Infinity-Signature", &signature)], Some(body.as_bytes()), QUICK)
            .unwrap();
        refused((r.status, r.body))
    };
    assert_eq!(send([8; 32], ADDRESS, unix(), "ranked").1, "UNKNOWN_SERVER");
    assert_eq!(send(SERVER, ADDRESS, unix(), "other").1, "SIGNATURE");
    assert_eq!(send(SERVER, "https://elsewhere.example", unix(), "ranked").1, "STALE");
    assert_eq!(send(SERVER, ADDRESS, unix() - 600, "ranked").1, "STALE");
    assert_eq!(send(SERVER, ADDRESS, unix(), "ranked").0, 200);
    assert_eq!(get("Ann", &format!("{url}/ranked"))["lines"][0]["value"], 7);
    let mine = json!({"match": MATCH, "lines": [line("Ann", 99)]});
    assert_eq!(refused(ask("Ann", Method::Post, &format!("{url}/ranked/results"), Some(mine))).1, "SERVER_ONLY");
}
