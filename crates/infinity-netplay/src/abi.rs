// SPDX-License-Identifier: MIT
//! `include/netplay.h`, field by field. What each means is written there; a test holds the two together.

use std::ffi::{c_char, c_int, c_void};

pub const VERSION: u32 = 1;
pub const ROOMS: u32 = 1;
pub const SERVER: u32 = 2;

pub const UNREACHABLE: u32 = 1;
pub const REFUSED: u32 = 2;
pub const FULL: u32 = 3;
pub const OTHER_VERSION: u32 = 4;
pub const GONE: u32 = 5;

pub const PASS: c_int = 0;
pub const TAKEN: c_int = 1;
pub const REPLACED: c_int = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetplayAddress {
    pub ip: [u8; 4],
    pub port: u16,
    pub zero: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetplayRoom {
    pub size: u32,
    pub players: u32,
    pub max_players: u32,
    pub hidden: u32,
    pub name: *const c_char,
    pub data: *const u8,
    pub data_size: u32,
    pub host: NetplayAddress,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetplayPlayer {
    pub size: u32,
    pub proven: u32,
    pub name: [u8; 48],
    pub id: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetplayServer {
    pub size: u32,
    pub ready: u32,
    pub address: [u8; 256],
    pub pass: [u8; 1024],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetplayScore {
    pub size: u32,
    pub place: u32,
    pub score: i64,
    pub also: [i64; 4],
    pub when: i64,
    pub name: [u8; 48],
    pub id: [u8; 64],
    pub info: [u8; 64],
    pub info_size: u32,
    pub me: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetplayGame {
    pub size: u32,
    pub version: u32,
    pub ctx: *mut c_void,
    pub id: *const c_char,
    pub build: *const c_char,
    pub shape: u32,
    pub max_players: u32,
    pub data_folder: *const c_char,
    pub log: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
    pub player_changed: Option<unsafe extern "C" fn(*mut c_void)>,
    pub rooms_found: Option<unsafe extern "C" fn(*mut c_void, u32, *const NetplayRoom, u32)>,
    pub join_room: Option<unsafe extern "C" fn(*mut c_void, *const NetplayRoom)>,
    pub join_failed: Option<unsafe extern "C" fn(*mut c_void, NetplayAddress, u32)>,
    pub send: Option<unsafe extern "C" fn(*mut c_void, *const u8, u32, NetplayAddress) -> c_int>,
    pub join_server: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
    pub scores_found: Option<unsafe extern "C" fn(*mut c_void, u32, *const NetplayScore, u32, u32)>,
    pub counted: Option<unsafe extern "C" fn(*mut c_void, *const c_char, c_int)>,
    /// Not in the tables of games from before it was there.
    pub keys: *const c_char,
    pub records: *const c_char,
}

pub type Inbound =
    unsafe extern "C" fn(*mut c_void, *const u8, u32, *mut NetplayAddress, *mut u8, u32, *mut u32) -> c_int;

#[repr(C)]
pub struct NetplayProvider {
    pub size: u32,
    pub version: u32,
    pub user: *mut c_void,
    pub name: *const c_char,
    pub start: Option<unsafe extern "C" fn(*mut c_void, u16)>,
    pub stop: Option<unsafe extern "C" fn(*mut c_void)>,
    pub tick: Option<unsafe extern "C" fn(*mut c_void)>,
    pub player: Option<unsafe extern "C" fn(*mut c_void, *mut NetplayPlayer) -> c_int>,
    pub open_page: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
    pub search: Option<unsafe extern "C" fn(*mut c_void, u32) -> c_int>,
    pub hosting: Option<unsafe extern "C" fn(*mut c_void, *const NetplayRoom)>,
    pub admit: Option<unsafe extern "C" fn(*mut c_void, NetplayAddress, *mut NetplayPlayer) -> c_int>,
    pub left: Option<unsafe extern "C" fn(*mut c_void, NetplayAddress, c_int)>,
    pub inbound: Option<Inbound>,
    pub outbound: Option<unsafe extern "C" fn(*mut c_void, *const u8, u32, NetplayAddress) -> c_int>,
    pub server: Option<unsafe extern "C" fn(*mut c_void, *const c_char, *mut NetplayServer)>,
    pub playing_on: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
    pub report: Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const NetplayScore, u32)>,
    pub scores: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, u32, u32) -> c_int>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A C compiler reads the header, and finds every struct and field where this file has it.
    #[test]
    fn the_header_says_the_same() {
        macro_rules! same {
            ($($t:ident { $($f:ident),* })*) => {{
                let mut c = String::from("#include <stddef.h>\n#include \"netplay.h\"\n");
                $(
                    c += &format!("_Static_assert(sizeof({0}) == {1}, \"{0}\");\n", stringify!($t), size_of::<$t>());
                    $(c += &format!("_Static_assert(offsetof({0}, {1}) == {2}, \"{0}.{1}\");\n", stringify!($t), stringify!($f), std::mem::offset_of!($t, $f));)*
                )*
                c
            }};
        }
        let mut c = same! {
            NetplayAddress { ip, port, zero }
            NetplayRoom { size, players, max_players, hidden, name, data, data_size, host }
            NetplayPlayer { size, proven, name, id }
            NetplayServer { size, ready, address, pass }
            NetplayScore { size, place, score, also, when, name, id, info, info_size, me }
            NetplayGame { size, version, ctx, id, build, shape, max_players, data_folder, log, player_changed, rooms_found, join_room, join_failed, send, join_server, scores_found, counted, keys, records }
            NetplayProvider { size, version, user, name, start, stop, tick, player, open_page, search, hosting, admit, left, inbound, outbound, server, playing_on, report, scores }
        };
        for (name, value) in [
            ("NETPLAY_VERSION", VERSION),
            ("NETPLAY_ROOMS", ROOMS),
            ("NETPLAY_SERVER", SERVER),
            ("NETPLAY_UNREACHABLE", UNREACHABLE),
            ("NETPLAY_REFUSED", REFUSED),
            ("NETPLAY_FULL", FULL),
            ("NETPLAY_OTHER_VERSION", OTHER_VERSION),
            ("NETPLAY_GONE", GONE),
            ("NETPLAY_PASS", PASS as u32),
            ("NETPLAY_TAKEN", TAKEN as u32),
            ("NETPLAY_REPLACED", REPLACED as u32),
            ("NETPLAY_SCORES_FRIENDS", 1),
            ("NETPLAY_SCORES_AROUND_ME", 2),
        ] {
            c += &format!("_Static_assert({name} == {value}, \"{name}\");\n");
        }
        let dir = std::env::temp_dir().join(format!("infinity-netplay-header-{}", std::process::id()));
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
}
