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
use std::io::{Read, Write};
use std::sync::Arc;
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
        name => {
            let id = format!("id-{}", name.to_lowercase());
            Ok(Player { name: name.into(), id, since: 0, until: u64::MAX, platform: 0 })
        }
    };
    // Ann and Bob are friends. While Dan asks, Identity does not answer.
    let friends = Arc::new(|pass: &str, among: &[String]| {
        let friend = match pass {
            "Ann" => "id-bob",
            "Bob" => "id-ann",
            "Dan" => return Err("no answer".to_string()),
            _ => "",
        };
        assert!(!among.is_empty());
        Ok(among.iter().filter(|id| *id == friend).cloned().collect())
    });
    let store = Store::in_memory().unwrap();
    let service = Service::new(Boards::read(&boards()).unwrap(), store, ADDRESS, Box::new(check), friends);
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

/// What this one tells of a match of kills.
fn tell(url: &str, who: &str, id: &str, lines: &Value) -> (u16, Value) {
    ask(who, Method::Post, &format!("{url}/kills/results"), Some(json!({"match": id, "lines": lines})))
}

/// Two players tell the same, and it is decided.
fn played(url: &str, id: &str, by: [&str; 2], lines: &Value) {
    by.iter().for_each(|who| assert_eq!(tell(url, who, id, lines).0, 200));
    let start = Instant::now();
    while get(by[0], &format!("{url}/kills/results/{id}"))["state"] == "waiting" {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_match_counts_when_its_players_agree() {
    let url = start();
    let results = format!("{url}/kills/results");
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
        assert_eq!(refused(tell(&url, who, id, &lines)), (no.0, no.1.to_string()));
    }
    assert_eq!(tell(&url, "Ann", MATCH, &lines), (200, json!({"state": "waiting"})));
    played(&url, MATCH, ["Ann", "Bob"], &lines);
    assert_eq!(get("Ann", &format!("{results}/{MATCH}")), json!({"state": "counts", "place": 2}));
    // Everybody may read, and nobody is told an account.
    for asked in ["kills", "kills?period=", "kills?period=month", "kills?period=ever&first=1&count=5"] {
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

    // Who brings a pass is shown themselves and those near them.
    let near = get("Ann", &format!("{url}/kills?around=me&count=1"));
    assert_eq!((&near["lines"][0]["me"], &near["lines"][0]["place"]), (&json!(true), &json!(2)));
    assert_eq!(get("Ann", &format!("{url}/kills"))["lines"][0].get("me"), None, "that is Bob");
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
fn a_player_sees_their_friends_and_is_told_of_nobody_else() {
    let url = start();
    played(&url, MATCH, ["Ann", "Bob"], &json!([line("Ann", 12), line("Bob", 20)]));
    let among =
        |who: &str, ids: Value| ask(who, Method::Post, &format!("{url}/kills/among"), Some(json!({"ids": ids})));
    let names = |r: (u16, Value)| {
        assert_eq!(r.0, 200, "{}", r.1);
        assert_eq!(r.1["lines"].as_array().unwrap().len(), r.1["total"], "{}", r.1);
        r.1["lines"].as_array().unwrap().iter().map(|l| (l["name"].clone(), l["place"].clone())).collect::<Vec<_>>()
    };
    let (ann, bob) = ((json!("Ann"), json!(2)), (json!("Bob"), json!(1)));
    let all = json!(["id-ann", "id-bob", "id-cid", "id-bob"]);
    // With their places on the whole board. The second time nobody has to be asked.
    for _ in 0..2 {
        assert_eq!(names(among("Ann", all.clone())), [bob.clone(), ann.clone()]);
    }
    assert_eq!(names(among("Ann", json!(["id-ann"]))), [ann]);
    assert_eq!(names(among("Ann", json!(["id-bob"]))), [bob]);
    assert_eq!(names(among("Cid", all.clone())), [], "whose accounts those are is not said to a stranger");
    assert_eq!(refused(among("Dan", all.clone())), (503, "BUSY".into()), "while nobody can tell");
    assert_eq!(names(among("Dan", json!([]))), []);
    assert_eq!(refused(among("", all)).1, "TOKEN_INVALID");
}

#[test]
fn nobody_is_named_by_the_word_of_others() {
    let url = start();
    let career = |name: &str| anybody("192.0.2.1", &url.replace("boards", &format!("players/{name}")));
    let mut bob = line("Bob", 3);
    bob["name"] = json!("Famous");
    played(&url, MATCH, ["Ann", "Bob"], &json!([line("Ann", 1), bob]));
    assert_eq!((career("Famous").0, career("Bob").1["places"][0]["value"].clone()), (404, json!(3)));
}

#[test]
fn a_web_page_may_read_what_everybody_gets_a_refusal_too() {
    let url = start();
    let at = url.split('/').nth(2).unwrap().to_string();
    let head = |path: &str, more: &str| {
        let mut s = std::net::TcpStream::connect(&at).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{more}\r\n").unwrap();
        let mut all = String::new();
        s.read_to_string(&mut all).unwrap();
        all.split("\r\n\r\n").next().unwrap().to_lowercase()
    };
    for (path, status) in [("/v1/boards", "200"), ("/v1/boards/nothing", "404"), ("/v1/boards/kills?period=x", "400")] {
        let h = head(path, "");
        assert!(h.starts_with(&format!("http/1.1 {status}")), "{h}");
        assert!(h.contains("access-control-allow-origin: *") && h.contains("vary: authorization"), "{path}: {h}");
        assert_eq!(h.contains("cache-control: public, max-age=60"), status == "200", "{path}: {h}");
    }
    let h = head("/v1/boards", "Authorization: Bearer Ann\r\n");
    assert!(h.contains("private, no-store") && h.contains("vary:") && !h.contains("access-control"), "{h}");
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
