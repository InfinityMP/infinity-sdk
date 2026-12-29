// SPDX-License-Identifier: AGPL-3.0-or-later
//! Games that were given a key that only plays, not their player's own: all of the SDK works with one, and the account is
//! safe from the game.

mod common;

use common::{GAME, Player, folder, network};
use infinity::code;
use infinity::http::{Http, Method, QUICK};
use infinity::rooms::Stage;
use infinity::run::Told;
use infinity::scores::{Heard, Line};
use infinity::server::{Config, Server};
use infinity::token::Got;
use serde_json::{Value, json};

fn ask(method: Method, path: &str, bearer: &str, body: Value) -> (u16, Value) {
    let (url, auth) = (format!("{}/identity/v1{path}", network().identity), format!("Bearer {bearer}"));
    let r = Http::default().send(method, &url, &[("Authorization", &auth)], Some(body.to_string().as_bytes()), QUICK);
    let r = r.unwrap();
    (r.status, r.body)
}

/// What a launcher does: signs its player in and gets the game a key of its own.
fn play_key(name: &str) -> String {
    let (_, signed) = ask(Method::Post, "/presence", "", json!({"name": name, "pin": infinity_dev::PIN}));
    let (status, made) = ask(Method::Post, "/play-keys", signed["token"].as_str().unwrap(), json!({"game": GAME}));
    assert_eq!(status, 201, "{made}");
    made["key"].as_str().unwrap().into()
}

/// A player whose game has that key and nothing else.
fn player(n: usize, key: &str) -> Player {
    Player::with(n, |s| {
        let dir = folder(&format!("key-{n}"));
        infinity::account::write_test_store(&dir, &network().identity, &format!("Player-{n}"), key);
        s.accounts = Some(dir);
    })
}

#[test]
fn a_game_plays_with_a_key_of_its_own() {
    let keys = ["Player-0", "Player-1"].map(play_key);
    let (mut ann, mut bob) = (player(0, &keys[0]), player(1, &keys[1]));
    // A room, with who is who.
    let code = ann.host();
    bob.join(&code);
    ann.until("he is here", |p| p.peers() == 1);
    let there = ann.inf.with(|r, _| r.peers());
    assert_eq!((there[0].name.as_str(), &there[0].id), ("Player-1", &bob.inf.me().id));
    // Friends, with their accounts, and their rooms.
    assert!(network().befriend("Player-0", "Player-1"));
    let found = |p: &Player| p.inf.friends().into_iter().find(|f| f.name == "Player-0" && !f.id.is_empty());
    bob.until("a friend", |p| found(p).is_some_and(|f| !f.join().is_empty()));
    assert_eq!(found(&bob).unwrap().id, ann.inf.me().id);
    bob.inf.with(|r, now| r.leave(now));
    bob.until("out", |p| p.stage() == Stage::None);
    // A game's own server.
    let at = "https://play.example.net:7000";
    let config = |game: &str| Config {
        game: game.into(),
        version: "1.0.0".into(),
        address: at.into(),
        key_file: folder(game).join("server.key"),
        identity: network().identity.clone(),
        beholder: network().beholder.clone(),
        records: network().records.clone(),
        ..Config::default()
    };
    let (its, others) = (Server::open(config(GAME)).unwrap(), Server::open(config("othergame")).unwrap());
    bob.until("a pass", |p| matches!(p.inf.server_pass(at), Got::Pass(_)));
    let Got::Pass(pass) = bob.inf.server_pass(at) else { unreachable!() };
    let ready = |s: &Server| s.check(&pass) != Err(code::WAIT);
    bob.until("the servers' keys", |_| ready(&its) && ready(&others));
    assert_eq!(its.check(&pass).unwrap().id, bob.inf.me().id);
    assert_eq!(others.check(&pass), Err(code::REFUSED), "the same address, but another game");
    // The leaderboards.
    let line = Line { id: bob.inf.me().id, name: "Player-1".into(), score: 1234, also: [0; 4], info: vec![] };
    assert_eq!(bob.inf.report("best", None, vec![line]), code::WAIT);
    bob.until("it counts", |p| p.told.iter().any(|t| matches!(t, Told::Scores(Heard::Counted { error: 0, .. }))));

    // And that key does nothing to the account, nor for another game.
    let (status, signed) = ask(Method::Post, "/presence", "", json!({"name": "Player-1", "pin": keys[1]}));
    assert_eq!((status, &signed["onlyGame"]), (200, &json!(GAME)));
    let t = signed["token"].as_str().unwrap();
    for (method, path, body) in [
        (Method::Put, "/players/me/name", json!({"name": "Mine-now"})),
        (Method::Post, "/play-keys", json!({"game": "othergame"})),
        (Method::Post, "/tokens", json!({"aud": at, "game": "othergame"})),
    ] {
        let (status, no) = ask(method, path, t, body);
        assert_eq!((status, &no["error"]["code"]), (403, &json!("KEY_LIMITED")), "{path}");
    }
}

/// What a game says goes to friends as a key and numbers. (Friends read it in their launcher, so it is asked for here.)
#[test]
fn friends_hear_what_a_game_says() {
    let mut eve = player(4, &play_key("Player-4"));
    let fay = play_key("Player-5");
    let (_, signed) = ask(Method::Post, "/presence", "", json!({"name": "Player-5", "pin": fay}));
    let fay = signed["token"].as_str().unwrap().to_string();
    assert!(network().befriend("Player-4", "Player-5"));
    // Slowly: the service answers 120 of these a minute.
    let get = |path: &str| {
        std::thread::sleep(std::time::Duration::from_millis(600));
        let (url, auth) = (format!("{}/identity/v1{path}", network().identity), format!("Bearer {fay}"));
        Http::default().send(Method::Get, &url, &[("Authorization", &auth)], None, QUICK).unwrap().body
    };
    let note = |key: &str, n: u32| infinity::social::Note::new(key, vec![("members".into(), n)]).unwrap();
    let detail = || get("/friends?detail=1")["friends"][0]["detail"].clone();
    for n in [2, 3] {
        assert_eq!(eve.inf.activity_detail(Some(note("raid", n))), code::OK);
        eve.until("friends read it", |_| detail() == json!({"key": "raid", "params": {"members": n}}));
    }
    assert_eq!(eve.inf.activity_detail(None), code::OK);
    eve.until("nothing to read", |_| detail().is_null());

    assert_eq!(eve.inf.call_friends(note("rescue", 1)), code::GONE);
    assert_eq!(eve.inf.playing_on(Some("https://play.example.net:7000")), code::OK);
    assert_eq!(eve.inf.call_friends(note("rescue", 1)), code::WAIT);
    let answer = |t: &Told| matches!(t, Told::Social(infinity::social::Heard::Asked { name, error: code::OK, .. }) if name.is_empty());
    eve.until("called", |p| p.told.iter().any(answer));
    assert_eq!(eve.inf.call_friends(note("rescue", 1)), code::REFUSED, "too soon");
    assert_eq!(get("/invites/waiting")["invites"][0]["say"], json!({"key": "rescue", "params": {"members": 1}}));
}
