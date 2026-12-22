// SPDX-License-Identifier: AGPL-3.0-or-later
//! A network, and players on it.

// Each test file uses a part of it.
#![allow(dead_code)]

use infinity::code;
use infinity::rooms::{Info, Stage};
use infinity::run::{Infinity, Settings, Sign, Told};
use infinity_dev::{Lists, Network, Ports};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const GAME: &str = "testgame";

/// One network for all the tests: each has players of its own.
pub fn network() -> &'static Network {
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

/// A folder of this test file's own.
pub fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(env!("CARGO_CRATE_NAME")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub struct Player {
    pub inf: Infinity,
    pub name: String,
    pub log: Arc<Mutex<Vec<String>>>,
    pub told: Vec<Told>,
}

impl Player {
    pub fn new(n: usize) -> Player {
        Player::with(n, |_| ())
    }

    pub fn with(n: usize, change: impl FnOnce(&mut Settings)) -> Player {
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

    pub fn until(&mut self, what: &str, done: impl Fn(&Player) -> bool) {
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

    pub fn stage(&self) -> Stage {
        self.inf.with(|r, _| r.room().stage)
    }

    pub fn peers(&self) -> u32 {
        self.inf.with(|r, _| r.room().peers)
    }

    pub fn host(&mut self) -> String {
        assert_eq!(self.inf.need_socket(), code::OK);
        self.open()
    }

    pub fn open(&mut self) -> String {
        let info = Info { max: 4, data: b"map=3".to_vec(), ..Info::default() };
        assert_eq!(self.inf.with(|r, now| r.host(info, now)), code::OK);
        self.until("the room is open", |p| p.stage() == Stage::Hosting);
        self.inf.with(|r, _| r.room().code)
    }

    pub fn join(&mut self, code: &str) {
        assert_eq!(self.inf.need_socket(), code::OK);
        assert_eq!(self.inf.with(|r, now| r.join(code, now)), code::OK);
        self.until("in the room", |p| p.stage() == Stage::Joined);
    }

    pub fn receive(&mut self) -> (u32, Vec<u8>) {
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
