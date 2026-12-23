// SPDX-License-Identifier: AGPL-3.0-or-later
//! The games' boards, as the operator writes them down:
//!
//! ```toml
//! [[board]]
//! game = "examplegame"
//! id = "kills"
//! title = "Kills"
//! word = "players"             # whose word counts: "players", "server" or "player" (alone: nobody can check it)
//! better = "more"              # or "less", for times
//! keep = "sum"                 # of a player: the "best", the "sum" or the "last"
//! periods = ["ever", "month"]  # and "week". The first is what the board's id alone shows
//! most = 500                   # the most one result may give
//! ```

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Word {
    Players,
    Server,
    Player,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Better {
    #[default]
    More,
    Less,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    #[default]
    Best,
    Sum,
    Last,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    Ever,
    Month,
    Week,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub game: String,
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub word: Word,
    #[serde(default)]
    pub better: Better,
    #[serde(default)]
    pub keep: Keep,
    #[serde(default = "ever")]
    pub periods: Vec<Period>,
    #[serde(default)]
    pub least: Option<i64>,
    #[serde(default)]
    pub most: Option<i64>,
    /// The ids in the list of rooms and servers of those whose word counts here. "*": any server's, for trying.
    #[serde(default)]
    pub servers: Vec<String>,
}

fn ever() -> Vec<Period> {
    vec![Period::Ever]
}

#[derive(Default)]
pub struct Boards(BTreeMap<String, BTreeMap<String, Board>>);

fn id_ok(id: &str) -> bool {
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=32).contains(&id.len()) && id.bytes().all(good)
}

impl Boards {
    pub fn read(text: &str) -> Result<Boards, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct All {
            #[serde(default)]
            board: Vec<Board>,
        }
        let all: All = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut boards = Boards::default();
        for b in all.board {
            let wrong = |why: &str| Err(format!("board {:?} of {:?}: {why}", b.id, b.game));
            if !id_ok(&b.id) || !id_ok(&b.game) {
                return wrong("ids are 1 to 32 lower-case letters, digits and dashes");
            }
            if b.periods.is_empty() || (1..b.periods.len()).any(|n| b.periods[..n].contains(&b.periods[n])) {
                return wrong("periods are one or more of \"ever\", \"month\" and \"week\", each once");
            }
            if (b.word == Word::Server) == b.servers.is_empty() {
                return wrong("servers are named for the word of a server, and only for that");
            }
            let game = boards.0.entry(b.game.clone()).or_default();
            if game.contains_key(&b.id) {
                return wrong("it is there twice");
            }
            game.insert(b.id.clone(), b);
        }
        Ok(boards)
    }

    pub fn get(&self, game: &str, id: &str) -> Option<&Board> {
        self.0.get(game)?.get(id)
    }

    pub fn of(&self, game: &str) -> impl Iterator<Item = &Board> {
        self.0.get(game).into_iter().flat_map(BTreeMap::values)
    }

    /// The board and the time a player asks for: `kills`, `kills:month`, `kills:last-week`, `kills:2026-11`.
    pub fn find(&self, game: &str, asked: &str, now: u64) -> Option<(&Board, String)> {
        let (id, when) = asked.split_once(':').unwrap_or((asked, ""));
        let b = self.get(game, id)?;
        let kept = |p: Period| b.periods.contains(&p);
        let when = match when {
            "" => b.periods[0].name(now),
            "ever" if kept(Period::Ever) => Period::Ever.name(now),
            "month" if kept(Period::Month) => Period::Month.name(now),
            "week" if kept(Period::Week) => Period::Week.name(now),
            "last-month" if kept(Period::Month) => Period::Month.name(Period::Month.begins(now).checked_sub(1)?),
            "last-week" if kept(Period::Week) => Period::Week.name(Period::Week.begins(now).checked_sub(1)?),
            // One that is over, by its name.
            other if (7..=8).contains(&other.len()) && other.is_ascii() => other.into(),
            _ => return None,
        };
        Some((b, when))
    }
}

const DAY: u64 = 86_400;

/// Year, month and day of this day since 1970 (Howard Hinnant's `civil_from_days`).
fn date(day: i64) -> (i64, u32, u32) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

impl Period {
    /// Its name: `ever`, `2026-12`, or `2026-w52` as ISO 8601 counts weeks.
    pub fn name(self, now: u64) -> String {
        let day = (now / DAY) as i64;
        match self {
            Period::Ever => "ever".into(),
            Period::Month => {
                let (y, m, _) = date(day);
                format!("{y}-{m:02}")
            }
            Period::Week => {
                // A week belongs to the year its Thursday is in. 1970 began on one.
                let thursday = day - (day + 3).rem_euclid(7) + 3;
                let year = date(thursday).0;
                let first = (0..).map(|n| thursday - 7 * n).take_while(|d| date(*d).0 == year).count();
                format!("{year}-w{first:02}")
            }
        }
    }

    /// Its first second.
    pub fn begins(self, now: u64) -> u64 {
        let day = (now / DAY) as i64;
        let first = match self {
            Period::Ever => 0,
            Period::Month => day - i64::from(date(day).2) + 1,
            Period::Week => day - (day + 3).rem_euclid(7),
        };
        first.max(0) as u64 * DAY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boards_that_come_with_the_installer_can_be_read() {
        assert!(
            Boards::read(include_str!("../deploy/boards.toml")).is_ok_and(|b| b.get("examplegame", "wins").is_some())
        );
    }

    /// 2026-12-22 12:00 UTC, a Tuesday.
    const NOW: u64 = 1_797_940_800;

    #[test]
    fn months_and_weeks_are_the_calendars() {
        for (now, month, week) in [
            (NOW, "2026-12", "2026-w52"),
            // 1 January 2027 is a Friday: still in the last week of 2026, which has 53.
            (1_798_761_600, "2027-01", "2026-w53"),
            (1_799_020_800, "2027-01", "2027-w01"),
            (0, "1970-01", "1970-w01"),
        ] {
            assert_eq!((Period::Month.name(now).as_str(), Period::Week.name(now).as_str()), (month, week));
        }
        // Tuesday 1 December, and Monday the 21st.
        assert_eq!((Period::Month.begins(NOW), Period::Week.begins(NOW)), (1_796_083_200, 1_797_811_200));
    }

    #[test]
    fn a_board_is_found_by_its_id_and_time() {
        let text = |more: &str| format!("[[board]]\ngame = \"g\"\nid = \"kills\"\nword = \"players\"\n{more}");
        let b = Boards::read(&text("periods = [\"ever\", \"month\"]")).unwrap();
        let find = |asked: &str| b.find("g", asked, NOW).map(|f| f.1);
        assert_eq!(find("kills").as_deref(), Some("ever"));
        assert_eq!(find("kills:month").as_deref(), Some("2026-12"));
        assert_eq!(find("kills:last-month").as_deref(), Some("2026-11"));
        assert_eq!(find("kills:2026-10").as_deref(), Some("2026-10"));
        assert_eq!((find("kills:week"), find("deaths"), find("kills:x")), (None, None, None));
        let twice = text("") + &text("");
        for bad in ["x", &text("periods = []"), &text("servers = [\"*\"]"), &text("typo = 1"), &twice] {
            assert!(Boards::read(bad).is_err(), "{bad}");
        }
        assert!(Boards::read(&text("").replace("players", "server")).is_err(), "whose?");
    }
}
