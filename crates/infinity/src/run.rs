// SPDX-License-Identifier: MIT
//! The threads around [`Rooms`]. The game's calls take its lock for a moment and never wait on the network:
//!
//! - one thread has the socket and the time: it reads datagrams, sends what is to be sent, and moves [`Rooms`] on;
//! - one asks Beholder: rooms listed and found, paths made;
//! - one asks the Identity service: the sign-in, passes, its keys.

use crate::http::{Http, Method, QUICK};
use crate::rooms::{Came, Event, Now, Rooms, stand_in, stands_for};
use crate::session::{Session, Trouble};
use crate::token::{Player, SELF};
use crate::{BEHOLDER, IDENTITY, Log, code};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use beholder_client::engine::{Done, IncomingJoin, Job, JoinAnswer, RelayPass, STUN_HOSTS};
use ed25519_dalek::SigningKey;
use serde_json::Value;
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often time moves on while there is a room, and while there is none.
const TICK: Duration = Duration::from_millis(10);
const IDLE: Duration = Duration::from_millis(50);
/// How often the account on this computer is looked at.
const ACCOUNT_EVERY: Duration = Duration::from_secs(3);
/// How long a goodbye may take when the game closes.
const GOODBYE: Duration = Duration::from_secs(2);
const BEHOLDER_WAIT: Duration = Duration::from_secs(8);

#[derive(Clone, Default)]
pub struct Settings {
    pub game: String,
    pub version: String,
    /// Where this game's own key is kept.
    pub folder: PathBuf,
    pub identity: String,
    pub beholder: String,
    /// Another folder for the account file every Infinity game shares.
    pub accounts: Option<PathBuf>,
    /// To try the relay on one network.
    pub force_relay: bool,
    /// What the player chose outside the game: a room's id or code, or a server's address.
    pub play: Option<String>,
    pub log: Log,
}

impl Settings {
    /// The usual ones, or those the Launcher and `infinity-dev` set for the games they start.
    pub fn usual(game: &str, version: &str, folder: &Path, log: Log) -> Settings {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Settings {
            game: game.into(),
            version: version.into(),
            folder: folder.into(),
            identity: set("INFINITY_IDENTITY").unwrap_or_else(|| IDENTITY.into()),
            beholder: set("INFINITY_BEHOLDER").unwrap_or_else(|| BEHOLDER.into()),
            accounts: None,
            force_relay: set("INFINITY_FORCE_RELAY").as_deref() == Some("1"),
            play: set("INFINITY_PLAY"),
            log,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sign {
    #[default]
    Out,
    In,
    /// Signed in, but may not play: the message says why.
    Held,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Me {
    pub sign: Sign,
    pub online: bool,
    pub name: String,
    pub id: String,
    pub message: String,
}

/// What the game is told: of its account, or of its room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Account,
    Room(Event),
    /// The player chose this outside the game: a room's id or code, or a server's address.
    Play(String),
}

struct Core {
    rooms: Rooms,
    me: Me,
    /// The first look at the account is done.
    looked: bool,
    account_changed: bool,
    /// Told once, when the player is signed in.
    play: Option<String>,
    socket: Option<Arc<UdpSocket>>,
    /// The game has a socket of its own.
    theirs: bool,
    stop: bool,
}

struct Shared {
    core: Mutex<Core>,
    /// The Identity thread has something to do.
    identity: Condvar,
    /// The network thread may go on: it waits here when the socket is the game's.
    net: Condvar,
    start: Instant,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> Now {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // From 1000 on: Beholder's client takes a 0 for "never".
        Now { at: Instant::now(), ms: 1000 + self.start.elapsed().as_millis() as u64, unix }
    }
}

impl Core {
    /// Sends what is to be sent, when the socket is ours. A game with its own asks for it.
    fn flush(&mut self) {
        let Some(s) = self.socket.clone() else { return };
        while let Some((d, to)) = self.rooms.next_send() {
            let _ = s.send_to(&d, to);
        }
    }
}

pub struct Infinity {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    jobs: Option<Sender<Job>>,
}

/// The key this game's rooms are listed under, kept in `folder` so that a game that starts again is the same to
/// Beholder. Two games running from one folder must not be the same: the second makes one up for itself. The file
/// stays locked while the game runs.
fn room_key(folder: &Path, log: &Log) -> (SigningKey, Option<File>) {
    let new = || SigningKey::from_bytes(&crate::line::random());
    let open = || File::options().read(true).write(true).create(true).truncate(false).open(folder.join("infinity.key"));
    let Ok(mut file) = open() else {
        log.line("the data folder cannot be written to: this game's room key is for this run only");
        return (new(), None);
    };
    if file.try_lock().is_err() {
        return (new(), None);
    }
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    if let Some(seed) = B64.decode(text.trim()).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) {
        return (SigningKey::from_bytes(&seed), Some(file));
    }
    let key = new();
    let _ = file
        .set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| file.write_all(B64.encode(key.to_bytes()).as_bytes()));
    (key, Some(file))
}

impl Infinity {
    /// None: the settings are no good, or the system gives no threads.
    pub fn open(s: Settings) -> Option<Infinity> {
        let game_ok = (1..=32).contains(&s.game.len())
            && s.game.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !game_ok || !beholder_proto::default_version_ok(&s.version) {
            return None;
        }
        let (key, lock) = room_key(&s.folder, &s.log);
        let mut rooms = Rooms::new(s.log.clone(), &s.game, &s.version, &s.identity, key);
        rooms.force_relay(s.force_relay);
        let session = Session::new(s.log.clone(), Http::default(), &s.identity, s.accounts.clone());
        // Many games take the player's name as they start: it is there at once, and the id once the service said it.
        let me = session.name().map_or_else(Me::default, |name| Me { sign: Sign::In, name, ..Me::default() });
        let core = Core {
            rooms,
            me,
            looked: false,
            account_changed: false,
            play: s.play.clone(),
            socket: None,
            theirs: false,
            stop: false,
        };
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            identity: Condvar::new(),
            net: Condvar::new(),
            start: Instant::now(),
        });
        let (jobs, todo) = channel();
        let beholder = s.beholder.trim_end_matches('/').to_string();
        let mut inf = Infinity { shared: shared.clone(), threads: Vec::new(), jobs: Some(jobs.clone()) };
        let (a, b, c) = (shared.clone(), shared.clone(), shared);
        let spawn =
            |name: &str, run: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).spawn(run);
        let all = [
            spawn("infinity-net", Box::new(move || net(&a, &jobs))),
            spawn("infinity-beholder", Box::new(move || ask_beholder(&b, &todo, &beholder))),
            spawn(
                "infinity-identity",
                Box::new(move || {
                    // The key's file is ours until the last thread is done.
                    let _lock = lock;
                    ask_identity(&c, &session);
                }),
            ),
        ];
        let mut ok = true;
        for t in all {
            match t {
                Ok(t) => inf.threads.push(t),
                Err(_) => ok = false,
            }
        }
        // Dropping it stops those that did start.
        ok.then_some(inf)
    }

    pub fn me(&self) -> Me {
        self.shared.lock().me.clone()
    }

    /// Whether the service said who [`Infinity::me`] is yet: it takes a moment after the start. The name on this
    /// computer's account is there before.
    pub fn looked(&self) -> bool {
        self.shared.lock().looked
    }

    pub fn poll(&self) -> Option<Told> {
        let mut c = self.shared.lock();
        if std::mem::take(&mut c.account_changed) {
            return Some(Told::Account);
        }
        if c.me.sign == Sign::In
            && c.me.online
            && let Some(what) = c.play.take()
        {
            return Some(Told::Play(what));
        }
        c.rooms.next_event().map(Told::Room)
    }

    /// Does something with the rooms, and sends what comes of it at once.
    pub fn with<R>(&self, what: impl FnOnce(&mut Rooms, Now) -> R) -> R {
        let mut c = self.shared.lock();
        let r = what(&mut c.rooms, self.shared.now());
        c.flush();
        drop(c);
        self.shared.identity.notify_all();
        self.shared.net.notify_all();
        r
    }

    /// A socket of our own, unless the game has one or it is there already.
    pub fn need_socket(&self) -> i32 {
        let mut c = self.shared.lock();
        if c.theirs || c.socket.is_some() {
            return code::OK;
        }
        let made = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
            s.set_read_timeout(Some(TICK))?;
            Ok((s.local_addr()?.port(), s))
        });
        let Ok((port, s)) = made else { return code::OFFLINE };
        c.rooms.use_port(port);
        c.socket = Some(Arc::new(s));
        code::OK
    }

    /// The game has a socket of its own, on this port: it gives us what comes, and sends what we have to send.
    pub fn use_socket(&self, port: u16) -> i32 {
        let mut c = self.shared.lock();
        if port == 0 || c.socket.is_some() || c.rooms.busy() {
            return code::ARGUMENT;
        }
        c.theirs = true;
        c.rooms.use_port(port);
        code::OK
    }

    pub fn inbound(&self, data: &[u8], from: SocketAddrV4) -> Came {
        self.with(|r, now| r.came(data, from, now))
    }

    pub fn outbound(&self, data: &[u8], to: SocketAddrV4) -> bool {
        let Some(peer) = stands_for(to.ip().octets()) else { return false };
        // To somebody who is not there any more: it goes nowhere, and never out on the real network.
        if peer != 0 {
            self.with(|r, _| r.send(peer, data));
        }
        true
    }

    pub fn next(&self) -> Option<(Vec<u8>, SocketAddrV4)> {
        self.shared.lock().rooms.next_send()
    }

    pub fn address_of(&self, peer: u32) -> SocketAddrV4 {
        stand_in(peer, self.shared.lock().rooms.port())
    }
}

impl Drop for Infinity {
    fn drop(&mut self) {
        {
            let mut c = self.shared.lock();
            let now = self.shared.now();
            c.rooms.leave(now);
            c.flush();
            // The room leaves the list at once.
            for job in c.rooms.take_jobs() {
                if let (Job::Withdraw { .. }, Some(jobs)) = (&job, &self.jobs) {
                    let _ = jobs.send(job);
                }
            }
            c.stop = true;
        }
        self.jobs = None;
        self.shared.identity.notify_all();
        self.shared.net.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// The socket and the time.
fn net(shared: &Shared, jobs: &Sender<Job>) {
    let mut buffer = vec![0; 65536];
    loop {
        let socket = {
            let mut c = shared.lock();
            if c.stop {
                return;
            }
            c.rooms.tick(shared.now());
            c.flush();
            for job in c.rooms.take_jobs() {
                let _ = jobs.send(job);
            }
            if c.account_waits(shared.now()) {
                shared.identity.notify_all();
            }
            match (&c.socket, c.rooms.busy()) {
                (Some(s), true) => s.clone(),
                (_, busy) => {
                    let _ = shared.net.wait_timeout(c, if busy { TICK } else { IDLE });
                    continue;
                }
            }
        };
        // Until there is nothing more to read, for as long as a tick lasts.
        let until = Instant::now() + TICK;
        while Instant::now() < until {
            match socket.recv_from(&mut buffer) {
                Ok((n, SocketAddr::V4(from))) => {
                    let mut c = shared.lock();
                    if let Came::Game(peer, data) = c.rooms.came(&buffer[..n], from, shared.now()) {
                        c.rooms.keep(peer, data);
                    }
                    c.flush();
                }
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                // Windows tells here of a datagram of ours that nobody took. The next read is as good as any.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
                Err(_) => {
                    std::thread::sleep(TICK);
                    break;
                }
            }
        }
    }
}

impl Core {
    /// Whether the Identity thread has work now.
    fn account_waits(&mut self, now: Now) -> bool {
        self.rooms.waits_for_identity(now)
    }
}

/// The address of this computer on the network that leads out. Nothing is sent for it.
fn own_address() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:80").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// A piece of Beholder's work, on the network.
fn run_job(http: &Http, base: &str, job: Job, wait: Duration) -> Done {
    let ask = |method, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>| -> Result<Value, String> {
        match http.send(method, &format!("{base}/v2/{path}"), headers, body, wait) {
            Ok(r) if r.ok() => Ok(r.body),
            Ok(r) => Err(r.code()),
            Err(e) => Err(format!("network: {e}")),
        }
    };
    let texts = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
    };
    match job {
        Job::Resolve => {
            // A network on this computer alone needs nobody to say how the world sees us.
            let hosts: &[&str] = if crate::http::is_local(base) { &[] } else { &STUN_HOSTS };
            let v4 = |h: &&str| {
                h.to_socket_addrs().ok()?.find_map(|a| match a {
                    SocketAddr::V4(a) => Some(a),
                    SocketAddr::V6(_) => None,
                })
            };
            Done::Resolved { stun: hosts.iter().filter_map(v4).collect(), lan: own_address() }
        }
        Job::Announce { game, body, sig } => {
            let r = ask(Method::Post, &format!("{game}/announce"), &[("Beholder-Signature", &sig)], Some(&body));
            Done::Announced(r.and_then(|v| v["id"].as_str().map(String::from).ok_or_else(|| "bad answer".into())))
        }
        Job::Withdraw { game, body, sig } => {
            let _ = ask(Method::Post, &format!("{game}/withdraw"), &[("Beholder-Signature", &sig)], Some(&body));
            Done::Withdrawn
        }
        Job::PollJoins { game, room, key, time, sig } => {
            let headers = [("Beholder-Key", key.as_str()), ("Beholder-Time", &time), ("Beholder-Signature", &sig)];
            let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
            let one = |i: &Value| IncomingJoin {
                join_id: text(&i["joinId"]),
                key: text(&i["key"]),
                name: text(&i["name"]),
                candidates: texts(&i["candidates"]),
                relay: RelayPass::from_json(&i["relay"]),
            };
            let r = ask(Method::Get, &format!("{game}/rooms/{room}/joins"), &headers, None);
            Done::Joins(r.map(|v| v["items"].as_array().into_iter().flatten().map(one).collect()))
        }
        Job::Rooms { game } => {
            Done::Rooms(ask(Method::Get, &format!("{game}/listings"), &[], None).map(|v| v.to_string()))
        }
        Job::Join { game, room, body, sig } => {
            let path = format!("{game}/rooms/{room}/join");
            let r = ask(Method::Post, &path, &[("Beholder-Signature", &sig)], Some(&body));
            Done::Joined(r.and_then(|v| {
                let join_id = v["joinId"].as_str().ok_or("bad answer")?.to_string();
                Ok(JoinAnswer {
                    join_id,
                    host: texts(&v["host"]["candidates"]),
                    relay: RelayPass::from_json(&v["relay"]),
                })
            }))
        }
    }
}

/// Beholder's thread. It ends when nobody can ask any more.
fn ask_beholder(shared: &Shared, jobs: &Receiver<Job>, base: &str) {
    let http = Http::default();
    for job in jobs {
        let stop = shared.lock().stop;
        if stop && !matches!(job, Job::Withdraw { .. }) {
            continue;
        }
        let done = run_job(&http, base, job, if stop { GOODBYE } else { BEHOLDER_WAIT });
        shared.lock().rooms.done(done, shared.now());
        shared.net.notify_all();
    }
}

fn error_of(t: &Trouble) -> i32 {
    match t {
        Trouble::SignedOut => code::SIGNED_OUT,
        Trouble::Unreachable { .. } => code::OFFLINE,
        Trouble::Refused { .. } => code::REFUSED,
    }
}

/// The Identity service's thread.
fn ask_identity(shared: &Shared, session: &Session) {
    // The sign-in the account's id is known for.
    let mut known: Option<(u64, Player)> = None;
    let mut look = Instant::now();
    loop {
        if Instant::now() >= look {
            look = Instant::now() + ACCOUNT_EVERY;
            let me = who(session, &mut known);
            let mut c = shared.lock();
            if me.online || me.sign != Sign::In {
                let player = known.as_ref().filter(|_| me.sign == Sign::In).map(|(_, p)| p.clone());
                c.rooms.signed_in(player, shared.now());
            }
            if !c.looked || c.me != me {
                (c.looked, c.me, c.account_changed) = (true, me, true);
            }
        }
        let (places, keys) = {
            let mut c = shared.lock();
            if c.stop {
                break;
            }
            let now = shared.now();
            let (places, keys) = (c.rooms.passes_due(now), c.rooms.keys_due(now));
            if places.is_empty() && !keys {
                let _ = shared.identity.wait_timeout(c, look.saturating_duration_since(Instant::now()));
                continue;
            }
            (places, keys)
        };
        if keys {
            let r = session.keys();
            shared.lock().rooms.keys(r.as_ref().ok());
        }
        for place in places {
            let r = session.token_for(&place);
            let (mut c, now) = (shared.lock(), shared.now());
            let kept = r.map(|token| c.rooms.pass(&place, &token, now).is_some());
            match kept {
                Ok(true) => {}
                Ok(false) => {
                    c.rooms.no_pass(&place, code::REFUSED, "Infinity gave a pass that cannot be read.", QUICK, now)
                }
                Err(t) => c.rooms.no_pass(&place, error_of(&t), &t.words(), t.retry(), now),
            }
        }
        shared.net.notify_all();
    }
    session.end();
}

/// Who is signed in on this computer, and whether the service says so too.
fn who(session: &Session, known: &mut Option<(u64, Player)>) -> Me {
    let r = session.signed().and_then(|s| {
        if let Some((n, p)) = known.as_ref()
            && *n == s.number
        {
            return Ok(p.clone());
        }
        // The account's id is in every pass: one made out to nobody tells it.
        let token = session.token_for(SELF)?;
        let id = crate::token::account_of(&token).unwrap_or_default();
        let p = Player { name: crate::clean(&s.name, 31), id, since: 0, until: 0 };
        *known = Some((s.number, p.clone()));
        Ok(p)
    });
    let (sign, online) = (Sign::In, true);
    match r {
        Ok(p) => Me { sign, online, name: p.name, id: p.id, message: String::new() },
        Err(Trouble::SignedOut) => Me::default(),
        Err(t) => {
            let name = session.on_device().unwrap_or_default();
            let wait = matches!(&t, Trouble::Unreachable { .. })
                || matches!(&t, Trouble::Refused { code, .. } if code == "RATE_LIMITED" || code.starts_with("HTTP 5"));
            if wait {
                let id = known.as_ref().filter(|(_, p)| p.name == name).map(|(_, p)| p.id.clone()).unwrap_or_default();
                return Me { sign, online: false, name, id, message: String::new() };
            }
            Me { sign: Sign::Held, online: false, name, id: String::new(), message: t.words() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_copies_of_a_game_in_one_folder_are_not_the_same() {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = Log::default();
        let (a, first) = room_key(&dir, &log);
        let (b, second) = room_key(&dir, &log);
        assert!(first.is_some() && second.is_none() && a != b);
        drop(first);
        let (again, lock) = room_key(&dir, &log);
        assert!(again == a, "the same after a restart");
        drop(lock);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(room_key(&dir, &log).1.is_none(), "no folder: a key for this run");
    }

    #[test]
    fn only_good_settings_open() {
        let s =
            |game: &str, version: &str| Settings { game: game.into(), version: version.into(), ..Settings::default() };
        for bad in [s("", "1"), s("Test Game", "1"), s("test", ""), s("test", "1/2")] {
            assert!(Infinity::open(bad).is_none());
        }
    }
}
