// SPDX-License-Identifier: MIT
//! The library behind `include/infinity.h`.
//!
//! - [`rooms`]: everything about a room, as pure logic: it is fed time, datagrams and answers, and says what to send.
//! - [`run`]: the threads around it: one for the socket and time, one for Beholder, one for the Identity service.
//! - [`ffi`]: the C functions.
//! - [`line`]: the encrypted line between two players; [`token`]: the passes that prove who they are.
//! - [`server`]: the other side: a game's own server.
//! - [`listing`], [`account`], [`session`], [`http`]: the list, the shared sign-in, and how the services are asked.

pub mod account;
pub mod ffi;
pub mod http;
pub mod line;
pub mod listing;
pub mod rooms;
pub mod run;
pub mod server;
pub mod session;
pub mod token;

use std::sync::Arc;

/// Infinity's Identity service, and its other name.
pub const IDENTITY: &str = "https://id.anarqz.dev";
pub const IDENTITY_ALIAS: &str = "https://id.infinitymp.dev";
pub const BEHOLDER: &str = beholder_client::DEFAULT_URL;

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
    let a = address.trim();
    let a = a.strip_suffix("#identity").unwrap_or(a).trim_end_matches('/').to_ascii_lowercase();
    if a == IDENTITY_ALIAS { IDENTITY.to_string() } else { a }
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
