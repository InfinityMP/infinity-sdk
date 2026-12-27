// SPDX-License-Identifier: AGPL-3.0-or-later
//! Leaderboards: what games report through `infinity.h`, and read there, with the real service in between.

mod common;

use common::{Player, network};
use infinity::ffi::{InfinityResult, InfinityScore, infinity_report, infinity_scores, infinity_scores_ask};
use infinity::rooms::Stage;
use infinity::run::Told;
use infinity::scores::Heard;
use infinity::{code, run::Sign};
use std::ffi::{CStr, CString};
use std::time::{Duration, Instant};

const ALL: u32 = 0;
const FRIENDS: u32 = 1;
const AROUND_ME: u32 = 2;

/// Reports as a C game does. Each line: the player's number in the room, the score, another number.
fn report(p: &Player, board: &str, the_match: Option<&str>, lines: &[(u32, i64, i64)]) -> i32 {
    let (board, the_match) = (CString::new(board).unwrap(), the_match.map(|m| CString::new(m).unwrap()));
    let one = |(peer, score, also): &(u32, i64, i64)| {
        let mut info = [0; 64];
        info[..3].copy_from_slice(b"map");
        InfinityResult {
            size: size_of::<InfinityResult>() as u32,
            peer: *peer,
            score: *score,
            also: [*also, 0, 0, 0],
            info,
            info_size: 3,
            zero: 0,
        }
    };
    let lines: Vec<_> = lines.iter().map(one).collect();
    let the_match = the_match.as_ref().map_or(std::ptr::null(), |m| m.as_ptr());
    unsafe { infinity_report(&p.inf, board.as_ptr(), the_match, lines.as_ptr(), lines.len() as u32) }
}

/// Place, name, score, the other number, and whether it is this player.
type Row = (u32, String, i64, i64, bool);

fn counted(p: &mut Player, board: &str, error: i32) -> String {
    let is = |t: &Told| match t {
        Told::Scores(Heard::Counted { board: b, error: e, text }) if b == board => {
            assert_eq!(*e, error, "{text}");
            Some(text.clone())
        }
        _ => None,
    };
    p.until("what became of it", |p| p.told.iter().any(|t| is(t).is_some()));
    let text = p.told.iter().find_map(is).unwrap();
    p.told.retain(|t| is(t).is_none());
    text
}

fn rows(p: &mut Player, board: &str, which: u32, count: u32) -> (Vec<Row>, u32) {
    let board = CString::new(board).unwrap();
    assert_eq!(unsafe { infinity_scores_ask(&p.inf, board.as_ptr(), which, 1, count) }, code::WAIT);
    let there = |t: &Told| match t {
        Told::Scores(Heard::Rows { error, text, .. }) => {
            assert_eq!(*error, code::OK, "{text}");
            true
        }
        _ => false,
    };
    p.until("the rows", |p| p.told.iter().any(there));
    p.told.retain(|t| !there(t));
    // SAFETY: plain numbers and texts, and every one has its size.
    let mut out: Vec<InfinityScore> = (0..count).map(|_| unsafe { std::mem::zeroed() }).collect();
    out[0].size = size_of::<InfinityScore>() as u32;
    let mut total = 0;
    let n = unsafe { infinity_scores(&p.inf, out.as_mut_ptr(), count, &mut total) };
    let one = |r: &InfinityScore| {
        assert_eq!(&r.info[..r.info_size as usize], b"map");
        let name = CStr::from_bytes_until_nul(&r.name).unwrap().to_str().unwrap();
        (r.place, name.to_string(), r.score, r.also[0], r.me == 1)
    };
    (out.iter().take(n as usize).map(one).collect(), total)
}

fn row(place: u32, name: &str, score: i64, also: i64, me: bool) -> Row {
    (place, name.into(), score, also, me)
}

#[test]
fn a_room_reports_and_one_who_lies_gains_nothing() {
    assert!(network().befriend("Player-0", "Player-2"));
    let (mut ann, mut bob, mut cid) = (Player::new(0), Player::new(1), Player::new(2));
    assert_eq!(report(&ann, "wins", Some("1"), &[(0, 1, 0)]), code::GONE, "she was in no room");
    let code = ann.host();
    bob.join(&code);
    cid.join(&code);
    for p in [&mut ann, &mut bob, &mut cid] {
        p.until("three in the room", |p| p.peers() == 2);
    }
    let number = |p: &Player| p.inf.with(|r, _| r.number());
    let (a, b, c) = (number(&ann), number(&bob), number(&cid));
    // Bob is gone when the match ends. It was his too.
    bob.inf.with(|r, now| r.leave(now));
    for p in [&mut ann, &mut cid] {
        p.until("Bob left", |p| p.peers() == 1);
    }
    let truth = [(a, 10, 1), (b, 7, 2), (c, 3, 3)];
    assert_eq!(report(&ann, "wins", Some("1"), &truth), code::WAIT);
    // Cid's game says something else of himself, and he closes it all before the others' word is in.
    assert_eq!(report(&cid, "wins", Some("1"), &[(a, 10, 1), (b, 7, 2), (0, 99, 3)]), code::WAIT);
    ann.inf.with(|r, now| r.leave(now));
    cid.until("the room is closed", |p| p.stage() == Stage::None);
    assert_eq!(report(&bob, "wins", Some("1"), &truth), code::WAIT);
    for p in [&mut ann, &mut bob, &mut cid] {
        counted(p, "wins", code::OK);
    }
    let all = [row(1, "Player-0", 10, 1, false), row(2, "Player-1", 7, 2, true), row(3, "Player-2", 3, 3, false)];
    for board in ["wins", "wins:month", "wins:week"] {
        assert_eq!(rows(&mut bob, board, ALL, 10), (all.to_vec(), 3), "{board}");
    }
    assert_eq!(rows(&mut cid, "wins", AROUND_ME, 1), (vec![row(3, "Player-2", 3, 3, true)], 3));
    // Friends keep their places on the whole board.
    let start = Instant::now();
    let friends = (vec![row(1, "Player-0", 10, 1, false), row(3, "Player-2", 3, 3, true)], 2);
    while rows(&mut cid, "wins", FRIENDS, 10) != friends {
        assert!(start.elapsed() < Duration::from_secs(25), "the friends' rows");
        // The service answers a player once a second, after the first sixty questions.
        std::thread::sleep(Duration::from_secs(1));
    }
    // The same match again changes nothing; the next one in the same room would have another text.
    assert_eq!(report(&ann, "wins", Some("1"), &truth), code::WAIT);
    counted(&mut ann, "wins", code::OK);
    assert_eq!(rows(&mut bob, "wins", ALL, 10).0, all);
}

#[test]
fn a_player_alone_reports_their_own() {
    let mut p = Player::new(3);
    for (score, best) in [(5, 5), (9, 9), (2, 9)] {
        assert_eq!(report(&p, "best", None, &[(0, score, 0)]), code::WAIT);
        counted(&mut p, "best", code::OK);
        let mine: Vec<Row> = rows(&mut p, "best", ALL, 5).0.into_iter().filter(|r| r.4).collect();
        assert_eq!(mine.iter().map(|r| (r.1.as_str(), r.2)).collect::<Vec<_>>(), [("Player-3", best)]);
    }
    assert_eq!(report(&p, "ranked", None, &[(0, 5, 0)]), code::WAIT);
    assert_eq!(counted(&mut p, "ranked", code::REFUSED), "Only the game's servers report here.");
    assert_eq!(report(&p, "nothing", None, &[(0, 5, 0)]), code::WAIT);
    assert_eq!(counted(&mut p, "nothing", code::REFUSED), "There is no such leaderboard.");
    p.inf.sign_out();
    p.until("signed out", |p| p.inf.me().sign == Sign::Out);
    assert_eq!(report(&p, "best", None, &[(0, 5, 0)]), code::SIGNED_OUT);
}

#[test]
fn a_game_that_names_no_records_server_uses_its_servers_or_the_lists() {
    let mut p = Player::with(4, |s| s.records.clear());
    let best = |p: &mut Player| rows(p, "best", ALL, 5).0.into_iter().find(|r| r.4).map(|r| r.2);
    // Nobody named one: Beholder's list does.
    assert_eq!(report(&p, "best", None, &[(0, 5, 0)]), code::WAIT);
    counted(&mut p, "best", code::OK);
    assert_eq!(best(&mut p), Some(5));
    // It says where it plays, and that server has boards of its own: here, none that answers.
    assert_eq!(p.inf.playing_on(Some("http://127.0.0.1:9")), code::OK);
    assert_eq!(unsafe { infinity_scores_ask(&p.inf, c"best".as_ptr(), ALL, 1, 5) }, code::WAIT);
    let away = |t: &Told| matches!(t, Told::Scores(Heard::Rows { error: code::OFFLINE, .. }));
    p.until("no answer", |p| p.told.iter().any(away));
    p.told.retain(|t| !away(t));
    assert_eq!(p.inf.playing_on(None), code::OK);
    assert_eq!(best(&mut p), Some(5));
}
