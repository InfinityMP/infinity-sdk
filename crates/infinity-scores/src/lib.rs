// SPDX-License-Identifier: AGPL-3.0-or-later
//! A ready-made records server for one game: its leaderboards, and its players' places on them, as `docs/records.md` has
//! them. The boards are written down in a file; a result comes from a room's players, a game's server, or a player who
//! plays alone, and each board says whose word it takes.
//!
//! - [`boards`]: what a board is, and which month or week it is;
//! - [`matches`]: what the players of a match agree on. It is kept in memory: who played with whom is never written down;
//! - [`store`]: the scores, in one SQLite file;
//! - [`gone`]: the results of a deleted account go too;
//! - [`friends`]: a player sees their friends' lines, and who those are;
//! - [`http`]: the requests.

pub mod boards;
pub mod friends;
pub mod gone;
pub mod http;
pub mod matches;
pub mod store;

use std::time::{SystemTime, UNIX_EPOCH};

/// Numbers shown beside a score: deaths, laps, coins.
pub const ALSO: usize = 4;
/// The most bytes of the game's own beside a score.
pub const INFO: usize = 64;
/// The most a number may be, either way: what every language reads without loss.
pub const MOST: i64 = 1 << 53;

/// What a player did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Score {
    pub score: i64,
    pub also: [i64; ALSO],
    pub info: Vec<u8>,
}

pub fn unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
