// SPDX-License-Identifier: MIT
//! Infinity as a `netplay.h` provider: one plugin for every game that has that header.
//!
//! The game knows rooms by addresses. Each room it finds gets one of our own making, and its first datagram there is its
//! way in: the room is joined, and what the game sends meanwhile waits. From then on the host is that address to it, and
//! the players in a room of its own are addresses too ([`infinity::rooms::stand_in`]).
//!
//! The game is called from [`Provider::tick`] alone, and never while the state is locked, so it may call back in. Only
//! its `send` is called from everywhere: it goes to the game's socket and no further.

pub mod abi;
mod browser;

use abi::*;
use infinity::rooms::{Came, Event, HOST, Info, PLAYERS, Rooms, Stage, stand_in, stands_for};
use infinity::run::{Infinity, Settings, Sign, Told};
use infinity::scores::{self, LINES, Line, ROWS, Which, board_ok};
use infinity::token::Got;
use infinity::{Log, code, listing};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::net::SocketAddrV4;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The addresses of rooms that were found begin here. Players in a room have numbers below it.
const FOUND: u32 = 1 << 16;
/// Their port, which means nothing: an address is told before the game has its own, and must stay as it is.
const PORT: u16 = 7000;
/// Datagrams of the game's kept while the way into a room is made.
const WAITING: usize = 64;
/// A game that sent its host nothing for this long is not in the room any more.
const SILENT: Duration = Duration::from_secs(120);
/// One the game is done with hears its last words: until it said nothing to them for this long.
const LAST_WORDS: Duration = Duration::from_secs(1);
/// A game that talks to them for longer than this is not done with them.
const TALKS_ON: Duration = Duration::from_secs(5);

/// Questions for leaderboards that wait for their turn.
const QUESTIONS: usize = 32;

/// The game's table, as it gave it.
struct Game(NetplayGame);
// SAFETY: the header lets a provider call the game from any thread.
unsafe impl Send for Game {}
// SAFETY: as above.
unsafe impl Sync for Game {}

/// A room somebody else keeps, as the game is told of it.
struct Shown {
    number: u32,
    name: String,
    players: u32,
    max: u32,
    data: Vec<u8>,
}

/// What the game is to hear, once nothing is locked.
enum Tell {
    Player,
    Found(u32, Vec<Shown>),
    JoinRoom(Shown),
    JoinFailed(u32, u32),
    JoinServer(String),
    /// None: they could not be had.
    Scores(u32, Option<(Vec<scores::Row>, u32)>),
    Counted(String, bool),
}

/// The game wants rows of a leaderboard. They are asked for one after the other.
struct Question {
    request: u32,
    board: String,
    which: Which,
    first: u32,
    count: u32,
    asked: bool,
}

/// The game is done with somebody: a player who left, or a room.
struct Parting {
    since: Instant,
    /// When the game last sent them something.
    spoke: Instant,
    /// There is no way back: they were put out, or the room is closed.
    for_good: bool,
}

impl Parting {
    fn new(for_good: bool) -> Parting {
        Parting { since: Instant::now(), spoke: Instant::now(), for_good }
    }

    /// Whether it is over. None: not yet.
    fn over(&self) -> Option<bool> {
        let quiet = self.spoke.elapsed() >= LAST_WORDS;
        (quiet || self.since.elapsed() >= TALKS_ON).then_some(quiet || self.for_good)
    }
}

/// Somebody else's room, which the game is in or on its way into.
struct Inside {
    number: u32,
    joined: bool,
    waiting: Vec<Vec<u8>>,
    /// When the game last sent something there.
    spoke: Instant,
    parting: Option<Parting>,
}

/// A sign-in the game asked for: a page in the browser, since nothing here is shown in the game.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SignIn {
    Asked,
    Opened,
    Named,
}

#[derive(Default)]
struct State {
    /// None once it was stopped.
    inf: Option<Arc<Infinity>>,
    /// The game has its socket, and said so.
    started: bool,
    /// The searches the list is awaited for.
    searches: Vec<u32>,
    /// The rooms found so far, by number: their ids. And the other way round.
    rooms: HashMap<u32, String>,
    numbers: HashMap<String, u32>,
    inside: Option<Inside>,
    /// The room of somebody else's that ended last, unless the game left it and fell silent.
    ended: Option<(u32, Parting)>,
    /// The game's own room, as it last told of it; whether it was closed; and the players who left it.
    hosting: Option<Info>,
    closing: Option<Parting>,
    leaving: HashMap<u32, Parting>,
    /// What the player chose outside the game: the room, until the list came; the server.
    chosen: Option<String>,
    server: Option<String>,
    /// The player asked for a sign-in, and this is what became of it.
    signing_in: Option<SignIn>,
    questions: VecDeque<Question>,
    /// Said by `outbound`, for the next tick.
    later: Vec<Tell>,
}

impl State {
    fn number(&mut self, id: &str) -> u32 {
        if let Some(n) = self.numbers.get(id) {
            return *n;
        }
        let n = FOUND + self.rooms.len() as u32;
        self.rooms.insert(n, id.into());
        self.numbers.insert(id.into(), n);
        n
    }

    /// The game is in no room of somebody else's any more. What it still says to the last one is no way back in.
    fn left_behind(&mut self) {
        if let Some(i) = self.inside.take() {
            self.ended = Some((i.number, Parting::new(true)));
        }
    }

    fn show(&mut self, l: &listing::Listing) -> Shown {
        let data = match &l.kind {
            listing::Kind::Room { data, .. } => data.clone(),
            listing::Kind::Server { .. } => Vec::new(),
        };
        Shown { number: self.number(&l.id), name: l.name.clone(), players: l.players, max: l.max, data }
    }
}

pub struct Provider {
    game: Game,
    log: Log,
    browser: fn(&str),
    state: Mutex<State>,
}

fn why(error: i32) -> u32 {
    match error {
        code::REFUSED | code::SIGNED_OUT => REFUSED,
        code::FULL => FULL,
        code::VERSION => OTHER_VERSION,
        code::GONE | code::OK => GONE,
        _ => UNREACHABLE,
    }
}

fn address(a: SocketAddrV4) -> NetplayAddress {
    NetplayAddress { ip: a.ip().octets(), port: a.port(), zero: 0 }
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

/// Hands the game's rooms to `f`, which must not keep them.
fn as_rooms(all: &[Shown], f: impl FnOnce(&[NetplayRoom])) {
    let names: Vec<CString> = all.iter().map(|r| c(&r.name)).collect();
    let one = |(r, name): (&Shown, &CString)| NetplayRoom {
        size: size_of::<NetplayRoom>() as u32,
        players: r.players,
        max_players: r.max,
        hidden: 0,
        name: name.as_ptr(),
        data: r.data.as_ptr(),
        data_size: r.data.len() as u32,
        host: address(stand_in(r.number, PORT)),
    };
    f(&all.iter().zip(&names).map(one).collect::<Vec<_>>());
}

/// The same for the rows of a leaderboard.
fn as_scores(all: &[scores::Row], f: impl FnOnce(&[NetplayScore])) {
    let one = |r: &scores::Row| {
        let mut s = NetplayScore {
            size: size_of::<NetplayScore>() as u32,
            place: r.place,
            score: r.line.score,
            also: r.line.also,
            when: r.when,
            name: [0; 48],
            id: [0; 64],
            info: [0; 64],
            info_size: r.line.info.len() as u32,
            me: r.me.into(),
        };
        put(&mut s.name, &r.line.name);
        s.info[..r.line.info.len()].copy_from_slice(&r.line.info);
        s
    };
    f(&all.iter().map(one).collect::<Vec<_>>());
}

impl Provider {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn infinity(&self) -> Option<Arc<Infinity>> {
        self.lock().inf.clone()
    }

    /// Sends what Infinity has to send, from the game's socket.
    fn flush(&self, inf: &Infinity) {
        let g = &self.game.0;
        let Some(send) = g.send else { return };
        while let Some((d, to)) = inf.next() {
            // SAFETY: the game's function, with bytes that live until it returns.
            unsafe { send(g.ctx, d.as_ptr(), d.len() as u32, address(to)) };
        }
    }

    fn tell(&self, all: Vec<Tell>) {
        let g = &self.game.0;
        for t in all {
            // SAFETY: the game's functions, with what lives until they return.
            unsafe {
                match t {
                    Tell::Player => g.player_changed.iter().for_each(|f| f(g.ctx)),
                    Tell::Found(request, rooms) => as_rooms(&rooms, |r| {
                        g.rooms_found.iter().for_each(|f| f(g.ctx, request, r.as_ptr(), r.len() as u32));
                    }),
                    Tell::JoinRoom(room) => {
                        as_rooms(&[room], |r| g.join_room.iter().for_each(|f| f(g.ctx, r.as_ptr())));
                    }
                    Tell::JoinFailed(number, why) => {
                        g.join_failed.iter().for_each(|f| f(g.ctx, address(stand_in(number, PORT)), why));
                    }
                    Tell::JoinServer(at) => {
                        let at = c(&at);
                        g.join_server.iter().for_each(|f| f(g.ctx, at.as_ptr()));
                    }
                    Tell::Counted(board, counts) => {
                        let board = c(&board);
                        g.counted.iter().for_each(|f| f(g.ctx, board.as_ptr(), counts.into()));
                    }
                    Tell::Scores(request, None) => {
                        g.scores_found.iter().for_each(|f| f(g.ctx, request, std::ptr::null(), 0, 0));
                    }
                    Tell::Scores(request, Some((rows, total))) => {
                        as_scores(&rows, |r| {
                            g.scores_found.iter().for_each(|f| f(g.ctx, request, r.as_ptr(), r.len() as u32, total));
                        });
                    }
                }
            }
        }
    }

    pub fn start(&self, port: u16) {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone() else { return };
        if port != 0 && inf.use_socket(port) == code::OK {
            s.started = true;
        }
    }

    pub fn stop(&self) {
        let inf = std::mem::take(&mut *self.lock()).inf;
        if let Some(inf) = inf {
            inf.with(|r, now| r.leave(now));
            // The goodbyes are the game's to send: its socket is still there.
            self.flush(&inf);
        }
    }

    pub fn tick(&self) {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone() else { return };
        let mut tell = std::mem::take(&mut s.later);
        while let Some(told) = inf.poll() {
            match told {
                Told::Account => {
                    tell.push(Tell::Player);
                    self.signing_in(&mut s, &inf);
                    self.open_room(&mut s, &inf);
                    if inf.me().sign != Sign::In {
                        tell.extend(std::mem::take(&mut s.searches).into_iter().map(|r| Tell::Found(r, Vec::new())));
                    } else if !s.searches.is_empty() {
                        inf.with(|r, now| r.browse(now));
                    }
                }
                Told::Play(at) if at.contains("://") => {
                    s.server = Some(at.clone());
                    tell.push(Tell::JoinServer(at));
                }
                Told::Play(room) => {
                    self.log.line(&format!("to room {room}, which the player chose outside the game"));
                    s.chosen = Some(room);
                    inf.with(|r, now| r.browse(now));
                }
                Told::Room(Event::Listings { error, text }) => {
                    if error != code::OK {
                        self.log.line(&format!("the rooms could not be had: {text}"));
                    }
                    inf.with(|r, _| self.listed(&mut s, r, error == code::OK, &mut tell));
                }
                Told::Room(Event::Room { .. }) => {
                    let room = inf.with(|r, _| r.room());
                    self.moved(&mut s, &inf, room.stage, room.error, &mut tell);
                }
                Told::Scores(scores::Heard::Rows { error, text, .. }) => {
                    if error != code::OK {
                        self.log.line(&format!("the leaderboard could not be had: {text}"));
                    }
                    if let Some(q) = s.questions.pop_front_if(|q| q.asked) {
                        tell.push(Tell::Scores(q.request, (error == code::OK).then(|| inf.scores())));
                    }
                }
                Told::Scores(scores::Heard::Counted { board, error, text }) => {
                    if error != code::OK {
                        self.log.line(&format!("the result does not count on the leaderboard {board}: {text}"));
                    }
                    tell.push(Tell::Counted(board, error == code::OK));
                }
                // The game sees who comes and goes in its own protocol, and asks for a pass again.
                Told::Room(Event::Joined { .. } | Event::Left { .. } | Event::Pass { .. }) | Told::Social(_) => {}
            }
        }
        self.part(&mut s, &inf);
        self.ask_scores(&mut s, &inf, &mut tell);

        drop(s);
        self.tell(tell);
        self.flush(&inf);
    }

    fn ask_scores(&self, s: &mut State, inf: &Infinity, tell: &mut Vec<Tell>) {
        while let Some(q) = s.questions.front_mut().filter(|q| !q.asked && inf.looked()) {
            q.asked = inf.scores_ask(&q.board, q.which, q.first, q.count) == code::WAIT;
            if !q.asked {
                tell.push(Tell::Scores(q.request, None));
                s.questions.pop_front();
            }
        }
    }

    /// False: there is nothing to ask, and no answer comes.
    pub fn scores(&self, request: u32, board: &str, which: Which, first: u32, count: u32) -> bool {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone() else { return false };
        let may = !inf.looked() || inf.me().sign == Sign::In;
        if !may || !board_ok(board) || !(1..=ROWS).contains(&count) || s.questions.len() >= QUESTIONS {
            return false;
        }
        s.questions.push_back(Question { request, board: board.into(), which, first, count, asked: false });
        true
    }

    pub fn report(&self, board: &str, the_match: Option<&str>, lines: Vec<Line>) {
        let Some(inf) = self.infinity() else { return };
        let why = match inf.report(board, the_match, lines) {
            code::OK | code::WAIT => return,
            code::SIGNED_OUT => "nobody is signed in to Infinity",
            code::GONE => "the game was in no room of Infinity's",
            code::REFUSED => "too many results wait already",
            _ => "the game reported something Infinity cannot carry",
        };
        self.log.line(&format!("the result does not go to the leaderboard {board}: {why}"));
        self.lock().later.push(Tell::Counted(board.into(), false));
    }

    /// The next step of a sign-in the game asked for.
    fn signing_in(&self, s: &mut State, inf: &Infinity) {
        let Some(step) = s.signing_in else { return };
        let me = inf.me();
        s.signing_in = match (me.sign, step) {
            (Sign::Open, SignIn::Asked) => {
                (self.browser)(&me.url);
                Some(SignIn::Opened)
            }
            // There is nowhere to ask for another name: a new player begins with the one that is free.
            (Sign::Choose, SignIn::Asked | SignIn::Opened) if !me.name.is_empty() => {
                inf.sign_in_name(&me.name);
                Some(SignIn::Named)
            }
            (Sign::Open | Sign::Choose, step) => Some(step),
            (Sign::Out, SignIn::Asked) if me.message.is_empty() => Some(step),
            _ => {
                if !me.message.is_empty() {
                    self.log.line(&format!("the sign-in did not work: {}", me.message));
                }
                None
            }
        };
    }

    /// Whether something is shown: a page to sign in. Friends are the Launcher's to show.
    pub fn open_page(&self, page: &str) -> bool {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone().filter(|_| page == "account") else { return false };
        let me = inf.me();
        match me.sign {
            Sign::In => return false,
            Sign::Open => (self.browser)(&me.url),
            _ => {
                s.signing_in = Some(SignIn::Asked);
                inf.sign_in();
            }
        }
        true
    }

    pub fn playing_on(&self, address: Option<&str>) {
        if let Some(inf) = self.infinity() {
            inf.playing_on(address);
        }
    }

    /// Ends what the game is done with, once its last words are out.
    fn part(&self, s: &mut State, inf: &Infinity) {
        if let Some(i) = &mut s.inside {
            let over = i.parting.as_ref().map(Parting::over);
            if over == Some(Some(false)) {
                i.parting = None;
            }
            if over == Some(Some(true)) || i.spoke.elapsed() > SILENT {
                self.leave_theirs(s, inf);
            }
        }
        if s.closing.as_ref().is_some_and(|p| p.over().is_some()) {
            s.closing = None;
            inf.with(|r, now| r.leave(now));
        }
        s.leaving.retain(|peer, p| {
            match p.over() {
                Some(true) if p.for_good => _ = inf.with(|r, now| r.kick(*peer, now)),
                Some(true) => inf.with(|r, now| r.let_go(*peer, now)),
                _ => {}
            }
            p.over().is_none()
        });
    }

    /// The list came, or did not.
    fn listed(&self, s: &mut State, rooms: &mut Rooms, ok: bool, tell: &mut Vec<Tell>) {
        let requests = std::mem::take(&mut s.searches);
        for request in requests {
            let ours =
                |l: &&&listing::Listing| matches!(l.kind, listing::Kind::Room { .. }) && l.version == rooms.version();
            let all = if ok { rooms.listings() } else { Vec::new() };
            tell.push(Tell::Found(request, all.iter().filter(ours).map(|l| s.show(l)).collect()));
        }
        if let Some(want) = s.chosen.take() {
            // One that is not in the list yet may be there in a moment: joining it looks again.
            let room = match rooms.find(&want) {
                Some(l) => s.show(l),
                None => Shown { number: s.number(&want), name: String::new(), players: 0, max: 0, data: Vec::new() },
            };
            tell.push(Tell::JoinRoom(room));
        }
    }

    /// The room is not what it was.
    fn moved(&self, s: &mut State, inf: &Infinity, stage: Stage, error: i32, tell: &mut Vec<Tell>) {
        let Some(i) = &mut s.inside else { return };
        match stage {
            Stage::Joined if !i.joined => {
                i.joined = true;
                for d in std::mem::take(&mut i.waiting) {
                    inf.with(|r, _| r.send(HOST, &d));
                }
            }
            Stage::None => {
                if i.parting.is_none() {
                    tell.push(Tell::JoinFailed(i.number, why(error)));
                }
                s.left_behind();
            }
            _ => {}
        }
    }

    /// Opens the game's room, or changes it; one that could not be opened before is tried again when the player's
    /// account changed.
    fn open_room(&self, s: &mut State, inf: &Infinity) {
        let Some(info) = s.hosting.clone() else { return };
        let r = inf.with(|r, now| r.host(info, now));
        match r {
            code::OK => {}
            // It is opened as soon as the sign-in is known.
            code::SIGNED_OUT if !inf.looked() => {}
            code::SIGNED_OUT => {
                self.log.line("this room is on the local network only: nobody is signed in to Infinity")
            }
            _ => self
                .log
                .line("this room is on the local network only: the game said something about it Infinity cannot carry"),
        }
    }

    pub fn hosting(&self, room: Option<Info>) {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone() else { return };
        let closed = s.hosting.is_some() && room.is_none();
        s.hosting = room;
        if s.hosting.is_some() {
            s.left_behind();
            if s.closing.take().is_some() {
                // Another room: nobody of the last one is in it.
                inf.with(|r, now| r.leave(now));
                s.leaving.clear();
            }
            self.open_room(&mut s, &inf);
        } else if closed && s.inside.is_none() {
            s.closing = Some(Parting::new(true));
        }
        drop(s);
        self.flush(&inf);
    }

    /// The game left the room it was in, or was on its way into.
    fn leave_theirs(&self, s: &mut State, inf: &Infinity) {
        s.inside = None;
        inf.with(|r, now| r.leave(now));
    }

    /// False: the game searches the local network instead.
    pub fn search(&self, request: u32) -> bool {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone() else { return false };
        if !s.started || inf.looked() && inf.me().sign != Sign::In {
            return false;
        }
        s.searches.push(request);
        // A room found before the player is known would not let them in: the list waits for that.
        if inf.looked() {
            inf.with(|r, now| r.browse(now));
        }
        true
    }

    /// Who is at this address: a player in our room, or the host of the one we are in. None: nobody we know.
    fn who(&self, at: NetplayAddress) -> Option<(String, String)> {
        let s = self.lock();
        let inf = s.inf.as_ref()?;
        let number = stands_for(at.ip)?;
        let number = match &s.inside {
            Some(i) if i.number == number && i.joined => HOST,
            _ => number,
        };
        inf.with(|r, _| r.peers()).into_iter().find(|p| p.peer == number).map(|p| (p.name, p.id))
    }

    pub fn left(&self, who: NetplayAddress, kicked: bool) {
        let mut s = self.lock();
        let Some(inf) = s.inf.clone() else { return };
        let Some(number) = stands_for(who.ip) else { return };
        if let Some(i) = s.inside.as_mut().filter(|i| i.number == number) {
            i.parting = Some(Parting::new(false));
        } else if inf.with(|r, _| r.peers()).iter().any(|p| p.peer == number) {
            s.leaving.insert(number, Parting::new(kicked));
        }
    }

    /// Whether the game may let them in, and who they are.
    fn admit(&self, from: NetplayAddress) -> Option<Option<(String, String)>> {
        let known = self.who(from);
        // Somebody on the local network comes in as they always could, and nobody vouches for them. An address of our
        // making that is nobody's any more does not.
        let Some(number) = stands_for(from.ip) else { return Some(None) };
        let mut s = self.lock();
        if s.leaving.get(&number).is_some_and(|p| p.for_good) {
            return None;
        }
        // One who left, and comes back before that was over.
        s.leaving.remove(&number);
        known.map(Some)
    }

    /// What a datagram is, and who from as the game knows them.
    pub fn inbound(&self, data: &[u8], from: SocketAddrV4) -> Option<Came> {
        let inf = self.infinity()?;
        let came = inf.inbound(data, from);
        self.flush(&inf);
        Some(came)
    }

    /// The address the game knows this player by.
    fn address_of(&self, peer: u32) -> NetplayAddress {
        let s = self.lock();
        let number = s.inside.as_ref().filter(|_| peer == HOST).map_or(peer, |i| i.number);
        address(stand_in(number, PORT))
    }

    /// False: a real address, and the game sends it itself.
    pub fn outbound(&self, data: &[u8], to: NetplayAddress) -> bool {
        let Some(number) = stands_for(to.ip) else { return false };
        let Some(inf) = self.infinity() else { return true };
        if number < FOUND {
            let s = &mut *self.lock();
            s.leaving.get_mut(&number).into_iter().chain(&mut s.closing).for_each(|p| p.spoke = Instant::now());
            inf.outbound(data, SocketAddrV4::new(to.ip.into(), to.port));
        } else {
            self.to_host(&mut self.lock(), &inf, number, data);
        }
        self.flush(&inf);
        true
    }

    fn to_host(&self, s: &mut State, inf: &Infinity, number: u32, data: &[u8]) {
        if let Some(i) = s.inside.as_mut().filter(|i| i.number == number) {
            i.spoke = Instant::now();
            i.parting.iter_mut().for_each(|p| p.spoke = Instant::now());
            if i.joined {
                inf.with(|r, _| r.send(HOST, data));
            } else if i.waiting.len() < WAITING {
                i.waiting.push(data.into());
            }
            return;
        }
        if let Some((_, p)) = s.ended.as_mut().filter(|e| e.0 == number && e.1.over().is_none()) {
            p.spoke = Instant::now();
            return;
        }
        let Some(id) = s.rooms.get(&number) else { return };
        let answer = inf.with(|r, now| r.join(id, now));
        (s.hosting, s.closing) = (None, None);
        s.left_behind();
        match answer {
            code::OK => {
                let waiting = vec![data.to_vec()];
                s.inside = Some(Inside { number, joined: false, waiting, spoke: Instant::now(), parting: None });
            }
            e => {
                s.inside = None;
                s.later.push(Tell::JoinFailed(number, why(e)));
            }
        }
    }

    /// The server to play on and, once there is one, the pass for it. Err: there is none.
    pub fn server(&self, address: Option<&str>) -> Result<(String, Option<String>), String> {
        let s = self.lock();
        let inf = s.inf.as_ref().ok_or("stopped")?;
        let at = address.map(String::from).or_else(|| s.server.clone()).ok_or("")?;
        let at = at.trim_end_matches('/').to_string();
        if !at.contains("://") || at.len() > 200 || at.ends_with(".invalid") {
            return Err(format!("{at} is not a server's address"));
        }
        if !inf.looked() {
            return Ok((at, None));
        }
        match inf.server_pass(&at) {
            Got::Wait => Ok((at, None)),
            Got::Pass(p) => Ok((at, Some(p))),
            Got::Failed(_, words) => Err(words),
        }
    }
}

// The table.

/// # Safety
/// `user` is what [`provider`] put in the table: it stays for as long as the program runs.
unsafe fn ours<R>(user: *mut c_void, otherwise: R, work: impl FnOnce(&Provider) -> R) -> R {
    // SAFETY: the caller's promise.
    let p = unsafe { &*user.cast::<Provider>() };
    // Whatever goes wrong in here never takes the game down.
    catch_unwind(AssertUnwindSafe(|| work(p))).unwrap_or(otherwise)
}

unsafe fn read<'a>(p: *const c_char) -> Option<&'a str> {
    // SAFETY: the header's texts end with a zero, and stay for the call.
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_str().ok()).flatten()
}

unsafe fn bytes<'a>(data: *const u8, length: u32) -> &'a [u8] {
    if data.is_null() || length == 0 {
        return &[];
    }
    // SAFETY: the other side says there are this many.
    unsafe { std::slice::from_raw_parts(data, length as usize) }
}

/// Writes a text into a place of the game's: false when it does not fit.
fn put(out: &mut [u8], text: &str) -> bool {
    let fits = text.len() < out.len();
    if fits {
        out[..text.len()].copy_from_slice(text.as_bytes());
        out[text.len()..].fill(0);
    }
    fits
}

/// A struct of the game's: None when it is not as long as the one we know.
unsafe fn given<'a, T>(p: *const T) -> Option<&'a T> {
    // SAFETY: every struct starts with its size, and the game's is that long.
    unsafe { (!p.is_null() && p.cast::<u32>().read() as usize >= size_of::<T>()).then(|| &*p) }
}

/// The game's table, with nothing in what came later than the header it was built with.
unsafe fn table_of(p: *const NetplayGame) -> Option<NetplayGame> {
    if p.is_null() {
        return None;
    }
    // SAFETY: every struct starts with its size, and the game's is that long.
    let size = unsafe { p.cast::<u32>().read() } as usize;
    if size < std::mem::offset_of!(NetplayGame, keys) {
        return None;
    }
    // SAFETY: no function and no text is zeros, and no more is copied than there is on either side.
    unsafe {
        let mut g: NetplayGame = std::mem::zeroed();
        let to = std::ptr::from_mut(&mut g).cast::<u8>();
        std::ptr::copy_nonoverlapping(p.cast::<u8>(), to, size.min(size_of::<NetplayGame>()));
        Some(g)
    }
}

/// Infinity's key among those a game has. Without one, its id: Infinity then says in the game that it isn't registered, and
/// a network without apps takes it as it is. A server's secret key goes on too, so that the log says what it does there.
fn key_of<'a>(keys: &'a str, id: &'a str) -> &'a str {
    let of = |good: fn(&str) -> bool| keys.split_ascii_whitespace().find(|k| good(k));
    of(infinity::app::has_secret).or_else(|| of(|k| k.starts_with("app_"))).unwrap_or(id)
}

/// The same, for one the game wants filled in.
unsafe fn place<'a, T>(out: *mut T) -> Option<&'a mut T> {
    // SAFETY: as above, and it is the game's to be written to.
    unsafe { given(out).is_some().then(|| &mut *out) }
}

fn write_player(out: &mut NetplayPlayer, who: Option<(String, String)>) {
    out.proven = who.is_some().into();
    let (name, id) = who.unwrap_or_default();
    put(&mut out.name, &name);
    put(&mut out.id, &id);
}

unsafe extern "C" fn start(user: *mut c_void, port: u16) {
    // SAFETY: the game gives back what the table holds; so in every function below.
    unsafe { ours(user, (), |p| p.start(port)) }
}

unsafe extern "C" fn stop(user: *mut c_void) {
    // SAFETY: as above.
    unsafe { ours(user, (), Provider::stop) }
}

unsafe extern "C" fn tick(user: *mut c_void) {
    // SAFETY: as above.
    unsafe { ours(user, (), Provider::tick) }
}

unsafe extern "C" fn player(user: *mut c_void, out: *mut NetplayPlayer) -> c_int {
    // SAFETY: as above, and the place is checked.
    unsafe {
        ours(user, 0, |p| {
            let (Some(out), Some(inf)) = (place(out), p.infinity()) else { return 0 };
            let me = inf.me();
            let there = me.sign == Sign::In;
            if there {
                let known = !me.id.is_empty();
                write_player(out, Some((me.name, me.id)));
                // From this computer's account alone, until the service said so too.
                out.proven = known.into();
            }
            there.into()
        })
    }
}

unsafe extern "C" fn search(user: *mut c_void, request: u32) -> c_int {
    // SAFETY: as above.
    unsafe { ours(user, 0, |p| p.search(request).into()) }
}

unsafe extern "C" fn hosting(user: *mut c_void, room: *const NetplayRoom) {
    // SAFETY: as above; the room's texts and bytes stay for the call.
    unsafe {
        ours(user, (), |p| {
            let room = given(room).map(|r| Info {
                name: read(r.name).unwrap_or_default().into(),
                max: r.max_players.min(PLAYERS),
                players: r.players,
                hidden: r.hidden != 0,
                data: bytes(r.data, r.data_size).to_vec(),
            });
            p.hosting(room);
        })
    }
}

unsafe extern "C" fn admit(user: *mut c_void, from: NetplayAddress, who: *mut NetplayPlayer) -> c_int {
    // SAFETY: as above, and the place is checked.
    unsafe {
        ours(user, 0, |p| {
            let Some(known) = p.admit(from) else { return 0 };
            if let Some(out) = place(who) {
                write_player(out, known);
            }
            1
        })
    }
}

unsafe extern "C" fn left(user: *mut c_void, who: NetplayAddress, kicked: c_int) {
    // SAFETY: as above.
    unsafe { ours(user, (), |p| p.left(who, kicked != 0)) }
}

unsafe extern "C" fn inbound(
    user: *mut c_void,
    data: *const u8,
    length: u32,
    from: *mut NetplayAddress,
    out: *mut u8,
    out_size: u32,
    out_length: *mut u32,
) -> c_int {
    // SAFETY: as above; the places are the game's, and long enough by what it says.
    unsafe {
        ours(user, TAKEN, |p| {
            if from.is_null() || out.is_null() || out_length.is_null() {
                return PASS;
            }
            let at = *from;
            match p.inbound(bytes(data, length), SocketAddrV4::new(at.ip.into(), at.port)) {
                None | Some(Came::Theirs) => PASS,
                Some(Came::Game(peer, d)) if d.len() <= out_size as usize => {
                    out.copy_from_nonoverlapping(d.as_ptr(), d.len());
                    *out_length = d.len() as u32;
                    *from = p.address_of(peer);
                    REPLACED
                }
                Some(_) => TAKEN,
            }
        })
    }
}

unsafe extern "C" fn outbound(user: *mut c_void, data: *const u8, length: u32, to: NetplayAddress) -> c_int {
    // SAFETY: as above.
    unsafe { ours(user, 1, |p| p.outbound(bytes(data, length), to).into()) }
}

unsafe extern "C" fn open_page(user: *mut c_void, page: *const c_char) -> c_int {
    // SAFETY: as above.
    unsafe { ours(user, 0, |p| read(page).is_some_and(|page| p.open_page(page)).into()) }
}

unsafe extern "C" fn playing_on(user: *mut c_void, address: *const c_char) {
    // SAFETY: as above.
    unsafe { ours(user, (), |p| p.playing_on(read(address))) }
}

unsafe extern "C" fn server(user: *mut c_void, address: *const c_char, out: *mut NetplayServer) {
    // SAFETY: as above, and the place is checked.
    unsafe {
        ours(user, (), |p| {
            let Some(out) = place(out) else { return };
            (out.address, out.pass, out.ready) = ([0; 256], [0; 1024], 2);
            match p.server(read(address)) {
                Ok((at, pass)) => {
                    let pass_fits = pass.as_deref().is_none_or(|t| put(&mut out.pass, t));
                    if put(&mut out.address, &at) && pass_fits {
                        out.ready = pass.is_some().into();
                    }
                }
                Err(words) if !words.is_empty() => p.log.line(&format!("no pass for that server: {words}")),
                Err(_) => {}
            }
        })
    }
}

unsafe extern "C" fn report(
    user: *mut c_void,
    board: *const c_char,
    the_match: *const c_char,
    results: *const NetplayScore,
    count: u32,
) {
    // SAFETY: as above; there are `count` results of the size the first one says.
    unsafe {
        ours(user, (), |p| {
            let (Some(board), Some(first)) = (read(board), given(results)) else { return };
            let text = |b: &[u8]| CStr::from_bytes_until_nul(b).ok().and_then(|t| t.to_str().ok()).unwrap_or("").into();
            let size = first.size as usize;
            let one = |n: usize| {
                let r = results.cast::<u8>().add(n * size).cast::<NetplayScore>().read_unaligned();
                // The player here needs no name.
                let (name, id) = if r.me != 0 { Default::default() } else { (text(&r.name), text(&r.id)) };
                let info = r.info[..r.info.len().min(r.info_size as usize)].to_vec();
                Line { id, name, score: r.score, also: r.also, info }
            };
            if (1..=LINES).contains(&(count as usize)) {
                p.report(board, read(the_match), (0..count as usize).map(one).collect());
            }
        })
    }
}

unsafe extern "C" fn scores(
    user: *mut c_void,
    request: u32,
    board: *const c_char,
    which: u32,
    first: u32,
    count: u32,
) -> c_int {
    let which = match which {
        1 => Which::Friends,
        2 => Which::AroundMe,
        _ => Which::All,
    };
    // SAFETY: as above.
    unsafe { ours(user, 0, |p| read(board).is_some_and(|b| p.scores(request, b, which, first, count)).into()) }
}

fn game_log(g: &NetplayGame) -> Log {
    let game = Game(*g);
    Log::new(move |line| {
        // The whole of it is moved in here, not its pointers alone.
        let g = &game;
        if let Some(log) = g.0.log {
            // SAFETY: the game's function, from any thread, with a text that lives until it returns.
            unsafe { log(g.0.ctx, c(line).as_ptr()) };
        }
    })
}

/// The table for this game, with these settings but the game's own log. None: Infinity cannot serve it. What is made
/// here stays for as long as the program runs: the game may call it at any time. `browser` opens a page.
pub fn provider(game: NetplayGame, settings: Settings, browser: fn(&str)) -> Option<&'static NetplayProvider> {
    let log = game_log(&game);
    let state = Mutex::new(State {
        inf: Some(Arc::new(Infinity::open(Settings { log: log.clone(), leave_invitations: true, ..settings })?)),
        ..State::default()
    });
    let ours = Box::leak(Box::new(Provider { game: Game(game), log, browser, state }));
    let rooms = game.shape & ROOMS != 0;
    Some(Box::leak(Box::new(NetplayProvider {
        size: size_of::<NetplayProvider>() as u32,
        version: VERSION,
        user: std::ptr::from_mut(ours).cast(),
        name: c"Infinity".as_ptr(),
        start: Some(start),
        stop: Some(stop),
        tick: Some(tick),
        player: Some(player),
        open_page: Some(open_page),
        search: rooms.then_some(search),
        hosting: rooms.then_some(hosting),
        admit: rooms.then_some(admit),
        left: rooms.then_some(left),
        inbound: rooms.then_some(inbound),
        outbound: rooms.then_some(outbound),
        server: (game.shape & SERVER != 0).then_some(server),
        playing_on: Some(playing_on),
        report: Some(report),
        scores: Some(scores),
    })))
}

/// What a game with `netplay.h` looks for in a provider's library.
///
/// # Safety
/// As the header says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn netplay_provider(game: *const NetplayGame) -> *const NetplayProvider {
    let made = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the game's table and its texts, which stay until the provider stopped.
        let (g, key, build, folder, records) = unsafe {
            let g = table_of(game).filter(|g| g.version == VERSION)?;
            (
                g,
                key_of(read(g.keys).unwrap_or_default(), read(g.id)?),
                read(g.build)?,
                read(g.data_folder).unwrap_or("."),
                read(g.records).unwrap_or_default(),
            )
        };
        // Without it the room's key is for this run only.
        let _ = std::fs::create_dir_all(folder);
        let log = game_log(&g);
        let mut settings = Settings::usual(key, build, folder.as_ref(), log.clone());
        // infinity-dev puts its own in place of the game's.
        if settings.records.is_empty() {
            settings.records = records.into();
        }
        // What is wrong is in the log by then.
        let made = provider(g, settings, browser::open);
        if made.is_none() {
            log.line("Infinity cannot serve this game");
        }
        made
    }));
    made.ok().flatten().map_or(std::ptr::null(), std::ptr::from_ref)
}
