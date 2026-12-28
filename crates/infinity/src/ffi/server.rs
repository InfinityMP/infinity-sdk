// SPDX-License-Identifier: MIT
//! The C functions of `include/infinity_server.h`. What they promise is written there.

use super::*;
use crate::server::{Config, Info, Meta, Server};
use crate::token::Player;

#[repr(C)]
pub struct InfinityServerConfig {
    size: u32,
    flags: u32,
    game: *const c_char,
    version: *const c_char,
    address: *const c_char,
    key_file: *const c_char,
    identity: *const c_char,
    beholder: *const c_char,
    records: *const c_char,
    log: Option<LogFn>,
    user: *mut c_void,
    secret_key: *const c_char,
}

/// The program's config, with nothing in what came later than the header it was built with.
unsafe fn config_of(p: *const InfinityServerConfig) -> Option<InfinityServerConfig> {
    if p.is_null() {
        return None;
    }
    // SAFETY: every struct of the header starts with its size.
    let size = unsafe { p.cast::<u32>().read_unaligned() } as usize;
    if !(std::mem::offset_of!(InfinityServerConfig, secret_key)..1 << 20).contains(&size) {
        return None;
    }
    // SAFETY: no text and no function is zeros, and no more is copied than there is on either side.
    unsafe {
        let mut c: InfinityServerConfig = std::mem::zeroed();
        let to = std::ptr::from_mut(&mut c).cast::<u8>();
        std::ptr::copy_nonoverlapping(p.cast::<u8>(), to, size.min(std::mem::size_of::<InfinityServerConfig>()));
        Some(c)
    }
}

#[repr(C)]
pub struct InfinityServerInfo {
    size: u32,
    players: u32,
    max_players: u32,
    zero: u32,
    name: *const c_char,
    region: *const c_char,
    details: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityPlayer {
    size: u32,
    name: [u8; 32],
    id: [u8; 64],
    until: i64,
    own: u32,
    platform: u32,
}
// SAFETY: numbers and arrays of numbers, the size first.
unsafe impl Given for InfinityPlayer {}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfinityServerResult {
    size: u32,
    info_size: u32,
    id: [u8; 64],
    score: i64,
    also: [i64; 4],
    info: [u8; 64],
}

fn player(p: &Player) -> InfinityPlayer {
    let (name, id, until, own) = (text(&p.name), text(&p.id), p.until as i64, p.own().into());
    InfinityPlayer { name, id, until, own, platform: p.platform.into(), ..InfinityPlayer::empty() }
}

/// As [`super::with`], for a server.
unsafe fn with<R>(server: *const Server, wrong: R, what: impl FnOnce(&Server) -> R) -> R {
    if server.is_null() {
        return wrong;
    }
    // SAFETY: from infinity_server_open, and not closed yet.
    let server = unsafe { &*server };
    catch_unwind(AssertUnwindSafe(|| what(server))).unwrap_or(wrong)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_server_open(config: *const InfinityServerConfig, out: *mut *mut Server) -> c_int {
    if out.is_null() {
        return code::ARGUMENT;
    }
    // SAFETY: a place for a pointer; the config is checked by its size, and its texts by `read`.
    unsafe {
        out.write(std::ptr::null_mut());
        let Some(c) = config_of(config) else { return code::ARGUMENT };
        let log = log_of(c.log, c.user);
        let (Some(version), Some(address), Some(key_file)) = (read(c.version), read(c.address), read(c.key_file))
        else {
            log.line("version, address and key_file are needed, as plain UTF-8");
            return code::ARGUMENT;
        };

        let service = |given, usual: &str, var| {
            let given = read(given).filter(|g| !g.is_empty()).map(String::from);
            given.or_else(|| std::env::var(var).ok().filter(|v| !v.is_empty())).unwrap_or_else(|| usual.into())
        };
        let config = Config {
            secret_key: read(c.secret_key).unwrap_or_default().into(),
            game: read(c.game).unwrap_or_default().into(),
            version: version.into(),
            address: address.into(),
            key_file: key_file.into(),
            identity: service(c.identity, crate::IDENTITY, "INFINITY_IDENTITY"),
            beholder: service(c.beholder, crate::BEHOLDER, "INFINITY_BEHOLDER"),
            // As in infinity_open.
            records: service(std::ptr::null(), read(c.records).unwrap_or_default(), "INFINITY_RECORDS"),
            own_accounts: c.flags & OWN_ACCOUNTS != 0,
            log: log.clone(),
        };
        match catch_unwind(AssertUnwindSafe(|| Server::open(config))) {
            Ok(Ok(server)) => out.write(Box::into_raw(Box::new(server))),
            Ok(Err(why)) => {
                log.line(&why);
                return code::ARGUMENT;
            }
            Err(_) => return code::ARGUMENT,
        }
    }
    code::OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_server_close(server: *mut Server) {
    if !server.is_null() {
        // SAFETY: from infinity_server_open, and closed once.
        let server = unsafe { Box::from_raw(server) };
        let _ = catch_unwind(AssertUnwindSafe(|| drop(server)));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_check(server: *const Server, pass: *const c_char, out: *mut InfinityPlayer) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(pass) = read(pass) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| match s.check(pass) {
            Ok(p) => give_one(out, || player(&p)),
            Err(e) => e,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_entered(server: *const Server, pass: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(pass) = read(pass) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| s.entered(pass))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_left(server: *const Server, id: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(id) = read(id) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| s.left(id))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_gone(server: *const Server, out: *mut InfinityPlayer) -> c_int {
    // SAFETY: passed on. Nobody is taken from the list for a struct that cannot hold them.
    unsafe {
        let Some(size) = size_of_theirs(out) else { return 0 };
        let Some(p) = with(server, None, Server::gone) else { return 0 };
        give(out.cast(), player(&p), size);
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_server_friends(
    server: *const Server,
    id: *const c_char,
    out: *mut InfinityPlayer,
    cap: u32,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(id) = read(id) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| match s.friends(id) {
            Some(all) => give_all(out, cap, all.iter().map(player).collect()),
            None => code::GONE,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_ticket(server: *const Server, id: *const c_char, out: *mut c_char) -> c_int {
    // SAFETY: passed on; there is room for 33.
    unsafe {
        let Some(id) = read(id).filter(|_| !out.is_null()) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| match s.ticket(id) {
            Some(t) => copy(&[t.as_bytes(), &[0]].concat(), out.cast(), 33).map_or(code::ARGUMENT, |_| code::OK),
            None => code::GONE,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_ticket_check(
    server: *const Server,
    ticket: *const c_char,
    out: *mut InfinityPlayer,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(ticket) = read(ticket) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| match s.ticket_check(ticket) {
            Some(p) => give_one(out, || player(&p)),
            None => code::REFUSED,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_allow(
    server: *const Server,
    what: *const c_char,
    who: *const c_char,
    burst: u32,
    per_minute: u32,
) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let (Some(what), Some(who)) = (read(what), read(who)) else { return 0 };
        with(server, 0, |s| s.allow(what, who, burst, per_minute).into())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_own_reset(server: *const Server, id: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(id) = read(id) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| s.own_reset(id))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_own_remove(server: *const Server, id: *const c_char) -> c_int {
    // SAFETY: passed on.
    unsafe {
        let Some(id) = read(id) else { return code::ARGUMENT };
        with(server, code::ARGUMENT, |s| s.own_remove(id))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_announce(server: *const Server, info: *const InfinityServerInfo) -> c_int {
    // SAFETY: passed on; the info is checked by its size.
    unsafe {
        if size_of_theirs(info).is_none() {
            return code::ARGUMENT;
        }
        let i = &*info;
        let details = match read(i.details).filter(|d| !d.is_empty()) {
            None => Meta::new(),
            Some(d) => match serde_json::from_str(d) {
                Ok(d) => d,
                Err(_) => return code::ARGUMENT,
            },
        };
        let info = Info {
            name: read(i.name).unwrap_or_default().into(),
            region: read(i.region).unwrap_or_default().into(),
            players: i.players,
            max: i.max_players,
            details,
        };
        with(server, code::ARGUMENT, |s| s.announce(info))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn infinity_server_report(
    server: *const Server,
    board: *const c_char,
    the_match: *const c_char,
    results: *const InfinityServerResult,
    count: u32,
) -> c_int {
    // SAFETY: passed on; there are `count` results of the size the first one says.
    unsafe {
        let (Some(board), Some(the_match), Some(size)) = (read(board), read(the_match), size_of_theirs(results)) else {
            return code::ARGUMENT;
        };
        if count as usize > scores::LINES {
            return code::ARGUMENT;
        }
        let one = |n: usize| {
            let r = results.cast::<u8>().add(n * size).cast::<InfinityServerResult>().read_unaligned();
            let id = CStr::from_bytes_until_nul(&r.id).ok()?.to_str().ok()?.to_string();
            let info = r.info[..r.info.len().min(r.info_size as usize)].to_vec();
            Some(Line { id, name: String::new(), score: r.score, also: r.also, info })
        };
        let lines = (0..count as usize).filter_map(one).collect();
        with(server, code::ARGUMENT, |s| s.report(board, the_match, lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_says_the_same() {
        let c = same! {
            "infinity_server.h"
            InfinityServerConfig { size, flags, game, version, address, key_file, identity, beholder, records, log, user, secret_key }
            InfinityServerResult { size, info_size, id, score, also, info }
            InfinityPlayer { size, name, id, until, own, platform }
            InfinityServerInfo { size, players, max_players, zero, name, region, details }
        };
        crate::ffi::tests::compiles("server", &(c + "_Static_assert(INFINITY_OWN_ACCOUNTS == 1, \"own accounts\");\n"));
    }

    /// A program built with the header from before secrets has a shorter config, and whatever comes after it.
    #[test]
    fn an_older_config_has_no_secret_key() {
        // SAFETY: zeros are no texts and no function.
        let mut c: InfinityServerConfig = unsafe { std::mem::zeroed() };
        (c.game, c.secret_key) = (c"examplegame".as_ptr(), std::ptr::without_provenance(1));
        let mut of = |size: usize| {
            c.size = size as u32;
            // SAFETY: as long as it says, or longer.
            unsafe { config_of(&c) }.map(|c| (!c.game.is_null(), c.secret_key.is_null()))
        };
        let old = std::mem::offset_of!(InfinityServerConfig, secret_key);
        assert_eq!((of(old), of(old - 1)), (Some((true, true)), None));
        assert_eq!(of(std::mem::size_of::<InfinityServerConfig>()), Some((true, false)));
    }

    #[test]
    fn nothing_given_is_no_crash() {
        let none = std::ptr::null_mut::<Server>();
        // SAFETY: every function checks for these.
        unsafe {
            let mut out = none;
            assert_eq!(infinity_server_open(std::ptr::null(), &mut out), code::ARGUMENT);
            infinity_server_close(none);
            assert_eq!(infinity_check(none, c"x".as_ptr(), std::ptr::null_mut()), code::ARGUMENT);
            assert_eq!(infinity_entered(none, std::ptr::null()), code::ARGUMENT);
            assert_eq!(infinity_gone(none, std::ptr::null_mut()), 0);
            assert_eq!(infinity_server_friends(none, c"x".as_ptr(), std::ptr::null_mut(), 0), code::ARGUMENT);
            assert_eq!(infinity_ticket(none, c"x".as_ptr(), std::ptr::null_mut()), code::ARGUMENT);
            assert_eq!(infinity_ticket_check(none, std::ptr::null(), std::ptr::null_mut()), code::ARGUMENT);
            assert_eq!(infinity_allow(none, c"join".as_ptr(), c"x".as_ptr(), 1, 1), 0);
            assert_eq!(infinity_own_reset(none, c"own-1".as_ptr()), code::ARGUMENT);
            assert_eq!(infinity_own_remove(none, std::ptr::null()), code::ARGUMENT);
            assert_eq!(infinity_announce(none, std::ptr::null()), code::ARGUMENT);
            assert_eq!(infinity_server_report(none, c"b".as_ptr(), c"1".as_ptr(), std::ptr::null(), 0), code::ARGUMENT);
        }
    }
}
