// SPDX-License-Identifier: AGPL-3.0-or-later
//! A game that has `netplay.h` and nothing else, on the network's real servers: it searches, connects and talks as on a
//! local network, and never learns what carries it. It reaches the plugin as a C game does, through the table alone.

mod browser;

use infinity::run::{Infinity, Settings};
use infinity::social::State;
use infinity_dev::{Lists, Network, Ports};
use infinity_netplay::abi::*;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::net::{SocketAddr, SocketAddrV4, UdpSocket};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const GAME: &str = "testgame";

/// Where this player plays. A Beholder lists four rooms per address and game, and the tests run side by side: those of
/// players 9 and up have a network of their own.
fn network(player: usize) -> &'static Network {
    static TWO: [OnceLock<(tokio::runtime::Runtime, Network)>; 2] = [OnceLock::new(), OnceLock::new()];
    let which = usize::from(player >= 9);
    let start = || {
        let run = tokio::runtime::Runtime::new().unwrap();
        let players: Vec<String> = (0..12).map(|n| format!("Gamer-{n}")).collect();
        let folder = folder(&format!("netplay-{which}"));
        let network = run.block_on(Network::start(GAME, Lists::Rooms, &players, &folder, Ports::default())).unwrap();
        (run, network)
    };
    &TWO[which].get_or_init(start).1
}

fn settings(player: usize) -> Settings {
    let name = format!("Gamer-{player}");
    network(player).settings(GAME, &name, &folder(&name))
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What the plugin opened in the browser.
static PAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A room as the game keeps it for its list.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    name: String,
    players: u32,
    max: u32,
    data: Vec<u8>,
    host: NetplayAddress,
}

#[derive(Default, Debug)]
struct Heard {
    log: Vec<String>,
    changed: u32,
    found: Vec<(u32, Vec<Found>)>,
    join: Option<Found>,
    failed: Vec<(NetplayAddress, u32)>,
    server: Option<String>,
    /// The request, the rows (None: they could not be had) and how many players the board has.
    scores: Vec<(u32, Option<Vec<Score>>, u32)>,
    counted: Vec<(String, bool)>,
}

/// Place, name, score, another number, whether it is the player here.
type Score = (u32, String, i64, i64, bool);

/// What the plugin's calls reach.
struct Inner {
    socket: UdpSocket,
    heard: Mutex<Heard>,
}

struct Game {
    inner: &'static Inner,
    net: &'static NetplayProvider,
}

unsafe fn inner<'a>(ctx: *mut c_void) -> &'a Inner {
    unsafe { &*ctx.cast() }
}

unsafe fn text(p: *const c_char) -> String {
    unsafe { CStr::from_ptr(p) }.to_str().unwrap().into()
}

unsafe fn rooms(all: *const NetplayRoom, count: u32) -> Vec<Found> {
    let all = if count == 0 { &[] } else { unsafe { std::slice::from_raw_parts(all, count as usize) } };
    let one = |r: &NetplayRoom| Found {
        name: unsafe { text(r.name) },
        players: r.players,
        max: r.max_players,
        data: unsafe { std::slice::from_raw_parts(r.data, r.data_size as usize) }.to_vec(),
        host: r.host,
    };
    all.iter().map(one).collect()
}

unsafe extern "C" fn log(ctx: *mut c_void, line: *const c_char) {
    unsafe { inner(ctx).heard.lock().unwrap().log.push(text(line)) }
}
unsafe extern "C" fn player_changed(ctx: *mut c_void) {
    unsafe { inner(ctx) }.heard.lock().unwrap().changed += 1;
}
unsafe extern "C" fn rooms_found(ctx: *mut c_void, request: u32, all: *const NetplayRoom, count: u32) {
    unsafe { inner(ctx).heard.lock().unwrap().found.push((request, rooms(all, count))) }
}
unsafe extern "C" fn join_room(ctx: *mut c_void, room: *const NetplayRoom) {
    unsafe { inner(ctx).heard.lock().unwrap().join = rooms(room, 1).pop() }
}
unsafe extern "C" fn join_failed(ctx: *mut c_void, host: NetplayAddress, why: u32) {
    unsafe { inner(ctx) }.heard.lock().unwrap().failed.push((host, why));
}
unsafe extern "C" fn join_server(ctx: *mut c_void, address: *const c_char) {
    unsafe { inner(ctx).heard.lock().unwrap().server = Some(text(address)) }
}
unsafe extern "C" fn scores_found(ctx: *mut c_void, request: u32, rows: *const NetplayScore, count: u32, total: u32) {
    let one = |r: &NetplayScore| {
        let name = CStr::from_bytes_until_nul(&r.name).unwrap().to_str().unwrap().to_string();
        (r.place, name, r.score, r.also[0], r.me == 1)
    };
    let all = (!rows.is_null()).then(|| unsafe { std::slice::from_raw_parts(rows, count as usize) });
    unsafe { inner(ctx) }.heard.lock().unwrap().scores.push((request, all.map(|a| a.iter().map(one).collect()), total));
}
unsafe extern "C" fn counted(ctx: *mut c_void, board: *const c_char, counts: c_int) {
    unsafe { inner(ctx).heard.lock().unwrap().counted.push((text(board), counts == 1)) }
}
unsafe extern "C" fn send(ctx: *mut c_void, data: *const u8, length: u32, to: NetplayAddress) -> c_int {
    let data = unsafe { std::slice::from_raw_parts(data, length as usize) };
    unsafe { inner(ctx) }.socket.send_to(data, SocketAddrV4::new(to.ip.into(), to.port)).is_ok().into()
}

fn empty<T>(size: impl FnOnce(&mut T)) -> T {
    // SAFETY: the header's structs are plain numbers and texts.
    let mut t = unsafe { std::mem::zeroed() };
    size(&mut t);
    t
}

impl Game {
    fn new(n: usize) -> Game {
        let g = Game::with(settings(n));
        g.until("told of the sign-in", |g| g.player().is_some() && g.inner.heard.lock().unwrap().changed > 0);
        g
    }

    /// One whose network is not there yet.
    fn without_network(settings: Settings) -> Game {
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let inner: &'static Inner = Box::leak(Box::new(Inner { socket, heard: Mutex::default() }));
        let table = NetplayGame {
            size: size_of::<NetplayGame>() as u32,
            version: VERSION,
            ctx: std::ptr::from_ref(inner).cast_mut().cast(),
            id: c"testgame".as_ptr(),
            build: c"1.0.0".as_ptr(),
            shape: ROOMS | SERVER,
            max_players: 4,
            data_folder: std::ptr::null(),
            log: Some(log),
            player_changed: Some(player_changed),
            rooms_found: Some(rooms_found),
            join_room: Some(join_room),
            join_failed: Some(join_failed),
            send: Some(send),
            join_server: Some(join_server),
            scores_found: Some(scores_found),
            counted: Some(counted),
            keys: std::ptr::null(),
            records: std::ptr::null(),
        };
        let net = infinity_netplay::provider(table, settings, |url| PAGES.lock().unwrap().push(url.into())).unwrap();
        Game { inner, net }
    }

    fn with(settings: Settings) -> Game {
        let g = Game::without_network(settings);
        g.start();
        g
    }

    fn start(&self) {
        unsafe { self.net.start.unwrap()(self.net.user, self.inner.socket.local_addr().unwrap().port()) };
    }

    /// A frame of the game: a datagram for it, if one came, and who it is from.
    fn frame(&self) -> Option<(Vec<u8>, NetplayAddress)> {
        unsafe { self.net.tick.unwrap()(self.net.user) };
        let (mut raw, mut out) = ([0; 4096], [0; 4096]);
        while let Ok((n, SocketAddr::V4(at))) = self.inner.socket.recv_from(&mut raw) {
            let mut from = NetplayAddress { ip: at.ip().octets(), port: at.port(), zero: 0 };
            let (user, mut length) = (self.net.user, 0);
            let inbound = self.net.inbound.unwrap();
            match unsafe { inbound(user, raw.as_ptr(), n as u32, &mut from, out.as_mut_ptr(), 4096, &mut length) } {
                PASS => return Some((raw[..n].to_vec(), from)),
                REPLACED => return Some((out[..length as usize].to_vec(), from)),
                _ => {}
            }
        }
        None
    }

    fn until(&self, what: &str, done: impl Fn(&Game) -> bool) {
        let start = Instant::now();
        while !done(self) {
            self.frame();
            assert!(start.elapsed() < Duration::from_secs(25), "{what}\n{:#?}", self.inner.heard.lock().unwrap());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn send(&self, data: &[u8], to: NetplayAddress) {
        if unsafe { self.net.outbound.unwrap()(self.net.user, data.as_ptr(), data.len() as u32, to) } == 0 {
            self.inner.socket.send_to(data, SocketAddrV4::new(to.ip.into(), to.port)).unwrap();
        }
    }

    fn player(&self) -> Option<(String, String)> {
        let mut p: NetplayPlayer = empty(|p: &mut NetplayPlayer| p.size = size_of::<NetplayPlayer>() as u32);
        (unsafe { self.net.player.unwrap()(self.net.user, &mut p) } == 1).then(|| who(&p))
    }

    /// Whether the one there may come in; their name and id, and whether somebody vouches for them.
    fn admit(&self, from: NetplayAddress) -> Option<(String, String, bool)> {
        let mut p: NetplayPlayer = empty(|p: &mut NetplayPlayer| p.size = size_of::<NetplayPlayer>() as u32);
        let may = unsafe { self.net.admit.unwrap()(self.net.user, from, &mut p) } == 1;
        may.then(|| (who(&p).0, who(&p).1, p.proven == 1))
    }

    fn host(&self, name: &str, players: u32, hidden: bool) {
        let name = CString::new(name).unwrap();
        let room = NetplayRoom {
            size: size_of::<NetplayRoom>() as u32,
            players,
            max_players: 4,
            hidden: hidden.into(),
            name: name.as_ptr(),
            data: b"map=3".as_ptr(),
            data_size: 5,
            host: NetplayAddress::default(),
        };
        unsafe { self.net.hosting.unwrap()(self.net.user, &room) };
    }

    fn close(&self) {
        unsafe { self.net.hosting.unwrap()(self.net.user, std::ptr::null()) };
    }

    fn search(&self, request: u32) -> bool {
        unsafe { self.net.search.unwrap()(self.net.user, request) != 0 }
    }

    /// Searches until a room of this name is there.
    fn find(&self, name: &str) -> Found {
        let start = Instant::now();
        for request in 1.. {
            assert!(self.search(request));
            self.until("the search's answer", |g| {
                g.inner.heard.lock().unwrap().found.last().is_some_and(|f| f.0 == request)
            });
            let found = self.inner.heard.lock().unwrap().found.pop().unwrap().1;
            if let Some(r) = found.into_iter().find(|r| r.name == name) {
                return r;
            }
            assert!(start.elapsed() < Duration::from_secs(25), "{name} is not in the list");
            std::thread::sleep(Duration::from_millis(500));
        }
        unreachable!()
    }

    /// Each result: a player's name, their id, whether it is the player here, and the score.
    fn report(&self, board: &CStr, the_match: Option<&CStr>, results: &[(&str, &str, bool, i64)]) {
        let one = |(name, id, me, score): &(&str, &str, bool, i64)| {
            empty(|s: &mut NetplayScore| {
                (s.size, s.score, s.me) = (size_of::<NetplayScore>() as u32, *score, (*me).into());
                s.also[0] = 1;
                s.name[..name.len()].copy_from_slice(name.as_bytes());
                s.id[..id.len()].copy_from_slice(id.as_bytes());
            })
        };
        let all: Vec<_> = results.iter().map(one).collect();
        let the_match = the_match.map_or(std::ptr::null(), CStr::as_ptr);
        unsafe { self.net.report.unwrap()(self.net.user, board.as_ptr(), the_match, all.as_ptr(), all.len() as u32) };
    }

    fn scores(&self, request: u32, board: &CStr) -> Option<(Option<Vec<Score>>, u32)> {
        if unsafe { self.net.scores.unwrap()(self.net.user, request, board.as_ptr(), 0, 1, 10) } == 0 {
            return None;
        }
        self.until("the scores", |g| g.inner.heard.lock().unwrap().scores.iter().any(|s| s.0 == request));
        self.inner.heard.lock().unwrap().scores.pop().map(|s| (s.1, s.2))
    }

    fn stop(&self) {
        unsafe { self.net.stop.unwrap()(self.net.user) };
    }

    fn failed(&self) -> Vec<(NetplayAddress, u32)> {
        self.inner.heard.lock().unwrap().failed.clone()
    }
}

fn who(p: &NetplayPlayer) -> (String, String) {
    let text = |b: &[u8]| CStr::from_bytes_until_nul(b).unwrap().to_str().unwrap().to_string();
    (text(&p.name), text(&p.id))
}

/// What reaches `to`, while both games go on.
fn next(to: &Game, other: &Game) -> (Vec<u8>, NetplayAddress) {
    let start = Instant::now();
    loop {
        other.frame();
        if let Some(d) = to.frame() {
            return d;
        }
        assert!(start.elapsed() < Duration::from_secs(25), "nothing came: {:#?}", other.inner.heard.lock().unwrap());
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A guest gets into the host's room as on a local network; what the host sees of it.
fn meet(host: &Game, guest: &Game, at: NetplayAddress) -> NetplayAddress {
    guest.send(b"connect", at);
    guest.send(b"and more", at);
    let (d, from) = next(host, guest);
    assert_eq!(d, b"connect", "what was sent on the way in waited, and came in order");
    assert_eq!(next(host, guest), (b"and more".to_vec(), from));
    host.send(b"welcome", from);
    assert_eq!(next(guest, host), (b"welcome".to_vec(), at), "the host is the address the game was given");
    from
}

#[test]
fn a_game_finds_a_room_and_plays_in_it() {
    let (ann, bob) = (Game::new(0), Game::new(1));
    ann.host("Ann's room", 1, false);
    ann.until("open", |g| g.inner.heard.lock().unwrap().log.iter().any(|l| l.contains("is open")));
    let room = bob.find("Ann's room");
    assert_eq!((room.players, room.max, room.data.as_slice()), (1, 4, b"map=3".as_slice()));
    let from = meet(&ann, &bob, room.host);
    // Each knows for certain who the other is.
    let (ann_is, bob_is) = (ann.player().unwrap(), bob.player().unwrap());
    assert_eq!((ann_is.0.as_str(), bob_is.0.as_str()), ("Gamer-0", "Gamer-1"));
    assert!(!ann_is.1.is_empty() && ann_is.1 != bob_is.1);
    assert_eq!(ann.admit(from), Some((bob_is.0, bob_is.1, true)));
    assert_eq!(bob.admit(room.host), Some((ann_is.0, ann_is.1, true)));
    // Somebody on the local network, whom nobody vouches for, and an address of nobody's.
    assert_eq!(ann.admit(NetplayAddress { ip: [192, 168, 1, 7], ..from }), Some((String::new(), String::new(), false)));
    assert_eq!(ann.admit(NetplayAddress { ip: [240, 0, 0, 99], ..from }), None);
    // The host closes the room: the game hears it at once.
    ann.close();
    bob.until("the room is gone", |g| {
        ann.frame();
        g.failed() == [(room.host, GONE)]
    });
    ann.stop();
    bob.stop();
}

#[test]
fn a_match_is_on_the_leaderboard() {
    let (ann, bob) = (Game::new(7), Game::new(8));
    ann.host("Third room", 1, false);
    let room = bob.find("Third room");
    let from = meet(&ann, &bob, room.host);
    // One game knows the other player by id, the other by name.
    let (_, bobs_id, _) = ann.admit(from).unwrap();
    ann.report(c"wins", Some(c"1"), &[("", "", true, 3), ("", &bobs_id, false, 5)]);
    bob.report(c"wins", Some(c"1"), &[("Gamer-7", "", false, 3), ("", "", true, 5)]);
    let counted =
        |g: &Game, board: &str, counts| g.inner.heard.lock().unwrap().counted.contains(&(board.into(), counts));
    for g in [&ann, &bob] {
        g.until("it counts", |g| counted(g, "wins", true));
    }
    let all = [(1, "Gamer-8".to_string(), 5, 1, true), (2, "Gamer-7".to_string(), 3, 1, false)];
    assert_eq!(bob.scores(1, c"wins"), Some((Some(all.to_vec()), 2)));
    // Alone, with nothing said of who it is.
    ann.report(c"best", None, &[("", "", false, 12)]);
    ann.until("it counts", |g| counted(g, "best", true));
    assert_eq!(ann.scores(2, c"best"), Some((Some(vec![(1, "Gamer-7".to_string(), 12, 1, true)]), 1)));
    ann.report(c"ranked", None, &[("", "", false, 12)]);
    ann.until("only a server may", |g| counted(g, "ranked", false));
    assert_eq!(ann.scores(900, c"nothing"), Some((None, 0)), "there is no such board");
    assert_eq!(ann.scores(901, c"Not a board"), None);
    ann.stop();
    bob.stop();
}

#[test]
fn a_guest_comes_and_goes_and_is_put_out() {
    let (ann, bob) = (Game::new(2), Game::new(3));
    ann.host("Second room", 1, false);
    let room = bob.find("Second room");
    let first = meet(&ann, &bob, room.host);
    // The player leaves, and comes back the same way.
    unsafe { bob.net.left.unwrap()(bob.net.user, room.host, 0) };
    // What a game says as it goes is still heard, and is no way back in.
    bob.send(b"bye", room.host);
    assert_eq!(next(&ann, &bob), (b"bye".to_vec(), first));
    let gone = |g: &Game| {
        bob.frame();
        g.inner.heard.lock().unwrap().log.iter().any(|l| l.contains("is not in the room any more"))
    };
    ann.until("told", gone);
    let again = meet(&ann, &bob, room.host);
    assert_ne!(first, again, "an address is nobody else's later");
    assert_eq!(ann.admit(first), None);
    assert!(bob.failed().is_empty(), "leaving is no failure");
    unsafe { ann.net.left.unwrap()(ann.net.user, again, 1) };
    assert_eq!(ann.admit(again), None);
    ann.send(b"you are out", again);
    assert_eq!(next(&bob, &ann), (b"you are out".to_vec(), room.host));
    bob.until("put out", |g| {
        ann.frame();
        g.failed() == [(room.host, REFUSED)]
    });
    // The game says goodbye there a few times more: that is no way back in. Once it was quiet, it may try again.
    let refused = || ann.inner.heard.lock().unwrap().log.iter().filter(|l| l.contains("was not let in")).count();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        bob.send(b"bye", room.host);
        ann.frame();
        bob.frame();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!((refused(), bob.failed().len()), (0, 1));
    std::thread::sleep(Duration::from_millis(1100));
    bob.send(b"let me in", room.host);
    bob.until("refused", |g| {
        ann.frame();
        g.failed().len() == 2
    });
    assert_eq!((refused(), bob.failed()[1]), (1, (room.host, REFUSED)));
}

#[test]
fn a_player_who_comes_straight_back_is_not_cut_off() {
    let (ann, bob) = (Game::new(9), Game::new(10));
    ann.host("Third room", 1, false);
    let room = bob.find("Third room");
    let at = meet(&ann, &bob, room.host);
    // Both games are done with each other, and the player is back at once.
    unsafe { bob.net.left.unwrap()(bob.net.user, room.host, 0) };
    unsafe { ann.net.left.unwrap()(ann.net.user, at, 0) };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(7) {
        bob.send(b"let me in", room.host);
        assert_eq!(next(&ann, &bob), (b"let me in".to_vec(), at));
        assert!(ann.admit(at).is_some());
        ann.send(b"welcome", at);
        assert_eq!(next(&bob, &ann), (b"welcome".to_vec(), room.host));
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(bob.failed().is_empty());
    // The player opens a room of their own. The game's late goodbye to the last one does not take them out of it.
    bob.host("Bob's own", 1, false);
    let own = |g: &Game| {
        ann.frame();
        bob.send(b"bye", room.host);
        g.inner.heard.lock().unwrap().log.iter().filter(|l| l.contains("is open")).count() == 1
    };
    bob.until("open", own);
    for _ in 0..60 {
        bob.send(b"bye", room.host);
        ann.frame();
        bob.frame();
        std::thread::sleep(Duration::from_millis(20));
    }
    let entered = |g: &Game| g.inner.heard.lock().unwrap().log.iter().filter(|l| l.contains("'s room")).count();
    assert_eq!(entered(&bob), 1);
    // Back in Ann's, once that was quiet.
    std::thread::sleep(Duration::from_millis(1100));
    let at = meet(&ann, &bob, room.host);
    // The host's last words, as the room closes.
    ann.close();
    ann.send(b"closed", at);
    assert_eq!(next(&bob, &ann), (b"closed".to_vec(), room.host));
    bob.until("the room is gone", |g| {
        ann.frame();
        g.failed() == [(room.host, GONE)]
    });
}

#[test]
fn a_room_chosen_outside_the_game_is_joined() {
    let ann = Game::new(4);
    ann.host("Hidden room", 1, true);
    let opened = |g: &Game| {
        let h = g.inner.heard.lock().unwrap();
        h.log.iter().find_map(|l| Some(l.strip_prefix("room ")?.strip_suffix(" is open")?.to_string()))
    };
    ann.until("open", |g| opened(g).is_some());
    let mut s = settings(5);
    s.play = opened(&ann);
    // Many games open their socket only when the player goes online.
    let bob = Game::without_network(s);
    bob.until("told to join", |g| g.inner.heard.lock().unwrap().join.is_some());
    bob.start();
    let room = bob.inner.heard.lock().unwrap().join.take().unwrap();
    meet(&ann, &bob, room.host);
    assert!(room.name.is_empty() || room.data == b"map=3", "it is known, or it is not: {room:?}");
    // Nobody finds it by searching.
    assert!(bob.search(9));
    bob.until("the list", |g| g.inner.heard.lock().unwrap().found.iter().any(|f| f.0 == 9));
    assert!(bob.inner.heard.lock().unwrap().found.iter().all(|f| f.1.iter().all(|r| r.name != "Hidden room")));
}

#[test]
fn a_game_that_is_quicker_than_the_sign_in_gets_in_too() {
    let quick = |n: usize| Game::with(settings(n));
    let ann = quick(7);
    // Her name is there at once, for games that take it as they start; the id is not known yet.
    assert_eq!(ann.player(), Some(("Gamer-7".into(), String::new())));
    ann.host("Quick room", 1, false);
    ann.until("open", |g| g.inner.heard.lock().unwrap().log.iter().any(|l| l.contains("is open")));
    let bob = quick(8);
    let room = bob.find("Quick room");
    meet(&ann, &bob, room.host);
    assert!(bob.failed().is_empty());
}

#[test]
fn with_nobody_signed_in_the_game_is_as_it_was() {
    let s = Settings { accounts: Some(folder("no gamer")), ..network(0).settings(GAME, "x", &folder("no gamer")) };
    let g = Game::with(s);
    // On a busy computer it may be known already: then the game is told at once to search the local network.
    let early = g.search(0);
    g.until("known", |g| g.inner.heard.lock().unwrap().changed > 0);
    if early {
        g.until("a search before that has an answer", |g| g.inner.heard.lock().unwrap().found == [(0, vec![])]);
    }
    assert_eq!(g.player(), None);
    assert!(!g.search(1), "it searches the local network");
    g.host("Mine", 1, false);
    let lan = UdpSocket::bind("127.0.0.1:0").unwrap();
    lan.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    lan.send_to(b"getinfo", ("127.0.0.1", g.inner.socket.local_addr().unwrap().port())).unwrap();
    let start = Instant::now();
    let (d, from) = loop {
        if let Some(d) = g.frame() {
            break d;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
    };
    assert_eq!(d, b"getinfo");
    g.send(b"info", from);
    let mut b = [0; 16];
    assert_eq!(lan.recv(&mut b).unwrap(), 4);
}

#[test]
fn a_player_signs_in_from_the_game() {
    let at = folder("ivy");
    let _ = std::fs::remove_dir_all(&at);
    let g = Game::with(Settings { accounts: Some(at.clone()), ..network(0).settings(GAME, "x", &at) });
    g.until("known", |g| g.inner.heard.lock().unwrap().changed > 0);
    let page = |name: &CStr| unsafe { g.net.open_page.unwrap()(g.net.user, name.as_ptr()) };
    assert_eq!((g.player(), page(c"friends"), page(c"account")), (None, 0, 1));
    g.until("the browser", |_| !PAGES.lock().unwrap().is_empty());
    let url = PAGES.lock().unwrap()[0].clone();
    browser::log_in(&url, "", "Ivy");
    g.until("signed in", |g| g.player().is_some_and(|p| p.0 == "ivy" && !p.1.is_empty()));
    assert_eq!((page(c"account"), PAGES.lock().unwrap().len()), (0, 1), "nothing more to show");
    assert!(g.search(1), "and plays on Infinity");
}

#[test]
fn friends_see_where_the_game_plays() {
    let g = Game::new(10);
    let n = network(10);
    assert!(n.befriend("Gamer-10", "Gamer-11"));
    let friend = Infinity::open(settings(11)).unwrap();
    let on = |address: *const c_char| unsafe { g.net.playing_on.unwrap()(g.net.user, address) };
    let joins = |wanted: bool| {
        move |_: &Game| friend.friends().iter().any(|f| f.state == State::Playing && f.join().is_empty() != wanted)
    };
    on(c"https://play.example.net".as_ptr());
    g.until("she can be followed", joins(true));
}

#[test]
fn a_server_gets_a_pass() {
    let mut s = settings(6);
    s.play = Some("https://play.example.net:7000".into());
    let g = Game::with(s);
    let ask = |g: &Game, address: *const c_char| {
        let mut out: NetplayServer = empty(|o: &mut NetplayServer| o.size = size_of::<NetplayServer>() as u32);
        unsafe { g.net.server.unwrap()(g.net.user, address, &mut out) };
        let text = |b: &[u8]| CStr::from_bytes_until_nul(b).unwrap().to_str().unwrap().to_string();
        (out.ready, text(&out.address), text(&out.pass))
    };
    assert_eq!(ask(&g, std::ptr::null()).0, 2, "nothing is chosen yet");
    g.until("told of the server", |g| g.inner.heard.lock().unwrap().server.is_some());
    // The one that was chosen, and one the game names.
    for (given, address) in
        [(None, "https://play.example.net:7000"), (Some(c"https://b.example.net/"), "https://b.example.net")]
    {
        let given = given.map_or(std::ptr::null(), CStr::as_ptr);
        g.until("a pass", |g| ask(g, given).0 != 0);
        let (ready, at, pass) = ask(&g, given);
        assert_eq!((ready, at.as_str()), (1, address));
        assert!(pass.starts_with("nplnid1") && !g.inner.heard.lock().unwrap().log.join("\n").contains(&pass));
    }
    assert_eq!(ask(&g, c"not a server".as_ptr()).0, 2);
}

#[test]
fn only_a_good_table_is_served() {
    let data = CString::new(folder("a good table").to_str().unwrap()).unwrap();
    let bad = |change: fn(&mut NetplayGame)| {
        let mut t: NetplayGame = empty(|t: &mut NetplayGame| {
            (t.size, t.version) = (size_of::<NetplayGame>() as u32, VERSION);
            (t.id, t.build, t.data_folder) = (c"testgame".as_ptr(), c"1.0.0".as_ptr(), data.as_ptr());
        });
        change(&mut t);
        unsafe { infinity_netplay::netplay_provider(&t) }.is_null()
    };
    assert!(bad(|t| t.size = 16) && bad(|t| t.version = 2) && bad(|t| t.id = std::ptr::null()));
    assert!(bad(|t| t.id = c"Test Game".as_ptr()) && bad(|t| t.build = c"1/2".as_ptr()));
    assert!(bad(|t| t.keys = c"other_1 app_testgame".as_ptr()), "a key that is cut off");
    assert!(bad(|t| t.keys = c"app_testgame_01 secret_testgame_abc".as_ptr()), "everybody could read it");
    // One with a key is served by it, and so is a game built before there were keys.
    let good = |change: fn(&mut NetplayGame)| !bad(change);
    assert!(good(|t| (t.id, t.keys) = (c"Test Game".as_ptr(), c"other_1 app_testgame_01".as_ptr())));
    assert!(good(|t| {
        t.size = std::mem::offset_of!(NetplayGame, keys) as u32;
        t.keys = c"app_never_".as_ptr();
    }));
    assert!(unsafe { infinity_netplay::netplay_provider(std::ptr::null()) }.is_null());
}
