// SPDX-License-Identifier: MIT
//! Leaderboards, as pure logic: results on their way until it is known what became of them, and the rows last asked for.

use crate::session::Trouble;
use crate::{clean, code};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const ALSO: usize = 4;
pub const INFO: usize = 64;
/// The most a number may be, either way: the services read no more without loss.
pub const MOST: i64 = 1 << 53;
/// The most players in a result, and rows in an answer.
pub const LINES: usize = 64;
pub const ROWS: u32 = 100;
/// The most results on their way at once.
const REPORTS: usize = 64;
/// How often it is asked what became of a match. The service waits 90 seconds for its players.
const ASK_EVERY: Duration = Duration::from_secs(2);
/// A match nobody could be told of for this long is over: its other players' results were decided without this one.
const GIVE_UP: Duration = Duration::from_secs(600);

/// What a player did in a match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The account.
    pub id: String,
    /// Where the account is not known, it is looked for by this.
    pub name: String,
    pub score: i64,
    /// Other numbers beside it, which are kept by the same rule: deaths, laps.
    pub also: [i64; ALSO],
    /// The game's own.
    pub info: Vec<u8>,
}

impl Line {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "value": self.score, "also": self.also, "info": B64.encode(&self.info)})
    }

    pub fn good(&self) -> bool {
        let possible = |n: &i64| (-MOST..=MOST).contains(n);
        self.info.len() <= INFO && possible(&self.score) && self.also.iter().all(possible)
    }
}

/// One line for each account: a player who left and came back has two, and the last one counts.
pub fn once(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    for l in lines {
        out.retain(|o| o.id != l.id);
        out.push(l);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub place: u32,
    pub when: i64,
    /// Whose it is, by name alone: a board tells nobody's account.
    pub line: Line,
    /// It is this player's.
    pub me: bool,
}

fn row(v: &Value) -> Option<Row> {
    let mut also = [0; ALSO];
    for (to, from) in also.iter_mut().zip(v["also"].as_array().into_iter().flatten()) {
        *to = from.as_i64().unwrap_or(0);
    }
    let line = Line {
        id: String::new(),
        name: clean(v["name"].as_str().unwrap_or_default(), 31),
        score: v["value"].as_i64()?,
        also,
        info: v["info"].as_str().and_then(|i| B64.decode(i).ok()).filter(|i| i.len() <= INFO).unwrap_or_default(),
    };
    Some(Row {
        place: v["place"].as_u64()?.try_into().ok()?,
        when: v["at"].as_i64().unwrap_or(0),
        line,
        me: v["me"] == true,
    })
}

/// A board's id, which a time may follow: `kills:month`.
pub fn board_ok(board: &str) -> bool {
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    let (id, when) = board.split_once(':').unwrap_or((board, "ever"));
    [id, when].iter().all(|t| (1..=32).contains(&t.len()) && t.bytes().all(good))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    All,
    /// The player and their friends, with their places on the whole board.
    Friends,
    AroundMe,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    /// The address of the server that has the board. Empty: the one that Beholder's list names, when it is asked.
    pub at: String,
    pub board: String,
    pub which: Which,
    pub first: u32,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The address of the server that has the board. Empty: the one that Beholder's list names, when it is asked.
    pub at: String,
    pub board: String,
    /// The match, by a text only its players know.
    pub id: String,
    pub lines: Vec<Line>,
}

struct Sent {
    report: Report,
    /// The service has it: it is asked what became of it.
    there: bool,
    since: Instant,
    next: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The rows of this board are there, or cannot be had.
    Rows { board: String, error: i32, text: String },
    /// This board's result counts, or does not.
    Counted { board: String, error: i32, text: String },
}

/// What to ask the service now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    Send(Report),
    /// What became of this result.
    Became(Report),
    Rows(Ask),
}

#[derive(Default)]
pub struct Scores {
    sent: VecDeque<Sent>,
    /// The service was away so many times in a row, and is asked again then.
    misses: u32,
    away: Option<Instant>,
    wanted: Option<Ask>,
    rows: Vec<Row>,
    total: u32,
    heard: VecDeque<Heard>,
}

impl Scores {
    /// Another player, or nobody. What is on its way was the last one's: nobody else can send it.
    pub fn forget(&mut self) {
        let (error, text) = (code::SIGNED_OUT, Trouble::SignedOut.words());
        let mut heard = std::mem::take(&mut self.heard);
        let counted = |s: &Sent| Heard::Counted { board: s.report.board.clone(), error, text: text.clone() };
        heard.extend(self.sent.iter().map(counted));
        heard.extend(self.wanted.take().map(|a| Heard::Rows { board: a.board, error, text: text.clone() }));
        *self = Scores { heard, ..Scores::default() };
    }

    pub fn news(&mut self) -> Option<Heard> {
        self.heard.pop_front()
    }

    pub fn report(&mut self, report: Report, now: Instant) -> i32 {
        let boards = board_ok(&report.board) && !report.board.contains(':');
        if !boards || report.lines.is_empty() || report.lines.len() > LINES || !report.lines.iter().all(Line::good) {
            return code::ARGUMENT;
        }
        if self.sent.iter().any(|s| s.report.id == report.id && s.report.board == report.board) {
            return code::OK;
        }
        if self.sent.len() >= REPORTS {
            return code::REFUSED;
        }
        self.sent.push_back(Sent { report, there: false, since: now, next: now });
        code::WAIT
    }

    pub fn ask(&mut self, ask: Ask) -> i32 {
        if !board_ok(&ask.board) || !(1..=ROWS).contains(&ask.count) {
            return code::ARGUMENT;
        }
        self.wanted = Some(ask);
        code::WAIT
    }

    pub fn rows(&self) -> (&[Row], u32) {
        (&self.rows, self.total)
    }

    /// Err: nothing before then.
    pub fn work(&self, now: Instant) -> Result<Work, Option<Instant>> {
        if let Some(a) = &self.wanted {
            return Ok(Work::Rows(a.clone()));
        }
        let Some(s) = self.sent.iter().min_by_key(|s| s.next) else { return Err(None) };
        match () {
            _ if self.away.is_some_and(|a| a > now) => Err(self.away),
            _ if s.next > now => Err(Some(s.next)),
            _ if s.there => Ok(Work::Became(s.report.clone())),
            _ => Ok(Work::Send(s.report.clone())),
        }
    }

    /// The service's answer to that work.
    pub fn answered(&mut self, work: &Work, answer: Result<Value, Trouble>, now: Instant) {
        match &answer {
            Err(t) if t.passes() => {
                self.away = Some(now + t.retry().max(Duration::from_secs(5 << self.misses.min(4))));
                self.misses += 1;
            }
            _ => (self.away, self.misses) = (None, 0),
        }
        let Report { board, id, .. } = match work {
            // Another one is wanted by now.
            Work::Rows(a) if self.wanted.as_ref() != Some(a) => return,
            Work::Rows(a) => {
                self.wanted = None;
                let (mut error, mut text) = (code::OK, String::new());
                match answer {
                    Ok(v) => {
                        self.rows = v["lines"].as_array().into_iter().flatten().filter_map(row).collect();
                        self.total = v["total"].as_u64().unwrap_or(0) as u32;
                    }
                    Err(t) => {
                        (self.rows, self.total) = (Vec::new(), 0);
                        (error, text) = (t.error(), words(&t));
                    }
                }
                return self.heard.push_back(Heard::Rows { board: a.board.clone(), error, text });
            }
            Work::Send(r) | Work::Became(r) => r,
        };
        let Some(at) = self.sent.iter().position(|s| s.report.board == *board && s.report.id == *id) else { return };
        let s = &mut self.sent[at];
        let late = now.duration_since(s.since) > GIVE_UP;
        let (error, text) = match answer {
            Ok(v) if v["state"] == "counts" => (code::OK, String::new()),
            Ok(v) if v["state"] == "waiting" && !late => {
                (s.there, s.next) = (true, now + ASK_EVERY);
                return;
            }
            Ok(_) => (code::REFUSED, "This match doesn't count: its players' games don't tell the same.".into()),
            // It was started again, and forgot the matches it waited for.
            Err(Trouble::Refused { code, .. }) if code == "NO_MATCH" && s.there && !late => {
                (s.there, s.next) = (false, now);
                return;
            }
            // Playing alone, nobody waits for it: it is kept for as long as the game runs.
            Err(t) if t.passes() && !(late && s.report.lines.len() > 1) => return,
            Err(t) => (t.error(), words(&t)),
        };
        let board = board.clone();
        self.sent.remove(at);
        self.heard.push_back(Heard::Counted { board, error, text });
    }
}

fn words(t: &Trouble) -> String {
    match t {
        Trouble::Refused { code, .. } => match code.as_str() {
            "NO_BOARD" => "There is no such leaderboard.".into(),
            "PERIOD" => "This leaderboard isn't kept for that time.".into(),
            "NO_RECORDS" => "This game has no leaderboards yet.".into(),
            "SERVER_ONLY" => "Only the game's servers report here.".into(),
            _ => t.words(),
        },
        Trouble::Unreachable { .. } => "The leaderboards cannot be reached right now.".into(),
        Trouble::SignedOut => t.words(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, score: i64) -> Line {
        Line { id: id.into(), name: "Ann".into(), score, also: [1, 0, 0, 0], info: b"map".to_vec() }
    }

    fn report(id: &str, players: usize) -> Report {
        let lines = (0..players).map(|n| line(&format!("id-{n}"), 5)).collect();
        Report { at: "https://records.example.net".into(), board: "kills".into(), id: id.into(), lines }
    }

    fn refused(code: &str) -> Result<Value, Trouble> {
        Err(Trouble::Refused { code: code.into(), retry: Duration::from_secs(5) })
    }

    fn down() -> Result<Value, Trouble> {
        Err(Trouble::Unreachable { retry: Duration::from_secs(5) })
    }

    fn state(state: &str) -> Result<Value, Trouble> {
        Ok(json!({"state": state}))
    }

    #[test]
    fn a_result_is_followed_until_it_counts() {
        let (mut s, t) = (Scores::default(), Instant::now());
        let at = |secs| t + Duration::from_secs(secs);
        assert_eq!(s.report(report("1", 2), t), code::WAIT);
        assert_eq!(s.report(report("1", 2), t), code::OK, "it is on its way");
        let send = Work::Send(report("1", 2));
        assert_eq!(s.work(t), Ok(send.clone()));
        // The service is down, and then it is not.
        s.answered(&send, down(), t);
        assert_eq!(s.work(t), Err(Some(at(5))));
        s.answered(&send, state("waiting"), at(5));
        let ask = Work::Became(report("1", 2));
        assert_eq!((s.work(at(6)), s.work(at(7))), (Err(Some(at(7))), Ok(ask.clone())));
        // It was started again.
        s.answered(&ask, refused("NO_MATCH"), at(7));
        assert_eq!(s.work(at(7)), Ok(send.clone()));
        s.answered(&send, state("waiting"), at(7));
        assert_eq!(s.news(), None);
        s.answered(&ask, state("counts"), at(9));
        assert_eq!(s.news(), Some(Heard::Counted { board: "kills".into(), error: code::OK, text: String::new() }));
        assert_eq!(s.work(at(9)), Err(None));
    }

    #[test]
    fn what_cannot_count_ends_and_what_can_waits() {
        let (mut s, t) = (Scores::default(), Instant::now());
        let (send, alone) = (Work::Send(report("1", 2)), Work::Send(report("2", 1)));
        for (answer, error) in [
            (state("refused"), code::REFUSED),
            (refused("NO_BOARD"), code::REFUSED),
            (Err(Trouble::SignedOut), code::SIGNED_OUT),
        ] {
            s.report(report("1", 2), t);
            s.answered(&send, answer, t);
            assert!(matches!(s.news(), Some(Heard::Counted { error: e, .. }) if e == error));
        }
        // After ten minutes the others' match is over. A score made alone still counts when the service is back.
        s.report(report("1", 2), t);
        s.report(report("2", 1), t);
        s.answered(&send, down(), t + GIVE_UP * 2);
        s.answered(&alone, refused("RATE_LIMITED"), t + GIVE_UP * 2);
        assert!(matches!(s.news(), Some(Heard::Counted { error: code::OFFLINE, .. })));
        assert_eq!((s.news(), s.sent.len()), (None, 1));
        s.forget();
        assert!(matches!(s.news(), Some(Heard::Counted { error: code::SIGNED_OUT, .. })));
        assert_eq!(s.work(t + GIVE_UP * 9), Err(None), "nobody else can send it");
    }

    #[test]
    fn one_question_at_a_time_while_the_service_is_away() {
        let (mut s, t) = (Scores::default(), Instant::now());
        let at = |secs| t + Duration::from_secs(secs);
        for id in ["1", "2", "3"] {
            s.report(report(id, 2), t);
        }
        s.answered(&Work::Send(report("1", 2)), down(), t);
        assert_eq!(s.work(at(4)), Err(Some(at(5))), "the others wait too");
        s.answered(&Work::Send(report("1", 2)), down(), at(5));
        assert_eq!(s.work(at(14)), Err(Some(at(15))), "and longer each time");
        s.answered(&Work::Send(report("1", 2)), state("counts"), at(15));
        assert_eq!(s.work(at(15)), Ok(Work::Send(report("2", 2))));
        let twice = once(vec![line("a", 1), line("b", 2), line("a", 3)]);
        assert_eq!(twice, [line("b", 2), line("a", 3)]);
    }

    #[test]
    fn only_good_results_are_taken() {
        let (mut s, t) = (Scores::default(), Instant::now());
        let with = |change: fn(&mut Report)| {
            let mut r = report("1", 2);
            change(&mut r);
            r
        };
        let bad: [fn(&mut Report); 5] = [
            |r| r.board = "Kills".into(),
            |r| r.board = "kills:month".into(),
            |r| r.lines.clear(),
            |r| r.lines[0].score = MOST + 1,
            |r| r.lines[1].info = vec![0; INFO + 1],
        ];
        for change in bad {
            assert_eq!(s.report(with(change), t), code::ARGUMENT);
        }
        assert!((0..REPORTS).all(|n| s.report(report(&n.to_string(), 1), t) == code::WAIT));
        assert_eq!(s.report(report("more", 1), t), code::REFUSED);
    }

    #[test]
    fn the_rows_last_asked_for_are_there() {
        let (mut s, t) = (Scores::default(), Instant::now());
        let ask = |board: &str| Ask {
            at: "https://records.example.net".into(),
            board: board.into(),
            which: Which::All,
            first: 1,
            count: 10,
        };
        assert_eq!(s.ask(Ask { count: 101, ..ask("kills") }), code::ARGUMENT);
        assert_eq!((s.ask(ask("kills")), s.ask(ask("kills:month"))), (code::WAIT, code::WAIT));
        let rows = json!({"total": 7, "lines": [{"place": 1, "at": 9, "name": "Ann", "value": 5, "me": true,
            "also": [1], "info": B64.encode("map")}, {"place": "x"}]});
        s.answered(&Work::Rows(ask("kills")), Ok(rows.clone()), t);
        assert_eq!((s.news(), s.rows().1), (None, 0), "another board is wanted by now");
        s.answered(&Work::Rows(ask("kills:month")), Ok(rows), t);
        assert_eq!(s.rows(), (&[Row { place: 1, when: 9, line: line("", 5), me: true }][..], 7));
        s.ask(ask("laps"));
        s.answered(&Work::Rows(ask("laps")), down(), t);
        assert_eq!(s.rows(), (&[][..], 0), "never the rows of another board");
        let errors: Vec<_> = std::iter::from_fn(|| s.news()).collect();
        assert!(matches!(&errors[..], [Heard::Rows { error: 0, .. }, Heard::Rows { error: code::OFFLINE, .. }]));
    }
}
