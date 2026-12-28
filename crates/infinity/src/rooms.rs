// SPDX-License-Identifier: MIT
//! Rooms: one player hosts, the others join. No I/O here: [`Rooms`] is fed time, datagrams and answers, and says what
//! to send, what to fetch and what to tell the game.
//!
//! A room is listed on Beholder with the public half of its door's key. A joiner finds it, by id or by code, and gets a
//! path to the host from Beholder: straight through the routers, or through the relay. On that path it says hello with
//! a pass made out to this room, which only the host can read. The host checks it, and the two have an encrypted line.
//! On the line the host shows a pass of its own. Only then is the joiner in, and does the game hear of anybody.
//!
//! The players form a star: each joiner has one line, to the host, and the host carries what joiners say to each other.
//! So the network vouches for the host towards a joiner and for every joiner towards the host, and a joiner hears of
//! the other joiners from the host.
//!
//! What goes on a line, by its first byte:
//!
//! ```text
//! GAME    who (2): the game's datagram. To the host: who it is for, 0 everyone. From the host: who said it.
//! PING    stamp (4), the number of the list of players it has (4), 0 when it has none yet
//! PONG    stamp (4)
//! PLAYERS number (4), you are (2), the host's pass (2 + n, empty when not asked for), count (2),
//!         then for each player: who (2), name (1 + n), id (1 + n),
//!         then for each player, in the same order, what they play on (1), as in a pass: 0 not known.
//!         Older versions send nothing here, and pass over it
//! OUT     why (1)
//! ```

use crate::line::{self, Hello, Line, Papers, Refusal, RoomKey};
use crate::listing::{self, Kind, Listing};
use crate::social::Here;
use crate::token::{Bad, Got, Keyring, Passes, Player, Side, audience, platform};
use crate::{Log, code};
use beholder_client::engine::{self, Done, Engine, Job};
use ed25519_dalek::SigningKey;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

/// The longest datagram of a game's.
pub const PACKET: usize = 8192;
/// The most players in a room.
pub const PLAYERS: u32 = 64;
/// The host's number. Joiners count on from it, and no number comes twice in a room.
pub const HOST: u32 = 1;

const HELLO_AGAIN: Duration = Duration::from_millis(250);
/// How long a joiner says hello, or waits for the host's pass, before it gives up.
const PATIENCE: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(1);
/// A line on which nothing came this long is over.
const QUIET: Duration = Duration::from_secs(30);
/// How long the host takes hellos from an address Beholder told it of, and from how many at once.
const INTRODUCED: Duration = Duration::from_secs(60);
const DOOR: usize = 32;
/// How many hellos from addresses it was not told of yet the host looks at in a tick: each takes some work.
const EARLY_HELLOS: u32 = 8;
/// A joiner who never spoke on its line is forgotten after this.
const SILENT: Duration = Duration::from_secs(10);
/// How long somebody who is out and did not hear it is told again.
const FAREWELL: Duration = Duration::from_secs(5);
/// How long what still comes for a line that ended is known for ours, and for how many lines.
const PAST: Duration = Duration::from_secs(30);
const PASTS: usize = 256;
/// How often the list is fetched, for the game and for a joiner who waits for a room to appear in it.
const LIST_EVERY: Duration = Duration::from_secs(10);
const LOOK_AGAIN: Duration = Duration::from_secs(2);
/// How long a room is looked for: the list may be this old when it comes.
const LOOK_FOR: Duration = Duration::from_secs(14);
const KEYS_AGAIN: Duration = Duration::from_secs(5);
/// Datagrams kept for a game that does not take them, and those that came before the host proved itself.
const INBOX: usize = 2048;
const EARLY: usize = 64;

const GAME: u8 = 0;
const PING: u8 = 1;
const PONG: u8 = 2;
const PLAYERS_ARE: u8 = 3;
const OUT: u8 = 4;

/// Why somebody is out of a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Closed = 1,
    Kicked = 2,
    /// The same account came in again from somewhere else.
    Again = 3,
}

impl Why {
    fn read(b: u8) -> Option<Why> {
        [Why::Closed, Why::Kicked, Why::Again].into_iter().find(|w| *w as u8 == b)
    }

    /// For the one who is out.
    fn words(self) -> (i32, &'static str) {
        match self {
            Why::Closed => (code::GONE, "The host closed the room."),
            Why::Kicked => (code::REFUSED, "The host put you out of this room."),
            Why::Again => (code::GONE, "You joined this room from somewhere else."),
        }
    }
}

/// The time, on this computer's steady clock and on its calendar.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub at: Instant,
    pub ms: u64,
    pub unix: u64,
}

/// What the game hears of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Listings { error: i32, text: String },
    Room { error: i32, text: String },
    Joined { peer: u32, name: String },
    Left { peer: u32, name: String, text: String },
    Pass { server: String, error: i32, text: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    None,
    Opening,
    Hosting,
    Joining,
    Joined,
}

/// The room, as the game may ask.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomNow {
    pub stage: Stage,
    pub me: u32,
    /// The others in it.
    pub peers: u32,
    pub id: String,
    pub code: String,
    pub name: String,
    /// Why the last one ended.
    pub error: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub peer: u32,
    pub name: String,
    pub id: String,
    pub relayed: bool,
    pub ping: u32,
    pub address: SocketAddrV4,
    /// What they play on, as in `Player`; 0 when that is not known.
    pub platform: u8,
}

/// What the game says of the room it hosts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub max: u32,
    /// 0: those connected.
    pub players: u32,
    pub hidden: bool,
    pub data: Vec<u8>,
}

/// What a datagram that came to the socket is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Came {
    /// The game's own business.
    Theirs,
    Taken,
    /// A datagram of the game's, from this player.
    Game(u32, Vec<u8>),
}

struct Guest {
    path: SocketAddrV4,
    relayed: bool,
    /// Its number for the line, to know a hello said again.
    number: u32,
    line: Line,
    welcome: Vec<u8>,
    player: Player,
    heard: Instant,
    ping: u32,
    /// It spoke on its line: it is in.
    ready: bool,
    /// The number of the list of players it has. 0: none, so it has not seen our pass either.
    has: u32,
}

struct Hosting {
    key: RoomKey,
    /// Told to those who are in: the names of the matches played here are made from it.
    secret: [u8; 16],
    code: String,
    info: Info,
    id: String,
    guests: BTreeMap<u32, Guest>,
    next: u32,
    introduced: HashMap<SocketAddrV4, (Instant, bool)>,
    kicked: HashSet<String>,
    /// Grows with every change of who is here.
    number: u32,
    /// The game was told that the room cannot be listed.
    told: bool,
}

enum Step {
    /// For the room in the list, since when, and when it is fetched again.
    Looking(Instant),
    /// For Beholder's path to the host.
    Path,
    /// For the host's answer.
    Hello { path: SocketAddrV4, relayed: bool, hello: Option<Hello>, until: Instant, next: Instant },
    /// For the host's own pass.
    Proof { line: Box<Line>, path: SocketAddrV4, relayed: bool, until: Instant, next: Instant, early: Vec<Vec<u8>> },
}

struct Joining {
    /// The id or the code of the room.
    want: String,
    since: Instant,
    room: Option<Listing>,
    key: [u8; 32],
    step: Step,
}

struct Other {
    name: String,
    id: String,
    platform: u8,
}

struct Inside {
    room: Listing,
    key: [u8; 32],
    path: SocketAddrV4,
    relayed: bool,
    line: Line,
    heard: Instant,
    pinged: Instant,
    ping: u32,
    me: u32,
    number: u32,
    others: BTreeMap<u32, Other>,
}

#[allow(clippy::large_enum_variant)] // there is one of them
enum Place {
    Nowhere,
    Host(Hosting),
    Joining(Joining),
    Inside(Inside),
}

/// Everybody who was in the room, or in the last one: a match may end with its room, and players leave before it does.
#[derive(Default)]
struct Met {
    me: u32,
    secret: [u8; 16],
    all: BTreeMap<u32, (String, String)>,
}

/// A line that is over, while its other end may not know.
struct Farewell {
    line: Line,
    path: SocketAddrV4,
    why: Why,
    until: Instant,
}

pub struct Rooms {
    log: Log,
    game: String,
    version: String,
    /// What a joiner's game must be.
    build: [u8; 32],
    engine: Engine,
    /// Work for Beholder.
    jobs: Vec<Job>,
    /// The socket's port.
    port: u16,
    me: Option<Player>,
    place: Place,
    error: i32,
    farewells: Vec<Farewell>,
    /// The numbers of lines that ended, and until when they are kept.
    past: VecDeque<(u32, Instant)>,
    met: Met,
    out: VecDeque<(Vec<u8>, SocketAddrV4)>,
    events: VecDeque<Event>,
    inbox: VecDeque<(u32, Vec<u8>)>,
    list: Vec<Listing>,
    listed: Option<Instant>,
    /// The game waits to hear of the list; it is being fetched; it is fetched again no sooner than this.
    browsing: bool,
    fetching: bool,
    ring: Keyring,
    keys_asked: Option<Instant>,
    keys_failed: bool,
    passes: Passes,
    /// Servers whose pass the game waits for.
    awaited: HashSet<String>,
    /// Somebody is signed in on this computer, and the service hasn't said yet who.
    expected: bool,
    /// How far this computer's calendar is behind the Identity service's.
    behind: i64,
    early_hellos: u32,
}

/// An error of Beholder's, as the game and the player hear it.
fn beholder_says(what: &str) -> (i32, String) {
    let is = |c: &str| what.starts_with(c);
    let (e, words) = match () {
        _ if is("INCOMPATIBLE") => (code::VERSION, "The host plays another version of the game."),
        _ if is("ROOM_FULL") => (code::FULL, "The room is full."),
        _ if is("NOT_FOUND") => (code::GONE, "That room is not there any more."),
        _ if is("RATE_LIMITED") => (code::REFUSED, "Too many tries. Wait a little and try again."),
        _ if is("BANNED") => (code::REFUSED, "This player may not play here."),
        _ if is("STALE") => (code::REFUSED, "This computer's clock is wrong. Set it and try again."),
        _ if is("UNKNOWN_GAME") => (code::REFUSED, "The network does not know this game."),
        _ if is("network:") || is("HTTP 5") => (code::OFFLINE, "Infinity cannot be reached right now."),
        _ if is("no network address") => (code::OFFLINE, "This computer is not connected to a network."),
        _ if is("the relay") || is("couldn't reach") || is("the host has no") || is("too many relay") => {
            (code::UNREACHABLE, "No connection to the host could be made.")
        }
        _ => match crate::app::refused(what) {
            Some(words) => (code::REFUSED, words),
            None => return (code::REFUSED, format!("The network said no ({}).", crate::clean(what, 60))),
        },
    };
    (e, words.into())
}

fn refusal(why: Refusal) -> i32 {
    match why {
        Refusal::OtherBuild => code::VERSION,
        Refusal::Full => code::FULL,
        _ => code::REFUSED,
    }
}

/// The address that stands for a player: in 240.0.0.0/8, which nobody has. The range routers share (100.64.0.0/10) would
/// not do: Tailscale gives its computers addresses in it, and friends play over that.
pub fn stand_in(peer: u32, port: u16) -> SocketAddrV4 {
    let [_, a, b, c] = peer.to_be_bytes();
    SocketAddrV4::new(Ipv4Addr::new(240, a, b, c), port)
}

/// Whom an address stands for; None for a real address.
pub fn stands_for(ip: [u8; 4]) -> Option<u32> {
    (ip[0] == 240).then(|| u32::from_be_bytes([0, ip[1], ip[2], ip[3]]))
}

fn find<'a>(list: &'a [Listing], want: &str) -> Option<&'a Listing> {
    list.iter().find(|l| match &l.kind {
        Kind::Room { key, .. } => l.id == want || listing::code(key) == want,
        Kind::Server { .. } => false,
    })
}

fn game(who: u32, data: &[u8]) -> Vec<u8> {
    [&[GAME], &(who as u16).to_be_bytes()[..], data].concat()
}

/// Reads a line's message, piece by piece; nothing in it is taken on trust.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn short(&mut self) -> Option<u32> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?).into())
    }
    fn long(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn text(&mut self, max: usize) -> Option<String> {
        let n = self.byte()?;
        Some(crate::clean(std::str::from_utf8(self.take(n.into())?).ok()?, max))
    }
}

struct PlayersAre {
    number: u32,
    me: u32,
    secret: [u8; 16],
    pass: String,
    all: BTreeMap<u32, Other>,
}

fn read_players(message: &[u8]) -> Option<PlayersAre> {
    let mut r = Reader(message);
    let (number, me) = (r.long()?, r.short()?);
    let secret = r.take(16)?.try_into().ok()?;
    let n = r.short()?;
    let pass = String::from_utf8(r.take(n as usize)?.to_vec()).ok()?;
    let mut all = Vec::new();
    for _ in 0..r.short()?.min(PLAYERS) {
        all.push((r.short()?, Other { name: r.text(31)?, id: r.text(63)?, platform: 0 }));
    }
    for (_, other) in &mut all {
        // An older host ends before this, and a newer one may have a number that is not known here.
        let Some(n) = r.byte() else { break };
        other.platform = platform(n.into());
    }
    Some(PlayersAre { number, me, secret, pass, all: all.into_iter().collect() })
}

impl Hosting {
    fn crowd(&self) -> u32 {
        1 + self.guests.values().filter(|g| g.ready).count() as u32
    }

    /// What Beholder shows as the number of players.
    fn players(&self) -> u32 {
        self.info.players.max(self.crowd()).min(self.info.max)
    }

    fn players_are(&self, you: u32, host: &Player, pass: &str) -> Vec<u8> {
        let mut m = vec![PLAYERS_ARE];
        m.extend(self.number.to_be_bytes());
        m.extend((you as u16).to_be_bytes());
        m.extend(self.secret);
        m.extend((pass.len() as u16).to_be_bytes());
        m.extend(pass.as_bytes());
        let guests = self.guests.iter().filter(|(n, g)| g.ready && **n != you).map(|(n, g)| (*n, &g.player));
        let all: Vec<(u32, &Player)> = [(HOST, host)].into_iter().chain(guests).collect();
        m.extend((all.len() as u16).to_be_bytes());
        for (n, p) in &all {
            m.extend((*n as u16).to_be_bytes());
            for text in [&p.name, &p.id] {
                m.push(text.len() as u8);
                m.extend(text.as_bytes());
            }
        }
        // After them all, not in each: an older version reads the players one behind the other.
        m.extend(all.iter().map(|(_, p)| p.platform));
        m
    }
}

/// Puts a message on a line.
fn say(out: &mut VecDeque<(Vec<u8>, SocketAddrV4)>, line: &mut Line, path: SocketAddrV4, message: &[u8]) {
    out.extend(line.seal(message).unwrap_or_default().into_iter().map(|d| (d, path)));
}

impl Rooms {
    pub fn new(log: Log, game: &str, version: &str, identity: &str, key: SigningKey) -> Rooms {
        let build = Sha256::new().chain_update(b"infinity/build\n").chain_update(game).chain_update(b"\n");
        Rooms {
            log,
            game: game.into(),
            version: version.into(),
            build: build.chain_update(version).finalize().into(),
            engine: Engine::new(key),
            jobs: Vec::new(),
            port: 0,
            me: None,
            place: Place::Nowhere,
            error: 0,
            farewells: Vec::new(),
            past: VecDeque::new(),
            met: Met::default(),
            out: VecDeque::new(),
            events: VecDeque::new(),
            inbox: VecDeque::new(),
            list: Vec::new(),
            listed: None,
            browsing: false,
            fetching: false,
            ring: Keyring::new(identity),
            keys_asked: None,
            keys_failed: false,
            passes: Passes::default(),
            awaited: HashSet::new(),
            expected: false,
            behind: 0,
            early_hellos: 0,
        }
    }

    // What the threads around it take and give.

    /// The port of the socket the datagrams go through.
    pub fn use_port(&mut self, port: u16) {
        self.port = port;
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Joins go through the relay even when a straight path exists: to try the relay.
    pub fn force_relay(&mut self, on: bool) {
        self.engine.force_relay = on;
    }

    pub fn next_send(&mut self) -> Option<(Vec<u8>, SocketAddrV4)> {
        self.out.pop_front()
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    /// Whether there is anything that cannot wait: a room, or the way to one.
    pub fn busy(&self) -> bool {
        !matches!(self.place, Place::Nowhere) || !self.farewells.is_empty()
    }

    pub fn done(&mut self, d: Done, now: Now) {
        self.engine.done(d, now.ms);
        self.after_engine(now);
    }

    /// Somebody is signed in on this computer: who, the service says when it can ([`Self::signed_in`]). `id`: of the player
    /// that this is known to be; "": not known.
    pub fn expects_somebody(&mut self, id: &str, now: Now) {
        if self.me.as_ref().is_some_and(|m| m.id != id) {
            // Another one: nothing of the last player's is theirs.
            self.signed_in(None, now);
        }
        self.expected = true;
    }

    /// Who the player is; None: nobody is signed in.
    pub fn signed_in(&mut self, who: Option<Player>, now: Now) {
        self.expected = false;
        let same = |a: &Player, b: &Player| a.id == b.id;
        let another = self.me.as_ref().zip(who.as_ref()).is_none_or(|(a, b)| !same(a, b));
        if another {
            self.passes.clear();
            if !matches!(self.place, Place::Nowhere) {
                let words = if who.is_some() { "Another player signed in." } else { "You signed out of Infinity." };
                self.end(code::SIGNED_OUT, words, now);
            }
        }
        self.me = who;
        if self.me.is_none() {
            // They were told to wait for an event.
            for server in self.awaited.drain() {
                let text = "Sign in to Infinity first.".into();
                self.events.push_back(Event::Pass { server, error: code::SIGNED_OUT, text });
            }
        } else if another {
            for server in &self.awaited {
                self.passes.get(server, now.at);
            }
        }
    }

    /// The places whose passes are to be fetched now.
    pub fn passes_due(&mut self, now: Now) -> Vec<String> {
        self.passes.due(now.at)
    }

    /// A pass came. Gives the account's id.
    pub fn pass(&mut self, place: &str, token: &str, now: Now) -> Option<String> {
        if let Some(me) = &self.me
            && let Some(of) = crate::token::account_of(token).filter(|of| *of != me.id)
        {
            // Asked for before another player signed in. Theirs is on its way.
            self.passes.later(place, now.at);
            return Some(of);
        }
        let (id, behind) = self.passes.put(place, token, now.at, now.unix)?;
        self.behind = behind;
        if self.awaited.remove(place) {
            self.events.push_back(Event::Pass { server: place.into(), error: code::OK, text: String::new() });
        }
        Some(id)
    }

    pub fn no_pass(&mut self, place: &str, error: i32, text: &str, retry: Duration, now: Now) {
        self.passes.fail(place, error, text, retry, now.at);
        if self.awaited.remove(place) {
            // Also when another player signed in meanwhile, and that pass is forgotten.
            let _ = self.passes.untold(place);
            self.events.push_back(Event::Pass { server: place.into(), error, text: text.into() });
        }
    }

    /// Tells the game once why there is no pass for this server.
    fn say_why(&mut self, place: &str) {
        if let Some((error, text)) = self.passes.untold(place) {
            self.events.push_back(Event::Pass { server: place.into(), error, text });
        }
    }

    /// Whether [`Self::passes_due`] or [`Self::keys_due`] would have something.
    pub fn waits_for_identity(&mut self, now: Now) -> bool {
        let keys = !matches!(self.place, Place::Nowhere) && (self.ring.is_empty() || self.ring.missed);
        let asked = self.keys_asked.is_some_and(|at| now.at.duration_since(at) < KEYS_AGAIN);
        (keys && !asked) || !self.passes.due(now.at).is_empty()
    }

    /// Whether the Identity service's keys are to be fetched now.
    pub fn keys_due(&mut self, now: Now) -> bool {
        let wanted = !matches!(self.place, Place::Nowhere) && (self.ring.is_empty() || self.ring.missed);
        let due = wanted && self.keys_asked.is_none_or(|at| now.at.duration_since(at) >= KEYS_AGAIN);
        if due {
            self.keys_asked = Some(now.at);
        }
        due
    }

    pub fn keys(&mut self, answer: Option<&Value>) {
        self.keys_failed = !answer.is_some_and(|a| self.ring.fill(a));
    }

    // What the game asks.

    pub fn browse(&mut self, now: Now) {
        self.browsing = true;
        if self.listed.is_some_and(|at| now.at.duration_since(at) < LIST_EVERY) && !self.fetching {
            self.browsing = false;
            self.events.push_back(Event::Listings { error: code::OK, text: String::new() });
        } else {
            self.fetch(now);
        }
    }

    fn fetch(&mut self, now: Now) {
        if !self.fetching {
            self.fetching = true;
            self.engine.rooms_refresh(&self.game);
            self.run_engine(now);
        }
    }

    /// The list, for the player: not their own room, and none that is hidden.
    pub fn listings(&self) -> Vec<&Listing> {
        let mine = match &self.place {
            Place::Host(h) => Some(h.key.public()),
            _ => None,
        };
        let shown = |l: &&Listing| match &l.kind {
            Kind::Room { key, hidden, .. } => !hidden && Some(*key) != mine,
            Kind::Server { .. } => true,
        };
        self.list.iter().filter(shown).collect()
    }

    /// The room in the list with this id or code, hidden or not.
    pub fn find(&self, id_or_code: &str) -> Option<&Listing> {
        find(&self.list, &listing::read_code(id_or_code).unwrap_or_else(|| id_or_code.trim().into()))
    }

    /// The address of the server in the list with this id.
    pub fn server(&self, id: &str) -> Option<String> {
        self.list.iter().find_map(|l| match &l.kind {
            Kind::Server { address, .. } if l.id == id => Some(address.clone()),
            _ => None,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// Opens a room, or changes the one that is open.
    pub fn host(&mut self, mut info: Info, now: Now) -> i32 {
        let Some(me) = self.me.clone() else { return code::SIGNED_OUT };
        info.name = crate::clean(&info.name, 48);
        if info.name.is_empty() {
            info.name = me.name.clone();
        }
        if info.max < 2 || info.max > PLAYERS || info.data.len() > listing::DATA {
            return code::ARGUMENT;
        }
        if let Place::Host(h) = &mut self.place {
            let Some(meta) = listing::meta(&h.key.public(), info.hidden, &info.data) else { return code::ARGUMENT };
            let renamed = (&info.name, info.max) != (&h.info.name, h.info.max);
            h.info = info;
            if renamed {
                // Beholder's client changes these two only by announcing anew; the room and its key stay.
                let (name, max) = (h.info.name.clone(), h.info.max);
                self.engine.host_start(&self.game, &name, &self.version, max, meta.clone(), self.port, now.ms);
            }
            self.engine.host_update(h.players(), Some(meta), now.ms);
            return code::OK;
        }
        self.leave_quietly(now);
        let key = RoomKey::default();
        let Some(meta) = listing::meta(&key.public(), info.hidden, &info.data) else { return code::ARGUMENT };
        self.engine.host_start(&self.game, &info.name, &self.version, info.max, meta, self.port, now.ms);
        // Asked for now, so that it is there when the first one comes in.
        self.passes.get(&audience(&key.public(), Side::Host), now.at);
        let code = listing::code(&key.public());
        self.log.line(&format!("opening room {code}"));
        let secret = line::random();
        self.met = Met { me: HOST, secret, all: BTreeMap::new() };
        self.place = Place::Host(Hosting {
            key,
            secret,
            code,
            info,
            id: String::new(),
            guests: BTreeMap::new(),
            next: HOST + 1,
            introduced: HashMap::new(),
            kicked: HashSet::new(),
            number: 1,
            told: false,
        });
        self.error = 0;
        self.room_event(code::OK, "");
        self.run_engine(now);
        code::OK
    }

    /// Joins the room with this id or code.
    pub fn join(&mut self, want: &str, now: Now) -> i32 {
        if self.me.is_none() {
            return code::SIGNED_OUT;
        }
        let want = listing::read_code(want).unwrap_or_else(|| want.trim().to_string());
        if want.is_empty() || want.len() > 63 || !want.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return code::ARGUMENT;
        }
        if let Place::Host(h) = &self.place
            && (h.code == want || h.id == want)
        {
            return code::ARGUMENT;
        }
        self.leave_quietly(now);
        self.error = 0;
        self.place =
            Place::Joining(Joining { want, since: now.at, room: None, key: [0; 32], step: Step::Looking(now.at) });
        self.room_event(code::OK, "");
        self.tick(now);
        code::OK
    }

    pub fn leave(&mut self, now: Now) {
        if !matches!(self.place, Place::Nowhere) {
            self.leave_quietly(now);
            self.error = 0;
            self.room_event(code::OK, "");
        }
    }

    pub fn room(&self) -> RoomNow {
        match &self.place {
            Place::Nowhere => RoomNow { error: self.error, ..RoomNow::default() },
            Place::Host(h) => RoomNow {
                stage: if h.id.is_empty() { Stage::Opening } else { Stage::Hosting },
                me: HOST,
                peers: h.crowd() - 1,
                id: h.id.clone(),
                code: h.code.clone(),
                name: h.info.name.clone(),
                error: 0,
            },
            Place::Joining(j) => RoomNow {
                stage: Stage::Joining,
                id: j.room.as_ref().map(|r| r.id.clone()).unwrap_or_default(),
                name: j.room.as_ref().map(|r| r.name.clone()).unwrap_or_default(),
                ..RoomNow::default()
            },
            Place::Inside(i) => RoomNow {
                stage: Stage::Joined,
                me: i.me,
                peers: i.others.len() as u32,
                id: i.room.id.clone(),
                code: listing::code(&i.key),
                name: i.room.name.clone(),
                error: 0,
            },
        }
    }

    /// The room as this player's friends and those they invite may know it.
    pub fn here(&self) -> Option<Here> {
        match &self.place {
            Place::Host(h) if !h.id.is_empty() => Some(Here {
                code: h.code.clone(),
                name: h.info.name.clone(),
                hidden: h.info.hidden,
                full: h.players() >= h.info.max,
            }),
            Place::Inside(i) => Some(Here {
                code: listing::code(&i.key),
                name: i.room.name.clone(),
                hidden: matches!(i.room.kind, Kind::Room { hidden: true, .. }),
                // Only the host knows how many there are by now.
                full: false,
            }),
            _ => None,
        }
    }

    /// The code of the room the player is in, or is on the way to: an id, when they chose it from the list.
    pub fn heading(&self) -> Option<String> {
        match &self.place {
            Place::Joining(j) => Some(j.want.clone()),
            _ => self.here().map(|h| h.code),
        }
    }

    /// The name and account of a player of this room, or of the last one, also when they left. None: nobody of that
    /// number. 0 is nobody's, and ours is not known here either.
    pub fn who_was(&self, peer: u32) -> Option<(&str, &str)> {
        self.met.all.get(&peer).map(|(name, id)| (name.as_str(), id.as_str()))
    }

    /// The names and accounts of all of them.
    pub fn all_who_were(&self) -> impl Iterator<Item = (&str, &str)> {
        self.met.all.values().map(|(name, id)| (name.as_str(), id.as_str()))
    }

    /// Our number in this room, or in the last one. 0: there was none.
    pub fn number(&self) -> u32 {
        self.met.me
    }

    /// What the network knows a match of this room by, or of the last one: only its players can make it. None: there
    /// was no room.
    pub fn match_id(&self, text: &str) -> Option<String> {
        let digest = Sha256::new().chain_update(b"infinity/match\n").chain_update(self.met.secret).chain_update(text);
        (self.met.me != 0).then(|| digest.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect())
    }

    /// The others in the room.
    pub fn peers(&self) -> Vec<Peer> {
        let at = |peer| stand_in(peer, self.port);
        match &self.place {
            Place::Host(h) => {
                let one = |(n, g): (&u32, &Guest)| Peer {
                    peer: *n,
                    name: g.player.name.clone(),
                    id: g.player.id.clone(),
                    relayed: g.relayed,
                    ping: g.ping,
                    address: at(*n),
                    platform: g.player.platform,
                };
                h.guests.iter().filter(|(_, g)| g.ready).map(one).collect()
            }
            Place::Inside(i) => {
                let one = |(n, o): (&u32, &Other)| Peer {
                    peer: *n,
                    name: o.name.clone(),
                    id: o.id.clone(),
                    relayed: i.relayed,
                    ping: i.ping,
                    address: at(*n),
                    platform: o.platform,
                };
                i.others.iter().map(one).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn kick(&mut self, peer: u32, now: Now) -> i32 {
        let Place::Host(h) = &mut self.place else { return code::ARGUMENT };
        let Some(g) = h.guests.get(&peer) else { return code::GONE };
        h.kicked.insert(g.player.id.clone());
        self.put_out(peer, Why::Kicked, "put out", now);
        code::OK
    }

    /// Whom the host put out may come in again: the one with this account, or all of them with none.
    pub fn let_back(&mut self, id: Option<&str>) -> i32 {
        let Place::Host(h) = &mut self.place else { return code::ARGUMENT };
        match id {
            None => h.kicked.clear(),
            Some(id) if h.kicked.remove(id) => {}
            Some(_) => return code::GONE,
        }
        code::OK
    }

    /// Ends the line to a player who left the game, and who may come back in. Only the host's game can.
    pub fn let_go(&mut self, peer: u32, now: Now) {
        self.put_out(peer, Why::Closed, "gone", now);
    }

    /// Sends the game's datagram to a player, or to everyone with 0.
    pub fn send(&mut self, to: u32, data: &[u8]) -> i32 {
        if data.len() > PACKET {
            return code::ARGUMENT;
        }
        match &mut self.place {
            Place::Host(h) => {
                let mut sent = to == 0;
                for (_, g) in h.guests.iter_mut().filter(|(n, g)| g.ready && (to == 0 || **n == to)) {
                    say(&mut self.out, &mut g.line, g.path, &game(HOST, data));
                    sent = true;
                }
                if sent { code::OK } else { code::GONE }
            }
            Place::Inside(i) if to == 0 || i.others.contains_key(&to) => {
                say(&mut self.out, &mut i.line, i.path, &game(to, data));
                code::OK
            }
            _ => code::GONE,
        }
    }

    pub fn receive(&mut self) -> Option<(u32, Vec<u8>)> {
        self.inbox.pop_front()
    }

    /// Keeps a datagram for the game to take.
    pub fn keep(&mut self, from: u32, data: Vec<u8>) {
        if self.inbox.len() >= INBOX {
            self.inbox.pop_front();
        }
        self.inbox.push_back((from, data));
    }

    pub fn server_pass(&mut self, address: &str, now: Now) -> Got {
        if self.me.is_none() && !self.expected {
            return Got::Failed(code::SIGNED_OUT, "Sign in to Infinity first.".into());
        }
        let got = self.passes.get(address, now.at);
        match got {
            Got::Wait => _ = self.awaited.insert(address.into()),
            Got::Failed(..) => self.say_why(address), // one that was renewed in vain, with nobody waiting for it
            Got::Pass(_) => {}
        }
        got
    }

    // Datagrams.

    /// A datagram that came to the socket.
    pub fn came(&mut self, data: &[u8], from: SocketAddrV4, now: Now) -> Came {
        if stands_for(from.ip().octets()).is_some() {
            // Somebody would like to be taken for a player of ours.
            return Came::Taken;
        }
        if engine::is_ours(data) {
            self.engine.on_packet(data, from, now.ms);
            self.after_engine(now);
            return Came::Taken;
        }
        if line::is_hello(data) {
            return if self.hello(data, from, now) { Came::Taken } else { Came::Theirs };
        }
        let Some(number) = line::line_of(data) else { return Came::Theirs };
        if let Some(f) = self.farewells.iter_mut().find(|f| f.line.mine == number) {
            if f.line.open(data, now.at).is_some() {
                let (why, path) = (f.why, f.path);
                say(&mut self.out, &mut f.line, path, &[OUT, why as u8]);
            }
            return Came::Taken;
        }
        if self.past.iter().any(|(n, _)| *n == number) {
            return Came::Taken;
        }
        match &mut self.place {
            Place::Host(h) => {
                let Some((&peer, g)) = h.guests.iter_mut().find(|(_, g)| g.line.mine == number) else {
                    return Came::Theirs;
                };
                let message = g.line.open(data, now.at);
                if message.is_some() {
                    // Its router may give it another address while it plays: the line, not the address, is who it is.
                    (g.path, g.heard) = (from, now.at);
                }
                if g.line.ended() {
                    self.gone(peer, "left", now);
                    return Came::Taken;
                }
                message.map_or(Came::Taken, |m| self.guest_said(peer, &m, now))
            }
            Place::Joining(j) => match &mut j.step {
                Step::Hello { path, hello: Some(hello), .. } if *path == from => {
                    match hello.answer(data) {
                        Some(Ok(line)) => self.answered(line, now),
                        Some(Err(why)) => self.end(refusal(why), why.words(), now),
                        None => {}
                    }
                    Came::Taken
                }
                Step::Proof { line, .. } if line.mine == number => {
                    let message = line.open(data, now.at);
                    if line.ended() {
                        self.end(code::GONE, "The host closed the room.", now);
                    } else if let Some(m) = message {
                        self.proving(m, now);
                    }
                    Came::Taken
                }
                _ => Came::Theirs,
            },
            Place::Inside(i) if i.line.mine == number => {
                let message = i.line.open(data, now.at);
                if i.line.ended() {
                    self.end(code::GONE, "The host closed the room.", now);
                    return Came::Taken;
                }
                if message.is_some() {
                    i.heard = now.at;
                }
                message.map_or(Came::Taken, |m| self.host_said(&m, now))
            }
            _ => Came::Theirs,
        }
    }

    /// A hello at our door. False: it is none of ours.
    fn hello(&mut self, data: &[u8], from: SocketAddrV4, now: Now) -> bool {
        let Place::Host(h) = &mut self.place else { return false };
        if let Some(g) = h.guests.values().find(|g| g.path == from && Some(g.number) == line::joiner_of(data)) {
            // It did not hear the welcome.
            self.out.push_back((g.welcome.clone(), from));
            return true;
        }
        let Some(&(_, relayed)) = h.introduced.get(&from) else {
            // It may be faster here than Beholder's word of it. Then it is ours, and it is said again in a moment. A
            // datagram of the game's may begin like one: only our room's key tells.
            self.early_hellos += 1;
            return self.early_hellos > EARLY_HELLOS || h.key.open(data).is_some();
        };
        let Some(opening) = h.key.open(data) else { return true };
        let unix = now.unix.saturating_add_signed(self.behind);
        let verdict = if opening.papers.build != self.build {
            Err(Refusal::OtherBuild)
        } else {
            match self.ring.check(&opening.papers.token, &audience(&h.key.public(), Side::Joiner), &self.game, unix) {
                // It says hello again in a moment, and the keys may be here by then.
                Err(Bad::UnknownKey) if !self.keys_failed => return true,
                Err(Bad::UnknownKey) => Err(Refusal::Busy),
                Err(Bad::OtherPlace) => Err(Refusal::OtherRoom),
                Err(Bad::Expired) => Err(Refusal::Expired),
                Err(Bad::Invalid) => Err(Refusal::NotSignedIn),
                Ok(p) if h.kicked.contains(&p.id) => Err(Refusal::Kicked),
                Ok(p) if self.me.as_ref().is_some_and(|m| m.id == p.id) => Err(Refusal::Yourself),
                Ok(p) => Ok(p),
            }
        };
        let player = match verdict {
            Ok(p) => p,
            Err(why) => return self.refuse(&opening, from, why),
        };
        // The same account again: the old line is one that broke, or on another computer.
        let old = h.guests.iter().find(|(_, g)| g.player.id == player.id).map(|(n, _)| *n);
        if let Some(old) = old {
            self.put_out(old, Why::Again, "joined again", now);
        }
        let Place::Host(h) = &mut self.place else { return true };
        // Those still on their way in have a place too.
        if h.info.players.max(1 + h.guests.len() as u32) >= h.info.max {
            return self.refuse(&opening, from, Refusal::Full);
        }
        if h.next > u32::from(u16::MAX) {
            return self.refuse(&opening, from, Refusal::Crowded);
        }
        let (line, welcome) = opening.accept();
        self.out.push_back((welcome.clone(), from));
        h.introduced.remove(&from);
        let peer = h.next;
        h.next += 1;
        let number = opening.joiner;
        h.guests.insert(
            peer,
            Guest { path: from, relayed, number, line, welcome, player, heard: now.at, ping: 0, ready: false, has: 0 },
        );
        true
    }

    fn refuse(&mut self, opening: &line::Opening, to: SocketAddrV4, why: Refusal) -> bool {
        self.log.line(&format!("a player was not let in: {why:?}"));
        self.out.push_back((opening.refuse(why), to));
        true
    }

    fn guest_said(&mut self, peer: u32, message: &[u8], now: Now) -> Came {
        let Place::Host(h) = &mut self.place else { return Came::Taken };
        let mut r = Reader(message);
        match r.byte() {
            Some(GAME) => {
                let Some(to) = r.short() else { return Came::Taken };
                let data = r.0;
                if !h.guests.get(&peer).is_some_and(|g| g.ready) || data.len() > PACKET {
                    return Came::Taken;
                }
                for (_, g) in h.guests.iter_mut().filter(|(n, g)| g.ready && **n != peer && (to == 0 || **n == to)) {
                    say(&mut self.out, &mut g.line, g.path, &game(peer, data));
                }
                if to == 0 || to == HOST { Came::Game(peer, data.to_vec()) } else { Came::Taken }
            }
            Some(PING) => {
                let (Some(stamp), Some(has)) = (r.long(), r.long()) else { return Came::Taken };
                let Some(g) = h.guests.get_mut(&peer) else { return Came::Taken };
                say(&mut self.out, &mut g.line, g.path, &[&[PONG], &stamp.to_be_bytes()[..]].concat());
                g.has = has;
                if !g.ready {
                    g.ready = true;
                    let name = g.player.name.clone();
                    self.met.all.insert(peer, (name.clone(), g.player.id.clone()));
                    let how = if g.relayed { " through the relay" } else { "" };
                    self.log.line(&format!("{name} is in the room{how}"));
                    self.events.push_back(Event::Joined { peer, name });
                    self.crowd_changed(now);
                } else if has != h.number {
                    self.tell_players(peer, now);
                }
                // Our own measure of the way there and back.
                self.ping_guest(peer, now);
                Came::Taken
            }
            Some(PONG) => {
                if let (Some(stamp), Some(g)) = (r.long(), h.guests.get_mut(&peer)) {
                    g.ping = (now.ms as u32).wrapping_sub(stamp).min(9999);
                }
                Came::Taken
            }
            _ => Came::Taken,
        }
    }

    fn ping_guest(&mut self, peer: u32, now: Now) {
        let Place::Host(h) = &mut self.place else { return };
        let Some(g) = h.guests.get_mut(&peer) else { return };
        let ping = [&[PING], &(now.ms as u32).to_be_bytes()[..], &h.number.to_be_bytes()].concat();
        say(&mut self.out, &mut g.line, g.path, &ping);
    }

    /// Tells a joiner who is here, with our own pass when it has not seen it.
    fn tell_players(&mut self, peer: u32, now: Now) {
        let (Place::Host(h), Some(me)) = (&mut self.place, &self.me) else { return };
        let mut pass = String::new();
        if h.guests.get(&peer).is_some_and(|g| g.has == 0) {
            match self.passes.get(&audience(&h.key.public(), Side::Host), now.at) {
                Got::Pass(p) => pass = p,
                // It asks again in a moment.
                _ => return,
            }
        }
        let message = h.players_are(peer, me, &pass);
        if let Some(g) = h.guests.get_mut(&peer) {
            say(&mut self.out, &mut g.line, g.path, &message);
        }
    }

    /// Somebody came or went: everybody hears it, and the list.
    fn crowd_changed(&mut self, now: Now) {
        let Place::Host(h) = &mut self.place else { return };
        h.number += 1;
        self.engine.host_update(h.players(), None, now.ms);
        let all: Vec<u32> = h.guests.iter().filter(|(_, g)| g.ready).map(|(n, _)| *n).collect();
        for peer in all {
            self.tell_players(peer, now);
        }
    }

    /// Ends a guest's line, and tells it why.
    fn put_out(&mut self, peer: u32, why: Why, text: &str, now: Now) {
        let Place::Host(h) = &mut self.place else { return };
        let Some(g) = h.guests.remove(&peer) else { return };
        self.farewell(g.line, g.path, why, now);
        if g.ready {
            self.left(peer, g.player.name, text, now);
        }
    }

    /// Says a line is over. It may get lost: said three times, and again to whoever still speaks.
    fn farewell(&mut self, mut line: Line, path: SocketAddrV4, why: Why, now: Now) {
        for _ in 0..3 {
            say(&mut self.out, &mut line, path, &[OUT, why as u8]);
        }
        self.ended(line.mine, now);
        self.farewells.push(Farewell { line, path, why, until: now.at + FAREWELL });
    }

    /// A line is over. What is still on its way on it, a goodbye said again for one, must not reach the game.
    fn ended(&mut self, number: u32, now: Now) {
        if self.past.len() >= PASTS {
            self.past.pop_front();
        }
        self.past.push_back((number, now.at + PAST));
    }

    /// A guest is not there any more.
    fn gone(&mut self, peer: u32, text: &str, now: Now) {
        let Place::Host(h) = &mut self.place else { return };
        let Some(g) = h.guests.remove(&peer) else { return };
        self.ended(g.line.mine, now);
        if g.ready {
            self.left(peer, g.player.name, text, now);
        }
    }

    fn left(&mut self, peer: u32, name: String, text: &str, now: Now) {
        self.log.line(&format!("{name} is not in the room any more: {text}"));
        self.events.push_back(Event::Left { peer, name, text: text.into() });
        self.crowd_changed(now);
    }

    // The joiner's side.

    fn answered(&mut self, line: Line, now: Now) {
        let Place::Joining(j) = &mut self.place else { return };
        let Step::Hello { path, relayed, .. } = j.step else { return };
        let (line, until) = (Box::new(line), now.at + PATIENCE);
        j.step = Step::Proof { line, path, relayed, until, next: now.at, early: Vec::new() };
        self.tick_join(now);
    }

    /// A message on our line, while the host has yet to prove who it is.
    fn proving(&mut self, message: Vec<u8>, now: Now) {
        let Place::Joining(j) = &mut self.place else { return };
        let Step::Proof { early, .. } = &mut j.step else { return };
        match message.first() {
            Some(&GAME) if early.len() < EARLY => return early.push(message),
            Some(&OUT) => {
                let (e, words) = message.get(1).and_then(|b| Why::read(*b)).unwrap_or(Why::Closed).words();
                return self.end(e, words, now);
            }
            Some(&PLAYERS_ARE) => {}
            _ => return,
        }
        let Some(p) = read_players(&message[1..]).filter(|p| !p.pass.is_empty()) else { return };
        let unix = now.unix.saturating_add_signed(self.behind);
        let host = match self.ring.check(&p.pass, &audience(&j.key, Side::Host), &self.game, unix) {
            Ok(host) => host,
            // Our ping asks for it again, and the keys may be here by then.
            Err(Bad::UnknownKey) => return,
            Err(why) => {
                self.log.line(&format!("the host's pass is not good: {why:?}"));
                return self.end(code::REFUSED, "The host of that room could not prove who they are.", now);
            }
        };
        let Place::Joining(j) = std::mem::replace(&mut self.place, Place::Nowhere) else { return };
        let (Step::Proof { line, path, relayed, early, .. }, Some(room)) = (j.step, j.room) else { return };
        let how = if relayed { " through the relay" } else { "" };
        self.log.line(&format!("in {}'s room{how}", host.name));
        let mut others = p.all;
        others.remove(&p.me);
        others.insert(HOST, Other { name: host.name, id: host.id, platform: host.platform });
        let all = others.iter().map(|(n, o)| (*n, (o.name.clone(), o.id.clone()))).collect();
        self.met = Met { me: p.me, secret: p.secret, all };
        // The game hears of the room before it hears of the players in it.
        self.room_event(code::OK, "");
        for (peer, o) in &others {
            self.events.push_back(Event::Joined { peer: *peer, name: o.name.clone() });
        }
        self.place = Place::Inside(Inside {
            room,
            key: j.key,
            path,
            relayed,
            line: *line,
            heard: now.at,
            pinged: now.at,
            ping: 0,
            me: p.me,
            number: p.number,
            others,
        });
        self.ping_host(now);
        for m in early {
            if let Came::Game(from, data) = self.host_said(&m, now) {
                self.keep(from, data);
            }
        }
    }

    fn ping_host(&mut self, now: Now) {
        let Place::Inside(i) = &mut self.place else { return };
        i.pinged = now.at;
        let ping = [&[PING], &(now.ms as u32).to_be_bytes()[..], &i.number.to_be_bytes()].concat();
        say(&mut self.out, &mut i.line, i.path, &ping);
    }

    fn host_said(&mut self, message: &[u8], now: Now) -> Came {
        let Place::Inside(i) = &mut self.place else { return Came::Taken };
        let mut r = Reader(message);
        match r.byte() {
            Some(GAME) => {
                let Some(from) = r.short().filter(|n| i.others.contains_key(n)) else { return Came::Taken };
                if r.0.len() <= PACKET { Came::Game(from, r.0.to_vec()) } else { Came::Taken }
            }
            Some(PING) => {
                if let Some(stamp) = r.long() {
                    say(&mut self.out, &mut i.line, i.path, &[&[PONG], &stamp.to_be_bytes()[..]].concat());
                }
                Came::Taken
            }
            Some(PONG) => {
                if let Some(stamp) = r.long() {
                    i.ping = (now.ms as u32).wrapping_sub(stamp).min(9999);
                }
                Came::Taken
            }
            Some(PLAYERS_ARE) => {
                if let Some(mut p) = read_players(r.0).filter(|p| p.number > i.number) {
                    i.number = p.number;
                    p.all.remove(&i.me);
                    // Who the host is was proven, and does not change.
                    p.all.remove(&HOST);
                    let left: Vec<u32> =
                        i.others.keys().filter(|n| **n != HOST && !p.all.contains_key(n)).copied().collect();
                    for peer in left {
                        let name = i.others.remove(&peer).map(|o| o.name).unwrap_or_default();
                        self.events.push_back(Event::Left { peer, name, text: "left".into() });
                    }
                    for (peer, o) in p.all {
                        if let Entry::Vacant(place) = i.others.entry(peer) {
                            self.events.push_back(Event::Joined { peer, name: o.name.clone() });
                            self.met.all.insert(peer, (o.name.clone(), o.id.clone()));
                            place.insert(o);
                        }
                    }
                }
                Came::Taken
            }
            Some(OUT) => {
                let (e, words) = r.byte().and_then(Why::read).unwrap_or(Why::Closed).words();
                self.end(e, words, now);
                Came::Taken
            }
            _ => Came::Taken,
        }
    }

    // Time.

    pub fn tick(&mut self, now: Now) {
        self.early_hellos = 0;
        self.farewells.retain(|f| now.at < f.until);
        self.past.retain(|(_, until)| now.at < *until);
        if let Place::Host(h) = &mut self.place {
            h.introduced.retain(|_, (since, _)| now.at.duration_since(*since) < INTRODUCED);
            // Kept fresh, for whoever comes next.
            self.passes.get(&audience(&h.key.public(), Side::Host), now.at);
            let silent = |g: &Guest| now.at.duration_since(g.heard) > if g.ready { QUIET } else { SILENT };
            let lost: Vec<u32> = h.guests.iter().filter(|(_, g)| silent(g)).map(|(n, _)| *n).collect();
            for peer in lost {
                self.gone(peer, "lost the connection", now);
            }
        }
        if let Place::Inside(i) = &self.place {
            if now.at.duration_since(i.heard) > QUIET {
                self.end(code::UNREACHABLE, "The connection to the host was lost.", now);
            } else if now.at.duration_since(i.pinged) >= PING_EVERY {
                self.ping_host(now);
            }
        }
        self.tick_join(now);
        self.run_engine(now);
    }

    fn tick_join(&mut self, now: Now) {
        let Place::Joining(j) = &mut self.place else { return };
        match &mut j.step {
            Step::Looking(next) => {
                if now.at < *next || self.fetching {
                    return;
                }
                *next = now.at + LOOK_AGAIN;
                self.fetch(now);
            }
            Step::Path => {
                // Asked for early: it is there when the path is.
                self.passes.get(&audience(&j.key, Side::Joiner), now.at);
            }
            Step::Hello { path, hello, until, next, .. } => {
                if now.at > *until {
                    return self.end(code::UNREACHABLE, "The host does not answer.", now);
                }
                if hello.is_none() {
                    match self.passes.get(&audience(&j.key, Side::Joiner), now.at) {
                        Got::Wait => return,
                        Got::Failed(e, words) => return self.end(e, &words, now),
                        Got::Pass(token) => {
                            *hello = Hello::new(&j.key, &Papers { build: self.build, token });
                            // The host is given its time from the first hello on.
                            *until = now.at + PATIENCE;
                        }
                    }
                }
                if let Some(h) = hello
                    && now.at >= *next
                {
                    *next = now.at + HELLO_AGAIN;
                    self.out.push_back((h.bytes().to_vec(), *path));
                }
            }
            Step::Proof { line, path, until, next, .. } => {
                if now.at > *until {
                    return self.end(code::REFUSED, "The host of that room could not prove who they are.", now);
                }
                if now.at >= *next {
                    *next = now.at + HELLO_AGAIN;
                    let ping = [&[PING], &(now.ms as u32).to_be_bytes()[..], &[0; 4]].concat();
                    say(&mut self.out, line, *path, &ping);
                }
            }
        }
    }

    /// The list came, or did not: a joiner may find its room in it.
    fn look(&mut self, failed: Option<&str>, now: Now) {
        let Place::Joining(j) = &mut self.place else { return };
        let Step::Looking(_) = j.step else { return };
        let found = if failed.is_none() { find(&self.list, &j.want).cloned() } else { None };
        let Some(room) = found else {
            let (e, words) = beholder_says(failed.unwrap_or("NOT_FOUND"));
            // A room just opened, or a network that is just away, may be there in a moment. A clear no will not change.
            let hope = matches!(e, code::OFFLINE | code::GONE);
            if !hope || now.at.duration_since(j.since) > LOOK_FOR {
                self.end(e, &words, now);
            }
            return;
        };
        if room.version != self.version {
            return self.end(code::VERSION, "The host plays another version of the game.", now);
        }
        let Kind::Room { key, .. } = room.kind else { return };
        let name = self.me.as_ref().map(|m| m.name.clone()).unwrap_or_default();
        self.engine.join_start(&self.game, &room.id, &self.version, &name, self.port, now.ms);
        (j.key, j.room, j.step) = (key, Some(room), Step::Path);
        self.passes.get(&audience(&key, Side::Joiner), now.at);
    }

    fn run_engine(&mut self, now: Now) {
        let jobs = self.engine.tick(now.ms, now.unix);
        self.jobs.extend(jobs);
        self.after_engine(now);
    }

    /// What Beholder's client wants sent, and what it has to say.
    fn after_engine(&mut self, now: Now) {
        while let Some(p) = self.engine.next_send() {
            self.out.push_back(p);
        }
        while let Some(e) = self.engine.next_event() {
            self.beholder(e, now);
        }
    }

    fn beholder(&mut self, e: engine::Event, now: Now) {
        use engine::Event as E;
        match (e, &mut self.place) {
            (E::Hosting { room_id, .. }, Place::Host(h)) => {
                h.told = false;
                if h.id != room_id {
                    self.log.line(&format!("room {} is open", h.code));
                    h.id = room_id;
                    self.room_event(code::OK, "");
                }
            }
            (E::HostError(what), Place::Host(h)) => {
                self.log.line(&format!("the room's listing: {}", crate::clean(&what, 200)));
                // It is tried again by itself. The game hears of it once, and only of what matters to it.
                if !what.starts_with("no STUN") && !h.told {
                    h.told = true;
                    let (e, words) = beholder_says(&what);
                    self.room_event(e, &words);
                }
            }
            (E::PeerIncoming { addr, relay, .. }, Place::Host(h)) => {
                if h.introduced.len() < DOOR || h.introduced.contains_key(&addr) {
                    h.introduced.insert(addr, (now.at, relay));
                }
            }
            (E::JoinReady { addr, relay }, Place::Joining(j)) if matches!(j.step, Step::Path) => {
                let until = now.at + PATIENCE;
                j.step = Step::Hello { path: addr, relayed: relay, hello: None, until, next: now.at };
                self.tick_join(now);
            }
            (E::JoinFailed(what), Place::Joining(j)) if matches!(j.step, Step::Path) => {
                self.log.line(&format!("no path to the host: {}", crate::clean(&what, 200)));
                let (e, words) = beholder_says(&what);
                self.end(e, &words, now);
            }
            (E::RoomsUpdated, _) => {
                self.fetching = false;
                self.listed = Some(now.at);
                self.list = listing::read(&serde_json::from_str(&self.engine.rooms_json).unwrap_or_default());
                if std::mem::take(&mut self.browsing) {
                    self.events.push_back(Event::Listings { error: code::OK, text: String::new() });
                }
                self.look(None, now);
            }
            (E::RoomsFailed(what), _) => {
                self.fetching = false;
                if std::mem::take(&mut self.browsing) {
                    let (error, text) = beholder_says(&what);
                    self.events.push_back(Event::Listings { error, text });
                }
                self.look(Some(&what), now);
            }
            _ => {}
        }
    }

    // The end of a room.

    fn room_event(&mut self, error: i32, text: &str) {
        self.events.push_back(Event::Room { error, text: text.into() });
    }

    /// The room is over for us, and the game hears why.
    fn end(&mut self, error: i32, words: &str, now: Now) {
        self.log.line(&format!("not in a room any more: {words}"));
        self.leave_quietly(now);
        self.error = error;
        self.room_event(error, words);
    }

    /// Leaves whatever there is, with a word to the others.
    fn leave_quietly(&mut self, now: Now) {
        match std::mem::replace(&mut self.place, Place::Nowhere) {
            Place::Nowhere => return,
            Place::Host(h) => {
                self.engine.host_stop();
                for g in h.guests.into_values() {
                    self.farewell(g.line, g.path, Why::Closed, now);
                }
            }
            Place::Joining(j) => {
                self.engine.join_cancel();
                match j.step {
                    Step::Proof { mut line, path, .. } => {
                        self.out.push_back((line.end(), path));
                        self.ended(line.mine, now);
                    }
                    Step::Hello { hello: Some(h), .. } => self.ended(h.number(), now),
                    _ => {}
                }
            }
            Place::Inside(mut i) => {
                for _ in 0..3 {
                    self.out.push_back((i.line.end(), i.path));
                }
                self.ended(i.line.mine, now);
            }
        }
        self.inbox.clear();
        self.run_engine(now);
    }
}

#[cfg(test)]
mod tests;
