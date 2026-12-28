// SPDX-License-Identifier: MIT
//! Passes (`nplnid1.<payload>.<signature>`): the Identity service's signed word that a player signed in, made out to one
//! place. Whoever is shown one checks it with the service's public keys, without asking the network.
//!
//! In a room both sides show one. A joiner's is made out to the room, the host's to the host's side of it, so that a
//! host cannot show a joiner's pass to somebody else and be taken for them. Both places are host names under
//! `.invalid`, which never resolve, made from the room's key.

use crate::canonical;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const PREFIX: &str = "nplnid1";
/// How far this computer's clock may be from the Identity service's.
const SKEW_SECS: u64 = 60;
/// A pass nobody asked for in this time is not renewed.
const UNUSED: Duration = Duration::from_secs(120);
/// A pass made out to nothing, only to learn the account's id.
pub const SELF: &str = "https://me.infinity.invalid";

/// What a pass may say that its player plays on. The game says it of itself, so it is good for an icon and for no rule.
pub const PC: u8 = 1;
pub const SWITCH: u8 = 2;
pub const PS5: u8 = 3;
/// What this copy of the library runs on.
pub const HERE: u8 = if cfg!(target_vendor = "sie") { PS5 } else { PC };

/// The platform with this number; 0 for any other: not known.
pub fn platform(number: u64) -> u8 {
    if (u64::from(PC)..=u64::from(PS5)).contains(&number) { number as u8 } else { 0 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Joiner,
    Host,
}

/// The place passes for the room with this key are made out to.
pub fn audience(room_key: &[u8; 32], side: Side) -> String {
    let digest = Sha256::new().chain_update(b"infinity/room\n").chain_update(room_key).finalize();
    let label: String = digest[..12].iter().map(|b| format!("{b:02x}")).collect();
    format!("https://{}{label}.room.infinity.invalid", if side == Side::Host { 'h' } else { 'j' })
}

/// Why a pass is not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// Not the Identity service's, or not valid.
    Invalid,
    /// It names a key we do not have (yet).
    UnknownKey,
    /// Made out to another place, or for another game.
    OtherPlace,
    /// Out of date, or not yet good.
    Expired,
}

/// Who a good pass says the player is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub name: String,
    /// The account, which stays when the gamertag changes.
    pub id: String,
    /// When the pass was made, and when it runs out (Unix seconds).
    pub since: u64,
    pub until: u64,
    /// [`PC`], [`SWITCH`] or [`PS5`]; 0 when that is not known.
    pub platform: u8,
}

impl Player {
    /// An account of a server's own: never one of the network's.
    pub fn own(&self) -> bool {
        self.id.starts_with(crate::own::ID)
    }
}

fn claims(token: &str) -> Option<Value> {
    serde_json::from_slice(&B64.decode(token.split('.').nth(1)?).ok()?).ok()
}

/// The account a pass of our own is for.
pub fn account_of(token: &str) -> Option<String> {
    Some(crate::clean(claims(token)?["uid"].as_str()?, 63))
}

/// The Identity service's public keys, as last fetched.
pub struct Keyring {
    issuer: String,
    keys: Vec<(String, VerifyingKey)>,
    /// Games' other ids, each with the one that passes name the game by.
    others: HashMap<String, String>,
    /// A pass named a key that is not here: fetch them again.
    pub missed: bool,
}

impl Keyring {
    pub fn new(identity: &str) -> Keyring {
        Keyring { issuer: canonical(identity), keys: Vec::new(), others: HashMap::new(), missed: false }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Takes the answer of `GET /identity/v1/keys`. False: no usable key in it (the old ones stay).
    pub fn fill(&mut self, answer: &Value) -> bool {
        let keys: Vec<_> = answer["keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|k| {
                let bytes: [u8; 32] = B64.decode(k["publicKey"].as_str()?.trim()).ok()?.try_into().ok()?;
                Some((k["kid"].as_str()?.to_string(), VerifyingKey::from_bytes(&bytes).ok()?))
            })
            .take(16)
            .collect();
        if keys.is_empty() {
            return false;
        }
        self.keys = keys;
        let others = answer["gameAliases"].as_object().into_iter().flatten().take(1000);
        self.others = others.filter_map(|(id, kept)| Some((id.clone(), kept.as_str()?.into()))).collect();
        self.missed = false;
        true
    }

    /// The id the network keeps this game under.
    pub fn kept<'a>(&'a self, game: &'a str) -> &'a str {
        self.others.get(game).map_or(game, String::as_str)
    }

    /// Who `token` says the player is, when it is made out to `audience` for `game` and good at `now` (Unix seconds).
    pub fn check(&mut self, token: &str, audience: &str, game: &str, now: u64) -> Result<Player, Bad> {
        let player = self.signed(token, audience, game)?;
        if now > player.until.saturating_add(SKEW_SECS) || player.since > now.saturating_add(SKEW_SECS) {
            return Err(Bad::Expired);
        }
        Ok(player)
    }

    /// [`Keyring::check`] without the time: whose pass it is, or was.
    pub fn signed(&mut self, token: &str, audience: &str, game: &str) -> Result<Player, Bad> {
        if token.len() > crate::line::TOKEN {
            return Err(Bad::Invalid);
        }
        let mut parts = token.split('.');
        let (Some(PREFIX), Some(payload), Some(sig), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Bad::Invalid);
        };
        let c = claims(token).filter(|c| c["v"].as_u64() == Some(1)).ok_or(Bad::Invalid)?;
        let text = |k: &str| c[k].as_str().unwrap_or_default();
        let Some(key) = self.keys.iter().find(|(kid, _)| kid == text("kid")).map(|(_, k)| *k) else {
            self.missed = true;
            return Err(Bad::UnknownKey);
        };
        let sig: [u8; 64] = B64.decode(sig).ok().and_then(|s| s.try_into().ok()).ok_or(Bad::Invalid)?;
        key.verify_strict(format!("{PREFIX}.{payload}").as_bytes(), &Signature::from_bytes(&sig))
            .map_err(|_| Bad::Invalid)?;
        if canonical(text("iss")) != self.issuer {
            return Err(Bad::Invalid);
        }
        if text("aud") != audience {
            return Err(Bad::OtherPlace);
        }
        // One that names no game is good in any: the player's own software asked for it.
        let its =
            |g: &Value| g.as_str().is_some_and(|g| g == game || self.others.get(game).is_some_and(|kept| kept == g));
        if !c.get("game").is_none_or(its) {
            return Err(Bad::OtherPlace);
        }
        let (Some(since), Some(until)) = (c["iat"].as_u64(), c["exp"].as_u64()) else { return Err(Bad::Invalid) };
        let (name, id) = (crate::clean(text("name"), 31), crate::clean(text("uid"), 63));
        let player = Player { name, id, since, until, platform: platform(c["platform"].as_u64().unwrap_or_default()) };
        if player.name.is_empty() || player.id.is_empty() || player.own() { Err(Bad::Invalid) } else { Ok(player) }
    }
}

struct Pass {
    token: String,
    /// The token may be used, and should be renewed, up to and from here.
    good: Instant,
    renew: Instant,
    used: Instant,
    /// Why there is none, for whoever waits for it.
    failed: Option<(i32, String)>,
    /// The game heard why.
    told: bool,
    retry: Instant,
}

/// What asking for a pass gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    Pass(String),
    /// On its way.
    Wait,
    Failed(i32, String),
}

/// This player's own passes, one for each place, renewed while they are used.
#[derive(Default)]
pub struct Passes(HashMap<String, Pass>);

impl Passes {
    /// The pass for `audience`. One that is not there yet is fetched.
    pub fn get(&mut self, audience: &str, now: Instant) -> Got {
        let p = self.0.entry(audience.into()).or_insert_with(|| Pass {
            token: String::new(),
            good: now,
            renew: now,
            used: now,
            failed: None,
            told: false,
            retry: now,
        });
        p.used = now;
        if !p.token.is_empty() && now < p.good {
            return Got::Pass(p.token.clone());
        }
        match &p.failed {
            // Told once; asking again tries again, when it may.
            Some((e, why)) if now < p.retry => Got::Failed(*e, why.clone()),
            _ => Got::Wait,
        }
    }

    /// The places whose passes are to be fetched now.
    pub fn due(&mut self, now: Instant) -> Vec<String> {
        self.0.retain(|_, p| now.duration_since(p.used) < UNUSED);
        self.0.iter().filter(|(_, p)| now >= p.renew && now >= p.retry).map(|(a, _)| a.clone()).collect()
    }

    /// Keeps a fetched pass. Gives the account's id, and how many seconds this computer's clock is behind.
    pub fn put(&mut self, audience: &str, token: &str, now: Instant, unix: u64) -> Option<(String, i64)> {
        let c = claims(token)?;
        let (iat, exp) = (c["iat"].as_u64()?, c["exp"].as_u64()?);
        let lasts = Duration::from_secs(exp.saturating_sub(iat).min(24 * 3600));
        if let Some(p) = self.0.get_mut(audience) {
            p.token = token.into();
            p.good = now + lasts.saturating_sub(Duration::from_secs(30));
            p.renew = now + lasts.mul_f32(0.6);
            p.failed = None;
        }
        Some((crate::clean(c["uid"].as_str()?, 63), iat as i64 - unix as i64))
    }

    /// What came is of no use: it is asked for once more, in a second.
    pub fn later(&mut self, audience: &str, now: Instant) {
        if let Some(p) = self.0.get_mut(audience) {
            p.retry = now + Duration::from_secs(1);
        }
    }

    pub fn fail(&mut self, audience: &str, error: i32, why: &str, retry: Duration, now: Instant) {
        if let Some(p) = self.0.get_mut(audience) {
            p.failed = Some((error, why.into()));
            p.told = false;
            p.retry = now + retry;
        }
    }

    /// Why there is none: the first time that this is asked after each failure.
    pub fn untold(&mut self, audience: &str) -> Option<(i32, String)> {
        let p = self.0.get_mut(audience).filter(|p| !p.told)?;
        p.told = p.failed.is_some();
        p.failed.clone()
    }

    /// Another player signed in: none of them holds any more.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    pub const ISS: &str = "https://id.example.net";

    pub const GAME: &str = "testgame";

    pub fn sign(key: &SigningKey, name: &str, aud: &str, iat: u64) -> String {
        sign_for(key, name, aud, None, iat)
    }

    /// With a `game`: a pass for that game alone.
    pub fn sign_for(key: &SigningKey, name: &str, aud: &str, game: Option<&str>, iat: u64) -> String {
        sign_with(key, name, aud, game.map_or(json!({}), |g| json!({"game": g})), iat)
    }

    /// With more in it.
    pub fn sign_with(key: &SigningKey, name: &str, aud: &str, more: Value, iat: u64) -> String {
        let mut c = json!({"v":1,"iss":ISS,"kid":"k1","sub":name,"uid":format!("uid-{name}"),"name":name,"aud":aud,"iat":iat,"exp":iat+600});
        c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let body = format!("{PREFIX}.{}", B64.encode(c.to_string()));
        format!("{body}.{}", B64.encode(key.sign(body.as_bytes()).to_bytes()))
    }

    pub fn ring(key: &SigningKey) -> Keyring {
        let mut r = Keyring::new(ISS);
        assert!(r.fill(&json!({"keys":[{"kid":"k1","publicKey":B64.encode(key.verifying_key().to_bytes())}]})));
        r
    }

    #[test]
    fn a_pass_is_for_one_place_and_time() {
        let key = SigningKey::from_bytes(&[3; 32]);
        let (mut r, room) = (ring(&key), [9; 32]);
        let (join, host) = (audience(&room, Side::Joiner), audience(&room, Side::Host));
        assert_ne!(join, host);
        let t = sign(&key, "Ann", &join, 1000);
        assert_eq!(
            r.check(&t, &join, GAME, 1100),
            Ok(Player { name: "Ann".into(), id: "uid-Ann".into(), since: 1000, until: 1600, platform: 0 })
        );
        assert_eq!(r.check(&t, &host, GAME, 1100), Err(Bad::OtherPlace), "a joiner's pass never makes a host");
        assert_eq!(r.check(&t, &audience(&[8; 32], Side::Joiner), GAME, 1100), Err(Bad::OtherPlace));
        assert_eq!(r.check(&t, &join, GAME, 1700), Err(Bad::Expired));
        assert_eq!(r.check(&t, &join, GAME, 900), Err(Bad::Expired));
        let mut bad = t.clone().into_bytes();
        bad[20] ^= 1;
        assert!(r.check(&String::from_utf8(bad).unwrap(), &join, GAME, 1100).is_err());
        assert_eq!(
            r.check(&sign(&SigningKey::from_bytes(&[4; 32]), "Ann", &join, 1000), &join, GAME, 1100),
            Err(Bad::Invalid)
        );
        let mut empty = Keyring::new(ISS);
        assert_eq!(empty.check(&t, &join, GAME, 1100), Err(Bad::UnknownKey));
        assert!(empty.missed);
    }

    #[test]
    fn a_pass_for_one_game_is_no_good_in_another() {
        let (key, server) = (SigningKey::from_bytes(&[3; 32]), "https://play.example.net:8000");
        let mut r = ring(&key);
        let of = |game| sign_for(&key, "Ann", server, game, 1000);
        assert!(r.check(&of(None), server, GAME, 1100).is_ok() && r.check(&of(Some(GAME)), server, GAME, 1100).is_ok());
        assert_eq!(r.check(&of(Some("othergame")), server, GAME, 1100), Err(Bad::OtherPlace));
        // The network may keep the game under another id: it says so beside its keys.
        assert_eq!(r.check(&of(Some("oldgame")), server, GAME, 1100), Err(Bad::OtherPlace));
        let public = B64.encode(key.verifying_key().to_bytes());
        r.fill(&json!({"keys":[{"kid":"k1","publicKey":public}],"gameAliases":{GAME:"oldgame","third":"othergame"}}));
        assert!(r.check(&of(Some("oldgame")), server, GAME, 1100).is_ok());
        assert_eq!(r.check(&of(Some("othergame")), server, GAME, 1100), Err(Bad::OtherPlace));
    }

    #[test]
    fn a_pass_says_what_it_is_played_on_or_nothing() {
        let (key, server) = (SigningKey::from_bytes(&[3; 32]), "https://play.example.net:8000");
        let mut r = ring(&key);
        for (said, heard) in [
            (json!({}), 0),
            (json!({"platform": 1}), PC),
            (json!({"platform": 2}), SWITCH),
            (json!({"platform": 3}), PS5),
            (json!({"platform": 0}), 0),
            (json!({"platform": 4}), 0),
            (json!({"platform": 259}), 0),
            (json!({"platform": "3"}), 0),
            (json!({"platform": null}), 0),
        ] {
            let pass = sign_with(&key, "Ann", server, said.clone(), 1000);
            assert_eq!(r.check(&pass, server, GAME, 1100).unwrap().platform, heard, "{said}");
        }
        assert_eq!(platform(HERE.into()), HERE);
    }

    #[test]
    fn passes_are_kept_renewed_and_forgotten() {
        let (key, mut p, t0) = (SigningKey::from_bytes(&[3; 32]), Passes::default(), Instant::now());
        let at = |s| t0 + Duration::from_secs(s);
        assert_eq!(p.get("a", t0), Got::Wait);
        assert_eq!(p.due(t0), ["a"]);
        let token = sign(&key, "Ann", "a", 5000);
        assert_eq!(p.put("a", &token, t0, 4990), Some(("uid-Ann".into(), 10)));
        assert_eq!(p.get("a", at(300)), Got::Pass(token.clone()));
        assert!(p.due(at(300)).is_empty());
        assert_eq!(p.get("a", at(380)), Got::Pass(token), "still good while it is renewed");
        assert_eq!(p.due(at(380)), ["a"]);
        assert_eq!(p.get("a", at(480)), Got::Pass(sign(&key, "Ann", "a", 5000)));
        assert_eq!(p.get("a", at(580)), Got::Wait, "never one about to run out");
        p.fail("a", -3, "down", Duration::from_secs(5), at(580));
        assert_eq!(p.get("a", at(581)), Got::Failed(-3, "down".into()));
        assert!(p.due(at(581)).is_empty());
        assert_eq!(p.get("a", at(586)), Got::Wait);
        assert!(p.due(at(900)).is_empty(), "nobody uses it");
    }
}
