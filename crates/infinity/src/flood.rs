// SPDX-License-Identifier: MIT
//! How often somebody may do something: some times at once, and then one more each time a while has passed.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

/// The most remembered. Beyond it, those not seen before count as one together.
const MOST: usize = 50_000;
/// Looking through all of them is not done more often than this.
const SWEEP: Duration = Duration::from_secs(1);

/// So much is left, as of then.
pub(crate) struct Left(pub f64, pub Instant);

impl Left {
    /// What is left by now.
    pub fn now(&self, most: f64, every: Duration, now: Instant) -> f64 {
        (self.0 + now.duration_since(self.1).as_secs_f64() / every.as_secs_f64()).min(most)
    }

    pub fn take(&mut self, most: f64, every: Duration, now: Instant) -> bool {
        let left = self.now(most, every, now);
        let may = left >= 1.0;
        *self = Left(if may { left - 1.0 } else { left }, now);
        may
    }
}

struct Kept {
    left: Left,
    most: f64,
    every: Duration,
}

/// Who did what how often.
#[derive(Default)]
pub struct Flood {
    all: HashMap<String, Kept>,
    swept: Option<Instant>,
}

/// Whoever has one IPv6 address has a whole network of them (/64), so that is what counts.
fn whose(who: &str) -> String {
    let ip = who.parse::<IpAddr>().ok().or_else(|| who.parse::<SocketAddr>().ok().map(|a| a.ip()));
    match ip.map(|ip| ip.to_canonical()) {
        Some(IpAddr::V6(ip)) => Ipv6Addr::from_bits(ip.to_bits() >> 64 << 64).to_string(),
        Some(ip) => ip.to_string(),
        None => crate::clean(who, 80),
    }
}

impl Flood {
    /// Whether `who` may do `what` once more, and if so it counts: `burst` times at once, then `per_minute` a minute.
    pub fn allow(&mut self, what: &str, who: &str, burst: u32, per_minute: u32, now: Instant) -> bool {
        if burst == 0 || per_minute == 0 {
            return false;
        }
        let (most, every) = (f64::from(burst), Duration::from_secs(60) / per_minute);
        let mut key = format!("{what}\n{}", whose(who));
        if self.all.len() >= MOST && !self.all.contains_key(&key) {
            if self.swept.is_none_or(|at| now.duration_since(at) >= SWEEP) {
                self.swept = Some(now);
                self.all.retain(|_, k| k.left.now(k.most, k.every, now) < k.most);
            }
            if self.all.len() >= MOST {
                key = format!("{what}\n");
            }
        }
        let k = self.all.entry(key).or_insert(Kept { left: Left(most, now), most, every });
        (k.most, k.every) = (most, every);
        k.left.take(most, every, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_at_once_and_then_so_many_a_minute() {
        let (mut f, start) = (Flood::default(), Instant::now());
        let mut may =
            |what: &str, who: &str, after: u64| f.allow(what, who, 3, 60, start + Duration::from_millis(after));
        assert!((0..3).all(|_| may("join", "192.0.2.1:5000", 0)));
        assert!(!may("join", "192.0.2.1:6000", 0), "another port is no other person");
        assert!(may("join", "192.0.2.2", 0) && may("chat", "192.0.2.1", 0), "others, and other things");
        assert!(!may("join", "192.0.2.1", 900));
        assert!(may("join", "192.0.2.1", 1000) && !may("join", "192.0.2.1", 1000), "one more after a second");
        assert!((0..3).all(|_| may("join", "192.0.2.1", 90_000)) && !may("join", "192.0.2.1", 90_000), "never more");
        assert!(!f.allow("join", "x", 0, 5, start) && !f.allow("join", "x", 5, 0, start));
    }

    #[test]
    fn a_home_with_ipv6_is_one() {
        for (a, b) in [
            ("2001:db8:1:2::1", "[2001:db8:1:2:aaaa::9]:7000"),
            ("::ffff:192.0.2.1", "192.0.2.1"),
            ("some one", "some one"),
        ] {
            assert_eq!(whose(a), whose(b));
        }
        assert_ne!(whose("2001:db8:1:2::1"), whose("2001:db8:1:3::1"));
    }

    #[test]
    fn a_flood_of_new_ones_fills_no_memory() {
        let (mut f, start) = (Flood::default(), Instant::now());
        assert!(f.allow("join", "regular", 2, 1, start));
        for n in 0..MOST as u32 + 100 {
            f.allow("join", &std::net::Ipv4Addr::from_bits(n).to_string(), 2, 1, start);
        }
        assert!(f.all.len() <= MOST + 1, "{}", f.all.len());
        assert!(!f.allow("join", "198.51.100.1", 2, 1, start), "the new ones count together now");
        assert!(f.allow("join", "regular", 2, 1, start), "one from before does not");
        let later = start + Duration::from_secs(120);
        assert!(f.allow("join", "198.51.100.1", 2, 1, later));
        assert!(f.all.len() < 10, "those who stopped are forgotten: {}", f.all.len());
    }
}
