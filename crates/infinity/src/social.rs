// SPDX-License-Identifier: MIT
//! Friends and invitations, as pure logic: what the Identity service answers goes in, and out comes what the game shows
//! and what is to be asked next.
//!
//! Friends learn where a player is by an address. A server has one; a room gets one made from its code
//! ([`room_address`]), and a hidden room tells nobody its code but those who are invited.

use crate::account::name_ok;
use crate::session::Trouble;
use crate::{clean, code, listing};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// How often the list and the invitations are asked for: usually, and while the player looks at them.
const LIST_EVERY: Duration = Duration::from_secs(30);
const INVITES_EVERY: Duration = Duration::from_secs(10);
const LOOKING_EVERY: Duration = Duration::from_secs(4);
/// The player is looking for as long as the game asked this lately.
const LOOKING: Duration = Duration::from_secs(5);
/// The service keeps an invitation for as long.
const INVITE_FOR: Duration = Duration::from_secs(300);
/// What the player does in the game changes often, and the service takes 30 changes a minute.
const DETAIL_EVERY: Duration = Duration::from_secs(5);
/// The service lets one call to all friends through in as long.
const CALL_EVERY: Duration = Duration::from_secs(65);
/// The most things the player may have asked for that are not done yet.
const ASKED: usize = 32;

/// The most numbers in a [`Note`].
pub const NUMBERS: usize = 4;

const ROOM: &str = ".code.infinity.invalid";
/// Where a player is who plays, but where nobody can follow.
const NOWHERE: &str = "https://nowhere.infinity.invalid";

/// The ids [`Social::place_of`] knows begin with these. No room's id has a dot in it.
const FRIEND: &str = "f.";
const INVITE: &str = "i.";

fn room_address(code: &str) -> String {
    format!("https://{}{ROOM}", code.to_ascii_lowercase())
}

/// Where somebody plays: a room's code, or a server's address.
pub fn place_at(address: &str) -> Option<String> {
    let address = address.trim().trim_end_matches('/');
    let host = address.strip_prefix("https://").or_else(|| address.strip_prefix("http://"))?;
    match host.strip_suffix(ROOM) {
        Some(code) => listing::read_code(code),
        None => (!host.is_empty() && !host.ends_with(".invalid") && address.len() <= 200).then(|| address.into()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Offline,
    Online,
    Playing,
    /// Wants to be friends.
    AsksYou,
    /// Was asked, and has not answered.
    Asked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Friend {
    pub name: String,
    /// The account. Empty until the service said it.
    pub id: String,
    pub state: State,
    pub avatar: String,
    /// What they play, for the player to read.
    pub game: String,
    /// This game, where the player can follow: a room's code, or a server's address.
    pub place: Option<String>,
}

impl Friend {
    /// What [`crate::run::Infinity::join`] takes to follow them.
    pub fn join(&self) -> String {
        self.place.as_ref().map_or_else(String::new, |_| format!("{FRIEND}{}", self.name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub from: String,
    /// The room's or server's name.
    pub text: String,
    place: String,
    at: Instant,
}

impl Invite {
    pub fn id(&self) -> String {
        format!("{INVITE}{}", self.from)
    }

    /// It is to one of these.
    fn leads_to(&self, at: Option<&str>, server: Option<&str>) -> bool {
        [at, server].into_iter().flatten().any(|p| p == self.place)
    }
}

/// What the game says to friends: the key of a text of its app, and the numbers that go into it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    key: String,
    numbers: Vec<(String, u32)>,
}

impl Note {
    /// None: the service would not take it.
    pub fn new(key: &str, numbers: Vec<(String, u32)>) -> Option<Note> {
        let word = |t: &str| {
            (1..=24).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        let twice = |n: usize, name: &str| numbers[..n].iter().any(|(before, _)| before == name);
        let number =
            |(n, (name, value)): (usize, &(String, u32))| word(name) && name != "player" && *value <= 9999 && !twice(n, name);
        let good = word(key) && numbers.len() <= NUMBERS && numbers.iter().enumerate().all(number);
        good.then(|| Note { key: key.into(), numbers })
    }

    pub fn json(&self) -> Value {
        let params: serde_json::Map<_, _> = self.numbers.iter().map(|(n, v)| (n.clone(), json!(v))).collect();
        json!({"key": self.key, "params": params})
    }
}

/// What the player asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Add(String),
    Remove(String),
    /// Where to, and what it is called.
    Invite(String, String, String),
    /// All friends. Where to, what it is called, and why.
    Call(String, String, Note),
}

impl Act {
    fn name(&self) -> &str {
        match self {
            Act::Add(n) | Act::Remove(n) | Act::Invite(n, ..) => n,
            Act::Call(..) => "",
        }
    }
}

/// Where this player is, for their friends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whereabouts {
    pub address: String,
    pub joinable: bool,
    /// What they do there.
    pub detail: Option<Note>,
}

/// A room as those outside may know it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    pub code: String,
    pub name: String,
    pub hidden: bool,
    pub full: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The player's own picture is another one.
    Me,
    /// The list is another one.
    Friends,
    Invite {
        from: String,
        id: String,
        text: String,
    },
    /// What the player asked for about this one is done, or not.
    Asked {
        name: String,
        error: i32,
        text: String,
    },
}

/// What to ask the service now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    Act(Act),
    Tell(Whereabouts),
    List,
    Ids,
    Invites,
    /// Nothing before this.
    Wait(Instant),
}

pub struct Social {
    game: String,
    friends: Vec<Friend>,
    /// The accounts of the friends, by name, and whether they are to be asked for.
    ids: HashMap<String, String>,
    ids_due: bool,
    pub avatar: String,
    invites: Vec<Invite>,
    acts: VecDeque<Act>,
    heard: VecDeque<Heard>,
    /// The game last asked for the list or the invitations.
    looked: Option<Instant>,
    /// When these were last asked for.
    listed: Option<Instant>,
    invited: Option<Instant>,
    /// Nothing is asked before this: the service said so, or does not answer.
    rest: Option<Instant>,
    /// What it was last told, and in which sign-in: another one begins with nothing.
    told: Option<(u64, Whereabouts, Instant)>,
    /// What the game says the player does.
    detail: Option<Note>,
    /// The one that the service did not take, in this sign-in: it is left out, and all the rest is told.
    refused: Option<(u64, Note)>,
    /// When all friends were last called.
    called: Option<Instant>,
    /// The server the game says it plays on.
    server: Option<String>,
    /// Somebody else shows the invitations.
    leave_invites: bool,
}

fn words(t: &Trouble) -> String {
    match t {
        Trouble::Refused { code, .. } => match code.as_str() {
            "FRIEND_UNKNOWN" => "There is no player of that name.".into(),
            "FRIEND_SELF" => "That is your own name.".into(),
            "REQUEST_NOT_FOUND" => "There is no such request any more.".into(),
            _ => t.words(),
        },
        _ => t.words(),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let pair = |p: &[u8]| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok();
    (text.len().is_multiple_of(2) && text.len() <= 1024).then(|| text.as_bytes().chunks(2).map(pair).collect())?
}

/// What an invitation carries: at most 512 bytes.
pub fn invitation(address: &str, name: &str) -> String {
    hex(json!({"v": 1, "at": address, "name": name}).to_string().as_bytes())
}

impl Social {
    pub fn new(game: &str) -> Social {
        Social {
            game: game.into(),
            friends: Vec::new(),
            ids: HashMap::new(),
            ids_due: false,
            avatar: String::new(),
            invites: Vec::new(),
            acts: VecDeque::new(),
            heard: VecDeque::new(),
            looked: None,
            listed: None,
            invited: None,
            rest: None,
            told: None,
            detail: None,
            refused: None,
            called: None,
            server: None,
            leave_invites: false,
        }
    }

    /// Leaves the invitations to somebody else: the service gives each only once.
    pub fn leaving_invites(mut self, yes: bool) -> Social {
        self.leave_invites = yes;
        self
    }

    /// Another player, or nobody: nothing of the last one's stays.
    pub fn forget(&mut self) {
        let had = !self.friends.is_empty();
        *self = Social {
            server: self.server.take(),
            detail: self.detail.take(),
            looked: self.looked,
            leave_invites: self.leave_invites,
            ..Social::new(&self.game)
        };
        if had {
            self.heard.push_back(Heard::Friends);
        }
    }

    pub fn news(&mut self) -> Option<Heard> {
        self.heard.pop_front()
    }

    fn looking(&self, now: Instant) -> bool {
        self.looked.is_some_and(|at| now.duration_since(at) < LOOKING)
    }

    /// The player looks at them now. True: they begin to, and what is shown may be old.
    pub fn look(&mut self, now: Instant) -> bool {
        let begins = !self.looking(now);
        self.looked = Some(now);
        begins
    }

    pub fn friends(&self) -> Vec<Friend> {
        self.friends.clone()
    }

    /// The accounts of the friends. None: not known yet.
    pub fn ids(&self) -> Option<Vec<String>> {
        let known = self.listed.is_some() && !self.ids_due;
        known.then(|| self.friends.iter().map(|f| f.id.clone()).filter(|id| !id.is_empty()).collect())
    }

    /// `at`: where the player is, or is on the way to.
    pub fn invites(&mut self, at: Option<&str>, now: Instant) -> Vec<Invite> {
        let server = self.server.as_deref();
        self.invites.retain(|i| now.duration_since(i.at) < INVITE_FOR && !i.leads_to(at, server));
        self.invites.clone()
    }

    pub fn dismiss(&mut self, id: &str) -> i32 {
        let before = self.invites.len();
        self.invites.retain(|i| i.id() != id);
        if self.invites.len() < before { code::OK } else { code::GONE }
    }

    /// Where the friend or the inviter behind this id is. None: it is not such an id. An invitation is used up.
    pub fn place_of(&mut self, id: &str) -> Option<Result<String, i32>> {
        if let Some(name) = id.strip_prefix(FRIEND) {
            let friend = self.friends.iter().find(|f| f.name.eq_ignore_ascii_case(name));
            return Some(friend.and_then(|f| f.place.clone()).ok_or(code::GONE));
        }
        id.starts_with(INVITE).then(|| {
            let at = self.invites.iter().position(|i| i.id() == id).ok_or(code::GONE)?;
            Ok(self.invites.remove(at).place)
        })
    }

    /// The server the game is on.
    pub fn server(&self) -> Option<&str> {
        self.server.as_deref()
    }

    /// The game is on this server now.
    pub fn playing_on(&mut self, address: Option<&str>) -> i32 {
        let at = address.map(|a| place_at(a).filter(|p| p.contains("://")));
        if at == Some(None) {
            return code::ARGUMENT;
        }
        self.server = at.flatten();
        code::OK
    }

    /// What the player does now, for their friends to read. None: nothing to tell. True: it is news.
    pub fn doing(&mut self, detail: Option<Note>) -> bool {
        let news = self.detail != detail;
        self.detail = detail;
        news
    }

    fn act(&mut self, act: Act) -> i32 {
        match matches!(act, Act::Call(..)) || name_ok(act.name()) {
            true if self.acts.len() < ASKED => {
                self.acts.push_back(act);
                code::WAIT
            }
            true => code::REFUSED,
            false => code::ARGUMENT,
        }
    }

    pub fn add(&mut self, name: &str) -> i32 {
        self.act(Act::Add(name.trim().into()))
    }

    pub fn remove(&mut self, name: &str) -> i32 {
        self.act(Act::Remove(name.trim().into()))
    }

    /// Where an invitation leads, and what that is called.
    fn door(&self, room: Option<&Here>) -> Option<(String, String)> {
        match (room, &self.server) {
            (Some(r), _) => Some((room_address(&r.code), r.name.clone())),
            (None, Some(s)) => Some((s.clone(), String::new())),
            (None, None) => None,
        }
    }

    /// Invites a friend to where this player is.
    pub fn invite(&mut self, name: &str, room: Option<&Here>) -> i32 {
        let Some((at, called)) = self.door(room) else { return code::GONE };
        self.act(Act::Invite(name.trim().into(), at, called))
    }

    /// Calls all friends to where this player is, and says why. REFUSED: they were called a moment ago.
    pub fn call(&mut self, why: Note, room: Option<&Here>, now: Instant) -> i32 {
        let Some((at, called)) = self.door(room) else { return code::GONE };
        if self.called.is_some_and(|at| now.duration_since(at) < CALL_EVERY) {
            return code::REFUSED;
        }
        let r = self.act(Act::Call(at, called, why));
        if r == code::WAIT {
            self.called = Some(now);
        }
        r
    }

    fn whereabouts(&self, sign_in: u64, room: Option<&Here>) -> Whereabouts {
        let taken = |d: &&Note| !self.refused.as_ref().is_some_and(|(n, no)| *n == sign_in && no == *d);
        let detail = self.detail.as_ref().filter(taken);
        let at = |address: String, joinable| Whereabouts { address, joinable, detail: detail.cloned() };
        match (room, &self.server) {
            // Its code opens it: friends do not learn it either, nor what goes on in there.
            (Some(r), _) if r.hidden => Whereabouts { detail: None, ..at(NOWHERE.into(), false) },
            (Some(r), _) => at(room_address(&r.code), !r.full),
            (None, Some(s)) => at(s.clone(), true),
            (None, None) => at(NOWHERE.into(), false),
        }
    }

    /// What to ask next, in the sign-in with this number.
    pub fn work(&mut self, sign_in: u64, room: Option<&Here>, now: Instant) -> Work {
        // What the player waits for is tried at once, whatever went wrong before.
        if let Some(a) = self.acts.pop_front() {
            return Work::Act(a);
        }
        if let Some(rest) = self.rest.filter(|r| *r > now) {
            return Work::Wait(rest);
        }
        let place = self.whereabouts(sign_in, room);
        // The service takes shorter ids than the list of rooms does.
        let tell = match &self.told {
            _ if self.game.len() > 24 => None,
            Some((n, was, _)) if *n == sign_in && *was == place => None,
            Some((n, was, at)) if *n == sign_in && (&was.address, was.joinable) == (&place.address, place.joinable) => {
                Some(*at + DETAIL_EVERY)
            }
            _ => Some(now),
        };
        if tell.is_some_and(|at| at <= now) {
            return Work::Tell(place);
        }
        let wait = |until: Instant| Work::Wait(tell.map_or(until, |at| at.min(until)));
        let looking = self.looking(now);
        let due = |last: Option<Instant>, every: Duration| {
            last.map_or(now, |at| at + if looking { LOOKING_EVERY } else { every })
        };
        let (list, invites) = (due(self.listed, LIST_EVERY), due(self.invited, INVITES_EVERY));
        match () {
            _ if list <= now => Work::List,
            _ if self.ids_due => Work::Ids,
            _ if self.leave_invites => wait(list),
            _ if invites <= now => Work::Invites,
            _ => wait(list.min(invites)),
        }
    }

    /// An answer that was no answer: a pause, and the player hears of what they asked for.
    pub fn failed(&mut self, work: &Work, t: &Trouble, now: Instant) {
        match work {
            Work::Act(a) => {
                if let Act::Call(..) = a {
                    self.called = None;
                }
                self.heard.push_back(Heard::Asked { name: a.name().into(), error: t.error(), text: words(t) })
            }
            _ => self.rest = Some(now + t.retry()),
        }
    }

    pub fn told(&mut self, sign_in: u64, place: Whereabouts, now: Instant) {
        self.told = Some((sign_in, place, now));
    }

    /// The service does not take it, and would not the next time either. Without what the player does it is tried once more:
    /// friends do not keep what they read before.
    pub fn not_taken(&mut self, sign_in: u64, place: Whereabouts, now: Instant) {
        match place.detail {
            Some(d) => self.refused = Some((sign_in, d)),
            None => self.told(sign_in, place, now),
        }
    }

    /// What the player asked for is done.
    pub fn done(&mut self, act: &Act, answer: &Value) {
        let (mut error, mut text) = (code::OK, String::new());
        let name = act.name().to_string();
        match act {
            Act::Add(_) if answer["state"] == "accepted" => text = format!("You and {name} are friends now."),
            Act::Add(_) => text = format!("You asked {name} to be friends."),
            Act::Remove(_) => {}
            Act::Invite(..) if answer["sent"].as_array().is_some_and(|s| !s.is_empty()) => {
                text = format!("You invited {name}.")
            }
            Act::Invite(..) => (error, text) = (code::REFUSED, "Only friends can be invited.".into()),
            Act::Call(..) if answer["sent"].as_array().is_some_and(|s| !s.is_empty()) => {
                text = "You called your friends.".into()
            }
            Act::Call(..) => (error, text) = (code::REFUSED, "You have no friends on Infinity yet.".into()),
        }
        if !matches!(act, Act::Invite(..) | Act::Call(..)) {
            self.listed = None;
        }
        self.heard.push_back(Heard::Asked { name, error, text });
    }

    pub fn list(&mut self, answer: &Value, now: Instant) {
        self.listed = Some(now);
        let mine = self.game.clone();
        let named = |v: &Value| v["name"].as_str().filter(|n| name_ok(n)).map(String::from);
        let ids = &self.ids;
        let friend = |v: &Value| {
            let name = named(v)?;
            let state = match v["state"].as_str() {
                Some("playing") => State::Playing,
                Some("online") => State::Online,
                _ => State::Offline,
            };
            let here = v["joinable"] == true && v["game"].as_str() == Some(&mine);
            let id = v["uid"].as_str().map(|id| clean(id, 63)).or_else(|| ids.get(&name).cloned());
            Some(Friend {
                id: id.unwrap_or_default(),
                name,
                state,
                avatar: picture(&v["avatarUrl"]),
                game: clean(v["gameName"].as_str().or(v["game"].as_str()).unwrap_or_default(), 47),
                place: v["server"].as_str().filter(|_| here).and_then(place_at),
            })
        };
        let some = |list: &str, state: State| {
            let one = move |v: &Value| {
                let (id, avatar, game) = Default::default();
                Some(Friend { name: named(v)?, id, state, avatar, game, place: None })
            };
            answer[list].as_array().into_iter().flatten().filter_map(one).collect::<Vec<_>>()
        };
        // Those who wait for an answer come first.
        let mut all = some("incoming", State::AsksYou);
        let mut friends: Vec<_> = answer["friends"].as_array().into_iter().flatten().filter_map(friend).collect();
        friends.sort_by_key(|f| match f.state {
            State::Playing => 0,
            State::Online => 1,
            _ => 2,
        });
        all.extend(friends);
        all.extend(some("outgoing", State::Asked));
        let avatar = picture(&answer["myAvatarUrl"]);
        if avatar != self.avatar {
            self.avatar = avatar;
            self.heard.push_back(Heard::Me);
        }
        let nameless = |f: &Friend| f.id.is_empty() && !matches!(f.state, State::AsksYou | State::Asked);
        let unknown = all.iter().any(nameless);
        // Once for each change of the list: one the service does not know stays without.
        self.ids_due = unknown && all != self.friends;
        if all != self.friends {
            self.friends = all;
            self.heard.push_back(Heard::Friends);
        }
    }

    /// The friends' accounts.
    pub fn accounts(&mut self, answer: &Value) {
        self.ids_due = false;
        let one = |v: &Value| Some((v["name"].as_str()?.to_string(), clean(v["uid"].as_str()?, 63)));
        self.ids = answer["friendAccounts"].as_array().into_iter().flatten().filter_map(one).collect();
        let mut changed = false;
        for f in &mut self.friends {
            if let Some(id) = self.ids.get(&f.name).filter(|id| **id != f.id) {
                f.id = id.clone();
                changed = true;
            }
        }
        if changed {
            self.heard.push_back(Heard::Friends);
        }
    }

    /// Invitations that came: the service gives each once. One to where the player is, or is on the way to (`at`), asks
    /// nothing any more: they followed it from outside the game.
    pub fn invited(&mut self, answer: &Value, at: Option<&str>, now: Instant) {
        self.invited = Some(now);
        for v in answer["invites"].as_array().into_iter().flatten().take(16) {
            let read = || {
                let from = v["from"].as_str().filter(|n| name_ok(n))?;
                let data: Value = serde_json::from_slice(&unhex(v["data"].as_str()?)?).ok()?;
                let place = place_at(data["at"].as_str().filter(|_| data["v"] == 1)?)?;
                let text = clean(data["name"].as_str().unwrap_or_default(), 60);
                Some(Invite { from: from.into(), text, place, at: now })
            };
            // One in another form is the game's own, from before it used this.
            let Some(i) = read() else { continue };
            self.invites.retain(|old| old.from != i.from);
            if i.leads_to(at, self.server.as_deref()) {
                continue;
            }
            self.heard.push_back(Heard::Invite { from: i.from.clone(), id: i.id(), text: i.text.clone() });
            self.invites.push(i);
        }
    }
}

/// A picture's address, when it is one the game may load.
fn picture(v: &Value) -> String {
    v.as_str()
        .filter(|u| u.starts_with("https://") && u.len() < 256 && !u.contains(char::is_whitespace))
        .unwrap_or("")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(code: &str) -> Here {
        Here { code: code.into(), name: "Ann's room".into(), hidden: false, full: false }
    }

    fn heard(s: &mut Social) -> Vec<Heard> {
        std::iter::from_fn(|| s.news()).collect()
    }

    fn friend(name: &str, game: &str, server: &str, joinable: bool) -> Value {
        json!({"friends": [{"name": name, "state": "playing", "game": game, "gameName": "Test Game", "server": server, "joinable": joinable}]})
    }

    #[test]
    fn places_are_rooms_or_servers() {
        let at = room_address("K7Q2-M9XD");
        assert_eq!(at, "https://k7q2-m9xd.code.infinity.invalid", "the service takes it as a server's address");
        assert_eq!(place_at(&at).as_deref(), Some("K7Q2-M9XD"));
        assert_eq!(place_at(" https://play.example.net:7000/ ").as_deref(), Some("https://play.example.net:7000"));
        for bad in ["", "K7Q2-M9XD", "javascript:x", "https://", NOWHERE, "https://bad.code.infinity.invalid"] {
            assert_eq!(place_at(bad), None, "{bad}");
        }
    }

    #[test]
    fn friends_are_followed_only_where_that_works() {
        let mut s = Social::new("testgame");
        let now = Instant::now();
        s.list(&friend("Bob", "testgame", &room_address("K7Q2-M9XD"), true), now);
        assert_eq!(heard(&mut s), [Heard::Friends]);
        let f = &s.friends()[0];
        assert_eq!((f.state, f.game.as_str(), f.join().as_str()), (State::Playing, "Test Game", "f.Bob"));
        assert_eq!(s.place_of("f.bob"), Some(Ok("K7Q2-M9XD".into())));
        assert_eq!(s.place_of("K7Q2-M9XD"), None, "a room's own code is no friend's");
        s.list(&friend("Bob", "testgame", &room_address("K7Q2-M9XD"), true), now);
        assert_eq!(heard(&mut s), [], "nothing changed");
        for (game, server, joinable) in [
            ("other", "https://a.example", true),
            ("testgame", NOWHERE, true),
            ("testgame", "https://a.example", false),
        ] {
            s.list(&friend("Bob", game, server, joinable), now);
            assert_eq!(s.friends()[0].join(), "", "{game} {server}");
            assert_eq!(s.place_of("f.Bob"), Some(Err(code::GONE)));
        }
        // Requests come before friends, and those that were sent after them. Names nobody can have are left out.
        let all = json!({"friends": [{"name": "Bob", "state": "offline"}, {"name": "<b>", "state": "online"}],
            "incoming": [{"name": "Cid"}], "outgoing": [{"name": "Dan"}], "myAvatarUrl": "javascript:x"});
        s.list(&all, now);
        let short: Vec<_> = s.friends().into_iter().map(|f| (f.name, f.state)).collect();
        assert_eq!(
            short,
            [("Cid".into(), State::AsksYou), ("Bob".into(), State::Offline), ("Dan".into(), State::Asked)]
        );
        assert_eq!(s.avatar, "");
        heard(&mut s);
        s.forget();
        assert_eq!((heard(&mut s), s.friends()), (vec![Heard::Friends], vec![]), "they are not the next player's");
    }

    #[test]
    fn a_hidden_room_tells_its_code_only_to_the_invited() {
        let mut s = Social::new("testgame");
        let open = here("K7Q2-M9XD");
        let hidden = Here { hidden: true, ..open.clone() };
        assert_eq!(s.whereabouts(1, Some(&hidden)), Whereabouts { address: NOWHERE.into(), joinable: false, detail: None });
        assert_eq!(s.whereabouts(1, Some(&open)), Whereabouts { address: room_address("K7Q2-M9XD"), joinable: true, detail: None });
        assert!(!s.whereabouts(1, Some(&Here { full: true, ..open })).joinable);
        assert_eq!(s.invite("Bob", None), code::GONE, "nowhere to invite to");
        assert_eq!(s.invite("B b", Some(&hidden)), code::ARGUMENT);
        assert_eq!(s.invite("Bob", Some(&hidden)), code::WAIT);
        let Work::Act(Act::Invite(to, at, name)) = s.work(1, None, Instant::now()) else { panic!() };
        assert_eq!((to.as_str(), place_at(&at).as_deref()), ("Bob", Some("K7Q2-M9XD")));

        let mut bob = Social::new("testgame");
        let now = Instant::now();
        let old = json!({"from": "Cid", "data": "00ff"});
        let came = json!({"invites": [old, {"from": "Ann", "data": invitation(&at, &name)}]});
        bob.invited(&came, None, now);
        bob.invited(&came, None, now);
        let told = Heard::Invite { from: "Ann".into(), id: "i.Ann".into(), text: "Ann's room".into() };
        assert_eq!(heard(&mut bob), [told.clone(), told]);
        assert_eq!(bob.invites(None, now).len(), 1, "the newer one stands for the older");
        assert_eq!(bob.place_of("i.Ann"), Some(Ok("K7Q2-M9XD".into())));
        assert_eq!(bob.place_of("i.Ann"), Some(Err(code::GONE)), "used up");
        bob.invited(&came, None, now);
        assert_eq!((bob.dismiss("i.Ann"), bob.dismiss("i.Ann")), (code::OK, code::GONE));
        bob.invited(&came, None, now);
        assert!(bob.invites(None, now + INVITE_FOR).is_empty(), "it does not wait forever");
    }

    #[test]
    fn an_invitation_to_where_the_player_is_asks_nothing() {
        let now = Instant::now();
        let from = |who: &str, at: &str| json!({"invites": [{"from": who, "data": invitation(at, "")}]});
        let (room, server) = (from("Ann", &room_address("K7Q2-M9XD")), from("Cid", "https://play.example.net:7000"));
        let mut s = Social::new("testgame");
        s.invited(&room, Some("K7Q2-M9XD"), now);
        assert_eq!(s.playing_on(Some("https://play.example.net:7000/")), code::OK);
        s.invited(&server, None, now);
        assert!(heard(&mut s).is_empty() && s.invites(None, now).is_empty());

        // Elsewhere it is news. It ends when the player gets there another way.
        assert_eq!(s.playing_on(None), code::OK);
        s.invited(&room, Some("2222-3333"), now);
        s.invited(&server, None, now);
        assert_eq!((heard(&mut s).len(), s.invites(Some("2222-3333"), now).len()), (2, 2));
        assert_eq!(s.invites(Some("K7Q2-M9XD"), now)[0].from, "Cid");
        assert_eq!(s.playing_on(Some("https://play.example.net:7000")), code::OK);
        assert!(s.invites(None, now).is_empty());
    }

    #[test]
    fn the_longest_invitation_fits() {
        let at = format!("https://{}.example", "a".repeat(184));
        let long = invitation(&at, &"\u{1f600}".repeat(48));
        assert!(long.len() <= 1024, "{}", long.len());
        let mut s = Social::new("testgame");
        s.invited(&json!({"invites": [{"from": "Ann", "data": long}]}), None, Instant::now());
        assert_eq!(s.place_of("i.Ann"), Some(Ok(at)));
    }

    #[test]
    fn the_service_is_asked_when_something_is_due() {
        let mut s = Social::new("testgame");
        let t = Instant::now();
        let at = |secs| t + Duration::from_secs(secs);
        let Work::Tell(place) = s.work(1, None, t) else { panic!() };
        s.told(1, place.clone(), t);
        assert_eq!(s.work(1, None, t), Work::List);
        s.list(&json!({"friends": [{"name": "Bob", "state": "online"}]}), t);
        assert_eq!(s.work(1, None, t), Work::Ids);
        s.accounts(&json!({"friendAccounts": [{"name": "Bob", "uid": "uid-Bob"}]}));
        assert_eq!(s.friends[0].id, "uid-Bob");
        assert_eq!(s.work(1, None, t), Work::Invites);
        s.invited(&json!({"invites": []}), None, t);
        assert_eq!(s.work(1, None, t), Work::Wait(at(10)));
        s.leave_invites = true;
        assert_eq!(s.work(1, None, at(29)), Work::Wait(at(30)), "somebody else asks for them");
        s.leave_invites = false;
        assert!(s.look(at(9)) && !s.look(at(9)), "only the first look is news");
        assert_eq!(s.work(1, None, at(9)), Work::List, "sooner while the player looks");
        // Another sign-in, another room: friends are told again.
        assert_eq!(s.work(2, None, at(1)), Work::Tell(place));
        assert!(matches!(s.work(1, Some(&here("K7Q2-M9XD")), at(1)), Work::Tell(w) if w.joinable));
        // The service is down: nothing is asked for a while, but what the player wants.
        s.failed(&Work::List, &Trouble::Unreachable { retry: Duration::from_secs(20) }, at(9));
        assert_eq!(s.work(2, None, at(10)), Work::Wait(at(29)));
        assert_eq!(s.add("Cid"), code::WAIT);
        let w = s.work(2, None, at(10));
        assert_eq!(w, Work::Act(Act::Add("Cid".into())));
        heard(&mut s);
        s.failed(&w, &Trouble::Refused { code: "FRIEND_UNKNOWN".into(), retry: Duration::ZERO }, at(10));
        let text = "There is no player of that name.".into();
        assert_eq!(heard(&mut s), [Heard::Asked { name: "Cid".into(), error: code::REFUSED, text }]);
        s.done(&Act::Invite("Cid".into(), String::new(), String::new()), &json!({"sent": []}));
        assert!(matches!(&heard(&mut s)[..], [Heard::Asked { error: code::REFUSED, .. }]), "not a friend");
        assert!((0..ASKED).all(|_| s.remove("Cid") == code::WAIT) && s.remove("Cid") == code::REFUSED);
    }

    fn raid(members: u32) -> Note {
        Note::new("raid", vec![("members".into(), members), ("of".into(), 4)]).unwrap()
    }

    #[test]
    fn friends_read_what_the_player_does_but_not_in_a_hidden_room() {
        for (key, numbers) in [
            ("In a raid", vec![]),
            ("", vec![]),
            ("raid", vec![("player".into(), 1)]),
            ("raid", vec![("n".into(), 10_000)]),
            ("raid", vec![("n".into(), 1), ("n".into(), 2)]),
            ("raid", ["a", "b", "c", "d", "e"].map(|n| (n.into(), 1)).to_vec()),
        ] {
            assert_eq!(Note::new(key, numbers.clone()), None, "{key} {numbers:?}");
        }
        let mut s = Social::new("testgame");
        let t = Instant::now();
        let at = |secs| t + Duration::from_secs(secs);
        s.doing(Some(raid(1)));
        let Work::Tell(place) = s.work(1, None, t) else { panic!() };
        assert_eq!((&place.detail, place.joinable), (&Some(raid(1)), false), "in no room, and still told");
        s.told(1, place, t);
        s.list(&json!({"friends": []}), t);
        s.invited(&json!({"invites": []}), None, t);
        // It changes: friends hear of it, but not at once. Where they play is told at once.
        s.doing(Some(raid(2)));
        assert_eq!(s.work(1, None, at(1)), Work::Wait(at(5)));
        assert!(matches!(s.work(1, Some(&here("K7Q2-M9XD")), at(1)), Work::Tell(w) if w.detail == Some(raid(2))));
        assert!(matches!(s.work(1, None, at(5)), Work::Tell(w) if w.detail == Some(raid(2))));
        s.doing(Some(raid(1)));
        assert_eq!(s.work(1, None, at(6)), Work::Wait(at(10)), "back to what they know: nothing to tell");
        let hidden = Here { hidden: true, ..here("K7Q2-M9XD") };
        assert_eq!(s.whereabouts(1, Some(&hidden)).detail, None);
        // The service does not take it: friends do not keep the one before, and hear all the rest. Said again, it is not told
        // again; another one is, and so is that one in another sign-in.
        s.doing(Some(raid(3)));
        let Work::Tell(place) = s.work(1, None, at(20)) else { panic!() };
        s.not_taken(1, place.clone(), at(20));
        let Work::Tell(plain) = s.work(1, None, at(20)) else { panic!() };
        assert_eq!(plain, Whereabouts { detail: None, ..place.clone() });
        s.told(1, plain, at(20));
        assert!(!s.doing(Some(raid(3))), "the same again is no news");
        assert!(!matches!(s.work(1, None, at(40)), Work::Tell(_)));
        assert!(matches!(s.work(2, None, at(40)), Work::Tell(w) if w == place));
        s.doing(Some(raid(1)));
        assert!(matches!(s.work(1, None, at(40)), Work::Tell(w) if w.detail == Some(raid(1))));
        // The next player of this game does the same thing.
        s.forget();
        assert_eq!(s.whereabouts(1, None).detail, Some(raid(1)));
        s.doing(None);
        assert_eq!(s.whereabouts(1, None).detail, None);
    }

    #[test]
    fn all_friends_are_called_with_a_reason() {
        let (mut s, t) = (Social::new("testgame"), Instant::now());
        assert_eq!(s.call(raid(3), None, t), code::GONE, "nowhere to call them to");
        assert_eq!(s.playing_on(Some("https://play.example.net:7000")), code::OK);
        assert_eq!(s.call(raid(3), None, t), code::WAIT);
        assert_eq!(s.call(raid(3), None, t + Duration::from_secs(59)), code::REFUSED, "a button pressed again and again");
        let Work::Act(call) = s.work(1, None, t) else { panic!() };
        assert_eq!(call, Act::Call("https://play.example.net:7000".into(), String::new(), raid(3)));
        s.done(&call, &json!({"sent": ["Bob"]}));
        s.done(&call, &json!({"sent": []}));
        let asked = |error, text: &str| Heard::Asked { name: String::new(), error, text: text.into() };
        assert_eq!(
            heard(&mut s),
            [
                asked(code::OK, "You called your friends."),
                asked(code::REFUSED, "You have no friends on Infinity yet.")
            ]
        );
        // One that never got there may be tried again.
        s.failed(&Work::Act(call), &Trouble::Unreachable { retry: Duration::ZERO }, t);
        assert_eq!(s.call(raid(3), None, t), code::WAIT);
        assert_eq!(s.call(raid(3), None, t + CALL_EVERY), code::WAIT);
    }

    #[test]
    fn only_real_servers_are_told_to_friends() {
        let mut s = Social::new("testgame");
        assert_eq!(s.playing_on(Some("https://play.example.net:7000/")), code::OK);
        assert_eq!(
            s.whereabouts(1, None),
            Whereabouts { address: "https://play.example.net:7000".into(), joinable: true, detail: None }
        );
        for bad in ["play.example.net", NOWHERE, &room_address("K7Q2-M9XD")] {
            assert_eq!(s.playing_on(Some(bad)), code::ARGUMENT, "{bad}");
        }
        assert!(s.whereabouts(1, None).joinable, "it is still there");
        assert_eq!(s.playing_on(None), code::OK);
        assert!(!s.whereabouts(1, None).joinable);
    }
}
