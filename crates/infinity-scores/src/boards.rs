// SPDX-License-Identifier: AGPL-3.0-or-later
//! The game's boards, as its developer writes them down:
//!
//! ```toml
//! game = "examplegame"
//!
//! [[board]]
//! id = "kills"
//! title = "Kills"
//! columns = [{ title = "Kills" }, { title = "Deaths" }]   # what the numbers are; unit = "ms" for a time
//! word = "players"             # whose word counts: "players", "server" or "player" (alone: nobody can check it)
//! better = "more"              # or "less", for times
//! keep = "sum"                 # of a player: the "best", the "sum" or the "last"
//! periods = ["ever", "month"]  # and "week". The first is what the board's id alone shows
//! most = 500                   # the most one result may give
//! ```

use crate::ALSO;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Number,
    /// A time in milliseconds.
    Ms,
}

/// What a number of a line is, for whoever shows it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub title: String,
    #[serde(default)]
    pub unit: Unit,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// A heading over several boards: the tracks, the modes.
    #[serde(default)]
    pub group: String,
    /// The score's, and those of the numbers beside it.
    #[serde(default)]
    pub columns: Vec<Column>,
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

impl Board {
    /// As `docs/records.md` lists it.
    pub fn json(&self) -> Value {
        let mut v = json!({"id": self.id, "title": self.title, "columns": self.columns, "periods": self.periods});
        if !self.group.is_empty() {
            v["group"] = json!(self.group);
        }
        if self.word == Word::Player {
            v["checked"] = json!(false);
        }
        v
    }
}

/// The boards of one game, in the order in which they are shown.
#[derive(Debug)]
pub struct Boards {
    pub game: String,
    pub all: Vec<Board>,
}

/// What there is none of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    Board,
    Period,
}

/// The most boards, and characters of a title, that everybody shows (`docs/records.md`).
const MOST_BOARDS: usize = 500;
const MOST_TITLE: usize = 48;

fn id_ok(id: &str) -> bool {
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=32).contains(&id.len()) && id.bytes().all(good)
}

impl Boards {
    pub fn read(text: &str) -> Result<Boards, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct All {
            game: String,
            #[serde(default)]
            board: Vec<Board>,
        }
        const IDS: &str = "ids are 1 to 32 lower-case letters, digits and dashes";
        let All { game, board } = toml::from_str(text).map_err(|e| e.to_string())?;
        if !id_ok(&game) {
            return Err(format!("game {game:?}: {IDS}"));
        }
        let mut all: Vec<Board> = Vec::new();
        for mut b in board {
            let wrong = |why: &str| Err(format!("board {:?}: {why}", b.id));
            if !id_ok(&b.id) {
                return wrong(IDS);
            }
            let long = |title: &str| title.chars().count() > MOST_TITLE;
            if long(&b.title) || long(&b.group) || b.columns.iter().any(|c| long(&c.title)) {
                return wrong("its title, its group and its columns' titles have 48 characters at most");
            }
            if b.columns.len() > 1 + ALSO {
                return wrong("a line has five numbers at most, so a board has five columns");
            }
            if b.periods.is_empty() || (1..b.periods.len()).any(|n| b.periods[..n].contains(&b.periods[n])) {
                return wrong("periods are one or more of \"ever\", \"month\" and \"week\", each once");
            }
            if (b.word == Word::Server) == b.servers.is_empty() {
                return wrong("servers are named for the word of a server, and only for that");
            }
            if all.iter().any(|a| a.id == b.id) {
                return wrong("it is there twice");
            }
            if b.title.is_empty() {
                b.title = b.id.clone();
            }
            if b.columns.is_empty() {
                b.columns = vec![Column { title: b.title.clone(), unit: Unit::Number }];
            }
            all.push(b);
        }
        if all.len() > MOST_BOARDS {
            return Err(format!("{} boards: 500 at most", all.len()));
        }
        Ok(Boards { game, all })
    }

    pub fn get(&self, id: &str) -> Option<&Board> {
        self.all.iter().find(|b| b.id == id)
    }

    /// The board, and the name of the period somebody asks for: `month`, `last-week`, `2026-11`; nothing for its first.
    pub fn find(&self, id: &str, when: &str, now: u64) -> Result<(&Board, String), Missing> {
        let b = self.get(id).ok_or(Missing::Board)?;
        Ok((b, b.period(when, now).ok_or(Missing::Period)?))
    }
}

impl Board {
    fn period(&self, when: &str, now: u64) -> Option<String> {
        let kept = |p: Period| self.periods.contains(&p);
        Some(match when {
            "" => self.periods[0].name(now),
            "ever" if kept(Period::Ever) => Period::Ever.name(now),
            "month" if kept(Period::Month) => Period::Month.name(now),
            "week" if kept(Period::Week) => Period::Week.name(now),
            "last-month" if kept(Period::Month) => Period::Month.name(Period::Month.begins(now).checked_sub(1)?),
            "last-week" if kept(Period::Week) => Period::Week.name(Period::Week.begins(now).checked_sub(1)?),
            // One that is over, by its name.
            other if self.periods.iter().any(|p| p.names(other)) => other.into(),
            _ => return None,
        })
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

    /// Whether this is the name of one: of a month, or of a week.
    fn names(self, name: &str) -> bool {
        let like: &[u8] = match self {
            Period::Ever => return false,
            Period::Month => b"0000-00",
            Period::Week => b"0000-w00",
        };
        let same = |(b, l): (u8, &u8)| if *l == b'0' { b.is_ascii_digit() } else { b == *l };
        name.len() == like.len() && name.bytes().zip(like).all(same)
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
        assert!(Boards::read(include_str!("../deploy/boards.toml")).is_ok_and(|b| b.get("wins").is_some()));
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
        let one = |more: &str| format!("[[board]]\nid = \"kills\"\nword = \"players\"\n{more}\n");
        let text = |more: &str| format!("game = \"g\"\n{}", one(more));
        let b = Boards::read(&text("periods = [\"ever\", \"month\"]")).unwrap();
        for (when, is) in [("", "ever"), ("month", "2026-12"), ("last-month", "2026-11"), ("2026-10", "2026-10")] {
            assert_eq!(b.find("kills", when, NOW).unwrap().1, is);
        }
        for when in ["week", "last-week", "x", "2026-w51", "2026-1x", "nothing"] {
            assert_eq!(b.find("kills", when, NOW).unwrap_err(), Missing::Period, "{when}");
        }
        assert_eq!(b.find("deaths", "", NOW).unwrap_err(), Missing::Board);
        let shown = json!({"id": "kills", "title": "kills", "columns": [{"title": "kills", "unit": "number"}], "periods": ["ever", "month"]});
        assert_eq!(b.all[0].json(), shown, "what the file leaves out");
        let long = |n: usize| format!("title = \"{}\"", "\u{e9}".repeat(n));
        assert!(Boards::read(&text(&long(48))).is_ok() && Boards::read(&text(&long(49))).is_err());
        let many = |n: usize| {
            "game = \"g\"\n".to_string()
                + &(0..n).map(|n| one("").replace("kills", &format!("b{n}"))).collect::<String>()
        };
        assert!(Boards::read(&many(500)).is_ok() && Boards::read(&many(501)).is_err());
        let six = format!("columns = [{}]", "{ title = \"a\" },".repeat(6));
        let (twice, nobodys) = (text("") + &one(""), one(""));
        let more = ["periods = []", "servers = [\"*\"]", "typo = 1", &six].map(text);
        for bad in ["x", &twice, &nobodys].into_iter().chain(more.iter().map(String::as_str)) {
            assert!(Boards::read(bad).is_err(), "{bad}");
        }
        assert!(Boards::read(&text("").replace("players", "server")).is_err(), "whose?");
    }
}
