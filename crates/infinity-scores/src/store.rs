// SPDX-License-Identifier: AGPL-3.0-or-later
//! The scores, in one SQLite file. Of a player it holds the account, the gamertag, the scores and when they were made:
//! no address, no key, and not who they played with.

use crate::boards::{Better, Board, Keep};
use crate::matches::Told;
use crate::{ALSO, MOST, Score};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use infinity::own;
use rusqlite::{Connection, OptionalExtension, Row as Sql, Transaction, params};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS players (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,            -- '': another player has the one we knew, so this one has a new one
    at INTEGER NOT NULL,
    gone INTEGER                   -- since when there is no such account any more, as far as is known
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS players_by_name ON players (name COLLATE NOCASE);
CREATE TABLE IF NOT EXISTS scores (
    board TEXT NOT NULL,
    period TEXT NOT NULL,          -- 'ever', '2026-12' or '2026-w52'
    id TEXT NOT NULL,
    score INTEGER NOT NULL,
    sorted INTEGER NOT NULL,       -- the best is the least: the score, turned round where more is better
    a INTEGER NOT NULL, b INTEGER NOT NULL, c INTEGER NOT NULL, d INTEGER NOT NULL,
    info BLOB NOT NULL,
    at INTEGER NOT NULL,           -- Unix seconds
    PRIMARY KEY (board, period, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS scores_by_rank ON scores (board, period, sorted, at, id);
CREATE INDEX IF NOT EXISTS scores_of_player ON scores (id);
CREATE TABLE IF NOT EXISTS totals (     -- how many scores a board has, which would be long to count each time
    board TEXT NOT NULL, period TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (board, period)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS score_in AFTER INSERT ON scores BEGIN
    INSERT INTO totals VALUES (new.board, new.period, 1) ON CONFLICT DO UPDATE SET n = n + 1;
END;
CREATE TRIGGER IF NOT EXISTS score_out AFTER DELETE ON scores BEGIN
    UPDATE totals SET n = n - 1 WHERE board = old.board AND period = old.period;
END;
CREATE TABLE IF NOT EXISTS counted (    -- the matches that counted, so that none does twice
    match TEXT PRIMARY KEY, at INTEGER NOT NULL
) WITHOUT ROWID;
";
/// How long a match is remembered by its id.
const REMEMBER: u64 = 30 * 86_400;

/// A board at a time, as in [`crate::boards::Boards::find`].
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub board: &'a str,
    pub period: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// 1 is the best. The same score is the same place.
    pub place: u32,
    pub id: String,
    pub name: String,
    pub score: Score,
    pub at: u64,
}

impl Row {
    /// As `docs/records.md` has it, for the player with this account or for anybody. The account itself never goes out.
    pub fn json(&self, me: Option<&str>) -> Value {
        let mut v = json!({"place": self.place, "name": self.name, "value": self.score.score, "also": self.score.also,
            "at": self.at});
        if !self.score.info.is_empty() {
            v["info"] = json!(B64.encode(&self.score.info));
        }
        if me == Some(self.id.as_str()) {
            v["me"] = json!(true);
        }
        v
    }
}

pub struct Store(Connection);

const COLUMNS: &str = "s.id, COALESCE(p.name, ''), s.score, s.a, s.b, s.c, s.d, s.info, s.at, s.sorted
    FROM scores s LEFT JOIN players p ON p.id = s.id WHERE s.board = ?1 AND s.period = ?2";

/// A row whose place is not known yet, and what it is sorted by.
fn row(r: &Sql) -> Result<(i64, Row)> {
    let also = [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?];
    let score = Score { score: r.get(2)?, also, info: r.get(7)? };
    Ok((r.get(9)?, Row { place: 0, id: r.get(0)?, name: r.get(1)?, score, at: r.get(8)? }))
}

fn sorted(better: Better, score: i64) -> i64 {
    if better == Better::More { -score } else { score }
}

fn count(t: &Transaction, b: &Board, period: &str, who: &str, s: &Score, now: u64) -> Result<()> {
    let old: Option<Score> = t
        .query_row(
            "SELECT score, a, b, c, d, info FROM scores WHERE board = ?1 AND period = ?2 AND id = ?3",
            params![b.id, period, who],
            |r| {
                let also = [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?];
                Ok(Score { score: r.get(0)?, also, info: r.get(5)? })
            },
        )
        .optional()?;
    let new = match (b.keep, old) {
        // The one who had it first keeps the place.
        (Keep::Best, Some(old)) if sorted(b.better, s.score) >= sorted(b.better, old.score) => return Ok(()),
        (Keep::Sum, Some(old)) => {
            let sum = |a: i64, b: i64| (a + b).clamp(-MOST, MOST);
            let also: [i64; ALSO] = std::array::from_fn(|n| sum(old.also[n], s.also[n]));
            Score { score: sum(old.score, s.score), also, info: s.info.clone() }
        }
        _ => s.clone(),
    };
    let [a1, a2, a3, a4] = new.also;
    let by = sorted(b.better, new.score);
    t.execute(
        "INSERT INTO scores (board, period, id, score, sorted, a, b, c, d, info, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT DO UPDATE SET score = ?4, sorted = ?5, a = ?6, b = ?7, c = ?8, d = ?9, info = ?10, at = ?11",
        params![b.id, period, who, new.score, by, a1, a2, a3, a4, new.info, now],
    )?;
    Ok(())
}

/// Whoever had this gamertag before has another one by now.
fn free(t: &Transaction, id: &str, name: &str, now: u64) -> Result<()> {
    t.prepare_cached("UPDATE players SET name = '', at = ?3 WHERE name = ?2 COLLATE NOCASE AND id <> ?1")?
        .execute(params![id, name, now])
        .map(|_| ())
}

/// Writes down who this is, by the name of a [`crate::matches::Line`].
fn known(t: &Transaction, id: &str, name: &str, now: u64) -> Result<()> {
    if id.starts_with(own::ID) {
        // An account of a server's own is named as it likes, and takes nobody's gamertag.
        t.prepare_cached(
            "INSERT OR IGNORE INTO players (id, name, at) SELECT ?1,
             CASE WHEN EXISTS (SELECT 1 FROM players WHERE name = ?2 COLLATE NOCASE) THEN '' ELSE ?2 END, ?3",
        )?
        .execute(params![id, name, now])?;
        return Ok(());
    }
    free(t, id, name, now)?;
    t.prepare_cached(
        "INSERT INTO players (id, name, at) VALUES (?1, ?2, ?3)
         ON CONFLICT DO UPDATE SET name = ?2, at = ?3 WHERE name <> ?2",
    )?
    .execute(params![id, name, now])
    .map(|_| ())
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        Store::with(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Store> {
        Store::with(Connection::open_in_memory()?)
    }

    fn with(db: Connection) -> Result<Store> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "busy_timeout", 5000)?;
        db.execute_batch(SCHEMA)?;
        // Scores from before the totals.
        db.execute(
            "INSERT INTO totals SELECT board, period, COUNT(*) FROM scores WHERE NOT EXISTS (SELECT 1 FROM totals)
             GROUP BY board, period",
            [],
        )?;
        Ok(Store(db))
    }

    /// The same scores for those who only read: they and who writes don't wait for each other. None: it is in memory.
    pub fn reader(&self) -> Result<Option<Store>> {
        let Some(path) = self.0.path().filter(|p| !p.is_empty()) else { return Ok(None) };
        let db = Connection::open(path)?;
        db.pragma_update(None, "busy_timeout", 5000)?;
        db.pragma_update(None, "query_only", true)?;
        Ok(Some(Store(db)))
    }

    /// Whether [`Store::named`] would change nothing.
    pub fn is_named(&self, id: &str, name: &str) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM players WHERE name = ?2 COLLATE NOCASE AND id <> ?1)
                       OR EXISTS (SELECT 1 FROM players WHERE id = ?1 AND name <> ?2)";
        self.0.prepare_cached(sql)?.query_row([id, name], |r| r.get(0)).map(|other: bool| !other)
    }

    /// The gamertag of this account by now, as its pass says. Whoever had it before has another one. An account that nothing
    /// is kept of stays unknown.
    pub fn named(&mut self, id: &str, name: &str, now: u64) -> Result<()> {
        let t = self.0.transaction()?;
        free(&t, id, name, now)?;
        t.prepare_cached("UPDATE players SET name = ?2, at = ?3 WHERE id = ?1 AND name <> ?2")?
            .execute(params![id, name, now])?;
        t.commit()
    }

    /// The account with this gamertag, and how it is written. Those of a server's own have none.
    pub fn who_is(&self, name: &str) -> Result<Option<(String, String)>> {
        self.0
            .prepare_cached("SELECT id, name FROM players WHERE name = ?1 COLLATE NOCASE AND name <> ''")?
            .query_row([name], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map(|is: Option<(String, String)>| is.filter(|(id, _)| !id.starts_with(own::ID)))
    }

    /// Writes down what counts of a match, on the board of every period it is kept for. False: this match counted
    /// before.
    pub fn count(&mut self, b: &Board, id: &str, lines: &Told, now: u64) -> Result<bool> {
        let t = self.0.transaction()?;
        t.execute("DELETE FROM counted WHERE at < ?1", [now.saturating_sub(REMEMBER)])?;
        let key = format!("{}/{id}", b.id);
        if t.execute("INSERT OR IGNORE INTO counted (match, at) VALUES (?1, ?2)", params![key, now])? == 0 {
            return Ok(false);
        }
        for (who, line) in lines {
            // Nothing is kept of somebody whom nobody can name.
            if line.name.is_empty() {
                continue;
            }
            known(&t, who, &line.name, now)?;
            for p in &b.periods {
                count(&t, b, &p.name(now), who, &line.score, now)?;
            }
        }
        t.commit()?;
        Ok(true)
    }

    pub fn total(&self, at: At) -> Result<u32> {
        self.0
            .prepare_cached("SELECT n FROM totals WHERE board = ?1 AND period = ?2")?
            .query_row(params![at.board, at.period], |r| r.get(0))
            .optional()
            .map(Option::unwrap_or_default)
    }

    fn better_than(&self, at: At, sorted: i64) -> Result<u32> {
        self.0
            .prepare_cached("SELECT COUNT(*) FROM scores WHERE board = ?1 AND period = ?2 AND sorted < ?3")?
            .query_row(params![at.board, at.period, sorted], |r| r.get(0))
    }

    /// Gives rows in their order the places they have, when `before` others are better than the first.
    fn placed(rows: Vec<(i64, Row)>, before: u32, skipped: u32) -> Vec<Row> {
        let mut last = None;
        let mut place = before + 1;
        let one = |(n, (sorted, mut r)): (u32, (i64, Row))| {
            if last.is_some_and(|l| l != sorted) {
                place = skipped + n + 1;
            }
            last = Some(sorted);
            r.place = place;
            r
        };
        (0..).zip(rows).map(one).collect()
    }

    /// `count` rows after the first `skip`.
    pub fn rows(&self, at: At, skip: u32, count: u32) -> Result<Vec<Row>> {
        let mut q =
            self.0.prepare_cached(&format!("SELECT {COLUMNS} ORDER BY s.sorted, s.at, s.id LIMIT ?4 OFFSET ?3"))?;
        let rows: Vec<_> = q.query_map(params![at.board, at.period, skip, count], row)?.collect::<Result<_>>()?;
        let before = rows.first().map_or(Ok(0), |(sorted, _)| self.better_than(at, *sorted))?;
        Ok(Store::placed(rows, before, skip))
    }

    fn one(&self, at: At, id: &str) -> Result<Option<(i64, Row)>> {
        let mut q = self.0.prepare_cached(&format!("SELECT {COLUMNS} AND s.id = ?3"))?;
        q.query_row(params![at.board, at.period, id], row).optional()
    }

    /// The row of this account. None: it is not on the board.
    pub fn row(&self, at: At, id: &str) -> Result<Option<Row>> {
        let Some((sorted, r)) = self.one(at, id)? else { return Ok(None) };
        Ok(Some(Row { place: self.better_than(at, sorted)? + 1, ..r }))
    }

    /// `count` rows with this account's in the middle. None: it is not on the board.
    pub fn around(&self, at: At, id: &str, count: u32) -> Result<Option<Vec<Row>>> {
        let Some((sorted, me)) = self.one(at, id)? else { return Ok(None) };
        let before: u32 = self
            .0
            .prepare_cached(
                "SELECT COUNT(*) FROM scores WHERE board = ?1 AND period = ?2 AND (sorted, at, id) < (?3, ?4, ?5)",
            )?
            .query_row(params![at.board, at.period, sorted, me.at, id], |r| r.get(0))?;
        // At the end of the board, more of those before.
        let last = self.total(at)?.saturating_sub(count);
        self.rows(at, before.saturating_sub(count / 2).min(last), count).map(Some)
    }

    /// `count` of the rows of these accounts, with their places on the whole board, and how many of them have one.
    pub fn among(&self, at: At, ids: &[String], skip: u32, count: u32) -> Result<(Vec<Row>, u32)> {
        let mut ids: Vec<&String> = ids.iter().collect();
        ids.sort_unstable();
        ids.dedup();
        let mut rows = Vec::new();
        for id in ids {
            rows.extend(self.one(at, id)?);
        }
        rows.sort_by(|(a, x), (b, y)| (a, x.at, &x.id).cmp(&(b, y.at, &y.id)));
        let total = rows.len() as u32;
        let place = |(sorted, mut r): (i64, Row)| {
            r.place = self.better_than(at, sorted)? + 1;
            Ok(r)
        };
        let shown = rows.into_iter().skip(skip as usize).take(count as usize);
        Ok((shown.map(place).collect::<Result<_>>()?, total))
    }

    /// Everything kept of a player.
    pub fn export(&self, id: &str) -> Result<Option<Value>> {
        let name: Option<String> =
            self.0.query_row("SELECT name FROM players WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        let mut q = self.0.prepare("SELECT board, period, score, a, b, c, d, info, at FROM scores WHERE id = ?1")?;
        let one = |r: &Sql| {
            let info: Vec<u8> = r.get(7)?;
            Ok(json!({"board": r.get::<_, String>(0)?, "period": r.get::<_, String>(1)?, "value": r.get::<_, i64>(2)?,
                "also": [r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?],
                "info": B64.encode(info), "at": r.get::<_, u64>(8)?}))
        };
        let scores = q.query_map([id], one)?.collect::<Result<Vec<_>>>()?;
        Ok(name.map(|name| json!({"id": id, "name": name, "scores": scores})))
    }

    /// Forgets a player. False: nothing was kept of them.
    pub fn delete(&mut self, id: &str) -> Result<bool> {
        let t = self.0.transaction()?;
        let n = t.execute("DELETE FROM scores WHERE id = ?1", [id])?
            + t.execute("DELETE FROM players WHERE id = ?1", [id])?;
        t.commit()?;
        Ok(n > 0)
    }

    /// Every account something is kept of.
    pub fn players(&self) -> Result<Vec<String>> {
        self.0.prepare("SELECT id FROM players ORDER BY id")?.query_map([], |r| r.get(0))?.collect()
    }

    /// These accounts are gone, and no others. Forgets those that have been since `before`, and says how many.
    pub fn gone(&mut self, ids: &[String], now: u64, before: u64) -> Result<u32> {
        let t = self.0.transaction()?;
        let known: Vec<String> = t
            .prepare("SELECT id FROM players WHERE gone IS NOT NULL")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_>>()?;
        let ids: HashSet<&String> = ids.iter().collect();
        for back in known.iter().filter(|id| !ids.contains(id)) {
            t.execute("UPDATE players SET gone = NULL WHERE id = ?1", [back])?;
        }
        for id in ids {
            t.execute("UPDATE players SET gone = ?2 WHERE id = ?1 AND gone IS NULL", params![id, now])?;
        }
        t.execute("DELETE FROM scores WHERE id IN (SELECT id FROM players WHERE gone <= ?1)", [before])?;
        let n = t.execute("DELETE FROM players WHERE gone <= ?1", [before])?;
        t.commit()?;
        Ok(n as u32)
    }

    /// A copy of the database, also while the service runs.
    pub fn backup(&self, to: &Path) -> Result<()> {
        self.0.execute("VACUUM INTO ?1", [to.to_string_lossy()]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards::Boards;
    use crate::matches::{Line, Matches, WINDOW};
    use std::time::Instant;

    /// 2026-12-22 12:00 UTC.
    const NOW: u64 = 1_797_940_800;
    const MONTH: u64 = 31 * 86_400;

    fn board(more: &str) -> Board {
        let text = format!("game = \"g\"\n[[board]]\nid = \"b\"\nword = \"players\"\n{more}");
        Boards::read(&text).unwrap().get("b").unwrap().clone()
    }

    fn lines(all: &[(&str, i64, i64)]) -> Told {
        let score = |score, deaths| Score { score, also: [deaths, 0, 0, 0], info: vec![score as u8] };
        let one =
            |(who, s, d): &(&str, i64, i64)| (who.to_string(), Line { name: who.to_uppercase(), score: score(*s, *d) });
        all.iter().map(one).collect()
    }

    fn at(period: &str) -> At<'_> {
        At { board: "b", period }
    }

    fn short(rows: &[Row]) -> Vec<(u32, &str, i64)> {
        rows.iter().map(|r| (r.place, r.name.as_str(), r.score.score)).collect()
    }

    #[test]
    fn sums_grow_for_each_period_and_the_same_score_shares_a_place() {
        let (mut s, b) = (Store::in_memory().unwrap(), board("keep = \"sum\"\nperiods = [\"ever\", \"month\"]"));
        assert!(s.count(&b, "1", &lines(&[("ann", 6, 3), ("bob", 30, 9), ("cid", 10, 2)]), NOW).unwrap());
        assert!(!s.count(&b, "1", &lines(&[("ann", 6, 3)]), NOW).unwrap(), "the same match counts once");
        s.count(&b, "2", &lines(&[("ann", 4, 1), ("dan", 1, 1)]), NOW + 1).unwrap();
        let ever = s.rows(at("ever"), 0, 10).unwrap();
        assert_eq!(short(&ever), [(1, "BOB", 30), (2, "CID", 10), (2, "ANN", 10), (4, "DAN", 1)]);
        assert_eq!(
            (ever[2].score.also[0], &ever[2].score.info[..]),
            (4, &[4][..]),
            "deaths add up, the rest is the last"
        );
        // From the middle of those who share a place.
        assert_eq!(short(&s.rows(at("ever"), 2, 2).unwrap()), [(2, "ANN", 10), (4, "DAN", 1)]);
        let place = |s: &Store, who: &str| s.row(at("ever"), who).unwrap().map(|r| r.place);
        assert_eq!((place(&s, "ann"), place(&s, "nobody")), (Some(2), None));
        // The next month begins with nothing.
        s.count(&b, "3", &lines(&[("dan", 5, 0)]), NOW + MONTH).unwrap();
        assert_eq!(short(&s.rows(at("2027-01"), 0, 10).unwrap()), [(1, "DAN", 5)]);
        assert_eq!((s.total(at("2026-12")).unwrap(), s.total(at("ever")).unwrap()), (4, 4));
        assert_eq!(place(&s, "dan"), Some(4));
    }

    #[test]
    fn the_best_time_is_the_shortest_and_the_first_to_have_it_stays_ahead() {
        let (mut s, b) = (Store::in_memory().unwrap(), board("better = \"less\""));
        for (n, (who, ms)) in [("ann", 900), ("bob", 800), ("ann", 800), ("ann", 850), ("cid", 700)].iter().enumerate()
        {
            s.count(&b, &n.to_string(), &lines(&[(who, *ms, 0)]), NOW + n as u64).unwrap();
        }
        let rows = s.rows(at("ever"), 0, 10).unwrap();
        assert_eq!(short(&rows), [(1, "CID", 700), (2, "BOB", 800), (2, "ANN", 800)]);
        assert_eq!(rows[2].at, NOW + 2);
        let b = board("keep = \"last\"");
        s.count(&b, "9", &lines(&[("cid", 1, 0)]), NOW).unwrap();
        assert_eq!(s.one(at("ever"), "cid").unwrap().unwrap().1.score.score, 1);
    }

    #[test]
    fn a_player_sees_who_is_near_and_how_friends_do() {
        let (mut s, b) = (Store::in_memory().unwrap(), board(""));
        let all: Vec<_> = (0..20).map(|n| (format!("p{n:02}"), 100 - n)).collect();
        let all: Vec<_> = all.iter().map(|(who, n)| (who.as_str(), *n, 0)).collect();
        s.count(&b, "1", &lines(&all), NOW).unwrap();
        let near = |who: &str| {
            let rows = s.around(at("ever"), who, 5).unwrap();
            rows.map(|r| r.iter().map(|r| r.place).collect::<Vec<_>>())
        };
        assert_eq!(near("p10"), Some(vec![9, 10, 11, 12, 13]));
        assert_eq!(near("p00"), Some(vec![1, 2, 3, 4, 5]));
        assert_eq!(near("p19"), Some(vec![16, 17, 18, 19, 20]));
        assert_eq!(near("nobody"), None);
        let friends = ["p07", "nobody", "p03", "p03"].map(String::from);
        let (rows, total) = s.among(at("ever"), &friends, 0, 10).unwrap();
        assert_eq!(
            (short(&rows), total),
            (vec![(4, "P03", 97), (8, "P07", 93)], 2),
            "the places are the whole board's"
        );
        let (rows, total) = s.among(at("ever"), &friends, 1, 10).unwrap();
        assert_eq!((short(&rows), total), (vec![(8, "P07", 93)], 2));
    }

    #[test]
    fn a_player_is_known_by_their_own_name_and_forgotten_when_they_ask() {
        let (mut s, b) = (Store::in_memory().unwrap(), board(""));
        s.count(&b, "1", &lines(&[("ann", 1, 0)]), NOW).unwrap();
        s.named("ann", "Ann_2", NOW).unwrap();
        s.count(&b, "2", &lines(&[("ann", 2, 0)]), NOW).unwrap();
        assert_eq!(short(&s.rows(at("ever"), 0, 1).unwrap()), [(1, "ANN", 2)], "a new pass, a new name");
        assert_eq!(s.export("ann").unwrap().unwrap()["scores"][0]["value"], 2);
        assert!(s.delete("ann").unwrap() && !s.delete("ann").unwrap() && s.export("ann").unwrap().is_none());
        assert_eq!(s.total(at("ever")).unwrap(), 0);
    }

    #[test]
    fn a_gamertag_is_one_player_s_at_a_time() {
        let (mut s, b) = (Store::in_memory().unwrap(), board(""));
        s.count(&b, "1", &lines(&[("ann", 9, 0), ("bob", 5, 0)]), NOW).unwrap();
        let who = |s: &Store, name: &str| s.who_is(name).unwrap();
        assert_eq!(who(&s, "aNN"), Some(("ann".into(), "ANN".into())));
        let one = |who: &str, name: &str, score| {
            Told::from([(who.to_string(), Line { name: name.into(), score: Score { score, ..Score::default() } })])
        };
        // An account of a server's own that calls itself Ann takes nothing from her, and has no career under a gamertag.
        s.count(&b, "2", &one("own-1", "Ann", 7), NOW).unwrap();
        s.count(&b, "3", &one("own-2", "Gus", 6), NOW).unwrap();
        let all = s.rows(at("ever"), 0, 9).unwrap();
        assert_eq!(short(&all), [(1, "ANN", 9), (2, "", 7), (3, "Gus", 6), (4, "BOB", 5)]);
        assert_eq!(who(&s, "gus"), None);
        assert!(s.delete("own-1").unwrap() && s.delete("own-2").unwrap());
        // Somebody's pass says Ann: then the first one has another name by now, until her pass says which.
        s.count(&b, "4", &one("eve", "Ann", 7), NOW).unwrap();
        assert_eq!(short(&s.rows(at("ever"), 0, 2).unwrap()), [(1, "", 9), (2, "Ann", 7)]);
        assert_eq!((who(&s, "ann"), who(&s, "")), (Some(("eve".into(), "Ann".into())), None));
        assert!(!s.is_named("ann", "Annie").unwrap() && !s.is_named("dan", "ANN").unwrap());
        s.named("ann", "Annie", NOW).unwrap();
        assert!(s.is_named("ann", "Annie").unwrap() && s.is_named("dan", "Dan").unwrap());
        assert_eq!(who(&s, "annie"), Some(("ann".into(), "Annie".into())));
        // Who only looks is not written down.
        s.named("dan", "Dan", NOW).unwrap();
        assert_eq!((who(&s, "dan"), s.players().unwrap().len()), (None, 3));
    }

    #[test]
    fn two_who_make_it_up_write_nothing_under_another_s_name() {
        let (mut s, b, now) = (Store::in_memory().unwrap(), board("keep = \"sum\""), Instant::now());
        // Eve played here once.
        s.count(&b, "0", &lines(&[("eve", 5, 0)]), NOW).unwrap();
        let (mut m, key) = (Matches::default(), ("b".to_string(), "1".to_string()));
        let by = |who: &str| {
            let mut all = lines(&[("ann", 1, 0), ("bob", 2, 0), ("somebody", 3, 0), ("eve", 900, 0)]);
            // As the service takes it: only their own pass says who somebody is.
            all.iter_mut().filter(|(id, _)| *id != who).for_each(|(_, l)| l.name.clear());
            all
        };
        for who in ["ann", "bob"] {
            m.tell(&key, who, by(who), now).unwrap();
        }
        let (_, agreed) = m.due(now + WINDOW).remove(0);
        s.count(&b, "1", &agreed, NOW).unwrap();
        assert_eq!(short(&s.rows(at("ever"), 0, 9).unwrap()), [(1, "EVE", 5), (2, "BOB", 2), (3, "ANN", 1)]);
        assert_eq!(s.who_is("SOMEBODY").unwrap(), None);
    }

    #[test]
    fn those_who_read_see_what_is_written_and_a_total_is_what_is_there() {
        let folder = std::env::temp_dir().join(format!("infinity-scores-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        {
            let (mut s, b) =
                (Store::open(&folder.join("scores.db")).unwrap(), board("periods = [\"ever\", \"month\"]"));
            let r = s.reader().unwrap().unwrap();
            assert_eq!(r.total(at("ever")).unwrap(), 0);
            s.count(&b, "1", &lines(&[("ann", 1, 0), ("bob", 2, 0)]), NOW).unwrap();
            s.count(&b, "2", &lines(&[("ann", 3, 0)]), NOW).unwrap();
            assert_eq!((r.total(at("ever")).unwrap(), r.total(at("2026-12")).unwrap()), (2, 2));
            assert_eq!(short(&r.rows(at("ever"), 0, 9).unwrap()), [(1, "ANN", 3), (2, "BOB", 2)]);
            assert!(s.delete("ann").unwrap());
            assert_eq!((r.total(at("ever")).unwrap(), r.total(at("2026-12")).unwrap()), (1, 1));
            assert!(r.0.execute("DELETE FROM scores", []).is_err(), "it only reads");
            // A file from before the totals.
            s.count(&b, "3", &lines(&[("ann", 3, 0)]), NOW).unwrap();
            s.0.execute("DELETE FROM totals", []).unwrap();
            drop(s);
            let s = Store::open(&folder.join("scores.db")).unwrap();
            assert_eq!((s.total(at("ever")).unwrap(), s.total(at("2026-12")).unwrap()), (2, 2));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
