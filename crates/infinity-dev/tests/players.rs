// SPDX-License-Identifier: AGPL-3.0-or-later
//! Players meet through the network's real servers, on this computer: each has its own threads and sockets, and nothing
//! is made up but the accounts.

use infinity::code;
use infinity::rooms::{Came, Event, Info, Stage};
use infinity::run::{Infinity, Settings, Sign, Told};
use infinity::token::Got;
use infinity_dev::{Lists, Network, Ports};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const GAME: &str = "testgame";

/// One network for all the tests: each has players of its own.
fn network() -> &'static Network {
    static ONE: OnceLock<(tokio::runtime::Runtime, Network)> = OnceLock::new();
    let start = || {
        let run = tokio::runtime::Runtime::new().unwrap();
        let folder = folder("network");
        let players: Vec<String> = (0..12).map(|n| format!("Player-{n}")).collect();
        let network = run.block_on(Network::start(GAME, Lists::Rooms, &players, &folder, Ports::default())).unwrap();
        (run, network)
    };
    &ONE.get_or_init(start).1
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Player {
    inf: Infinity,
    name: String,
    log: Arc<Mutex<Vec<String>>>,
    told: Vec<Told>,
}

impl Player {
    fn new(n: usize) -> Player {
        Player::with(n, |_| ())
    }

    fn with(n: usize, change: impl FnOnce(&mut Settings)) -> Player {
        let name = format!("Player-{n}");
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let to = log.clone();
        let mut s = network().settings(GAME, &name, &folder(&name));
        s.log = infinity::Log::new(move |l| to.lock().unwrap().push(l.into()));
        change(&mut s);
        let mut p = Player { inf: Infinity::open(s).unwrap(), name, log, told: vec![] };
        p.until("signed in", |p| p.inf.me().sign == Sign::In && p.inf.me().online);
        p
    }

    fn until(&mut self, what: &str, done: impl Fn(&Player) -> bool) {
        let start = Instant::now();
        loop {
            while let Some(t) = self.inf.poll() {
                self.told.push(t);
            }
            if done(self) {
                return;
            }
            if start.elapsed() > Duration::from_secs(25) {
                panic!(
                    "{} waited too long: {what}\n{:?}\n{:#?}\n{:#?}",
                    self.name,
                    self.inf.me(),
                    self.told,
                    self.log.lock().unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stage(&self) -> Stage {
        self.inf.with(|r, _| r.room().stage)
    }

    fn peers(&self) -> u32 {
        self.inf.with(|r, _| r.room().peers)
    }

    fn host(&mut self) -> String {
        assert_eq!(self.inf.need_socket(), code::OK);
        self.open()
    }

    fn open(&mut self) -> String {
        let info = Info { max: 4, data: b"map=3".to_vec(), ..Info::default() };
        assert_eq!(self.inf.with(|r, now| r.host(info, now)), code::OK);
        self.until("the room is open", |p| p.stage() == Stage::Hosting);
        self.inf.with(|r, _| r.room().code)
    }

    fn join(&mut self, code: &str) {
        assert_eq!(self.inf.need_socket(), code::OK);
        assert_eq!(self.inf.with(|r, now| r.join(code, now)), code::OK);
        self.until("in the room", |p| p.stage() == Stage::Joined);
    }

    fn receive(&mut self) -> (u32, Vec<u8>) {
        let start = Instant::now();
        loop {
            if let Some(d) = self.inf.with(|r, _| r.receive()) {
                return d;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{} received nothing", self.name);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn talk(host: &mut Player, guest: &mut Player, relayed: bool) {
    host.until("somebody is here", |p| p.peers() == 1);
    let (h, g) = (host.inf.with(|r, _| r.peers()), guest.inf.with(|r, _| r.peers()));
    assert_eq!((h[0].name.as_str(), g[0].name.as_str()), (guest.name.as_str(), host.name.as_str()));
    assert_eq!((&h[0].id, &g[0].id), (&guest.inf.me().id, &host.inf.me().id), "the ids are the accounts'");
    assert!(!h[0].id.is_empty() && h[0].id != g[0].id);
    assert_eq!((h[0].relayed, g[0].relayed), (relayed, relayed));
    let long: Vec<u8> = (0..8192).map(|n| (n * 13) as u8).collect();
    assert_eq!(host.inf.with(|r, _| r.send(0, &long)), code::OK);
    assert_eq!(guest.receive(), (1, long));
    assert_eq!(guest.inf.with(|r, _| r.send(1, b"thanks")), code::OK);
    assert_eq!(host.receive(), (2, b"thanks".to_vec()));
}

#[test]
fn two_players_meet_and_talk() {
    let (mut ann, mut bob) = (Player::new(0), Player::new(1));
    let code = ann.host();
    let start = Instant::now();
    bob.join(&code);
    println!("joined in {} ms", start.elapsed().as_millis());
    talk(&mut ann, &mut bob, false);
    // The game closes: the host hears of it at once, not after half a minute.
    drop(bob);
    let left = |t: &Told| matches!(t, Told::Room(Event::Left { peer: 2, text, .. }) if text == "left");
    ann.until("they left", |p| p.told.iter().any(left));
}

#[test]
fn two_players_meet_through_the_relay() {
    let (mut ann, mut bob) = (Player::new(2), Player::with(3, |s| s.force_relay = true));
    let code = ann.host();
    bob.join(&code);
    talk(&mut ann, &mut bob, true);
    drop(ann);
    bob.until("the room is closed", |p| p.stage() == Stage::None);
    assert_eq!(bob.inf.with(|r, _| r.room().error), code::GONE);
}

#[test]
fn a_room_is_found_in_the_list() {
    let (mut ann, mut bob) = (Player::new(4), Player::new(5));
    ann.host();
    bob.inf.with(|r, now| r.browse(now));
    bob.until("the list", |p| p.told.contains(&Told::Room(Event::Listings { error: 0, text: String::new() })));
    let name = ann.name.clone();
    let found = bob.inf.with(|r, _| r.listings().iter().find(|l| l.name == name).map(|l| (l.id.clone(), l.max)));
    let (id, max) = found.expect("the room, under its host's name");
    assert_eq!(max, 4);
    bob.join(&id);
    talk(&mut ann, &mut bob, false);
}

/// A game with a socket of its own: it gives what comes to the SDK first, and sends what the SDK wants sent.
struct Old {
    p: Player,
    socket: UdpSocket,
}

impl Old {
    fn new(n: usize) -> Old {
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let p = Player::new(n);
        assert_eq!(p.inf.use_socket(socket.local_addr().unwrap().port()), code::OK);
        Old { p, socket }
    }

    /// A frame of the game. A datagram for it, if one came, and who from.
    fn frame(&self) -> Option<(Vec<u8>, std::net::SocketAddrV4)> {
        let mut b = [0; 4096];
        while let Some((d, to)) = self.p.inf.next() {
            let _ = self.socket.send_to(&d, to);
        }
        let Ok((n, std::net::SocketAddr::V4(from))) = self.socket.recv_from(&mut b) else { return None };
        match self.p.inf.inbound(&b[..n], from) {
            Came::Theirs => Some((b[..n].to_vec(), from)),
            Came::Taken => None,
            Came::Game(peer, d) => Some((d, self.p.inf.address_of(peer))),
        }
    }
}

#[test]
fn games_with_their_own_socket_keep_their_network_code() {
    let (ann, bob) = (Old::new(6), Old::new(7));
    let room = |o: &Old| o.p.inf.with(|r, _| r.room());
    let run = |a: &Old, b: &Old, what: &str, done: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(25), "{what}");
            a.frame();
            b.frame();
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let info = Info { max: 2, ..Info::default() };
    assert_eq!(ann.p.inf.with(|r, now| r.host(info, now)), code::OK);
    run(&ann, &bob, "open", &|| room(&ann).stage == Stage::Hosting);
    assert_eq!(bob.p.inf.with(|r, now| r.join(&room(&ann).code, now)), code::OK);
    run(&ann, &bob, "joined", &|| room(&bob).stage == Stage::Joined && room(&ann).peers == 1);
    // To them it is a game on an ordinary network: an address to send to, and one an answer goes back to.
    let host = bob.p.inf.address_of(1);
    assert_eq!(host.ip().octets()[..2], [100, 64]);
    assert!(bob.p.inf.outbound(b"connect", host), "it is not for the real network");
    assert!(!bob.p.inf.outbound(b"x", "192.0.2.1:9".parse().unwrap()), "that one is the game's to send");
    let get = |a: &Old, b: &Old| {
        let start = Instant::now();
        loop {
            b.frame();
            if let Some(d) = a.frame() {
                return d;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "nothing came");
        }
    };
    let (d, from) = get(&ann, &bob);
    assert_eq!(d, b"connect");
    assert!(ann.p.inf.outbound(b"welcome", from));
    assert_eq!(get(&bob, &ann), (b"welcome".to_vec(), host));
    // Somebody on the local network, without Infinity: the game hears them as ever.
    let lan = UdpSocket::bind("127.0.0.1:0").unwrap();
    lan.send_to(b"getinfo", ("127.0.0.1", ann.socket.local_addr().unwrap().port())).unwrap();
    assert_eq!(get(&ann, &bob).0, b"getinfo");
}

#[test]
fn a_server_gets_a_pass_it_can_check() {
    let mut ann = Player::new(8);
    let server = "https://play.example.net:8000";
    assert_eq!(ann.inf.with(|r, now| r.server_pass(server, now)), Got::Wait);
    ann.until("the pass", |p| {
        p.told.contains(&Told::Room(Event::Pass { server: server.into(), error: 0, text: String::new() }))
    });
    let Got::Pass(pass) = ann.inf.with(|r, now| r.server_pass(server, now)) else { panic!() };
    // As a server does it: the keys once, then no network.
    let http = infinity::http::Http::default();
    let url = format!("{}/identity/v1/keys", network().identity);
    let keys = http.send(infinity::http::Method::Get, &url, &[], None, Duration::from_secs(5)).unwrap().body;
    let mut ring = infinity::token::Keyring::new(&network().identity);
    assert!(ring.fill(&keys));
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let who = ring.check(&pass, server, unix).unwrap();
    assert_eq!((who.name, who.id), (ann.name.clone(), ann.inf.me().id));
    assert!(ring.check(&pass, "https://other.example.net", unix).is_err());
}

#[test]
fn nobody_signed_in_is_no_error() {
    let s = Settings { accounts: Some(folder("nobody")), ..network().settings(GAME, "x", &folder("nobody")) };
    let inf = Infinity::open(s).unwrap();
    let start = Instant::now();
    while inf.poll() != Some(Told::Account) {
        assert!(start.elapsed() < Duration::from_secs(5), "the game hears that nobody is signed in");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(inf.me().sign, Sign::Out);
    assert_eq!(inf.with(|r, now| r.join("K7Q2-M9XD", now)), code::SIGNED_OUT);
}

#[test]
fn nothing_secret_reaches_the_log() {
    let (mut ann, mut bob) = (Player::new(9), Player::new(10));
    let code = ann.host();
    bob.join(&code);
    ann.until("somebody is here", |p| p.peers() == 1);
    let all = [ann.log.lock().unwrap().join("\n"), bob.log.lock().unwrap().join("\n")].concat();
    assert!(all.contains("signed in to Infinity as Player-9"), "{all}");
    for secret in ["nplnid1", "246810", "Bearer"] {
        assert!(!all.contains(secret), "{all}");
    }
}
