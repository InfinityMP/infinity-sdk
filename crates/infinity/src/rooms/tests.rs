// SPDX-License-Identifier: MIT
//! Whole rooms, with a made-up network and a clock of its own: nothing here leaves the process, and nothing waits.

use super::*;
use crate::token::tests::{GAME, ISS, ring, sign, sign_with};
use beholder_client::engine::{IncomingJoin, JoinAnswer};
use serde_json::json;

const STEP: u64 = 10;
/// Where the made-up network's time starts.
const UNIX: u64 = 1_800_000_000;

struct Side1 {
    rooms: Rooms,
    at: SocketAddrV4,
    name: &'static str,
    /// Its calendar is this far off.
    clock: i64,
    events: Vec<Event>,
    got: Vec<(u32, Vec<u8>)>,
    /// The passes it was given, by place.
    passes: Vec<(String, String)>,
}

/// Beholder, the Identity service and the wires, all in here.
struct World {
    start: Instant,
    ms: u64,
    key: SigningKey,
    players: Vec<Side1>,
    listings: BTreeMap<String, Value>,
    joins: Vec<(String, IncomingJoin)>,
    joined: usize,
    /// Of every datagram on the wire, the ones for which this says so are lost.
    lose: fn(usize, &[u8]) -> bool,
    sent: usize,
    wire: Vec<Vec<u8>>,
    identity_up: bool,
    /// What the passes of each player say they play on.
    on: fn(&str) -> Value,
}

impl World {
    fn new(names: &[&'static str]) -> World {
        World::with(names, |_| "1.0.0")
    }

    fn with(names: &[&'static str], version: fn(usize) -> &'static str) -> World {
        let one = |(n, name): (usize, &&'static str)| {
            let mut rooms =
                Rooms::new(Log::default(), "testgame", version(n), ISS, SigningKey::from_bytes(&[n as u8 + 1; 32]));
            let at = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, n as u8 + 1), 4000);
            rooms.use_port(at.port());
            Side1 { rooms, at, name, clock: 0, events: vec![], got: vec![], passes: vec![] }
        };
        let players = names.iter().enumerate().map(one).collect();
        let mut w = World {
            start: Instant::now(),
            ms: 1000,
            key: SigningKey::from_bytes(&[3; 32]),
            players,
            listings: BTreeMap::new(),
            joins: vec![],
            joined: 0,
            lose: |_, _| false,
            sent: 0,
            wire: vec![],
            identity_up: true,
            on: |_| json!({}),
        };
        for (n, name) in names.iter().enumerate() {
            let now = w.now(n);
            let who = Player { name: (*name).into(), id: format!("uid-{name}"), since: 0, until: 0, platform: 0 };
            w.players[n].rooms.signed_in(Some(who), now);
        }
        w
    }

    fn now(&self, n: usize) -> Now {
        let unix = (UNIX + self.ms / 1000).saturating_add_signed(self.players[n].clock);
        Now { at: self.start + Duration::from_millis(self.ms), ms: self.ms, unix }
    }

    fn services(&mut self, n: usize) {
        let now = self.now(n);
        let unix = UNIX + self.ms / 1000;
        for job in self.players[n].rooms.take_jobs() {
            let d = match job {
                Job::Resolve => Done::Resolved { stun: vec![], lan: Some(*self.players[n].at.ip()) },
                Job::Announce { body, .. } => {
                    let a: Value = serde_json::from_slice(&body).unwrap();
                    let id = beholder_proto::listing_id(a["publicKey"].as_str().unwrap()).unwrap();
                    self.listings.insert(id.clone(), a);
                    Done::Announced(Ok(id))
                }
                Job::Withdraw { body, .. } => {
                    let a: Value = serde_json::from_slice(&body).unwrap();
                    self.listings.remove(&beholder_proto::listing_id(a["publicKey"].as_str().unwrap()).unwrap());
                    Done::Withdrawn
                }
                Job::Rooms { .. } => {
                    let one = |(id, a): (&String, &Value)| {
                        let mut a = a.clone();
                        a["id"] = json!(id);
                        a
                    };
                    let items: Vec<Value> = self.listings.iter().map(one).collect();
                    Done::Rooms(Ok(json!({"kind": "room", "items": items}).to_string()))
                }
                Job::Join { room, body, .. } => match self.listings.get(&room) {
                    None => Done::Joined(Err("NOT_FOUND".into())),
                    Some(host) => {
                        let a: Value = serde_json::from_slice(&body).unwrap();
                        let list =
                            |v: &Value| -> Vec<String> { serde_json::from_value(v["candidates"].clone()).unwrap() };
                        self.joined += 1;
                        let join_id = format!("j{}", self.joined);
                        let (key, name) = ("k".to_string(), a["name"].as_str().unwrap().to_string());
                        let j = IncomingJoin { join_id: join_id.clone(), key, name, candidates: list(&a), relay: None };
                        self.joins.push((room, j));
                        Done::Joined(Ok(JoinAnswer { join_id, host: list(host), relay: None }))
                    }
                },
                Job::PollJoins { room, .. } => {
                    let (mine, rest) = std::mem::take(&mut self.joins).into_iter().partition(|(r, _)| *r == room);
                    self.joins = rest;
                    Done::Joins(Ok(mine.into_iter().map(|(_, j): (String, _)| j).collect()))
                }
            };
            self.players[n].rooms.done(d, now);
        }
        let p = &mut self.players[n];
        for place in p.rooms.passes_due(now) {
            if self.identity_up {
                let token = sign_with(&self.key, p.name, &place, (self.on)(p.name), unix);
                p.passes.push((place.clone(), token.clone()));
                p.rooms.pass(&place, &token, now);
            } else {
                p.rooms.no_pass(&place, code::OFFLINE, "down", Duration::from_secs(5), now);
            }
        }
        if p.rooms.keys_due(now) {
            if self.identity_up {
                p.rooms.ring = ring(&self.key);
                p.rooms.keys_failed = false;
            } else {
                p.rooms.keys(None);
            }
        }
    }

    fn step(&mut self) {
        self.ms += STEP;
        for n in 0..self.players.len() {
            let now = self.now(n);
            self.players[n].rooms.tick(now);
            self.services(n);
        }
        let mut flying = vec![];
        for p in &mut self.players {
            while let Some((d, to)) = p.rooms.next_send() {
                self.sent += 1;
                if !(self.lose)(self.sent, &d) {
                    flying.push((p.at, to, d));
                }
            }
        }
        for (from, to, d) in flying {
            assert!(d.len() <= crate::line::WIRE);
            self.wire.push(d.clone());
            if let Some(n) = self.players.iter().position(|p| p.at == to) {
                let now = self.now(n);
                if let Came::Game(peer, data) = self.players[n].rooms.came(&d, from, now) {
                    self.players[n].got.push((peer, data));
                }
            }
        }
        for p in &mut self.players {
            while let Some(e) = p.rooms.next_event() {
                p.events.push(e);
            }
            while let Some(g) = p.rooms.receive() {
                p.got.push(g);
            }
        }
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / STEP {
            self.step();
        }
    }

    fn until(&mut self, what: &str, ms: u64, done: impl Fn(&World) -> bool) {
        for _ in 0..ms / STEP {
            if done(self) {
                return;
            }
            self.step();
        }
        let how: Vec<_> = self.players.iter().map(|p| (p.name, p.rooms.room(), p.events.clone())).collect();
        panic!("not within {ms} ms: {what}\n{how:#?}");
    }

    fn stage(&self, n: usize) -> Stage {
        self.players[n].rooms.room().stage
    }

    fn open(&mut self, n: usize, info: Info) -> String {
        let now = self.now(n);
        assert_eq!(self.players[n].rooms.host(info, now), code::OK);
        self.until("the room is open", 5000, |w| w.stage(n) == Stage::Hosting);
        self.players[n].rooms.room().code
    }

    fn join(&mut self, n: usize, want: &str) {
        let now = self.now(n);
        assert_eq!(self.players[n].rooms.join(want, now), code::OK);
    }

    fn joined(&mut self, n: usize, want: &str) {
        self.join(n, want);
        self.until("joined", 20_000, |w| w.stage(n) == Stage::Joined);
    }

    fn take_events(&mut self, n: usize) -> Vec<Event> {
        std::mem::take(&mut self.players[n].events)
    }

    /// Why this player is not in a room, as it was told last.
    fn why(&self, n: usize) -> (i32, String) {
        let one = |e: &Event| match e {
            Event::Room { error, text } if *error != 0 => Some((*error, text.clone())),
            _ => None,
        };
        self.players[n].events.iter().rev().find_map(one).unwrap_or_default()
    }
}

fn info(max: u32) -> Info {
    Info { name: "Ann's room".into(), max, data: b"map=1".to_vec(), ..Info::default() }
}

#[test]
fn two_players_meet_by_code() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code.to_lowercase());
    w.run(1500);
    let (ann, bob) = (w.players[0].rooms.room(), w.players[1].rooms.room());
    assert_eq!((ann.me, ann.peers, bob.me, bob.peers), (1, 1, 2, 1));
    assert_eq!((bob.code, bob.name.as_str()), (code, "Ann's room"));
    let peer = |n: usize| w.players[n].rooms.peers()[0].clone();
    assert_eq!((peer(0).name.as_str(), peer(0).id.as_str(), peer(0).peer), ("Bob", "uid-Bob", 2));
    assert_eq!((peer(1).name.as_str(), peer(1).id.as_str(), peer(1).peer), ("Ann", "uid-Ann", 1));
    assert!(peer(0).ping > 0 && peer(1).ping > 0, "the way there and back is measured");
    // The game hears of the room first, then of who is in it.
    let heard: Vec<_> = w.take_events(1).into_iter().skip(1).collect();
    let room = Event::Room { error: 0, text: String::new() };
    assert_eq!(heard, [room, Event::Joined { peer: 1, name: "Ann".into() }]);
    // Datagrams both ways, the longest too, and nothing of them in the clear.
    let long: Vec<u8> = (0..PACKET).map(|n| (n * 31) as u8).collect();
    w.wire.clear();
    assert_eq!(w.players[1].rooms.send(1, b"secret-hello"), 0);
    assert_eq!(w.players[0].rooms.send(0, &long), 0);
    assert_eq!(w.players[0].rooms.send(2, &[]), 0, "an empty one is a datagram too");
    assert_eq!(w.players[0].rooms.send(9, b"x"), code::GONE);
    assert_eq!(w.players[0].rooms.send(0, &[0; PACKET + 1]), code::ARGUMENT);
    w.run(50);
    assert_eq!(w.players[0].got, [(2, b"secret-hello".to_vec())]);
    assert_eq!(w.players[1].got, [(1, long), (1, vec![])]);
    assert!(!w.wire.iter().any(|d| d.windows(12).any(|s| s == b"secret-hello")));
}

#[test]
fn passes_never_cross_the_wire_in_the_clear() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    let all: Vec<&(String, String)> = w.players.iter().flat_map(|p| &p.passes).collect();
    assert_eq!(all.len(), 2, "one each: {all:?}");
    for (_, token) in all {
        let part = &token.as_bytes()[8..40];
        assert!(!w.wire.iter().any(|d| d.windows(part.len()).any(|s| s == part)));
    }
}

#[test]
fn a_third_player_talks_to_the_second_through_the_host() {
    let mut w = World::new(&["Ann", "Bob", "Cid"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.joined(2, &code);
    w.run(100);
    assert_eq!(w.players[1].rooms.room().peers, 2);
    assert!(w.players[1].events.contains(&Event::Joined { peer: 3, name: "Cid".into() }));
    let named = |p: &Peer| (p.peer, p.name.clone(), p.id.clone());
    let seen: Vec<_> = w.players[2].rooms.peers().iter().map(named).collect();
    assert_eq!(seen, [(1, "Ann".into(), "uid-Ann".into()), (2, "Bob".into(), "uid-Bob".into())]);
    w.players[1].rooms.send(3, b"only cid");
    w.players[2].rooms.send(0, b"all");
    w.run(50);
    assert_eq!(w.players[0].got, [(3, b"all".to_vec())], "the host does not hear what is for another");
    assert_eq!(w.players[1].got, [(3, b"all".to_vec())]);
    assert_eq!(w.players[2].got, [(2, b"only cid".to_vec())]);
    // One leaves: the others hear it.
    let now = w.now(1);
    w.players[1].rooms.leave(now);
    w.run(100);
    let left = |text: &str| Event::Left { peer: 2, name: "Bob".into(), text: text.into() };
    assert!(w.players[0].events.contains(&left("left")) && w.players[2].events.contains(&left("left")));
    assert_eq!((w.stage(1), w.stage(2)), (Stage::None, Stage::Joined));
}

/// Everybody in a room hears what everybody else plays on, also of those they have no pass of.
#[test]
fn a_room_knows_what_its_players_play_on() {
    let mut w = World::new(&["Ann", "Bob", "Cid", "Dan"]);
    w.on = |name| match name {
        "Ann" => json!({"platform": 3}),
        "Bob" => json!({"platform": 2}),
        "Cid" => json!({"platform": 9}),
        _ => json!({"platform": 1}),
    };
    let code = w.open(0, info(4));
    for n in 1..4 {
        w.joined(n, &code);
    }
    w.run(1000);
    let all = [("Ann", 3), ("Bob", 2), ("Cid", 0), ("Dan", 1)];
    for n in 0..4 {
        let heard: Vec<_> = w.players[n].rooms.peers().iter().map(|p| (p.name.clone(), p.platform)).collect();
        let mut wanted: Vec<_> = all.iter().map(|(name, on)| (name.to_string(), *on)).collect();
        wanted.remove(n);
        assert_eq!(heard, wanted, "player {n}");
    }
}

/// A host from before platforms ends its list after the players; one that comes later may know more of them, and say more.
#[test]
fn a_list_of_players_is_read_from_older_and_newer_hosts() {
    let mut old =
        [&7u32.to_be_bytes()[..], &2u16.to_be_bytes(), &[9; 16], &0u16.to_be_bytes(), &2u16.to_be_bytes()].concat();
    for (who, name) in [(1u16, "Ann"), (3, "Cid")] {
        old.extend(who.to_be_bytes());
        for text in [name, "id"] {
            old.push(text.len() as u8);
            old.extend(text.as_bytes());
        }
    }
    let read = |more: &[u8]| {
        let p = read_players(&[&old, more].concat()).unwrap();
        assert_eq!((p.number, p.me, p.all[&1].name.as_str(), p.all[&3].name.as_str()), (7, 2, "Ann", "Cid"));
        (p.all[&1].platform, p.all[&3].platform)
    };
    assert_eq!(read(&[]), (0, 0));
    assert_eq!(read(&[3, 2]), (3, 2));
    assert_eq!(read(&[0, 1]), (0, 1));
    assert_eq!(read(&[200, 2, 5, 5, 5]), (0, 2));
    assert_eq!(read(&[3]), (3, 0));
}

#[test]
fn the_list_shows_rooms_but_not_hidden_ones() {
    let mut w = World::new(&["Ann", "Bob", "Cid"]);
    w.open(0, info(4));
    let secret = w.open(1, Info { hidden: true, ..info(3) });
    let now = w.now(2);
    w.players[2].rooms.browse(now);
    w.run(50);
    assert_eq!(w.take_events(2), [Event::Listings { error: 0, text: String::new() }]);
    let list = w.players[2].rooms.listings();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].name.as_str(), list[0].players, list[0].max), ("Ann's room", 1, 4));
    assert!(matches!(&list[0].kind, Kind::Room { data, .. } if data == b"map=1"));
    let id = list[0].id.clone();
    // Again at once: the same list, without asking.
    let now = w.now(2);
    w.players[2].rooms.browse(now);
    assert!(w.players[2].rooms.take_jobs().is_empty());
    assert_eq!(w.players[2].rooms.next_event(), Some(Event::Listings { error: 0, text: String::new() }));
    // By id, and the hidden one by its code.
    w.joined(2, &id);
    w.joined(2, &secret);
    assert_eq!(w.players[2].rooms.peers()[0].name, "Bob");
    w.run(100);
    assert_eq!(w.players[0].rooms.room().peers, 0, "the first room was left");
}

#[test]
fn a_room_changes_while_it_is_open() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    let now = w.now(0);
    let new = Info { name: "Finals".into(), max: 8, players: 3, hidden: false, data: b"map=2".to_vec() };
    assert_eq!(w.players[0].rooms.host(new, now), code::OK);
    w.run(3000);
    let a = w.listings.values().next().unwrap();
    assert_eq!((a["name"].as_str(), a["capacity"].as_u64(), a["players"].as_u64()), (Some("Finals"), Some(8), Some(3)));
    assert_eq!((w.stage(1), w.players[0].rooms.room().code), (Stage::Joined, code), "nobody notices");
}

#[test]
fn a_full_room_is_full_until_somebody_leaves() {
    let mut w = World::new(&["Ann", "Bob", "Cid"]);
    let code = w.open(0, info(2));
    w.joined(1, &code);
    w.join(2, &code);
    w.until("told", 15_000, |w| w.stage(2) == Stage::None);
    assert_eq!(w.why(2), (code::FULL, "The room is full.".into()));
    assert_eq!(w.players[2].rooms.room().error, code::FULL);
    let now = w.now(1);
    w.players[1].rooms.leave(now);
    w.run(100);
    w.joined(2, &code);
}

#[test]
fn who_was_put_out_does_not_come_back() {
    let mut w = World::new(&["Ann", "Bob", "Cid"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.run(50);
    let now = w.now(0);
    assert_eq!(w.players[0].rooms.kick(7, now), code::GONE);
    assert_eq!(w.players[0].rooms.kick(2, now), code::OK);
    w.run(50);
    assert_eq!(w.why(1), (code::REFUSED, "The host put you out of this room.".into()));
    assert!(w.players[0].events.contains(&Event::Left { peer: 2, name: "Bob".into(), text: "put out".into() }));
    w.join(1, &code);
    w.until("told", 15_000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1).0, code::REFUSED);
    w.joined(2, &code);
    assert_eq!(w.players[2].rooms.room().me, 5 - 2, "no number comes twice");
    let now = w.now(2);
    assert_eq!(w.players[2].rooms.kick(1, now), code::ARGUMENT, "only the host");
    assert_eq!(w.players[2].rooms.let_back(None), code::ARGUMENT, "only the host");
    // Unless the host thinks again.
    assert_eq!(w.players[0].rooms.let_back(Some("uid-Cid")), code::GONE, "was not put out");
    assert_eq!(w.players[0].rooms.let_back(Some("uid-Bob")), code::OK);
    w.joined(1, &code);
    let now = w.now(0);
    let bob = w.players[0].rooms.peers().iter().find(|p| p.name == "Bob").map(|p| p.peer).unwrap();
    assert_eq!(w.players[0].rooms.kick(bob, now), code::OK);
    assert_eq!(w.players[0].rooms.let_back(None), code::OK, "everybody");
    w.until("told", 15_000, |w| w.stage(1) == Stage::None);
    w.joined(1, &code);
}

#[test]
fn the_host_closes_the_room() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    let now = w.now(0);
    w.players[0].rooms.leave(now);
    w.run(100);
    assert_eq!(w.why(1), (code::GONE, "The host closed the room.".into()));
    assert!(w.listings.is_empty(), "and it is not listed any more");
    w.join(1, &code);
    w.until("told", 20_000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1), (code::GONE, "That room is not there any more.".into()));
}

#[test]
fn another_version_is_told_so() {
    let mut w = World::with(&["Ann", "Bob"], |n| if n == 0 { "1.0.0" } else { "1.0.1" });
    let code = w.open(0, info(4));
    w.join(1, &code);
    w.until("told", 5000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1).0, code::VERSION);
}

#[test]
fn a_wrong_clock_does_not_keep_players_apart() {
    let mut w = World::new(&["Ann", "Bob"]);
    // Hours off, each its own way. Beholder has its own say on that; here it is the passes.
    (w.players[0].clock, w.players[1].clock) = (7200, -9000);
    let code = w.open(0, info(4));
    w.joined(1, &code);
}

/// Loses about a third of the datagrams, without a pattern: one that keeps step with the hellos would lose them all.
fn a_third<const SEED: u32>(n: usize, _: &[u8]) -> bool {
    let mut x = (n as u32).wrapping_add(SEED << 20).wrapping_mul(0x9E37_79B1);
    x = (x ^ x >> 15).wrapping_mul(0x85EB_CA77);
    (x ^ x >> 13).is_multiple_of(3)
}

#[test]
fn a_third_of_the_datagrams_lost_is_no_trouble() {
    for lose in [a_third::<1>, a_third::<2>, a_third::<3>, a_third::<4>, a_third::<5>, a_third::<6>] {
        with_losses(lose);
    }
}

fn with_losses(lose: fn(usize, &[u8]) -> bool) {
    let mut w = World::new(&["Ann", "Bob", "Cid"]);
    w.lose = lose;
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.joined(2, &code);
    w.until("everybody knows everybody", 5000, |w| w.players.iter().all(|p| p.rooms.room().peers == 2));
    // Still there well after a line that heard nothing would have ended.
    w.run(45_000);
    assert_eq!((w.stage(1), w.stage(2)), (Stage::Joined, Stage::Joined));
    // Closing gets through as well.
    let now = w.now(0);
    w.players[0].rooms.leave(now);
    w.run(3000);
    assert_eq!((w.stage(1), w.stage(2)), (Stage::None, Stage::None));
}

#[test]
fn a_line_gone_quiet_is_over_on_both_ends() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.run(100);
    w.lose = |_, _| true;
    w.run(29_000);
    assert_eq!((w.players[0].rooms.room().peers, w.stage(1)), (1, Stage::Joined));
    w.run(3000);
    assert_eq!(w.why(1).0, code::UNREACHABLE);
    assert!(w.players[0].events.contains(&Event::Left {
        peer: 2,
        name: "Bob".into(),
        text: "lost the connection".into()
    }));
}

#[test]
fn a_player_whose_address_changes_stays() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.players[1].at = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 99), 5123);
    w.run(1500);
    w.players[0].rooms.send(2, b"still there?");
    w.players[1].rooms.send(1, b"yes");
    w.run(50);
    assert_eq!(w.players[1].got, [(1, b"still there?".to_vec())]);
    assert_eq!(w.players[0].got, [(2, b"yes".to_vec())]);
}

#[test]
fn the_same_account_is_in_a_room_once() {
    let mut w = World::new(&["Ann", "Bob", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.joined(2, &code);
    w.run(50);
    assert_eq!(w.why(1), (code::GONE, "You joined this room from somewhere else.".into()));
    assert_eq!(w.players[0].rooms.room().peers, 1);
    // The host's own account, from another computer.
    let mut w = World::new(&["Ann", "Ann"]);
    let code = w.open(0, info(4));
    w.join(1, &code);
    w.until("told", 5000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1).0, code::REFUSED);
}

#[test]
fn only_the_identity_service_s_word_counts() {
    // Bob signs his own passes, as Eve.
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    let place = |w: &World, side| {
        let Place::Host(h) = &w.players[0].rooms.place else { panic!() };
        audience(&h.key.public(), side)
    };
    w.run(1000);
    let now = w.now(1);
    let own = SigningKey::from_bytes(&[66; 32]);
    let door = place(&w, Side::Joiner);
    w.players[1].rooms.passes.get(&door, now.at);
    // Past our own check, as a changed game would.
    w.players[1].rooms.passes.put(&door, &sign(&own, "Eve", &door, now.unix), now.at, now.unix).unwrap();
    w.join(1, &code);
    w.until("told", 15_000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1), (code::REFUSED, Refusal::NotSignedIn.words().into()));
    // Bob's good pass, but for another place.
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    let (now, door) = (w.now(1), place(&w, Side::Joiner));
    w.players[1].rooms.passes.get(&door, now.at);
    let token = sign(&w.key, "Bob", "https://play.example.net", now.unix);
    w.players[1].rooms.pass(&door, &token, now);
    w.join(1, &code);
    w.until("told", 15_000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1), (code::REFUSED, Refusal::OtherRoom.words().into()));
    assert_eq!(w.players[0].rooms.room().peers, 0);
}

#[test]
fn a_host_who_cannot_prove_who_they_are_is_left() {
    let mut w = World::new(&["Ann", "Bob", "Cid"]);
    let code = w.open(0, info(4));
    let Place::Host(h) = &w.players[0].rooms.place else { panic!() };
    let (door, own) = (audience(&h.key.public(), Side::Joiner), audience(&h.key.public(), Side::Host));
    // Ann shows Cid's pass for her door, as if she were Cid, with a changed game: ours keeps no pass of somebody else's.
    let now = w.now(0);
    let stolen = sign(&w.key, "Cid", &door, now.unix);
    w.players[0].rooms.passes.put(&own, &stolen, now.at, now.unix).unwrap();
    w.join(1, &code);
    w.until("told", 15_000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1), (code::REFUSED, "The host of that room could not prove who they are.".into()));
    assert!(!w.players[1].events.iter().any(|e| matches!(e, Event::Joined { .. })), "the game never heard of Cid");
}

#[test]
fn what_is_not_ours_is_left_to_the_game() {
    let mut w = World::new(&["Ann", "Bob"]);
    w.open(0, info(4));
    let (now, stranger) = (w.now(0), "203.0.113.9:7000".parse().unwrap());
    let rooms = &mut w.players[0].rooms;
    for d in [&b"\xff\xff\xff\xffgetinfo"[..], b"", b"x", &[0xE1; 200], &[0xE3; 40], &[0xE2; 60]] {
        assert_eq!(rooms.came(d, stranger, now), Came::Theirs, "{d:?}");
    }
    assert!(rooms.next_send().is_none(), "strangers get no answer");
}

#[test]
fn a_hello_that_comes_before_beholder_s_word_is_not_the_game_s() {
    let mut w = World::new(&["Ann", "Bob"]);
    w.open(0, info(4));
    let Place::Host(h) = &w.players[0].rooms.place else { panic!() };
    let papers = Papers { build: [0; 32], token: "x".into() };
    let ours = Hello::new(&h.key.public(), &papers).unwrap();
    let another = Hello::new(&RoomKey::default().public(), &papers).unwrap();
    let (now, stranger) = (w.now(0), "203.0.113.9:7000".parse().unwrap());
    let rooms = &mut w.players[0].rooms;
    assert_eq!(rooms.came(ours.bytes(), stranger, now), Came::Taken);
    assert_eq!(rooms.came(another.bytes(), stranger, now), Came::Theirs, "for all we know it is the game's");
    assert!(rooms.next_send().is_none(), "it is told nothing before Beholder's word");
    // A flood of them is dropped, not looked at.
    let n = (0..100).filter(|_| rooms.came(another.bytes(), stranger, now) == Came::Theirs).count();
    assert!(n < 10, "{n}");
}

#[test]
fn what_comes_late_on_a_line_is_not_the_game_s() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    let stray = |w: &mut World, n: usize| {
        // Everything that was on the wire, once more.
        let (now, at) = (w.now(n), "203.0.113.9:7000".parse().unwrap());
        let ours = |d: &&Vec<u8>| !engine::is_ours(d) && !line::is_hello(d);
        let all: Vec<Vec<u8>> = w.wire.iter().filter(ours).cloned().collect();
        assert!(!all.is_empty());
        let rooms = &mut w.players[n].rooms;
        let mine: HashSet<u32> = rooms.past.iter().map(|p| p.0).collect();
        assert!(!mine.is_empty());
        for d in all.iter().filter(|d| line::line_of(d).is_some_and(|l| mine.contains(&l))) {
            assert_eq!(rooms.came(d, at, now), Came::Taken);
        }
    };
    w.joined(1, &code);
    w.run(100);
    let now = w.now(1);
    w.players[1].rooms.leave(now);
    w.run(100);
    stray(&mut w, 0);
    stray(&mut w, 1);
    // Not for ever: the numbers are free again.
    w.run(PAST.as_millis() as u64 + 100);
    assert!(w.players.iter().all(|p| p.rooms.past.is_empty()));
}

#[test]
fn damaged_messages_are_harmless() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.joined(1, &code);
    w.run(100);
    let mut random = 7u32;
    for n in 0..4000usize {
        let kind = (n % 7) as u8;
        let mut m = vec![kind];
        for _ in 0..n % 50 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            m.push((random >> 24) as u8);
        }
        // Whatever the other side says on its line; a goodbye is a goodbye.
        if kind != OUT {
            let now = w.now(0);
            w.players[0].rooms.guest_said(2, &m, now);
            w.players[1].rooms.host_said(&m, now);
        }
    }
    w.run(2000);
    assert_eq!((w.stage(0), w.stage(1)), (Stage::Hosting, Stage::Joined));
}

#[test]
fn without_the_identity_service_the_player_hears_why() {
    let mut w = World::new(&["Ann", "Bob"]);
    let code = w.open(0, info(4));
    w.identity_up = false;
    w.join(1, &code);
    w.until("told", 15_000, |w| w.stage(1) == Stage::None);
    assert_eq!(w.why(1), (code::OFFLINE, "down".into()));
    // Nobody signed in: nothing starts.
    let now = w.now(1);
    w.players[1].rooms.signed_in(None, now);
    assert_eq!(w.players[1].rooms.join(&code, now), code::SIGNED_OUT);
    assert_eq!(w.players[1].rooms.host(info(4), now), code::SIGNED_OUT);
    let now = w.now(0);
    w.players[0].rooms.signed_in(None, now);
    w.run(50);
    assert_eq!((w.stage(0), w.why(0).0), (Stage::None, code::SIGNED_OUT), "signing out closes the room");
}

#[test]
fn a_server_s_pass_comes_with_an_event() {
    let mut w = World::new(&["Ann"]);
    let server = "https://play.example.net:8000";
    let now = w.now(0);
    assert_eq!(w.players[0].rooms.server_pass(server, now), Got::Wait);
    w.run(20);
    let told = Event::Pass { server: server.into(), error: 0, text: String::new() };
    assert_eq!(w.take_events(0), [told]);
    let now = w.now(0);
    let Got::Pass(p) = w.players[0].rooms.server_pass(server, now) else { panic!() };
    assert_eq!(ring(&w.key).check(&p, server, GAME, UNIX).unwrap().name, "Ann");
}

/// A game asks as it starts: somebody is signed in on this computer, and the service has not said yet who that is.
#[test]
fn a_pass_asked_for_at_the_start_comes_too() {
    let mut w = World::new(&["Ann"]);
    let server = "https://play.example.net:8000";
    let now = w.now(0);
    let r = &mut w.players[0].rooms;
    let ann = Player { name: "Ann".into(), id: "uid-Ann".into(), since: UNIX, until: UNIX + 600, platform: 0 };
    r.signed_in(None, now);
    assert!(matches!(r.server_pass(server, now), Got::Failed(code::SIGNED_OUT, _)));
    assert_eq!(r.next_event(), None, "nobody is signed in: no event comes");
    r.expects_somebody("", now);
    assert_eq!(r.server_pass(server, now), Got::Wait);
    r.signed_in(Some(ann), now);
    assert_eq!(r.passes_due(now), [server], "what was asked for before is not forgotten");
    w.run(20);
    assert_eq!(w.take_events(0), [Event::Pass { server: server.into(), error: 0, text: String::new() }]);
    // Or nobody is, after all: whoever was told to wait hears that.
    let now = w.now(0);
    let r = &mut w.players[0].rooms;
    r.signed_in(None, now);
    r.expects_somebody("", now);
    assert_eq!(r.server_pass(server, now), Got::Wait);
    r.signed_in(None, now);
    r.signed_in(None, now);
    assert!(matches!(r.next_event(), Some(Event::Pass { error: code::SIGNED_OUT, .. })));
    assert_eq!(r.next_event(), None, "once");
}

/// Whoever plays gets passes of their own only, whenever the player on this computer changes.
#[test]
fn a_pass_is_never_handed_to_the_next_player() {
    let mut w = World::new(&["Ann"]);
    let server = "https://play.example.net:8000";
    let now = w.now(0);
    let bob = Player { name: "Bob".into(), id: "uid-Bob".into(), since: UNIX, until: UNIX + 600, platform: 0 };
    let (anns, bobs) = (sign(&w.key, "Ann", server, now.unix), sign(&w.key, "Bob", server, now.unix));
    let r = &mut w.players[0].rooms;
    // Bob signs in while Ann's is on its way.
    assert_eq!(r.server_pass(server, now), Got::Wait);
    r.signed_in(Some(bob), now);
    assert_eq!(r.passes_due(now), [server], "Bob's is asked for by itself");
    assert_eq!(r.pass(server, &anns, now).as_deref(), Some("uid-Ann"));
    assert_eq!((r.server_pass(server, now), r.next_event()), (Got::Wait, None));
    assert!(r.passes_due(now).is_empty(), "not over and over");
    let soon = Now { at: now.at + Duration::from_secs(1), ..now };
    assert_eq!(r.passes_due(soon), [server]);
    r.pass(server, &bobs, soon);
    assert_eq!(r.next_event(), Some(Event::Pass { server: server.into(), error: 0, text: String::new() }));
    assert_eq!(r.server_pass(server, soon), Got::Pass(bobs.clone()));
    // Without the network: the same player keeps theirs, and another one gets none.
    r.expects_somebody("uid-Bob", soon);
    assert_eq!(r.server_pass(server, soon), Got::Pass(bobs));
    r.expects_somebody("", soon);
    assert_eq!(r.server_pass(server, soon), Got::Wait);
}

#[test]
fn why_there_is_no_pass_is_told_once() {
    let mut w = World::new(&["Ann"]);
    let server = "https://play.example.net:8000";
    let no = |text: &str| Event::Pass { server: server.into(), error: code::REFUSED, text: text.into() };
    let failed = |text: &str| Got::Failed(code::REFUSED, text.into());
    let (now, retry) = (w.now(0), Duration::from_secs(5));
    let r = &mut w.players[0].rooms;
    assert_eq!(r.server_pass(server, now), Got::Wait);
    r.no_pass(server, code::REFUSED, "You are banned.", retry, now);
    assert_eq!((r.next_event(), r.next_event()), (Some(no("You are banned.")), None));
    // Until it may be asked again: the same answer at once, and no more events.
    assert_eq!(r.server_pass(server, now), failed("You are banned."));
    assert_eq!(r.next_event(), None);
    // Renewed in vain with nobody waiting for it: the game hears why when it asks.
    r.no_pass(server, code::REFUSED, "Update the game.", retry, now);
    assert_eq!(r.next_event(), None);
    for more in [Some(no("Update the game.")), None] {
        assert_eq!(r.server_pass(server, now), failed("Update the game."));
        assert_eq!(r.next_event(), more);
    }
    // Another player signs in while one waits: whoever waits hears that there is none.
    let bob = Player { name: "Bob".into(), id: "uid-Bob".into(), since: UNIX, until: UNIX + 600, platform: 0 };
    let other = "https://other.example.net";
    assert_eq!(r.server_pass(other, now), Got::Wait);
    r.signed_in(Some(bob), now);
    r.no_pass(other, code::REFUSED, "Too late.", retry, now);
    let told = Event::Pass { server: other.into(), error: code::REFUSED, text: "Too late.".into() };
    assert_eq!((r.next_event(), r.next_event()), (Some(told), None));
}

#[test]
fn made_up_addresses_stand_for_players() {
    assert_eq!(stand_in(1, 27015).to_string(), "240.0.0.1:27015");
    for peer in [1, 2, 300, 65535] {
        assert_eq!(stands_for(stand_in(peer, 1).ip().octets()), Some(peer));
    }
    for real in [[192, 168, 1, 1], [100, 101, 102, 103], [239, 0, 0, 1], [255; 4]] {
        assert_eq!(stands_for(real), None);
    }
}
