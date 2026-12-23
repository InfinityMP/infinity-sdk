// SPDX-License-Identifier: AGPL-3.0-or-later
//! A player's results go with their account: now and then the Identity service is asked which accounts are no more.

use crate::http::Service;
use crate::unix;
use infinity::http::{Http, Method, QUICK};
use infinity::own;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// Which of these accounts are no more, or why that cannot be told now.
pub type Ask = Arc<dyn Fn(&[String]) -> Result<Vec<String>, String> + Send + Sync>;

const EVERY: Duration = Duration::from_secs(3600);
/// The most accounts Identity is asked about at once, and what it is left alone for in between.
const AT_ONCE: usize = 400;
const PAUSE: Duration = Duration::from_millis(1100);
/// Seconds an account is gone before its results are. Its player may take it back, and a service that was put back from a
/// copy may not know everybody yet.
pub const WAIT: u64 = 86_400;
/// More than this many, and more than one in four, are not players who left: something is wrong with the answer.
const TOO_MANY: usize = 20;

/// Asks the Identity service at this address.
pub fn identity(address: &str) -> Ask {
    let (http, url) = (Http::default(), format!("{}/identity/v1/accounts/gone", address.trim_end_matches('/')));
    Arc::new(move |ids| {
        let body = json!({"accounts": ids}).to_string();
        let r = http.send(Method::Post, &url, &[], Some(body.as_bytes()), QUICK)?;
        if !r.ok() {
            return Err(r.why());
        }
        serde_json::from_value(r.body["gone"].clone()).map_err(|_| "an answer that cannot be read".into())
    })
}

impl Service {
    /// Forgets the players whose accounts are gone, for as long as the service runs.
    pub async fn forget(self: Arc<Service>, ask: Ask) {
        let mut every = tokio::time::interval(EVERY);
        loop {
            every.tick().await;
            match self.forget_now(&ask, unix()).await {
                Ok(0) => {}
                Ok(n) => println!("forgot {n} whose accounts are gone"),
                Err(e) => eprintln!("infinity-scores: whose accounts are gone: {e}"),
            }
        }
    }

    /// One round of it: how many were forgotten. Nobody is while any of the answers is missing.
    pub async fn forget_now(self: &Arc<Service>, ask: &Ask, now: u64) -> Result<u32, String> {
        let store = |_| "the store does not answer".to_string();
        let mut ids = self.stored(|s| s.players()).await.map_err(store)?;
        // Those of a server with accounts of its own are not Identity's to know.
        ids.retain(|id| !id.starts_with(own::ID));
        let mut gone = Vec::new();
        for (n, some) in ids.chunks(AT_ONCE).enumerate() {
            if n > 0 {
                tokio::time::sleep(PAUSE).await;
            }
            let (ask, some) = (ask.clone(), some.to_vec());
            let answer = tokio::task::spawn_blocking(move || ask(&some)).await;
            gone.extend(answer.map_err(|e| e.to_string())??);
        }
        if gone.len() > TOO_MANY && gone.len() * 4 > ids.len() {
            return Err(format!(
                "{} of {} would be: too many to be true, so nobody is forgotten",
                gone.len(),
                ids.len()
            ));
        }
        self.stored(move |s| s.gone(&gone, now, now.saturating_sub(WAIT))).await.map_err(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Score;
    use crate::boards::Boards;
    use crate::matches::{Line, Told};
    use crate::store::Store;
    use infinity::code;

    const NOW: u64 = 1_797_940_800;

    /// A service that keeps a score of each of these.
    fn service(who: &[String]) -> Arc<Service> {
        let boards = Boards::read("game = \"g\"\n[[board]]\nid = \"b\"\nword = \"players\"\n").unwrap();
        let mut store = Store::in_memory().unwrap();
        let line = |id: &String| (id.clone(), Line { name: id.clone(), score: Score::default() });
        store.count(boards.get("b").unwrap(), "1", &who.iter().map(line).collect::<Told>(), NOW).unwrap();
        let nobody = Arc::new(|_: &str, _: &[String]| Ok(Vec::new()));
        Service::new(boards, store, "https://scores.example.net", Box::new(|_| Err(code::REFUSED)), nobody)
    }

    fn names(all: &[&str]) -> Vec<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    fn says(gone: &[&str]) -> Ask {
        let gone = names(gone);
        Arc::new(move |of| Ok(of.iter().filter(|id| gone.contains(id)).cloned().collect()))
    }

    async fn left(s: &Arc<Service>) -> Vec<String> {
        s.stored(|s| s.players()).await.ok().unwrap()
    }

    #[tokio::test]
    async fn results_go_a_day_after_the_account() {
        let s = service(&names(&["ann", "bob", "cid", "own-dan"]));
        let gone = says(&["ann", "bob", "own-dan"]);
        assert_eq!(s.forget_now(&gone, NOW).await, Ok(0), "not at once");
        // Bob takes his account back, and is gone again later: the day begins anew.
        assert_eq!(s.forget_now(&says(&["ann"]), NOW + 3600).await, Ok(0));
        assert_eq!(s.forget_now(&gone, NOW + 7200).await, Ok(0));
        // While Identity does not answer nobody goes, however long it takes.
        let silent: Ask = Arc::new(|_| Err("no answer".into()));
        assert_eq!(s.forget_now(&silent, NOW + 9 * WAIT).await, Err("no answer".into()));
        assert_eq!(s.forget_now(&gone, NOW + WAIT).await, Ok(1));
        assert_eq!(left(&s).await, ["bob", "cid", "own-dan"], "a server's own account is not Identity's to know");
        assert_eq!(s.forget_now(&gone, NOW + WAIT + 7200).await, Ok(1));
        assert_eq!(left(&s).await, ["cid", "own-dan"]);
        assert!(s.stored(|s| s.export("ann")).await.ok().unwrap().is_none());
    }

    #[tokio::test]
    async fn an_identity_that_knows_nobody_deletes_nobody() {
        let all: Vec<String> = (0..100).map(|n| format!("p{n:03}")).collect();
        let s = service(&all);
        let nobody: Ask = Arc::new(|of| Ok(of.to_vec()));
        assert!(s.forget_now(&nobody, NOW).await.unwrap_err().starts_with("100 of 100 would be"));
        assert!(s.forget_now(&nobody, NOW + 9 * WAIT).await.is_err());
        // One in four may have left.
        let some: Vec<&str> = all[..25].iter().map(String::as_str).collect();
        assert_eq!(s.forget_now(&says(&some), NOW).await, Ok(0));
        assert_eq!(s.forget_now(&says(&some), NOW + WAIT).await, Ok(25));
        assert_eq!(left(&s).await.len(), 75);
    }
}
