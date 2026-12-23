// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the players of a match agree on. Each player's game tells the whole result; a player's line counts when more
//! than half of the others who have a say tell the same of them. Nobody has a say about themselves, but nothing counts of
//! somebody who told nothing: else two could make up a match and write what they like under a third's name.
//!
//! Only who was there has a say: somebody whom more than half of the other results name.

use crate::Score;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// How long a match waits for its players' results, from the first one.
pub const WINDOW: Duration = Duration::from_secs(90);
/// How long it is remembered what became of it, for those who ask.
pub const KEPT: Duration = Duration::from_secs(600);
/// The most matches at once.
const MOST_MATCHES: usize = 20_000;
/// The most players in a match.
pub const MOST_LINES: usize = 64;

/// What somebody tells of a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Their gamertag as their own pass has it. Empty: it is somebody else who tells of them.
    pub name: String,
    pub score: Score,
}

/// A match's result as one of its players tells it, by the players' accounts.
pub type Told = BTreeMap<String, Line>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Waiting,
    /// And the player's place by now.
    Counts(u32),
    /// The others told something else, or nobody else told anything.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy;

enum Stage {
    Open,
    /// Being written down.
    Writing,
    Decided(Instant, HashMap<String, u32>),
}

struct Match {
    first: Instant,
    told: BTreeMap<String, Told>,
    stage: Stage,
}

impl Match {
    fn verdict(&self, who: &str) -> Verdict {
        match &self.stage {
            Stage::Decided(_, places) => places.get(who).map_or(Verdict::Refused, |p| Verdict::Counts(*p)),
            _ => Verdict::Waiting,
        }
    }

    /// Everybody who was named has told.
    fn complete(&self) -> bool {
        self.told.values().flat_map(BTreeMap::keys).all(|who| self.told.contains_key(who))
    }
}

/// A match by its game, its board and the id its players gave it.
pub type Key = (String, String);

#[derive(Default)]
pub struct Matches(HashMap<Key, Match>);

impl Matches {
    /// What `who` tells. The first word stays; what comes when the match is decided is too late.
    pub fn tell(&mut self, key: &Key, who: &str, told: Told, now: Instant) -> Result<Verdict, Busy> {
        if !self.0.contains_key(key) && self.0.len() >= MOST_MATCHES {
            return Err(Busy);
        }
        let new = || Match { first: now, told: BTreeMap::new(), stage: Stage::Open };
        let m = self.0.entry(key.clone()).or_insert_with(new);
        if matches!(m.stage, Stage::Open) {
            m.told.entry(who.into()).or_insert(told);
        }
        Ok(m.verdict(who))
    }

    /// None: there is no such match, or none any more.
    pub fn verdict(&self, key: &Key, who: &str) -> Option<Verdict> {
        self.0.get(key).map(|m| m.verdict(who))
    }

    /// The matches whose time has come, and what counts of each.
    pub fn due(&mut self, now: Instant) -> Vec<(Key, Told)> {
        self.0.retain(|_, m| !matches!(m.stage, Stage::Decided(at, _) if now.duration_since(at) > KEPT));
        let ready = |m: &Match| m.complete() || now.duration_since(m.first) >= WINDOW;
        let due = self.0.iter_mut().filter(|(_, m)| matches!(m.stage, Stage::Open) && ready(m));
        due.map(|(key, m)| {
            m.stage = Stage::Writing;
            // Who played with whom is forgotten here.
            (key.clone(), agreed(&std::mem::take(&mut m.told)))
        })
        .collect()
    }

    /// The places of those whose lines count.
    pub fn decided(&mut self, key: &Key, places: HashMap<String, u32>, now: Instant) {
        if let Some(m) = self.0.get_mut(key) {
            m.stage = Stage::Decided(now, places);
        }
    }
}

fn agreed(all: &BTreeMap<String, Told>) -> Told {
    let most = |n: usize, of: usize| 2 * n > of;
    let named = |who: &str| all.iter().filter(|(by, told)| *by != who && told.contains_key(who)).count();
    let say: Vec<_> = all.iter().filter(|(who, _)| most(named(who), all.len() - 1)).collect();
    let mut counts = Told::new();
    for who in say.iter().flat_map(|(_, told)| told.keys()) {
        // Who they are is for their own pass to say, and that they were there.
        let Some(own) = all.get(who).and_then(|told| told.get(who)) else { continue };
        let others: Vec<_> = say.iter().filter(|(by, _)| *by != who).map(|(_, told)| told.get(who)).collect();
        let lines: Vec<&Line> = others.iter().copied().flatten().collect();
        let same = |of: &Line| lines.iter().filter(|l| l.score == of.score).count();
        if let Some(line) = lines.iter().find(|l| most(same(l), others.len())) {
            counts.insert(who.clone(), Line { name: own.name.clone(), score: line.score.clone() });
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    type Lines<'a> = &'a [(&'a str, i64)];

    fn told(lines: Lines) -> Told {
        let line = |score: &i64| Line { name: "N".into(), score: Score { score: *score, ..Score::default() } };
        lines.iter().map(|(who, score)| (who.to_string(), line(score))).collect()
    }

    /// What counts when each of these tells that.
    fn counts(all: &[(&str, Lines)]) -> Vec<(String, i64)> {
        let all = all.iter().map(|(who, lines)| (who.to_string(), told(lines))).collect();
        agreed(&all).into_iter().map(|(who, l)| (who, l.score.score)).collect()
    }

    fn is(lines: Lines) -> Vec<(String, i64)> {
        lines.iter().map(|(who, n)| (who.to_string(), *n)).collect()
    }

    #[test]
    fn nobody_has_a_say_about_themselves() {
        let both: Lines = &[("ann", 3), ("bob", 2)];
        assert_eq!(counts(&[("ann", both), ("bob", both)]), is(both));
        // Ann tells she did better than Bob saw.
        assert_eq!(counts(&[("ann", &[("ann", 9), ("bob", 2)]), ("bob", both)]), is(both));
        // Bob leaves Ann out: then she has no say, and nobody is there to agree with him.
        assert_eq!(counts(&[("ann", both), ("bob", &[("bob", 2)])]), is(&[]));
        assert_eq!(counts(&[("ann", both)]), is(&[]), "alone nobody can tell");
    }

    #[test]
    fn a_name_is_the_player_s_own_word() {
        let line = |name: &str| Line { name: name.into(), score: Score::default() };
        let by = |ann: &str, bob: &str, cid: &str| {
            Told::from([("ann".into(), line(ann)), ("bob".into(), line(bob)), ("cid".into(), line(cid))])
        };
        // Cid told nothing, whatever the two others say of them.
        let all = [("ann".into(), by("Ann", "x", "Famous")), ("bob".into(), by("x", "Bob", "Famous"))].into();
        let names: Vec<_> = agreed(&all).into_values().map(|l| l.name).collect();
        assert_eq!(names, ["Ann", "Bob"]);
    }

    #[test]
    fn more_than_half_of_the_others_agree() {
        let right: Lines = &[("ann", 5), ("bob", 1), ("cid", 2), ("dan", 0)];
        let wrong: Lines = &[("ann", 5), ("bob", 1), ("cid", 7), ("dan", 0)];
        assert_eq!(counts(&[("ann", right), ("bob", right), ("cid", wrong), ("dan", wrong)]), is(right));
        // Two against two is not more than half: that one line does not count.
        let (mut r, mut w) = (right.to_vec(), wrong.to_vec());
        r.push(("eve", 1));
        w.push(("eve", 1));
        let all = [("ann", &r[..]), ("bob", &r[..]), ("cid", &w[..]), ("dan", &w[..]), ("eve", &w[..])];
        assert_eq!(counts(&all), is(&[("ann", 5), ("bob", 1), ("dan", 0), ("eve", 1)]));
        // Who says nothing of a player does not agree.
        let short: Lines = &[("ann", 5), ("bob", 1), ("dan", 0)];
        let some = counts(&[("ann", short), ("bob", short), ("cid", right), ("dan", right)]);
        assert!(!some.iter().any(|(who, _)| who == "cid"), "{some:?}");
    }

    #[test]
    fn a_stranger_has_no_say() {
        let both: Lines = &[("ann", 3), ("bob", 2)];
        let eve: Lines = &[("ann", 0), ("bob", 2), ("eve", 50)];
        assert_eq!(counts(&[("ann", both), ("bob", both), ("eve", eve)]), is(both));
    }

    #[test]
    fn a_match_waits_for_everybody_or_its_time() {
        let (mut m, now) = (Matches::default(), Instant::now());
        let key = |id: &str| ("b".to_string(), id.to_string());
        let both = told(&[("ann", 3), ("bob", 2)]);
        assert_eq!(m.tell(&key("1"), "ann", both.clone(), now), Ok(Verdict::Waiting));
        assert!(m.due(now).is_empty(), "Bob has not told yet");
        assert_eq!(m.tell(&key("1"), "bob", both.clone(), now), Ok(Verdict::Waiting));
        let due = m.due(now);
        assert_eq!((due.len(), &due[0].0, due[0].1.len()), (1, &key("1"), 2));
        assert!(m.due(now).is_empty(), "only once");
        m.decided(&key("1"), HashMap::from([("ann".into(), 4)]), now);
        assert_eq!(m.verdict(&key("1"), "ann"), Some(Verdict::Counts(4)));
        assert_eq!(m.tell(&key("1"), "bob", both.clone(), now), Ok(Verdict::Refused), "too late to say more");
        // One player's game never tells.
        m.tell(&key("2"), "ann", both, now).unwrap();
        assert!(m.due(now + WINDOW - Duration::from_secs(1)).is_empty());
        assert_eq!(m.due(now + WINDOW), [(key("2"), Told::new())]);
        m.decided(&key("2"), HashMap::new(), now + WINDOW);
        assert_eq!(m.verdict(&key("2"), "ann"), Some(Verdict::Refused));
        m.due(now + WINDOW + KEPT + Duration::from_secs(1));
        assert_eq!((m.verdict(&key("1"), "ann"), m.verdict(&key("2"), "ann")), (None, None));
    }
}
