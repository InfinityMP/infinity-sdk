// SPDX-License-Identifier: AGPL-3.0-or-later
//! A player sees where their friends stand, and only friends: else anybody could learn which gamertag an account has by
//! now. Who is whose friend the Identity service says, to whoever has the player's pass. It is never written down.

use crate::http::{No, Service, lock};
use infinity::http::{Http, Method, QUICK};
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which of these accounts are friends of the one who brought this pass, or why that cannot be told now.
pub type Ask = Arc<dyn Fn(&str, &[String]) -> Result<Vec<String>, String> + Send + Sync>;

/// The most accounts Identity is asked about at once.
const AT_ONCE: usize = 400;
/// How long its word is good: a player looks through many boards, one after another.
const KEPT: Duration = Duration::from_secs(120);

/// What Identity said of a player, and about whom.
pub(crate) struct Friends {
    at: Instant,
    asked: HashSet<String>,
    are: HashSet<String>,
}

/// Asks the Identity service at this address.
pub fn identity(address: &str) -> Ask {
    let (http, url) = (Http::default(), format!("{}/identity/v1/seats/friends", address.trim_end_matches('/')));
    Arc::new(move |pass, among| {
        let mut friends = Vec::new();
        for some in among.chunks(AT_ONCE) {
            let body = json!({"token": pass, "among": some}).to_string();
            let r = http.send(Method::Post, &url, &[], Some(body.as_bytes()), QUICK)?;
            if !r.ok() {
                return Err(r.why());
            }
            let them: Result<Vec<String>, _> = serde_json::from_value(r.body["friends"].clone());
            friends.extend(them.map_err(|_| "an answer that cannot be read")?);
        }
        Ok(friends)
    })
}

impl Service {
    /// Those of these accounts whose lines this player may see together: their own, and their friends'.
    pub(crate) async fn theirs(self: &Arc<Service>, me: &str, pass: &str, ids: Vec<String>) -> Result<Vec<String>, No> {
        let (own, others): (HashSet<String>, HashSet<String>) = ids.into_iter().partition(|id| id == me);
        let mut are = {
            let mut all = lock(&self.friends);
            all.retain(|_, f| f.at.elapsed() < KEPT);
            let known = all.get(me).filter(|f| others.is_subset(&f.asked));
            known.map(|f| f.are.intersection(&others).cloned().collect::<Vec<_>>())
        };
        if are.is_none() && !others.is_empty() {
            let (ask, pass, among) =
                (self.who_are.clone(), pass.to_string(), others.iter().cloned().collect::<Vec<_>>());
            let said = tokio::task::spawn_blocking(move || ask(&pass, &among)).await;
            let said = said.unwrap_or_else(|e| Err(e.to_string())).map_err(|e| {
                eprintln!("infinity-scores: whose friends: {e}");
                No::busy()
            })?;
            let friends: HashSet<String> = said.into_iter().filter(|id| others.contains(id)).collect();
            are = Some(friends.iter().cloned().collect());
            lock(&self.friends).insert(me.into(), Friends { at: Instant::now(), asked: others, are: friends });
        }
        Ok(own.into_iter().chain(are.unwrap_or_default()).collect())
    }
}
