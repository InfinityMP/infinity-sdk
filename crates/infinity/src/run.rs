// SPDX-License-Identifier: MIT
//! The threads around [`Rooms`]. The game's calls take its lock for a moment and never wait on the network:
//!
//! - one thread has the socket and the time: it reads datagrams, sends what is to be sent, and moves [`Rooms`] on;
//! - one asks Beholder: rooms listed and found, paths made;
//! - one asks the Identity service: the sign-in, passes, its keys;
//! - one asks it about friends and invitations, and the leaderboards' service, so that a slow answer there holds nobody
//!   up at a room's door;
//! - for a game that asked for them, one makes the keys of servers' own accounts, which takes a moment;
//! - and for one that shows something there, one talks to Discord ([`Discord`]).

use crate::account::{DIR_VAR, Secret, name_ok};
use crate::app::AppKey;
use crate::discord::{Activity, Discord};
use crate::http::{Http, Method, QUICK, Reply};
use crate::line::random;
use crate::own::{self, Mine};
use crate::rooms::{Came, Event, Now, Rooms, Stage, stand_in, stands_for};
use crate::scores::{self, Ask, Line, Report, Scores, Which};
use crate::session::{Session, Trouble};
use crate::signin::{SignIn, Step};
use crate::social::{self, Act, Friend, Heard, Invite, Note, Social, Work};
use crate::token::{Got, Player, SELF};
use crate::{BEHOLDER, IDENTITY, Log, code};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use beholder_client::engine::{Done, IncomingJoin, Job, JoinAnswer, RelayPass, STUN_HOSTS};
use ed25519_dalek::SigningKey;
use serde_json::{Value, json};
use std::collections::VecDeque;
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
/// How often it is seen that the player went somewhere else, for their friends.
const FRIENDS_LOOK: Duration = Duration::from_secs(1);
/// How long a goodbye may take when the game closes.
const GOODBYE: Duration = Duration::from_secs(2);
const BEHOLDER_WAIT: Duration = Duration::from_secs(8);
/// How long it is believed what Beholder said of the game's records server, and that there is none.
const RECORDS_FOR: Duration = Duration::from_secs(600);
const NO_RECORDS_FOR: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub struct Settings {
    /// The game's App ID, or its id alone on a network without apps: [`AppKey`].
    pub app_key: String,
    pub version: String,
    /// Where this game's own key is kept.
    pub folder: PathBuf,
    pub identity: String,
    pub beholder: String,
    /// The address of the game's records server, which has its leaderboards. Empty: the server the game is on has them, or on
    /// none the one that Beholder's list names.
    pub records: String,
    /// Another folder for the account file every Infinity game shares.
    pub accounts: Option<PathBuf>,
    /// To try the relay on one network.
    pub force_relay: bool,
    /// Somebody else shows the player's invitations: each comes only once.
    pub leave_invitations: bool,
    /// What the player chose outside the game: a room's id or code, or a server's address.
    pub play: Option<String>,
    /// Servers may also take name-and-PIN accounts of their own: [`Infinity::own_sign_in`].
    pub own_accounts: bool,
    /// Nothing is shown on Discord, whatever the game says.
    pub no_discord: bool,
    pub log: Log,
}

impl Settings {
    /// The usual ones, or those the Launcher and `infinity-dev` set for the games they start.
    pub fn usual(app_key: &str, version: &str, folder: &Path, log: Log) -> Settings {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Settings {
            app_key: app_key.into(),
            version: version.into(),
            folder: folder.into(),
            identity: set("INFINITY_IDENTITY").unwrap_or_else(|| IDENTITY.into()),
            beholder: set("INFINITY_BEHOLDER").unwrap_or_else(|| BEHOLDER.into()),
            records: set("INFINITY_RECORDS").unwrap_or_default(),
            // A PS5 title has no folder that games share, unless something says where one is.
            accounts: (cfg!(target_vendor = "sie") && set(DIR_VAR).is_none()).then(|| folder.into()),
            force_relay: set("INFINITY_FORCE_RELAY").as_deref() == Some("1"),
            leave_invitations: false,
            play: set("INFINITY_PLAY"),
            own_accounts: false,
            no_discord: set("INFINITY_DISCORD").as_deref() == Some("0"),
            log,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sign {
    #[default]
    Out,
    /// The player is to open the page and compare the code.
    Open,
    /// A new player is to choose a name.
    Choose,
    In,
    /// Signed in, but may not play: the message says why.
    Held,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Me {
    pub sign: Sign,
    pub online: bool,
    /// The gamertag; with [`Sign::Choose`], one that is free.
    pub name: String,
    pub id: String,
    pub avatar: String,
    pub code: String,
    pub url: String,
    pub message: String,
}

/// What the player wants of the sign-in.
enum Wish {
    Begin,
    Name(String),
    Cancel,
    Out,
}

/// What the game is told: of its account, or of its room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Account,
    Social(Heard),
    Scores(scores::Heard),
    Room(Event),
    /// The player chose this outside the game: a room's id or code, or a server's address.
    Play(String),
}

/// The player's accounts on servers that keep their own. None in most games.
struct Own {
    mine: Mine,
    /// Those whose keys are to be made.
    asked: VecDeque<Asked>,
    /// The servers whose passes are there now.
    news: VecDeque<String>,
    /// What [`Own::mine`] says is not in its file yet.
    changed: bool,
}

#[derive(Clone)]
struct Asked {
    /// Which question this is: the player may ask again before it is answered.
    which: u64,
    address: String,
    name: String,
    pin: Secret,
    create: bool,
}

struct Core {
    rooms: Rooms,
    me: Me,
    /// The first look at the account is done.
    looked: bool,
    account_changed: bool,
    /// Told once, when the player is signed in.
    play: Option<String>,
    wishes: VecDeque<Wish>,
    social: Social,
    scores: Scores,
    own: Option<Own>,
    socket: Option<Arc<UdpSocket>>,
    /// The game has a socket of its own.
    theirs: bool,
    stop: bool,
}

struct Shared {
    core: Mutex<Core>,
    /// The Identity thread has something to do.
    identity: Condvar,
    /// The friends' thread has something to do.
    friends: Condvar,
    /// The thread that makes the keys of servers' own accounts has something to do.
    own: Condvar,
    /// The network thread may go on: it waits here when the socket is the game's.
    net: Condvar,
    game: String,
    records: String,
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
    discord: Option<Discord>,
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
    if !crate::lock_file(&file) {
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
    /// None: the settings are no good, which the log explains, or the system gives no threads.
    pub fn open(s: Settings) -> Option<Infinity> {
        let app = AppKey::read(&s.app_key).inspect_err(|why| s.log.line(&format!("the App ID: {why}"))).ok()?;
        if !beholder_proto::default_version_ok(&s.version) {
            s.log.line(&format!("{} is not a version", crate::app::shown(&s.version)));
            return None;
        }
        if app.text() == app.id() && !crate::http::is_local(&s.identity) {
            s.log.line(
                "the game gives its id and no App ID. That does for infinity-dev; Infinity itself takes the App ID on the \
                 app's page, app_<id>_...",
            );
        }
        let game = app.id().to_string();
        let (key, lock) = room_key(&s.folder, &s.log);
        let mut rooms = Rooms::new(s.log.clone(), &game, &s.version, &s.identity, key);
        rooms.force_relay(s.force_relay);
        let session = Arc::new(Session::new(s.log.clone(), Http::default(), &s.identity, app, s.accounts.clone()));
        // Many games take the player's name as they start: it is there at once, and the id once the service said it.
        let me = session.name().map_or_else(Me::default, |name| Me { sign: Sign::In, name, ..Me::default() });
        let core = Core {
            rooms,
            me,
            looked: false,
            account_changed: false,
            // A friend's whereabouts will do as well as a code.
            play: s.play.map(|p| social::place_at(&p).unwrap_or(p)),
            wishes: VecDeque::new(),
            social: Social::new(&game).leaving_invites(s.leave_invitations),
            scores: Scores::default(),
            own: s.own_accounts.then(|| Own {
                mine: Mine::open(s.folder.join("infinity.own")),
                asked: VecDeque::new(),
                news: VecDeque::new(),
                changed: false,
            }),
            socket: None,
            theirs: false,
            stop: false,
        };
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            identity: Condvar::new(),
            friends: Condvar::new(),
            own: Condvar::new(),
            net: Condvar::new(),
            game,
            records: crate::base(&s.records),
            start: Instant::now(),
        });
        {
            let (now, mut c) = (shared.now(), shared.lock());
            if c.me.sign == Sign::In {
                c.rooms.expects_somebody("", now);
            }
        }
        let (jobs, todo) = channel();
        let beholder = s.beholder.trim_end_matches('/').to_string();
        let discord = (!s.no_discord && cfg!(any(windows, all(unix, not(target_vendor = "sie"))))).then(|| Discord::new(s.log.clone()));
        let mut inf = Infinity { shared: shared.clone(), threads: Vec::new(), jobs: Some(jobs.clone()), discord };
        let (a, b, c, d, e) = (shared.clone(), shared.clone(), shared.clone(), shared.clone(), shared);
        let theirs = session.clone();
        let list = RecordsList::new(s.log.clone(), session.http().clone(), &beholder, &a.game);
        let log = s.log.clone();
        let spawn =
            |name: &str, run: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).spawn(run);
        let mut all = vec![
            spawn("infinity-net", Box::new(move || net(&a, &jobs))),
            spawn("infinity-beholder", Box::new(move || ask_beholder(&b, &todo, &beholder, &log))),
            spawn(
                "infinity-identity",
                Box::new(move || {
                    // The key's file is ours until the last thread is done.
                    let _lock = lock;
                    ask_identity(&c, &session);
                }),
            ),
            spawn("infinity-friends", Box::new(move || ask_friends(&d, &theirs, list))),
        ];
        if s.own_accounts {
            let log = s.log.clone();
            all.push(spawn("infinity-own", Box::new(move || make_own(&e, &log))));
        }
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
        let c = self.shared.lock();
        Me { avatar: c.social.avatar.clone(), ..c.me.clone() }
    }

    fn wish(&self, w: Wish) {
        self.shared.lock().wishes.push_back(w);
        self.shared.identity.notify_all();
    }

    /// Starts a sign-in, unless the player is signed in.
    pub fn sign_in(&self) -> i32 {
        {
            let mut c = self.shared.lock();
            if c.me.sign == Sign::In {
                return code::OK;
            }
            // What the last one ended with is over: the same words again are news.
            if c.me.sign == Sign::Out {
                c.me.message.clear();
            }
        }
        self.wish(Wish::Begin);
        code::WAIT
    }

    /// The gamertag a new player chose.
    pub fn sign_in_name(&self, name: &str) -> i32 {
        if self.shared.lock().me.sign != Sign::Choose {
            return code::GONE;
        }
        self.wish(Wish::Name(name.trim().into()));
        code::WAIT
    }

    pub fn sign_in_cancel(&self) {
        self.wish(Wish::Cancel);
    }

    /// Out of this game.
    pub fn sign_out(&self) {
        self.wish(Wish::Out);
    }

    /// To this server with an account of its own, from now on. `create`: it is to be made there. [`Event::Pass`] tells
    /// when its pass is there. Needs [`Settings::own_accounts`].
    pub fn own_sign_in(&self, address: &str, name: &str, pin: &str, create: bool) -> i32 {
        let Some(own) = &mut self.shared.lock().own else { return code::ARGUMENT };
        if !name_ok(name) || !own::pin_ok(pin) {
            return code::ARGUMENT;
        }
        own.asked.retain(|a| a.address != address);
        let which = u64::from_le_bytes(random());
        let (address, name, pin) = (address.into(), name.into(), Secret::new(pin));
        own.asked.push_back(Asked { which, address, name, pin, create });
        self.shared.own.notify_all();
        code::WAIT
    }

    /// Back to Infinity on this server.
    pub fn own_sign_out(&self, address: &str) -> i32 {
        let Some(own) = &mut self.shared.lock().own else { return code::ARGUMENT };
        own.asked.retain(|a| a.address != address);
        own.changed |= own.mine.remove(address);
        self.shared.own.notify_all();
        code::OK
    }

    /// The pass for this server: of the account of its own that the player uses there, or of the Infinity one.
    pub fn server_pass(&self, address: &str) -> Got {
        if let Some(own) = &self.shared.lock().own {
            if own.asked.iter().any(|a| a.address == address) {
                return Got::Wait;
            }
            if let Some(pass) = own.mine.pass(address, self.shared.now().unix) {
                return Got::Pass(pass);
            }
        }
        self.with(|r, now| r.server_pass(address, now))
    }

    fn social<R>(&self, what: impl FnOnce(&mut Social, &Rooms) -> R) -> R {
        let c = &mut *self.shared.lock();
        let r = what(&mut c.social, &c.rooms);
        self.shared.friends.notify_all();
        r
    }

    /// Something only a signed-in player can ask for.
    fn ask(&self, what: impl FnOnce(&mut Social, &Rooms) -> i32) -> i32 {
        if self.me().sign == Sign::In { self.social(what) } else { code::SIGNED_OUT }
    }

    /// What the game shows each frame: the friends' thread hears only of the first look.
    fn look<R>(&self, what: impl FnOnce(&mut Social) -> R) -> R {
        let mut c = self.shared.lock();
        if c.social.look(Instant::now()) {
            self.shared.friends.notify_all();
        }
        what(&mut c.social)
    }

    pub fn friends(&self) -> Vec<Friend> {
        self.look(|s| s.friends())
    }

    pub fn friend_add(&self, name: &str) -> i32 {
        self.ask(|s, _| s.add(name))
    }

    pub fn friend_remove(&self, name: &str) -> i32 {
        self.ask(|s, _| s.remove(name))
    }

    pub fn invite(&self, name: &str) -> i32 {
        self.ask(|s, r| s.invite(name, r.here().as_ref()))
    }

    /// Calls all friends to where the player is.
    pub fn call_friends(&self, why: Note) -> i32 {
        self.ask(|s, r| s.call(why, r.here().as_ref(), Instant::now()))
    }

    /// What the player does now, for friends to read; None: nothing to tell.
    pub fn activity_detail(&self, detail: Option<Note>) -> i32 {
        // A game may say it each frame: the friends' thread hears only of news.
        if self.shared.lock().social.doing(detail) {
            self.shared.friends.notify_all();
        }
        code::OK
    }

    /// What the player's Discord shows of this game; None: nothing.
    pub fn discord(&self, what: Option<Activity>) -> i32 {
        let what = match what.map(|a| a.good(&self.shared.game)) {
            Some(None) => return code::ARGUMENT,
            what => what.flatten(),
        };
        if let Some(d) = &self.discord {
            d.show(what);
        }
        code::OK
    }

    pub fn invites(&self) -> Vec<Invite> {
        let at = self.shared.lock().heading();
        self.look(|s| s.invites(at.as_deref(), Instant::now()))
    }

    pub fn invite_dismiss(&self, id: &str) -> i32 {
        self.social(|s, _| s.dismiss(id))
    }

    /// The game is on this server now; None: it left.
    pub fn playing_on(&self, address: Option<&str>) -> i32 {
        self.social(|s, _| s.playing_on(address))
    }

    /// This is how it ended. `the_match`: what its players call it, the same in each of their games; None: the player
    /// played alone. One of the lines is the player's own: with their account or name, or with neither. A line of
    /// somebody who was not in the room is left out.
    pub fn report(&self, board: &str, the_match: Option<&str>, lines: Vec<Line>) -> i32 {
        let mut c = self.shared.lock();
        if c.me.sign != Sign::In {
            return code::SIGNED_OUT;
        }
        let (me, alone) = ((c.me.name.clone(), c.me.id.clone()), the_match.is_none());
        let Some(id) = the_match.map_or_else(|| Some(social::hex(&random::<16>())), |text| c.rooms.match_id(text))
        else {
            return code::GONE;
        };
        let who = |l: Line| {
            let is = |name: &str, id: &str| match l.id.as_str() {
                "" => name.eq_ignore_ascii_case(&l.name),
                theirs => theirs == id,
            };
            let mine = is(&me.0, &me.1) || l.id.is_empty() && l.name.is_empty();
            let others = c.rooms.all_who_were().filter(|_| !alone);
            let (name, id) =
                if mine { Some((me.0.as_str(), me.1.as_str())) } else { others.into_iter().find(|(n, i)| is(n, i)) }?;
            Some(Line { name: name.into(), id: id.into(), ..l })
        };
        let lines = scores::once(lines.into_iter().filter_map(who).collect());
        if !lines.iter().any(|l| l.id == me.1) {
            return code::ARGUMENT;
        }
        let at = self.records(&c);
        let r = c.scores.report(Report { at, board: board.into(), id, lines }, Instant::now());
        self.shared.friends.notify_all();
        r
    }

    /// The address of whoever has the leaderboards now. Empty: Beholder's list knows ([`RecordsList`]).
    fn records(&self, c: &Core) -> String {
        let named = Some(self.shared.records.as_str()).filter(|r| !r.is_empty());
        named.or(c.social.server()).unwrap_or_default().into()
    }

    /// The account and name of a player of this room, or of the last one. 0, or our own number: the player here.
    pub fn who_was(&self, peer: u32) -> Option<(String, String)> {
        let c = self.shared.lock();
        if peer == 0 || peer == c.rooms.number() {
            return Some((c.me.id.clone(), c.me.name.clone()));
        }
        c.rooms.who_was(peer).map(|(name, id)| (id.into(), name.into()))
    }

    pub fn scores_ask(&self, board: &str, which: Which, first: u32, count: u32) -> i32 {
        let mut c = self.shared.lock();
        if c.me.sign != Sign::In {
            return code::SIGNED_OUT;
        }
        let at = self.records(&c);
        let r = c.scores.ask(Ask { at, board: board.into(), which, first: first.max(1), count });
        self.shared.friends.notify_all();
        r
    }

    /// The rows last asked for, and how many players the board has.
    pub fn scores(&self) -> (Vec<scores::Row>, u32) {
        let c = self.shared.lock();
        let (rows, total) = c.scores.rows();
        (rows.to_vec(), total)
    }

    /// Goes where a listing, a friend or an invitation is, or to the room with this code. A server is told to the game
    /// ([`Told::Play`]): it connects there itself.
    pub fn join(&self, id_or_code: &str) -> i32 {
        let place = match self.social(|s, _| s.place_of(id_or_code)) {
            Some(Err(e)) => return e,
            Some(Ok(place)) => place,
            None => social::place_at(id_or_code).unwrap_or_else(|| id_or_code.into()),
        };
        let server = self.with(|r, _| r.server(&place)).or_else(|| Some(place.clone()).filter(|p| p.contains("://")));
        match server {
            Some(at) if self.me().sign == Sign::In => {
                self.shared.lock().play = Some(at);
                code::OK
            }
            Some(_) => code::SIGNED_OUT,
            None => match self.need_socket() {
                code::OK => self.with(|r, now| r.join(&place, now)),
                e => e,
            },
        }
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
        match c.social.news() {
            Some(Heard::Me) => return Some(Told::Account),
            Some(h) => return Some(Told::Social(h)),
            None => {}
        }
        if let Some(h) = c.scores.news() {
            return Some(Told::Scores(h));
        }
        if let Some(server) = c.own.as_mut().and_then(|o| o.news.pop_front()) {
            return Some(Told::Room(Event::Pass { server, error: code::OK, text: String::new() }));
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

    /// The game has a socket of its own, on this port: it gives us what comes, and sends what we have to send. It may
    /// have another one for its next room.
    pub fn use_socket(&self, port: u16) -> i32 {
        let mut c = self.shared.lock();
        if c.theirs && port == c.rooms.port() {
            return code::OK;
        }
        if port == 0 || c.socket.is_some() || c.rooms.room().stage != Stage::None {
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
        self.shared.friends.notify_all();
        self.shared.identity.notify_all();
        self.shared.net.notify_all();
        self.shared.own.notify_all();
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
fn run_job(http: &Http, base: &str, job: Job, wait: Duration, network: &dyn Fn(Option<&str>)) -> Done {
    let ask = |method, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>| -> Result<Value, String> {
        let answer = http.send(method, &format!("{base}/v2/{path}"), headers, body, wait);
        network(answer.as_ref().err().map(String::as_str));
        match answer {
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
fn ask_beholder(shared: &Shared, jobs: &Receiver<Job>, base: &str, log: &Log) {
    let http = Http::default();
    // The player is only told that Infinity cannot be reached. Why is in the log, once until it answers.
    let away = std::cell::Cell::new(false);
    let network = |why: Option<&str>| {
        if let (false, Some(why)) = (away.replace(why.is_some()), why) {
            log.line(&format!("Beholder does not answer: {why}"));
        }
    };
    for job in jobs {
        let stop = shared.lock().stop;
        if stop && !matches!(job, Job::Withdraw { .. }) {
            continue;
        }
        let done = run_job(&http, base, job, if stop { GOODBYE } else { BEHOLDER_WAIT }, &network);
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
    let mut known = Known::default();
    let mut look = Instant::now();
    // The sign-in under way, and how the last one ended.
    let mut flow: Option<SignIn> = None;
    let mut ended = String::new();
    loop {
        let wish = shared.lock().wishes.pop_front();
        if wish.is_some() || flow.as_ref().is_some_and(|f| Instant::now() >= f.next) {
            sign_in(session, wish, &mut flow, &mut ended);
            look = Instant::now();
        }
        if Instant::now() >= look {
            look = Instant::now() + ACCOUNT_EVERY;
            let mut me = who(session, &mut known);
            if me.sign == Sign::In {
                (flow, ended) = (None, String::new());
            } else if let Some(f) = &flow {
                me = shown(f);
            } else if !ended.is_empty() {
                me.message = ended.clone();
            }
            let mut c = shared.lock();
            if me.sign == Sign::Out && c.wishes.iter().any(|w| matches!(w, Wish::Begin)) {
                me.message.clear();
            }
            if me.online || me.sign != Sign::In {
                let player = known.player.as_ref().filter(|_| me.sign == Sign::In).map(|(_, p)| p.clone());
                c.rooms.signed_in(player, shared.now());
            } else {
                c.rooms.expects_somebody(&me.id, shared.now());
            }
            if me.sign != Sign::In || (!me.id.is_empty() && !c.me.id.is_empty() && c.me.id != me.id) {
                c.social.forget();
                c.scores.forget();
            }
            if !c.looked || c.me != me {
                (c.looked, c.me, c.account_changed) = (true, me, true);
            }
            shared.friends.notify_all();
        }
        let next = flow.as_ref().map_or(look, |f| look.min(f.next));
        let (places, keys) = {
            let mut c = shared.lock();
            if c.stop {
                break;
            }
            let now = shared.now();
            let (places, keys) = (c.rooms.passes_due(now), c.rooms.keys_due(now));
            if places.is_empty() && !keys {
                if c.wishes.is_empty() {
                    let _ = shared.identity.wait_timeout(c, next.saturating_duration_since(Instant::now()));
                }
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

/// Makes the keys of servers' own accounts, and keeps them. A key takes a tenth of a second, which no frame has.
fn make_own(shared: &Shared, log: &Log) {
    let mut c = shared.lock();
    loop {
        let stop = c.stop;
        let Some(own) = &mut c.own else { return };
        if std::mem::take(&mut own.changed) {
            let mine = own.mine.clone();
            drop(c);
            if !mine.save() {
                log.line("the data folder cannot be written to: a server's own account is for this run only");
            }
            c = shared.lock();
        } else if stop {
            return;
        } else if let Some(a) = own.asked.front().cloned() {
            drop(c);
            let key = own::key(&shared.game, &a.name, &a.pin);
            c = shared.lock();
            let now = shared.now().unix;
            let Some(own) = &mut c.own else { return };
            // Unless the player asked for something else meanwhile.
            if let Some(n) = own.asked.iter().position(|b| b.which == a.which) {
                own.asked.remove(n);
                own.mine.put(&a.address, &a.name, key, a.create, now);
                own.changed = true;
                own.news.push_back(a.address);
            }
        } else {
            c = shared.own.wait(c).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// A step of the sign-in: what the player wants, or the next question.
fn sign_in(session: &Session, wish: Option<Wish>, flow: &mut Option<SignIn>, ended: &mut String) {
    let http = session.http();
    let step = match (wish, flow.as_mut()) {
        // One that is under way goes on: its code is on the screen.
        (Some(Wish::Begin), Some(_)) => return,
        (Some(Wish::Begin), None) => match SignIn::begin(http, session.identity(), session.app_key()) {
            Ok(f) => {
                ended.clear();
                *flow = Some(f);
                return;
            }
            Err(why) => Step::Over(why),
        },
        (Some(Wish::Name(name)), Some(f)) => f.name(http, &name),
        (Some(Wish::Name(_)), None) => return,
        (Some(Wish::Cancel), _) => Step::Over(String::new()),
        (Some(Wish::Out), _) => Step::Over(session.sign_out().err().unwrap_or_default()),
        (None, Some(f)) => f.poll(http),
        (None, None) => return,
    };
    let step = match step {
        Step::Done(a) => Step::Over(session.keep(&a).err().unwrap_or_default()),
        s => s,
    };
    if let Step::Over(why) = step {
        (*flow, *ended) = (None, why);
    }
}

/// The sign-in as the game shows it.
fn shown(f: &SignIn) -> Me {
    Me {
        sign: if f.suggested.is_some() { Sign::Choose } else { Sign::Open },
        name: f.suggested.clone().unwrap_or_default(),
        code: f.code.clone(),
        url: f.url.clone(),
        message: f.message.clone(),
        ..Me::default()
    }
}

/// The friends' thread.
fn ask_friends(shared: &Shared, session: &Session, mut list: RecordsList) {
    loop {
        // Not while the game waits for us: a sign-in may be on its way in there.
        let online = {
            let c = shared.lock();
            if c.stop {
                return;
            }
            c.me.sign == Sign::In && c.me.online
        };
        let number = if online { session.signed().map(|s| s.number).ok() } else { None };
        let job = {
            let mut c = shared.lock();
            let job = number.map_or(Err(FRIENDS_LOOK), |n| c.next(n, Instant::now()));
            match job {
                Ok(job) => job,
                Err(wait) => {
                    if !c.stop {
                        let _ = shared.friends.wait_timeout(c, wait.min(FRIENDS_LOOK));
                    }
                    continue;
                }
            }
        };
        let answer = match &job {
            Next::Social(work) => do_work(session, work, &shared.game),
            Next::Scores(work, ids) => ask_scores(session, &mut list, work, ids),
        };
        let (mut c, now) = (shared.lock(), Instant::now());
        // Somebody else may have signed in meanwhile: this is not for them.
        if c.me.sign != Sign::In {
            continue;
        }
        let (number, heading) = (number.unwrap_or_default(), c.heading());
        let s = &mut c.social;
        match job {
            Next::Scores(work, _) => c.scores.answered(&work, answer, now),
            Next::Social(work) => match (&work, answer) {
                (Work::Act(a), Ok(v)) => s.done(a, &v),
                (Work::Tell(place), Ok(_)) => s.told(number, place.clone(), now),
                (Work::List, Ok(v)) => s.list(&v, now),
                (Work::Ids, Ok(v)) => s.accounts(&v),
                (Work::Invites, Ok(v)) => s.invited(&v, heading.as_deref(), now),
                (Work::Wait(_), Ok(_)) => {}
                (work, Err(t)) => {
                    // A server in front of it that finds it away, as when it starts again, says nothing of what was told.
                    let away = matches!(&t, Trouble::Refused { code, .. } if code.starts_with("HTTP 5"));
                    if let (Work::Tell(place), false) = (work, away || t.passes() || t == Trouble::SignedOut) {
                        s.not_taken(number, place.clone(), now);
                    }
                    s.failed(work, &t, now);
                }
            },
        }
    }
}

/// What the friends' thread does.
enum Next {
    Social(Work),
    /// With the accounts of the player and their friends, for the rows that are about them.
    Scores(scores::Work, Vec<String>),
}

impl Core {
    /// Where the player is, or is on the way to. What they chose outside the game counts before the game hears of it.
    fn heading(&self) -> Option<String> {
        self.rooms.heading().or_else(|| self.play.clone())
    }

    /// What the friends' thread does next in this sign-in. Err: nothing for so long.
    fn next(&mut self, sign_in: u64, now: Instant) -> Result<Next, Duration> {
        let here = self.rooms.here();
        let until = match self.scores.work(now) {
            Ok(scores::Work::Rows(a)) if a.which == Which::Friends => match self.social.ids() {
                Some(mut ids) => {
                    ids.push(self.me.id.clone());
                    return Ok(Next::Scores(scores::Work::Rows(a), ids));
                }
                // Who they are is asked first.
                None => None,
            },
            // Played alone before the network said who this is.
            Ok(scores::Work::Send(_)) if self.me.id.is_empty() => Some(now + Duration::from_secs(1)),
            Ok(mut work) => {
                if let scores::Work::Send(r) = &mut work {
                    r.lines.iter_mut().filter(|l| l.id.is_empty()).for_each(|l| l.id = self.me.id.clone());
                }
                return Ok(Next::Scores(work, Vec::new()));
            }
            Err(until) => until,
        };
        match self.social.work(sign_in, here.as_ref(), now) {
            Work::Wait(at) => Err(until.map_or(at, |u| u.min(at)).saturating_duration_since(now)),
            work => Ok(Next::Social(work)),
        }
    }
}

/// Where the leaderboards are of a game that names no records server and is on no server: Beholder's list of the game
/// says it, from the page of the game's app.
struct RecordsList {
    log: Log,
    http: Http,
    url: String,
    /// The last one it named, which stays when it names none any more: nobody can say then whether that is meant.
    known: Option<String>,
    /// Why there is none.
    why: Trouble,
    /// It is asked again then.
    next: Option<Instant>,
}

impl RecordsList {
    fn new(log: Log, http: Http, beholder: &str, game: &str) -> RecordsList {
        let why = Trouble::Unreachable { retry: Duration::ZERO };
        RecordsList { log, http, url: format!("{beholder}/v2/{game}/listings"), known: None, why, next: None }
    }

    /// `https://host[:port]`; on a network of this computer alone, `http` too.
    fn good(&self, address: &str) -> bool {
        let http = Some(address).filter(|a| crate::http::is_local(&self.url) && crate::http::is_local(a));
        let rest = address.strip_prefix("https://").or(http.and_then(|a| a.strip_prefix("http://"))).unwrap_or("");
        let part = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
        (1..=200).contains(&rest.len()) && rest.chars().all(part)
    }

    fn address(&mut self, now: Instant) -> Result<String, Trouble> {
        if self.next.is_none_or(|n| n <= now) {
            let wait = self.ask();
            self.next = Some(now + wait);
        }
        self.known.clone().ok_or_else(|| self.why.clone())
    }

    /// How long that will do.
    fn ask(&mut self) -> Duration {
        let answer = self.http.send(Method::Get, &self.url, &[], None, BEHOLDER_WAIT);
        // Only Beholder's own word that there is none drops a result: not everything that answers is Beholder, one from before
        // this knew nothing of leaderboards, and one that has just started may not know the apps yet.
        let list = |r: &Reply| r.ok() && r.body["records"].is_string() || r.status == 404 && r.code() == "UNKNOWN_GAME";
        match answer {
            Ok(r) if list(&r) => {
                let named = r.body["records"].as_str().map(crate::base).filter(|a| self.good(a));
                if named.is_some() {
                    self.known = named;
                    return RECORDS_FOR;
                }
                if self.known.is_none() {
                    self.log.line(
                        "no leaderboards: the game names no records server and is on no server, and the list has none \
                         for it. It goes on the page of the game's app",
                    );
                }
                self.why = Trouble::Refused { code: "NO_RECORDS".into(), retry: NO_RECORDS_FOR };
                NO_RECORDS_FOR
            }
            Ok(Reply { retry_after, .. }) => self.away(retry_after),
            Err(_) => self.away(None),
        }
    }

    fn away(&mut self, wait: Option<Duration>) -> Duration {
        let retry = wait.unwrap_or_default().clamp(Duration::from_secs(5), NO_RECORDS_FOR);
        self.why = Trouble::Unreachable { retry };
        if self.known.is_some() { NO_RECORDS_FOR } else { retry }
    }
}

/// Asks the server that has the board, as `docs/records.md` says.
fn ask_scores(session: &Session, list: &mut RecordsList, work: &scores::Work, ids: &[String]) -> Result<Value, Trouble> {
    let (at, method, path, body) = match work {
        scores::Work::Send(r) => {
            let lines: Vec<Value> = r.lines.iter().map(Line::json).collect();
            (&r.at, Method::Post, format!("{}/results", r.board), Some(json!({"match": r.id, "lines": lines})))
        }
        scores::Work::Became(r) => (&r.at, Method::Get, format!("{}/results/{}", r.board, r.id), None),
        scores::Work::Rows(Ask { at, board, which, first, count }) => {
            let mut part = format!("first={first}&count={count}");
            let id = board.split_once(':').map_or(board.as_str(), |(id, period)| {
                if !period.is_empty() {
                    part = format!("period={period}&{part}");
                }
                id
            });
            match which {
                Which::All => (at, Method::Get, format!("{id}?{part}"), None),
                Which::AroundMe => (at, Method::Get, format!("{id}?{part}&around=me"), None),
                Which::Friends => (at, Method::Post, format!("{id}/among?{part}"), Some(json!({"ids": ids}))),
            }
        }
    };
    let at = if at.is_empty() { list.address(Instant::now())? } else { at.clone() };
    session.call_with_pass(&at, method, &format!("{at}/v1/boards/{path}"), body.as_ref())
}

fn do_work(session: &Session, work: &Work, game: &str) -> Result<Value, Trouble> {
    let (method, path, body) = match work {
        Work::Act(Act::Add(name)) => (Method::Post, "/friends".into(), Some(json!({"name": name}))),
        Work::Act(Act::Remove(name)) => (Method::Delete, format!("/friends/{name}"), None),
        Work::Act(Act::Invite(name, at, called)) => {
            let data = social::invitation(at, called);
            (Method::Post, "/invites".into(), Some(json!({"to": [name], "data": data, "game": game})))
        }
        Work::Act(Act::Call(at, called, why)) => {
            let data = social::invitation(at, called);
            (Method::Post, "/invites".into(), Some(json!({"to": [], "data": data, "game": game, "say": why.json()})))
        }
        Work::Tell(w) => {
            let mut body = json!({"game": game, "server": w.address, "joinable": w.joinable});
            if let Some(d) = &w.detail {
                body["detail"] = d.json();
            }
            (Method::Put, "/presence/activity".into(), Some(body))
        }
        Work::List => (Method::Get, "/friends?accounts=1".into(), None),
        Work::Ids => return session.friend_accounts(),
        Work::Invites => (Method::Get, format!("/invites?game={game}"), None),
        Work::Wait(_) => return Ok(Value::Null),
    };
    session.call(method, &path, body.as_ref(), QUICK)
}

/// What the Identity service said of a sign-in, by its number.
#[derive(Default)]
struct Known {
    /// The account's id.
    player: Option<(u64, Player)>,
    /// What this computer knows that account by.
    mark: String,
    /// Why it gives this game no pass, and until when it is not asked again.
    no: Option<(u64, Instant, Trouble)>,
}

/// Who is signed in on this computer, and whether the service says so too.
fn who(session: &Session, known: &mut Known) -> Me {
    let r = session.signed().and_then(|s| {
        if let Some((_, p)) = known.player.as_ref().filter(|(n, _)| *n == s.number) {
            return Ok(p.clone());
        }
        if let Some((.., why)) = known.no.as_ref().filter(|(n, until, _)| *n == s.number && Instant::now() < *until) {
            return Err(why.clone());
        }
        // The account's id is in every pass: one made out to nobody tells it.
        let token = session.token_for(SELF).inspect_err(|t| {
            known.no = matches!(t, Trouble::Refused { .. }).then(|| (s.number, Instant::now() + t.retry(), t.clone()));
        })?;
        let id = crate::token::account_of(&token).unwrap_or_default();
        let p = Player { name: crate::clean(&s.name, 31), id, since: 0, until: 0, platform: crate::token::HERE };
        known.player = Some((s.number, p.clone()));
        known.mark =
            session.name_and_mark().filter(|(name, _)| *name == s.name).map(|(_, mark)| mark).unwrap_or_default();
        Ok(p)
    });
    let (sign, online) = (Sign::In, true);
    match r {
        Ok(p) => Me { sign, online, name: p.name, id: p.id, ..Me::default() },
        Err(Trouble::SignedOut) => Me::default(),
        Err(t) => {
            let (name, mark) = session.name_and_mark().unwrap_or_default();
            let wait = matches!(&t, Trouble::Unreachable { .. })
                || matches!(&t, Trouble::Refused { code, .. } if code == "RATE_LIMITED" || code.starts_with("HTTP 5"));
            if wait {
                // By its key, so that a new name is no other player.
                let same = known.player.as_ref().filter(|_| !mark.is_empty() && mark == known.mark);
                let id = same.map(|(_, p)| p.id.clone()).unwrap_or_default();
                return Me { sign, name, id, ..Me::default() };
            }
            Me { sign: Sign::Held, name, message: t.words(), ..Me::default() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While the service is away, a new name is no other player, and another account is no old friend.
    #[test]
    fn a_renamed_player_is_the_same_without_the_network() {
        use crate::account::{self, Account, Secret};
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let up = Arc::new(AtomicBool::new(true));
        let is_up = up.clone();
        let token = crate::token::tests::sign(&SigningKey::from_bytes(&[3; 32]), "Ann", SELF, 1000);
        let (url, _) = crate::session::tests::serve(Arc::new(move |s| match s.line.as_str() {
            _ if !is_up.load(Relaxed) => (503, Value::Null, ""),
            "POST /identity/v1/presence" => {
                (200, serde_json::json!({"token": "t", "name": "Ann", "uid": "uid-Ann"}), "")
            }
            _ => (200, serde_json::json!({ "token": token }), ""),
        }));
        let dir = std::env::temp_dir().join(format!("infinity-sdk-renamed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, key: &str| {
            let secret = Secret::new(format!("d.{}.{}", key.repeat(4), "1b".repeat(16)));
            account::put(&dir.join(account::FILE), &url, &Account { name: name.into(), secret }, true).unwrap();
        };
        let app = AppKey::read("app_testgame_01").unwrap();
        let session = Session::new(Log::default(), Http::default(), &url, app, Some(dir.clone()));
        let mut known = Known::default();
        let mut look = |online: bool| {
            let me = who(&session, &mut known);
            assert_eq!((me.sign, me.online), (Sign::In, online), "{me:?}");
            (me.name, me.id)
        };
        let is = |name: &str, id: &str| (name.to_string(), id.to_string());
        put("Ann", "0a");
        assert_eq!(look(true), is("Ann", "uid-Ann"));
        up.store(false, Relaxed);
        put("Anna", "0a");
        assert_eq!(look(false), is("Anna", "uid-Ann"));
        put("Bob", "0b");
        assert_eq!(look(false), is("Bob", ""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_list_says_where_the_leaderboards_are() {
        use serde_json::json;
        type Said = (u16, Value, &'static str);
        let says: Arc<Mutex<Said>> = Arc::new(Mutex::new((200, Value::Null, "")));
        let it = says.clone();
        let (url, seen) = crate::session::tests::serve(Arc::new(move |_| it.lock().unwrap().clone()));
        let lines = Arc::new(Mutex::new(0));
        let to = lines.clone();
        let log = Log::new(move |_| *to.lock().unwrap() += 1);
        let mut list = RecordsList::new(log, Http::default(), &url, "testgame");
        let start = Instant::now();
        let mut at = |secs, said: Said| {
            *says.lock().unwrap() = said;
            list.address(start + Duration::from_secs(secs))
        };
        let named = |a: &str| (200, json!({"items": [], "records": a}), "");
        let none = Err(Trouble::Refused { code: "NO_RECORDS".into(), retry: NO_RECORDS_FOR });
        let away = |secs| Err(Trouble::Unreachable { retry: Duration::from_secs(secs) });
        assert_eq!(at(0, named("")), none);
        assert_eq!(at(59, named("https://records.example.net")), none, "it was asked a moment ago");
        assert_eq!((seen.lock().unwrap().len(), *lines.lock().unwrap()), (1, 1), "asked once, and said why");
        assert_eq!(seen.lock().unwrap()[0].line, "GET /v2/testgame/listings");
        assert_eq!(at(60, (404, json!({"error": {"code": "UNKNOWN_GAME"}}), "")), none);
        // Whatever isn't Beholder's own word says nothing, and a result is kept.
        assert_eq!(at(120, (503, Value::Null, "Retry-After: 7\r\n")), away(7));
        assert_eq!(at(126, named("https://records.example.net")), away(7), "nor is it asked before that");
        assert_eq!(at(127, (429, Value::Null, "Retry-After: 900\r\n")), away(60));
        assert_eq!(at(187, (200, json!("Welcome"), "")), away(5));
        assert_eq!(at(192, (404, Value::Null, "")), away(5));
        assert_eq!(at(197, (200, json!({"items": []}), "")), away(5), "a Beholder that knows nothing of leaderboards");
        let long = format!("https://{}", "a".repeat(201));
        let odd = ["", "http://records.example.net", "https://", "https://a/b", "https://a?b", "https://a@b", "https://a b"];
        let mut now = 202;
        for a in odd.into_iter().chain(["https://a\nb", long.as_str()]) {
            assert_eq!(at(now, named(a)), none, "{a:?}");
            now += 60;
        }
        let one = Ok("https://records.example.net:8443".to_string());
        assert_eq!(at(now, named("https://Records.example.net:8443/")), one);
        // It stays until there is another: the list is away, or forgot it.
        assert_eq!(at(now + 600, (503, Value::Null, "")), one);
        assert_eq!(at(now + 660, named("")), one);
        assert_eq!(at(now + 720, named("https://new.example.net")), Ok("https://new.example.net".into()));
        assert!(!RecordsList::new(Log::default(), Http::default(), crate::BEHOLDER, "x").good("http://127.0.0.1:80"));
    }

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
        for (app_key, version, why) in [
            ("", "1", "is no App ID"),
            ("Test Game", "1", "is no App ID"),
            ("secret_test_abc", "1", "the app's secret"),
            ("test", "", "not a version"),
            ("app_test_01", "1/2", "not a version"),
        ] {
            let said = Arc::new(Mutex::new(String::new()));
            let to = said.clone();
            let log = Log::new(move |l| *to.lock().unwrap() = l.into());
            let s = Settings { app_key: app_key.into(), version: version.into(), log, ..Settings::default() };
            assert!(Infinity::open(s).is_none());
            assert!(said.lock().unwrap().contains(why), "{app_key} {version}");
        }
    }
}
