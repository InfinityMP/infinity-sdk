// SPDX-License-Identifier: MIT
//! The C functions of `include/infinity.h`. What they promise is written there.
//!
//! The structs here are the header's, field by field; a test holds their sizes to what a C compiler makes of it.

#![allow(clippy::missing_safety_doc)] // the contract is in the header

/// What C has to say of these structs, for a compiler to check: their sizes, and where each field is.
#[cfg(test)]
macro_rules! same {
    ($header:literal $($t:ident { $($f:ident),* })*) => {{
        let mut c = format!("#include <stddef.h>\n#include \"{}\"\n", $header);
        $(
            c += &format!("_Static_assert(sizeof({0}) == {1}, \"{0}\");\n", stringify!($t), std::mem::size_of::<$t>());
            $(c += &format!("_Static_assert(offsetof({0}, {1}) == {2}, \"{0}.{1}\");\n", stringify!($t), stringify!($f), std::mem::offset_of!($t, $f));)*
        )*
        c
    }};
}

pub mod server;

use crate::discord::Activity;
use crate::listing::Kind;
use crate::rooms::{Came, Event, Info, Stage};
use crate::run::{Infinity, Settings, Sign, Told};
use crate::scores::{self, Line, Which};
use crate::social::{self, Friend, Heard, Invite, Note, State};
use crate::token::Got;
use crate::{Log, code};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::net::SocketAddrV4;
use std::panic::{AssertUnwindSafe, catch_unwind};

const VERSION: u32 = 1;
const EV_ACCOUNT: u32 = 1;
const EV_FRIENDS: u32 = 2;
const EV_INVITE: u32 = 3;
const EV_LISTINGS: u32 = 4;
const EV_ROOM: u32 = 5;
const EV_PEER_JOINED: u32 = 6;
const EV_PEER_LEFT: u32 = 7;
const EV_PASS: u32 = 8;
const EV_PLAY: u32 = 9;
const EV_SCORES: u32 = 10;
const EV_ASKED: u32 = 11;
const EV_COUNTED: u32 = 12;

/// Of [`InfinityConfig::flags`], and of a server's.
const OWN_ACCOUNTS: u32 = 1;

#[repr(C)]
pub struct InfinityConfig {
    size: u32,
    flags: u32,
    app_key: *const c_char,
    version: *const c_char,
    data_folder: *const c_char,
    identity: *const c_char,
    beholder: *const c_char,
    records: *const c_char,
    log: Option<LogFn>,
    user: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityEvent {
    size: u32,
    kind: u32,
    error: i32,
    peer: u32,
    id: [u8; 64],
    name: [u8; 32],
    text: [u8; 256],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityAccount {
    size: u32,
    state: u32,
    online: u32,
    name: [u8; 32],
    id: [u8; 64],
    avatar_url: [u8; 256],
    code: [u8; 16],
    url: [u8; 256],
    message: [u8; 256],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityFriend {
    size: u32,
    state: u32,
    joinable: u32,
    name: [u8; 32],
    id: [u8; 64],
    avatar_url: [u8; 256],
    game: [u8; 48],
    join: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityInvite {
    size: u32,
    id: [u8; 64],
    from: [u8; 32],
    text: [u8; 128],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityNumber {
    size: u32,
    value: u32,
    name: *const c_char,
}

#[repr(C)]
pub struct InfinityDiscord {
    size: u32,
    show: u32,
    name: *const c_char,
    image: *const c_char,
    details: *const c_char,
    state: *const c_char,
    image_text: *const c_char,
    button: [*const c_char; 2],
    button_url: [*const c_char; 2],
    start: i64,
    end: i64,
    party_size: u32,
    party_max: u32,
    application: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityResult {
    pub size: u32,
    pub peer: u32,
    pub score: i64,
    pub also: [i64; 4],
    pub info: [u8; 64],
    pub info_size: u32,
    pub zero: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityScore {
    pub size: u32,
    pub place: u32,
    pub score: i64,
    pub also: [i64; 4],
    pub when: i64,
    pub me: u32,
    pub info_size: u32,
    pub name: [u8; 32],
    pub info: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityListing {
    size: u32,
    kind: u32,
    players: u32,
    max_players: u32,
    official: u32,
    compatible: u32,
    id: [u8; 64],
    name: [u8; 64],
    region: [u8; 20],
    version: [u8; 36],
    address: [u8; 256],
    data: [u8; 200],
    data_size: u32,
}

#[repr(C)]
pub struct InfinityRoomInfo {
    size: u32,
    max_players: u32,
    players: u32,
    hidden: u32,
    name: *const c_char,
    data: *const u8,
    data_size: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityRoom {
    size: u32,
    state: u32,
    me: u32,
    peers: u32,
    id: [u8; 64],
    code: [u8; 16],
    name: [u8; 64],
    error: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityPeer {
    size: u32,
    peer: u32,
    relayed: u32,
    ping_ms: u32,
    name: [u8; 32],
    id: [u8; 64],
    ip: [u8; 4],
    port: u16,
    platform: u16,
}

/// A struct the game gets: plain numbers and texts, with its size first.
///
/// # Safety
/// `repr(C)`, its first field the `u32` size, and all zeros is a good value of it.
unsafe trait Given: Copy {
    fn empty() -> Self {
        // SAFETY: what the trait asks for.
        unsafe { std::mem::zeroed() }
    }
}
// SAFETY: numbers and arrays of numbers, the size first.
unsafe impl Given for InfinityEvent {}
// SAFETY: as above.
unsafe impl Given for InfinityAccount {}
// SAFETY: as above.
unsafe impl Given for InfinityFriend {}
// SAFETY: as above.
unsafe impl Given for InfinityInvite {}
// SAFETY: as above.
unsafe impl Given for InfinityScore {}
// SAFETY: as above.
unsafe impl Given for InfinityListing {}
// SAFETY: as above.
unsafe impl Given for InfinityRoom {}
// SAFETY: as above.
unsafe impl Given for InfinityPeer {}

/// The size the game gave its struct: at least version 1's. None: it is not one of ours.
unsafe fn size_of_theirs<T>(p: *const T) -> Option<usize> {
    if p.is_null() {
        return None;
    }
    // SAFETY: every struct of the header starts with its size.
    let size = unsafe { p.cast::<u32>().read_unaligned() } as usize;
    (size >= std::mem::size_of::<T>() && size < 1 << 20).then_some(size)
}

/// Writes a struct where the game wants it. A game built with a later header has a longer one: the rest stays as it is.
unsafe fn give<T: Given>(out: *mut u8, mut value: T, size: usize) {
    // SAFETY: the caller gave `size` bytes, at least as many as `T` has; the size is the first field of `value`.
    unsafe {
        (&raw mut value).cast::<u32>().write(size as u32);
        std::ptr::copy_nonoverlapping((&raw const value).cast::<u8>(), out, std::mem::size_of::<T>());
    }
}

unsafe fn give_one<T: Given>(out: *mut T, value: impl FnOnce() -> T) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(size) = size_of_theirs(out) else { return code::ARGUMENT };
        give(out.cast(), value(), size);
    }
    code::OK
}

/// Fills a list. The first one's size is the size of each.
unsafe fn give_all<T: Given>(out: *mut T, cap: u32, all: Vec<T>) -> c_int {
    let count = all.len() as c_int;
    if cap > 0 && !out.is_null() {
        // SAFETY: the game gave room for `cap` structs of that size.
        unsafe {
            let Some(size) = size_of_theirs(out) else { return code::ARGUMENT };
            for (n, value) in all.into_iter().take(cap as usize).enumerate() {
                give(out.cast::<u8>().add(n * size), value, size);
            }
        }
    }
    count
}

/// Text as a C array holds it: cut between characters when it is too long, and with a zero at the end.
fn text<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0; N];
    let mut n = s.len().min(N - 1);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    out[..n].copy_from_slice(&s.as_bytes()[..n]);
    out
}

unsafe fn read<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the game's texts end with a zero, and stay for the call.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

unsafe fn bytes<'a>(p: *const c_void, length: u32) -> Option<&'a [u8]> {
    match (p.is_null(), length) {
        (_, 0) => Some(&[]),
        (true, _) => None,
        // SAFETY: the game says there are this many.
        _ => Some(unsafe { std::slice::from_raw_parts(p.cast(), length as usize) }),
    }
}

/// Runs a function of the game's asking. Whatever goes wrong in here never takes the game down.
unsafe fn with<R>(inf: *const Infinity, wrong: R, what: impl FnOnce(&Infinity) -> R) -> R {
    if inf.is_null() {
        return wrong;
    }
    // SAFETY: from infinity_open, and not closed yet.
    let inf = unsafe { &*inf };
    catch_unwind(AssertUnwindSafe(|| what(inf))).unwrap_or(wrong)
}

/// The game's own pointer for its log.
struct User(*mut c_void);
// SAFETY: the header says the log is called from any thread.
unsafe impl Send for User {}
// SAFETY: as above.
unsafe impl Sync for User {}

impl User {
    fn get(&self) -> *mut c_void {
        self.0
    }
}

type LogFn = unsafe extern "C" fn(*mut c_void, *const c_char);

/// # Safety
/// The game's own function and pointer, as the header asks for them.
unsafe fn log_of(log: Option<LogFn>, user: *mut c_void) -> Log {
    log.map_or_else(Log::default, |log| {
        let user = User(user);
        Log::new(move |line| {
            if let Ok(line) = CString::new(line.replace('\0', " ")) {
                // SAFETY: the game's, with a text that lives until it returns.
                unsafe { log(user.get(), line.as_ptr()) };
            }
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn infinity_version() -> u32 {
    VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_open(config: *const InfinityConfig, out: *mut *mut Infinity) -> c_int {
    if out.is_null() {
        return code::ARGUMENT;
    }
    // SAFETY: a place for a pointer; the config is checked by its size, and its texts by `read`.
    unsafe {
        out.write(std::ptr::null_mut());
        if size_of_theirs(config).is_none() {
            return code::ARGUMENT;
        }
        let c = &*config;
        let (Some(app_key), Some(version)) = (read(c.app_key), read(c.version)) else { return code::ARGUMENT };

        let log = log_of(c.log, c.user);
        let folder = read(c.data_folder).unwrap_or(".");
        let mut settings = Settings::usual(app_key, version, folder.as_ref(), log);
        settings.own_accounts = c.flags & OWN_ACCOUNTS != 0;
        let services = [(c.identity, &mut settings.identity), (c.beholder, &mut settings.beholder)];
        for (given, usual) in services {
            if let Some(g) = read(given).filter(|g| !g.is_empty()) {
                *usual = g.into();
            }
        }
        // A game names its own always, so here it is infinity-dev that comes first.
        if settings.records.is_empty() {
            settings.records = read(c.records).unwrap_or_default().into();
        }
        let Ok(Some(inf)) = catch_unwind(AssertUnwindSafe(|| Infinity::open(settings))) else { return code::ARGUMENT };
        out.write(Box::into_raw(Box::new(inf)));
    }
    code::OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_close(inf: *mut Infinity) {
    if !inf.is_null() {
        // SAFETY: from infinity_open, and closed once.
        let inf = unsafe { Box::from_raw(inf) };
        let _ = catch_unwind(AssertUnwindSafe(|| drop(inf)));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_poll(inf: *const Infinity, out: *mut InfinityEvent) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(size) = size_of_theirs(out) else { return 0 };
        let Some(told) = with(inf, None, Infinity::poll) else { return 0 };
        give(out.cast(), event(told), size);
    }
    1
}

fn event(told: Told) -> InfinityEvent {
    let mut e = InfinityEvent::empty();
    match told {
        Told::Account | Told::Social(Heard::Me) => e.kind = EV_ACCOUNT,
        Told::Social(Heard::Friends) => e.kind = EV_FRIENDS,
        Told::Social(Heard::Invite { from, id, text: t }) => {
            (e.kind, e.name, e.id, e.text) = (EV_INVITE, text(&from), text(&id), text(&t));
        }
        Told::Social(Heard::Asked { name, error, text: t }) => {
            (e.kind, e.name, e.error, e.text) = (EV_ASKED, text(&name), error, text(&t));
        }
        Told::Scores(h) => {
            let (kind, board, error, words) = match h {
                scores::Heard::Rows { board, error, text } => (EV_SCORES, board, error, text),
                scores::Heard::Counted { board, error, text } => (EV_COUNTED, board, error, text),
            };
            (e.kind, e.id, e.error, e.text) = (kind, text(&board), error, text(&words));
        }
        Told::Play(what) if what.contains("://") => (e.kind, e.text) = (EV_PLAY, text(&what)),
        Told::Play(what) => (e.kind, e.id) = (EV_PLAY, text(&what)),
        Told::Room(Event::Listings { error, text: t }) => (e.kind, e.error, e.text) = (EV_LISTINGS, error, text(&t)),
        Told::Room(Event::Room { error, text: t }) => (e.kind, e.error, e.text) = (EV_ROOM, error, text(&t)),
        Told::Room(Event::Joined { peer, name }) => (e.kind, e.peer, e.name) = (EV_PEER_JOINED, peer, text(&name)),
        Told::Room(Event::Left { peer, name, text: t }) => {
            (e.kind, e.peer, e.name, e.text) = (EV_PEER_LEFT, peer, text(&name), text(&t));
        }
        Told::Room(Event::Pass { server, error: code::OK, .. }) => (e.kind, e.text) = (EV_PASS, text(&server)),
        Told::Room(Event::Pass { server, error, text: t }) => {
            (e.kind, e.error, e.text) = (EV_PASS, error, text(&t));
            if server.len() < e.id.len() {
                e.id = text(&server); // a part of an address would be another server's
            }
        }
    }
    e
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_account(inf: *const Infinity, out: *mut InfinityAccount) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            let me = i.me();
            give_one(out, || InfinityAccount {
                state: match me.sign {
                    Sign::Out => 0,
                    Sign::Open => 1,
                    Sign::Choose => 2,
                    Sign::In => 3,
                    Sign::Held => 4,
                },
                online: me.online.into(),
                name: text(&me.name),
                id: text(&me.id),
                avatar_url: text(&me.avatar),
                code: text(&me.code),
                url: text(&me.url),
                message: text(&me.message),
                ..InfinityAccount::empty()
            })
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_sign_in(inf: *const Infinity) -> c_int {
    // SAFETY: passed on.
    unsafe { with(inf, code::ARGUMENT, Infinity::sign_in) }
}

/// A function that takes a text and says how that went.
unsafe fn with_text(inf: *const Infinity, t: *const c_char, what: impl FnOnce(&Infinity, &str) -> i32) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(t) = read(t) else { return code::ARGUMENT };
        with(inf, code::ARGUMENT, |i| what(i, t))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_sign_in_name(inf: *const Infinity, gamertag: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe { with_text(inf, gamertag, Infinity::sign_in_name) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_sign_in_cancel(inf: *const Infinity) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            i.sign_in_cancel();
            code::OK
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_sign_out(inf: *const Infinity) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            i.sign_out();
            code::WAIT
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_friends(inf: *const Infinity, out: *mut InfinityFriend, cap: u32) -> c_int {
    let one = |f: Friend| InfinityFriend {
        size: 0,
        state: match f.state {
            State::Offline => 0,
            State::Online => 1,
            State::Playing => 2,
            State::AsksYou => 3,
            State::Asked => 4,
        },
        joinable: f.place.is_some().into(),
        name: text(&f.name),
        id: text(&f.id),
        avatar_url: text(&f.avatar),
        game: text(&f.game),
        join: text(&f.join()),
    };
    // SAFETY: passed on.
    unsafe { with(inf, code::ARGUMENT, |i| give_all(out, cap, i.friends().into_iter().map(one).collect())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_friend_add(inf: *const Infinity, name: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe { with_text(inf, name, Infinity::friend_add) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_friend_remove(inf: *const Infinity, name: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe { with_text(inf, name, Infinity::friend_remove) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_invite(inf: *const Infinity, name: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe { with_text(inf, name, Infinity::invite) }
}

/// None: the service would not take it.
unsafe fn note(key: *const c_char, numbers: *const InfinityNumber, count: u32) -> Option<Note> {
    // SAFETY: the game gave `count` numbers, of the size that the first one says.
    unsafe {
        let key = read(key)?;
        if count == 0 {
            return Note::new(key, Vec::new());
        }
        let size = size_of_theirs(numbers).filter(|_| count as usize <= social::NUMBERS)?;
        let one = |n: usize| {
            let v = numbers.cast::<u8>().add(n * size).cast::<InfinityNumber>().read_unaligned();
            Some((read(v.name)?.to_string(), v.value))
        };
        Note::new(key, (0..count as usize).map(one).collect::<Option<_>>()?)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_call_friends(
    inf: *const Infinity,
    key: *const c_char,
    numbers: *const InfinityNumber,
    count: u32,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(why) = note(key, numbers, count) else { return code::ARGUMENT };
        with(inf, code::ARGUMENT, |i| i.call_friends(why))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_activity_detail(
    inf: *const Infinity,
    key: *const c_char,
    numbers: *const InfinityNumber,
    count: u32,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let detail = if key.is_null() { None } else { note(key, numbers, count) };
        if detail.is_none() && !key.is_null() {
            return code::ARGUMENT;
        }
        with(inf, code::ARGUMENT, |i| i.activity_detail(detail))
    }
}

/// None: it is no struct of ours, or a text in it is no UTF-8.
unsafe fn shown_on_discord(what: *const InfinityDiscord) -> Option<Activity> {
    // SAFETY: checked by its size, and its texts by `read`.
    unsafe {
        size_of_theirs(what)?;
        let w = &*what;
        let text = |p: *const c_char| if p.is_null() { Some(String::new()) } else { read(p).map(String::from) };
        let button = |n: &usize| !w.button[*n].is_null();
        Some(Activity {
            application: text(w.application)?,
            name: text(w.name)?,
            image: text(w.image)?,
            details: text(w.details)?,
            state: text(w.state)?,
            image_text: text(w.image_text)?,
            start: w.start,
            end: w.end,
            party: (w.party_size, w.party_max),
            show: w.show,
            buttons: (0..2)
                .filter(button)
                .map(|n| Some((text(w.button[n])?, text(w.button_url[n])?)))
                .collect::<Option<_>>()?,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_discord(inf: *const Infinity, what: *const InfinityDiscord) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let shown = if what.is_null() { None } else { shown_on_discord(what) };
        if shown.is_none() && !what.is_null() {
            return code::ARGUMENT;
        }
        with(inf, code::ARGUMENT, |i| i.discord(shown))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_invites(inf: *const Infinity, out: *mut InfinityInvite, cap: u32) -> c_int {
    let one = |i: Invite| InfinityInvite { size: 0, id: text(&i.id()), from: text(&i.from), text: text(&i.text) };
    // SAFETY: passed on.
    unsafe { with(inf, code::ARGUMENT, |i| give_all(out, cap, i.invites().into_iter().map(one).collect())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_invite_dismiss(inf: *const Infinity, id: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe { with_text(inf, id, Infinity::invite_dismiss) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_playing_on(inf: *const Infinity, address: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe {
        if address.is_null() {
            return with(inf, code::ARGUMENT, |i| i.playing_on(None));
        }
        with_text(inf, address, |i, a| i.playing_on(Some(a)))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_browse(inf: *const Infinity) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            i.with(|r, now| r.browse(now));
            code::WAIT
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_listings(inf: *const Infinity, out: *mut InfinityListing, cap: u32) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            let all = i.with(|r, _| {
                let one = |l: &&crate::listing::Listing| {
                    let mut o = InfinityListing {
                        players: l.players,
                        max_players: l.max,
                        compatible: (l.version == r.version()).into(),
                        id: text(&l.id),
                        name: text(&l.name),
                        region: text(&l.region),
                        version: text(&l.version),
                        ..InfinityListing::empty()
                    };
                    match &l.kind {
                        Kind::Room { data, .. } => {
                            (o.kind, o.data_size) = (1, data.len() as u32);
                            o.data[..data.len()].copy_from_slice(data);
                        }
                        Kind::Server { address, official, details } => {
                            (o.kind, o.official, o.address) = (2, (*official).into(), text(address));
                            o.data_size = details.len() as u32;
                            o.data[..details.len()].copy_from_slice(details.as_bytes());
                        }
                    }
                    o
                };
                r.listings().iter().map(one).collect()
            });
            give_all(out, cap, all)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_host(inf: *const Infinity, info: *const InfinityRoomInfo) -> c_int {
    // SAFETY: passed on; the info is checked by its size.
    unsafe {
        if size_of_theirs(info).is_none() {
            return code::ARGUMENT;
        }
        let i = &*info;
        let Some(data) = bytes(i.data.cast(), i.data_size) else { return code::ARGUMENT };
        let info = Info {
            name: read(i.name).unwrap_or_default().into(),
            max: i.max_players,
            players: i.players,
            hidden: i.hidden != 0,
            data: data.to_vec(),
        };
        with(inf, code::ARGUMENT, |i| match i.need_socket() {
            code::OK => i.with(|r, now| r.host(info, now)),
            e => e,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_join(inf: *const Infinity, id_or_code: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe { with_text(inf, id_or_code, Infinity::join) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_leave(inf: *const Infinity) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            i.with(|r, now| r.leave(now));
            code::OK
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_room(inf: *const Infinity, out: *mut InfinityRoom) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            let room = i.with(|r, _| r.room());
            give_one(out, || InfinityRoom {
                size: 0,
                state: match room.stage {
                    Stage::None => 0,
                    Stage::Opening => 1,
                    Stage::Hosting => 2,
                    Stage::Joining => 3,
                    Stage::Joined => 4,
                },
                me: room.me,
                peers: room.peers,
                id: text(&room.id),
                code: text(&room.code),
                name: text(&room.name),
                error: room.error,
            })
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_peers(inf: *const Infinity, out: *mut InfinityPeer, cap: u32) -> c_int {
    // SAFETY: passed on.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            let one = |p: crate::rooms::Peer| InfinityPeer {
                size: 0,
                peer: p.peer,
                relayed: p.relayed.into(),
                ping_ms: p.ping,
                name: text(&p.name),
                id: text(&p.id),
                ip: p.address.ip().octets(),
                port: p.address.port(),
                platform: p.platform.into(),
            };
            let all = i.with(|r, _| r.peers()).into_iter().map(one).collect();
            give_all(out, cap, all)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_kick(inf: *const Infinity, peer: u32) -> c_int {
    // SAFETY: passed on.
    unsafe { with(inf, code::ARGUMENT, |i| i.with(|r, now| r.kick(peer, now))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_let_back(inf: *const Infinity, id: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let who = read(id);
        if who.is_none() && !id.is_null() {
            return code::ARGUMENT;
        }
        with(inf, code::ARGUMENT, |i| i.with(|r, _| r.let_back(who)))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_send(inf: *const Infinity, peer: u32, data: *const c_void, length: u32) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(data) = bytes(data, length) else { return code::ARGUMENT };
        with(inf, code::ARGUMENT, |i| i.with(|r, _| r.send(peer, data)))
    }
}

/// Copies a datagram for the game: its length, or None when it does not fit.
unsafe fn copy(data: &[u8], out: *mut c_void, cap: u32) -> Option<u32> {
    if out.is_null() || data.len() > cap as usize {
        return None;
    }
    // SAFETY: the game gave `cap` bytes.
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), out.cast(), data.len()) };
    Some(data.len() as u32)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_receive(inf: *const Infinity, peer: *mut u32, out: *mut c_void, cap: u32) -> c_int {
    // SAFETY: passed on; the peer's place may be none.
    unsafe {
        with(inf, 0, |i| {
            loop {
                let Some((from, data)) = i.with(|r, _| r.receive()) else { return 0 };
                // An empty one would read as none at all; one that does not fit is of no use to the game either.
                if let Some(n) = copy(&data, out, cap).filter(|n| *n > 0) {
                    if !peer.is_null() {
                        peer.write(from);
                    }
                    return n as c_int;
                }
            }
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_use_socket(inf: *const Infinity, port: u16) -> c_int {
    // SAFETY: passed on.
    unsafe { with(inf, code::ARGUMENT, |i| i.use_socket(port)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_inbound(
    inf: *const Infinity,
    data: *const c_void,
    length: u32,
    ip: *mut u8,
    port: *mut u16,
    out: *mut c_void,
    cap: u32,
    out_length: *mut u32,
) -> c_int {
    // SAFETY: passed on; the header asks for all of these.
    unsafe {
        let Some(data) = bytes(data, length) else { return 0 };
        if ip.is_null() || port.is_null() || out_length.is_null() {
            return 0;
        }
        let from = SocketAddrV4::new(ip.cast::<[u8; 4]>().read().into(), port.read_unaligned());
        with(inf, 0, |i| match i.inbound(data, from) {
            Came::Theirs => 0,
            Came::Taken => 1,
            Came::Game(peer, d) => {
                let Some(n) = copy(&d, out, cap) else { return 1 };
                let at = i.address_of(peer);
                ip.cast::<[u8; 4]>().write(at.ip().octets());
                port.write_unaligned(at.port());
                out_length.write_unaligned(n);
                2
            }
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_outbound(
    inf: *const Infinity,
    data: *const c_void,
    length: u32,
    ip: *const u8,
    port: u16,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(data) = bytes(data, length).filter(|_| !ip.is_null()) else { return 0 };
        let to = SocketAddrV4::new(ip.cast::<[u8; 4]>().read().into(), port);
        with(inf, 0, |i| i.outbound(data, to).into())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_next(
    inf: *const Infinity,
    out: *mut c_void,
    cap: u32,
    ip: *mut u8,
    port: *mut u16,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        if ip.is_null() || port.is_null() {
            return 0;
        }
        with(inf, 0, |i| {
            loop {
                let Some((data, to)) = i.next() else { return 0 };
                if let Some(n) = copy(&data, out, cap) {
                    ip.cast::<[u8; 4]>().write(to.ip().octets());
                    port.write_unaligned(to.port());
                    return n as c_int;
                }
            }
        })
    }
}

/// A server's address. A place of our own making is none: nobody asks for a room's pass this way.
unsafe fn server_at<'a>(address: *const c_char) -> Option<&'a str> {
    // SAFETY: passed on.
    let a = unsafe { read(address) }?.trim_end_matches('/');
    (a.contains("://") && a.len() <= 200 && !a.ends_with(".invalid")).then_some(a)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_own_sign_in(
    inf: *const Infinity,
    address: *const c_char,
    name: *const c_char,
    pin: *const c_char,
    create: u32,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(address) = server_at(address) else { return code::ARGUMENT };
        with(inf, code::ARGUMENT, |i| match (name.is_null(), read(name), read(pin)) {
            (true, ..) => i.own_sign_out(address),
            (_, Some(name), Some(pin)) => i.own_sign_in(address, name.trim(), pin, create != 0),
            _ => code::ARGUMENT,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_server_pass(
    inf: *const Infinity,
    address: *const c_char,
    out: *mut c_char,
    cap: u32,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(address) = server_at(address).filter(|_| !out.is_null()) else { return code::ARGUMENT };
        with(inf, code::ARGUMENT, |i| match i.server_pass(address) {
            Got::Wait => code::WAIT,
            Got::Failed(e, _) => e,
            Got::Pass(p) => match copy(&[p.as_bytes(), &[0]].concat(), out.cast(), cap) {
                Some(_) => code::OK,
                None => code::ARGUMENT,
            },
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_report(
    inf: *const Infinity,
    board: *const c_char,
    the_match: *const c_char,
    results: *const InfinityResult,
    count: u32,
) -> c_int {
    // SAFETY: passed on; there are `count` results of the size the first one says.
    unsafe {
        let (Some(board), Some(size)) = (read(board), size_of_theirs(results)) else { return code::ARGUMENT };
        if count == 0 || count as usize > scores::LINES || (read(the_match).is_none() && !the_match.is_null()) {
            return code::ARGUMENT;
        }
        with(inf, code::ARGUMENT, |i| {
            let one = |n: usize| {
                let r = results.cast::<u8>().add(n * size).cast::<InfinityResult>().read_unaligned();
                // Somebody this game never met: the others tell of them.
                let (id, name) = i.who_was(r.peer)?;
                let info = r.info[..r.info.len().min(r.info_size as usize)].to_vec();
                Some(Line { id, name, score: r.score, also: r.also, info })
            };
            i.report(board, read(the_match), (0..count as usize).filter_map(one).collect())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_scores_ask(
    inf: *const Infinity,
    board: *const c_char,
    which: u32,
    first: u32,
    count: u32,
) -> c_int {
    let which = match which {
        0 => Which::All,
        1 => Which::Friends,
        2 => Which::AroundMe,
        _ => return code::ARGUMENT,
    };
    // SAFETY: passed on.
    unsafe { with_text(inf, board, |i, b| i.scores_ask(b, which, first, count)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_scores(
    inf: *const Infinity,
    out: *mut InfinityScore,
    cap: u32,
    total: *mut u32,
) -> c_int {
    // SAFETY: passed on; the total is a place for a number, or null.
    unsafe {
        with(inf, code::ARGUMENT, |i| {
            let (rows, all) = i.scores();
            if !total.is_null() {
                total.write_unaligned(all);
            }
            let one = |r: scores::Row| {
                let mut info = [0; 64];
                info[..r.line.info.len()].copy_from_slice(&r.line.info);
                InfinityScore {
                    size: 0,
                    place: r.place,
                    score: r.line.score,
                    also: r.line.also,
                    when: r.when,
                    me: r.me.into(),
                    info_size: r.line.info.len() as u32,
                    name: text(&r.line.name),
                    info,
                }
            };
            give_all(out, cap, rows.into_iter().map(one).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_cut_between_characters() {
        assert_eq!(&text::<4>("abcdef"), b"abc\0");
        assert_eq!(&text::<5>("ab\u{20ac}"), b"ab\0\0\0", "the euro sign takes three");
        assert_eq!(&text::<6>("ab\u{20ac}"), b"ab\xe2\x82\xac\0");
    }

    #[test]
    fn a_pass_that_is_refused_says_why() {
        let told = |server: &str, error, text: &str| {
            event(Told::Room(Event::Pass { server: server.into(), error, text: text.into() }))
        };
        let e = told("https://play.example.net", code::OK, "");
        assert!((e.kind, e.error, e.id[0]) == (EV_PASS, 0, 0) && e.text == text("https://play.example.net"));
        let e = told("https://play.example.net", code::REFUSED, "You are banned.");
        assert!((e.kind, e.error) == (EV_PASS, code::REFUSED) && e.text == text("You are banned."));
        assert_eq!(e.id, text("https://play.example.net"));
        let long = format!("https://{}.example.net", "a".repeat(60));
        assert_eq!(told(&long, code::REFUSED, "No.").id[0], 0, "no part of an address");
    }

    #[test]
    fn lists_go_by_the_game_s_own_size() {
        // A game built with a later header, whose peers are 8 bytes longer.
        let each = std::mem::size_of::<InfinityPeer>() + 8;
        let mut room = vec![0xAAu8; each * 2];
        room[..4].copy_from_slice(&(each as u32).to_ne_bytes());
        let peer = |peer| InfinityPeer { peer, ..InfinityPeer::empty() };
        // SAFETY: room for two of that size.
        let n = unsafe { give_all(room.as_mut_ptr().cast::<InfinityPeer>(), 2, vec![peer(5), peer(6), peer(7)]) };
        assert_eq!(n, 3, "how many there are, not how many fit");
        let at = |n: usize| u32::from_ne_bytes(room[n..n + 4].try_into().unwrap());
        assert_eq!((at(0), at(4), at(each), at(each + 4)), (each as u32, 5, each as u32, 6));
        assert!(room[each - 8..each].iter().all(|b| *b == 0xAA), "what we do not know stays as it was");
        // An older or broken size is refused, and nothing is written.
        room[..4].copy_from_slice(&8u32.to_ne_bytes());
        // SAFETY: as above.
        assert_eq!(unsafe { give_all(room.as_mut_ptr().cast::<InfinityPeer>(), 2, vec![peer(9)]) }, code::ARGUMENT);
    }

    /// A C compiler takes this.
    pub fn compiles(name: &str, c: &str) {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-header-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("same.c"), c).unwrap();
        let target = if cfg!(windows) { "x86_64-pc-windows-msvc" } else { "x86_64-unknown-linux-gnu" };
        let built = cc::Build::new()
            .cargo_metadata(false)
            .opt_level(0)
            .host(target)
            .target(target)
            .std("c11")
            .include(concat!(env!("CARGO_MANIFEST_DIR"), "/../../include"))
            .out_dir(&dir)
            .file(dir.join("same.c"))
            .try_compile("same");
        std::fs::remove_dir_all(&dir).unwrap();
        built.unwrap();
    }

    /// A C compiler reads the header, and finds every struct and field where this file has it.
    #[test]
    fn the_header_says_the_same() {
        let c = same! {
            "infinity.h"
            InfinityConfig { size, flags, app_key, version, data_folder, identity, beholder, records, log, user }
            InfinityEvent { size, kind, error, peer, id, name, text }
            InfinityAccount { size, state, online, name, id, avatar_url, code, url, message }
            InfinityFriend { size, state, joinable, name, id, avatar_url, game, join }
            InfinityInvite { size, id, from, text }
            InfinityNumber { size, value, name }
            InfinityDiscord { size, show, name, image, details, state, image_text, button, button_url, start, end, party_size, party_max, application }
            InfinityResult { size, peer, score, also, info, info_size, zero }
            InfinityScore { size, place, score, also, when, me, info_size, name, info }
            InfinityListing { size, kind, players, max_players, official, compatible, id, name, region, version, address, data, data_size }
            InfinityRoomInfo { size, max_players, players, hidden, name, data, data_size }
            InfinityRoom { size, state, me, peers, id, code, name, error }
            InfinityPeer { size, peer, relayed, ping_ms, name, id, ip, port, platform }
        };
        let mut numbers = String::new();
        for (name, value) in [
            ("INFINITY_VERSION", VERSION as i32),
            ("INFINITY_MAX_PACKET", crate::rooms::PACKET as i32),
            ("INFINITY_MAX_PASS", crate::line::TOKEN as i32 + 1),
            ("INFINITY_WAIT", code::WAIT),
            ("INFINITY_E_ARGUMENT", code::ARGUMENT),
            ("INFINITY_E_SIGNED_OUT", code::SIGNED_OUT),
            ("INFINITY_E_OFFLINE", code::OFFLINE),
            ("INFINITY_E_REFUSED", code::REFUSED),
            ("INFINITY_E_VERSION", code::VERSION),
            ("INFINITY_E_FULL", code::FULL),
            ("INFINITY_E_GONE", code::GONE),
            ("INFINITY_E_UNREACHABLE", code::UNREACHABLE),
            ("INFINITY_EV_ACCOUNT", EV_ACCOUNT as i32),
            ("INFINITY_EV_FRIENDS", EV_FRIENDS as i32),
            ("INFINITY_EV_INVITE", EV_INVITE as i32),
            ("INFINITY_EV_LISTINGS", EV_LISTINGS as i32),
            ("INFINITY_EV_ROOM", EV_ROOM as i32),
            ("INFINITY_EV_PEER_JOINED", EV_PEER_JOINED as i32),
            ("INFINITY_EV_PEER_LEFT", EV_PEER_LEFT as i32),
            ("INFINITY_EV_PASS", EV_PASS as i32),
            ("INFINITY_EV_PLAY", EV_PLAY as i32),
            ("INFINITY_EV_SCORES", EV_SCORES as i32),
            ("INFINITY_EV_ASKED", EV_ASKED as i32),
            ("INFINITY_EV_COUNTED", EV_COUNTED as i32),
            ("INFINITY_SCORES_FRIENDS", 1),
            ("INFINITY_SCORES_AROUND_ME", 2),
        ] {
            numbers += &format!("_Static_assert({name} == {value}, \"{name}\");\n");
        }
        compiles("game", &(c + &numbers));
    }

    /// Numbers are read by the size that the game says, so that a later header may have longer ones.
    #[test]
    fn a_note_is_read_as_the_game_gives_it() {
        let one = |name: &std::ffi::CStr, value| InfinityNumber { size: std::mem::size_of::<InfinityNumber>() as u32, value, name: name.as_ptr() };
        let both = [one(c"members", 2), one(c"of", 4)];
        // SAFETY: the numbers and their names stay for the call.
        unsafe {
            let said = note(c"raid".as_ptr(), both.as_ptr(), 2).unwrap();
            assert_eq!(said.json(), serde_json::json!({"key": "raid", "params": {"members": 2, "of": 4}}));
            assert!(note(c"raid".as_ptr(), std::ptr::null(), 0).is_some(), "none is fine");
            let nameless = [InfinityNumber { name: std::ptr::null(), ..both[0] }];
            let short = [InfinityNumber { size: 8, ..both[0] }];
            for (key, numbers, count) in [
                (c"In a raid", both.as_ptr(), 2),
                (c"raid", std::ptr::null(), 1),
                (c"raid", both.as_ptr(), 5),
                (c"raid", nameless.as_ptr(), 1),
                (c"raid", short.as_ptr(), 1),
            ] {
                assert!(note(key.as_ptr(), numbers, count).is_none(), "{key:?} {count}");
            }
        }
    }

    #[test]
    fn what_discord_shows_is_read_as_the_game_gives_it() {
        // SAFETY: numbers and pointers; the texts stay for the test.
        unsafe {
            let mut w: InfinityDiscord = std::mem::zeroed();
            assert_eq!(shown_on_discord(&w), None, "without its size");
            w.size = std::mem::size_of::<InfinityDiscord>() as u32;
            assert_eq!(shown_on_discord(&w), Some(Activity::default()));
            (w.details, w.party_size, w.party_max, w.show) = (c"3rd".as_ptr(), 18, 24, 2);
            (w.button[1], w.button_url[1]) = (c"Get it".as_ptr(), c"https://example.net".as_ptr());
            let a = shown_on_discord(&w).unwrap();
            assert_eq!((a.details.as_str(), a.party, a.show), ("3rd", (18, 24), 2));
            assert_eq!(a.buttons, [("Get it".into(), "https://example.net".into())]);
            w.state = c"\xe9".as_ptr();
            assert_eq!(shown_on_discord(&w), None, "no UTF-8");
        }
    }

    /// `infinity_load.h` has every function of `infinity.h`, each at its own place.
    #[test]
    fn the_loader_knows_every_function() {
        let (header, loader) =
            (include_str!("../../../include/infinity.h"), include_str!("../../../include/infinity_load.h"));
        let functions: Vec<&str> = header
            .lines()
            .filter_map(|l| l.strip_prefix("INFINITY_API ")?.split_once("infinity_")?.1.split_once('('))
            .map(|(name, _)| name)
            .collect();
        assert!(functions.len() > 30, "{functions:?}");
        for f in &functions {
            assert!(loader.contains(&format!(" F({f})")), "F({f})");
            assert!(loader.contains(&format!("\n#define infinity_{f} infinity_loaded.{f}\n")), "#define infinity_{f}");
        }
        assert_eq!(loader.matches(" F(").count(), functions.len(), "and no other");
        let c = "#include \"infinity_load.h\"\n\
                 void *find(void *library, const char *name);\n\
                 int start(void *library, Infinity **out) {\n\
                 InfinityConfig c = {sizeof c};\n\
                 return infinity_load(library, find) && infinity_open(&c, out) == INFINITY_OK; }\n";
        compiles("loader", c);
        // And where the library is linked in: the same code, with the functions themselves.
        let itself = "int (*itself)(const InfinityConfig *, Infinity **) = infinity_open;\n";
        compiles("linked", &format!("#define INFINITY_LINKED 1\n{c}{itself}"));
    }

    #[test]
    fn nothing_given_is_no_crash() {
        let none = std::ptr::null_mut::<Infinity>();
        // SAFETY: every function checks for these.
        unsafe {
            assert_eq!(infinity_open(std::ptr::null(), std::ptr::null_mut()), code::ARGUMENT);
            let mut out = none;
            assert_eq!(infinity_open(std::ptr::null(), &mut out), code::ARGUMENT);
            infinity_close(none);
            assert_eq!(infinity_poll(none, std::ptr::null_mut()), 0);
            assert_eq!(infinity_join(none, c"x".as_ptr()), code::ARGUMENT);
            assert_eq!(infinity_friend_add(none, std::ptr::null()), code::ARGUMENT);
            assert_eq!(infinity_playing_on(none, std::ptr::null()), code::ARGUMENT);
            assert_eq!(infinity_friends(none, std::ptr::null_mut(), 5), code::ARGUMENT);
            assert_eq!(infinity_activity_detail(none, std::ptr::null(), std::ptr::null(), 0), code::ARGUMENT);
            assert_eq!(infinity_discord(none, std::ptr::null()), code::ARGUMENT);
            assert_eq!(infinity_call_friends(none, c"help".as_ptr(), std::ptr::null(), 1), code::ARGUMENT);
            assert_eq!(infinity_report(none, c"b".as_ptr(), std::ptr::null(), std::ptr::null(), 1), code::ARGUMENT);
            assert_eq!(infinity_scores(none, std::ptr::null_mut(), 5, std::ptr::null_mut()), code::ARGUMENT);
            assert_eq!(infinity_send(none, 0, std::ptr::null(), 5), code::ARGUMENT);
            assert_eq!(infinity_receive(none, std::ptr::null_mut(), std::ptr::null_mut(), 0), 0);
        }
    }
}
