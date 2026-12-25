// SPDX-License-Identifier: AGPL-3.0-or-later
//! Friends, invitations and signing in, through the network's real Identity service.

mod browser;
mod common;

use std::time::{Duration, Instant};

use browser::log_in;
use common::{GAME, Player, folder, network};
use infinity::account::{Account, FILE, Lookup, Secret, load_for, put};
use infinity::code;
use infinity::rooms::{Info, Stage};
use infinity::run::{Infinity, Settings, Sign, Told};
use infinity::social::{Friend, Heard, State};

fn asked(p: &mut Player, whom: &str, error: i32, words: &str) {
    let answer = Told::Social(Heard::Asked { name: whom.into(), error, text: words.into() });
    p.until(words, |p| p.told.contains(&answer));
    p.told.retain(|t| *t != answer);
}

fn friend(p: &Player, name: &str) -> Option<Friend> {
    p.inf.friends().into_iter().find(|f| f.name == name)
}

fn befriend(a: &mut Player, b: &mut Player) {
    assert_eq!(a.inf.friend_add(&b.name), code::WAIT);
    asked(a, &b.name.clone(), code::OK, &format!("You asked {} to be friends.", b.name));
    let name = a.name.clone();
    b.until("they ask", |p| friend(p, &name).is_some_and(|f| f.state == State::AsksYou));
    assert_eq!(b.inf.friend_add(&name.to_lowercase()), code::WAIT);
    let name = name.to_lowercase();
    asked(b, &name, code::OK, &format!("You and {name} are friends now."));
}

#[test]
fn a_friend_is_followed_into_their_room() {
    let (mut ann, mut bob) = (Player::new(0), Player::new(1));
    befriend(&mut ann, &mut bob);
    ann.until("Bob is there", |p| friend(p, "Player-1").is_some_and(|f| f.state == State::Playing && !f.id.is_empty()));
    let f = friend(&ann, "Player-1").unwrap();
    assert_eq!((&f.id, f.join().as_str()), (&bob.inf.me().id, ""), "he plays, but is in no room");
    ann.host();
    bob.until("Ann's room", |p| friend(p, "Player-0").is_some_and(|f| !f.join().is_empty()));
    assert_eq!(bob.inf.join(&friend(&bob, "Player-0").unwrap().join()), code::OK);
    bob.until("in her room", |p| p.stage() == Stage::Joined);
    ann.until("he is here", |p| p.peers() == 1);
    // Out of the room, nobody can follow her; and in the end they are strangers.
    ann.inf.with(|r, now| r.leave(now));
    bob.until("her room is gone", |p| friend(p, "Player-0").is_some_and(|f| f.join().is_empty()));
    assert_eq!(bob.inf.join("f.Player-0"), code::GONE);
    assert_eq!(ann.inf.friend_remove("Player-1"), code::WAIT);
    asked(&mut ann, "Player-1", code::OK, "");
    for (p, other) in [(&mut ann, "Player-1"), (&mut bob, "Player-0")] {
        p.until("strangers", |p| friend(p, other).is_none());
    }
    assert_eq!(ann.inf.friend_add("Nobody-here"), code::WAIT);
    asked(&mut ann, "Nobody-here", code::REFUSED, "There is no player of that name.");
}

#[test]
fn an_invitation_opens_a_hidden_room() {
    let (mut cid, mut dan) = (Player::new(2), Player::new(3));
    assert_eq!(cid.inf.invite("Player-3"), code::GONE, "there is nowhere to invite to");
    assert_eq!(cid.inf.need_socket(), code::OK);
    let info = Info { max: 4, hidden: true, name: "Cid's place".into(), ..Info::default() };
    assert_eq!(cid.inf.with(|r, now| r.host(info, now)), code::OK);
    cid.until("the room is open", |p| p.stage() == Stage::Hosting);
    assert_eq!(cid.inf.invite("Player-3"), code::WAIT);
    asked(&mut cid, "Player-3", code::REFUSED, "Only friends can be invited.");
    befriend(&mut cid, &mut dan);
    dan.until("Cid plays", |p| friend(p, "Player-2").is_some_and(|f| f.state == State::Playing));
    assert_eq!(friend(&dan, "Player-2").unwrap().join(), "", "but where is nobody's business");
    assert_eq!(cid.inf.invite("Player-3"), code::WAIT);
    asked(&mut cid, "Player-3", code::OK, "You invited Player-3.");
    let id = "i.Player-2".to_string();
    let came = Heard::Invite { from: "Player-2".into(), id: id.clone(), text: "Cid's place".into() };
    dan.until("the invitation", |p| p.told.contains(&Told::Social(came.clone())));
    assert_eq!(dan.inf.join(&id), code::OK);
    dan.until("in the room", |p| p.stage() == Stage::Joined);
    assert!(dan.inf.invites().is_empty() && dan.inf.join(&id) == code::GONE, "it is used up");

    // Asked again now that he is there: there is nothing to tell him.
    dan.told.clear();
    assert_eq!(cid.inf.invite("Player-3"), code::WAIT);
    asked(&mut cid, "Player-3", code::OK, "You invited Player-3.");
    let since = Instant::now();
    dan.until("time to look twice", |p| p.inf.invites().is_empty() && since.elapsed() > Duration::from_secs(7));
    assert!(!dan.told.iter().any(|t| matches!(t, Told::Social(Heard::Invite { .. }))), "{:?}", dan.told);
    // Out of the room it is news again.
    dan.inf.with(|r, now| r.leave(now));
    assert_eq!(cid.inf.invite("Player-3"), code::WAIT);
    dan.until("the next one", |p| p.told.contains(&Told::Social(came.clone())));
}

#[test]
fn a_friend_is_followed_to_a_server() {
    let (mut eve, mut fay) = (Player::new(4), Player::new(5));
    befriend(&mut eve, &mut fay);
    let at = "https://play.example.net:7000";
    assert_eq!(eve.inf.playing_on(Some(at)), code::OK);
    fay.until("the server", |p| friend(p, "Player-4").is_some_and(|f| !f.join().is_empty()));
    assert_eq!(fay.inf.join("f.Player-4"), code::OK);
    fay.until("told where", |p| p.told.contains(&Told::Play(at.into())));
    assert_eq!(eve.inf.playing_on(None), code::OK);
    fay.until("she left", |p| friend(p, "Player-4").is_some_and(|f| f.join().is_empty()));
}

/// Somebody at a computer where nobody is signed in.
fn stranger(name: &str) -> Player {
    let dir = folder(name);
    let _ = std::fs::remove_dir_all(&dir);
    let s = Settings { accounts: Some(dir.clone()), ..network().settings(GAME, "x", &dir) };
    let inf = Infinity::open(s).unwrap();
    let mut p = Player { inf, name: name.into(), log: Default::default(), told: vec![] };
    p.until("nobody is signed in", |p| p.told.contains(&Told::Account));
    assert_eq!(p.inf.me().sign, Sign::Out);
    p
}

/// The second time the words are the same, and the game is told all the same.
#[test]
fn a_sign_in_that_fails_twice_is_told_twice() {
    let dir = folder("ida");
    let _ = std::fs::remove_dir_all(&dir);
    let s = Settings { accounts: Some(dir.clone()), identity: "http://127.0.0.1:9".into(), ..network().settings(GAME, "x", &dir) };
    let mut p = Player { inf: Infinity::open(s).unwrap(), name: "ida".into(), log: Default::default(), told: vec![] };
    p.until("nobody is signed in", |p| p.told.contains(&Told::Account));
    let mut why = vec![];
    for _ in 0..2 {
        p.told.clear();
        assert_eq!(p.inf.sign_in(), code::WAIT);
        p.until("why not", |p| p.told.contains(&Told::Account) && !p.inf.me().message.is_empty());
        why.push(p.inf.me().message.clone());
    }
    assert_eq!(why[0], why[1]);
}

#[test]
fn a_new_player_signs_in_and_out() {
    let mut p = stranger("gil");
    assert_eq!((p.inf.sign_in_name("Gil"), p.inf.friend_add("Player-6")), (code::GONE, code::SIGNED_OUT));
    assert_eq!(p.inf.sign_in(), code::WAIT);
    p.until("a page to open", |p| p.inf.me().sign == Sign::Open);
    // The player closed the page, and starts again.
    p.inf.sign_in_cancel();
    p.until("cancelled", |p| p.inf.me().sign == Sign::Out);
    assert_eq!(p.inf.sign_in(), code::WAIT);
    p.until("a page to open", |p| p.inf.me().sign == Sign::Open);
    log_in(&p.inf.me().url, &p.inf.me().code, "Gil");
    p.until("a name to choose", |p| p.inf.me().sign == Sign::Choose);
    assert_eq!(p.inf.me().name, "gil");
    assert_eq!(p.inf.sign_in_name("Player-6"), code::WAIT);
    p.until("why not", |p| p.inf.me().message == "That gamertag is taken.");
    assert_eq!(p.inf.sign_in_name("Gil_7"), code::WAIT);
    p.until("signed in", |p| p.inf.me().sign == Sign::In && p.inf.me().online);
    assert_eq!((p.inf.me().name.as_str(), p.inf.sign_in()), ("Gil_7", code::OK));
    assert!(p.inf.me().avatar.is_empty() || p.inf.me().avatar.starts_with("https://"));

    // This game is signed in with that, and no other: there the player is asked too.
    let (file, identity) = (folder("gil").join(FILE), &network().identity);
    let who = |game: &str| match load_for(&file, identity, game) {
        Lookup::SignedIn(a) => a.name,
        _ => String::new(),
    };
    assert_eq!((who(GAME).as_str(), who("othergame").as_str()), ("Gil_7", ""));
    let open = |app_key: &str, data: &str| {
        let s = Settings { accounts: Some(folder("gil")), ..network().settings(app_key, "x", &folder(data)) };
        Player { inf: Infinity::open(s).unwrap(), name: "gil".into(), log: Default::default(), told: vec![] }
    };
    let mut other = open("app_othergame_01", "gil-other");
    other.until("signed out there", |p| p.told.contains(&Told::Account));
    assert_eq!(other.inf.me().sign, Sign::Out);
    // The same game with its whole key, on its next start.
    let mut again = open(&format!("app_{GAME}_01"), "gil-again");
    again.until("signed in", |p| p.inf.me().online);
    // A launcher signs somebody in for every game, and this one signs them out for itself.
    let everywhere = Account { name: "Player-9".into(), secret: Secret::new(infinity_dev::PIN) };
    put(&file, identity, &everywhere, false).unwrap();
    for p in [&mut p, &mut other] {
        p.until("the launcher's player", |p| p.inf.me().name == "Player-9" && p.inf.me().online);
    }
    p.inf.sign_out();
    p.until("signed out", |p| p.inf.me().sign == Sign::Out);
    assert_eq!((who(GAME).as_str(), who("othergame").as_str()), ("", "Player-9"));
}

#[test]
fn a_player_from_another_computer_signs_in() {
    let mut p = stranger("hal");
    assert_eq!(p.inf.sign_in(), code::WAIT);
    p.until("a page to open", |p| p.inf.me().sign == Sign::Open);
    log_in(&p.inf.me().url, &p.inf.me().code, "Player-7");
    p.until("signed in, with no name to choose", |p| p.inf.me().sign == Sign::In && p.inf.me().online);
    assert_eq!(p.inf.me().name, "Player-7");
}
