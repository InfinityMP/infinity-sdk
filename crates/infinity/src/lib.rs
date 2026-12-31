// SPDX-License-Identifier: MIT
//! The library behind `include/infinity.h`.
//!
//! - [`rooms`]: everything about a room, as pure logic: it is fed time, datagrams and answers, and says what to send.
//! - [`run`]: the threads around it: one for the socket and time, one for Beholder, two for the Identity service.
//! - [`signin`], [`social`], [`scores`]: a sign-in from inside the game; friends and invitations; leaderboards.
//! - [`ffi`]: the C functions.
//! - [`line`]: the encrypted line between two players; [`token`]: the passes that prove who they are.
//! - [`server`]: the other side: a game's own server; [`own`]: the accounts it may keep itself; [`flood`]: how
//!   often somebody may do something.
//! - [`listing`], [`account`], [`session`], [`http`]: the list, the shared sign-in, and how the services are asked.
//! - [`app`]: what the network knows the game and its servers by.
//! - [`discord`]: what the player does, on their Discord.

pub mod account;
pub mod app;
pub mod discord;
pub mod ffi;
pub mod flood;
pub mod http;
pub mod line;
pub mod listing;
pub mod own;
pub mod rooms;
pub mod run;
pub mod scores;
pub mod server;
pub mod session;
pub mod signin;
pub mod social;
pub mod token;

use std::fs::TryLockError;
use std::sync::Arc;

/// Infinity's Identity service, and its list of rooms and servers. A game's leaderboards are its own server's.
pub const IDENTITY: &str = "https://id.infinitymp.dev";
pub const BEHOLDER: &str = "https://beholder.infinitymp.dev";
/// The Identity service's first name: never asked, but accounts are kept under it and passes may still name it.
const FIRST_IDENTITY: &str = "https://id.anarqz.dev";

/// What a function did, as in `infinity.h`.
pub mod code {
    pub const OK: i32 = 0;
    pub const WAIT: i32 = 1;
    pub const ARGUMENT: i32 = -1;
    pub const SIGNED_OUT: i32 = -2;
    pub const OFFLINE: i32 = -3;
    pub const REFUSED: i32 = -4;
    pub const VERSION: i32 = -5;
    pub const FULL: i32 = -6;
    pub const GONE: i32 = -7;
    pub const UNREACHABLE: i32 = -8;
}

/// An Identity service's address as the account file and the passes are compared by: no trailing slash, no `#identity`
/// tag, lower case, and Infinity's under its first name.
pub fn canonical(address: &str) -> String {
    let a = base(address);
    if a == IDENTITY { FIRST_IDENTITY.to_string() } else { a }
}

/// An Identity service's address as it is asked.
pub fn base(address: &str) -> String {
    let a = address.trim();
    a.strip_suffix("#identity").unwrap_or(a).trim_end_matches('/').to_ascii_lowercase()
}

/// Text from the network as it may be shown: no control characters, no edge spaces, at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// Where lines for the game's log go. Never a pass, a key or a PIN.
#[derive(Clone)]
pub struct Log(Arc<dyn Fn(&str) + Send + Sync>);

impl Log {
    pub fn new(to: impl Fn(&str) + Send + Sync + 'static) -> Log {
        Log(Arc::new(to))
    }

    pub fn line(&self, text: &str) {
        (self.0)(text);
    }
}

impl Default for Log {
    fn default() -> Log {
        Log::new(|_| ())
    }
}

/// Keeps a file for this program alone, for as long as it is open. Whoever ended just now may hold it for a moment
/// longer: on Linux, a program that it had started and that has not begun yet does.
pub(crate) fn lock_file(file: &std::fs::File) -> bool {
    (0..6).any(|n| {
        std::thread::sleep(std::time::Duration::from_millis(if n == 0 { 0 } else { 20 }));
        match file.try_lock() {
            Ok(()) => true,
            // A PS5 runs a title once, and the drive its data is on may have no locks.
            Err(TryLockError::Error(_)) => cfg!(target_vendor = "sie"),
            Err(TryLockError::WouldBlock) => false,
        }
    })
}
