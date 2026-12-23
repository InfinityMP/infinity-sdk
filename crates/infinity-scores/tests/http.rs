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
        "[[board]]\ngame = \"g\"\nid = \"kills\"\ntitle = \"Kills\"\nword = \"players\"\nkeep = \"sum\"\nmost = 500\nperiods = [\"ever\", \"month\"]\n
         [[board]]\ngame = \"g\"\nid = \"lap\"\nword = \"player\"\nbetter = \"less\"\nleast = 1\n
         [[board]]\ngame = \"g\"\nid = \"ranked\"\nword = \"server\"\nservers = [\"{id}\"]\n"
    )
}

/// Runs the service; its address on this computer.
fn start() -> String {
    let check = |pass: &str, game: &str| match pass {
        _ if game != "g" => Err(code::REFUSED),
        "" => Err(code::REFUSED),
        "early" => Err(code::WAIT),
        name => Ok(Player { name: name.into(), id: format!("id-{}", name.to_lowercase()), since: 0, until: u64::MAX }),
    };
    let service = Service::new(Boards::read(&boards()).unwrap(), Store::in_memory().unwrap(), ADDRESS, Box::new(check));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/g", l.local_addr().unwrap());
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            l.set_nonblocking(true).unwrap();
            tokio::spawn(service.clone().decide());
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), service.router()).await.unwrap();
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

fn get(who: &str, url: &str) -> Value {
    let (status, body) = ask(who, Method::Get, url, None);
    assert_eq!(status, 200, "{url}: {body}");
    body
}

fn line(name: &str, score: i64) -> Value {
    json!({"id": format!("id-{}", name.to_lowercase()), "name": name, "score": score, "also": [1], "info": B64.encode("map")})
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
    for board in ["kills", "kills:month"] {
        let b = get("Cid", &format!("{url}/{board}?first=1&count=5"));
        assert_eq!(
            (&b["total"], &b["rows"][0]["name"], &b["rows"][1]["score"]),
            (&json!(2), &json!("Bob"), &json!(12))
        );
        assert_eq!((&b["rows"][0]["also"][0], &b["rows"][0]["info"]), (&json!(1), &json!(B64.encode("map"))));
    }
    let near = get("Ann", &format!("{url}/kills?around=me&count=1"));
    assert_eq!((&near["rows"][0]["id"], &near["rows"][0]["place"]), (&json!("id-ann"), &json!(2)));
    let (_, some) = ask("Ann", Method::Post, &format!("{url}/kills/among"), Some(json!({"ids": ["id-ann", "id-cid"]})));
    assert_eq!((&some["total"], &some["rows"][0]["place"]), (&json!(1), &json!(2)), "her place on the whole board");
    assert_eq!(ask("Ann", Method::Get, &format!("{url}/kills:week"), None).0, 404, "it is not kept by the week");
    assert_eq!(get("Ann", &url)["boards"][0]["title"], "Kills");
    let other = url.replace("/v1/g", "/v1/other");
    for (method, what) in
        [(Method::Get, ""), (Method::Get, "/kills"), (Method::Get, "/kills/results/x"), (Method::Post, "/kills/among")]
    {
        let r = ask("Ann", method, &format!("{other}{what}"), (what == "/kills/among").then(|| json!({"ids": []})));
        assert_eq!(refused(r), (401, "TOKEN_INVALID".into()), "a pass for one game reads no other's boards: {what}");
    }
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
    assert_eq!((&b["total"], &b["rows"][0]["score"]), (&json!(1), &json!(800)));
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
    assert_eq!(get("Ann", &format!("{url}/ranked"))["rows"][0]["score"], 7);
    let mine = json!({"match": MATCH, "lines": [line("Ann", 99)]});
    assert_eq!(refused(ask("Ann", Method::Post, &format!("{url}/ranked/results"), Some(mine))).1, "SERVER_ONLY");
}
