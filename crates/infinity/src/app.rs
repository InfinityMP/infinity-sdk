// SPDX-License-Identifier: MIT
//! What the network knows a game and its servers by: the app its developer made on the network's site.
//!
//! The game carries the App ID, `app_<id>_<more>`. It is no secret: it says which game asks. The developer's own servers carry
//! the app's secret, `secret_<id>_<the seed of an Ed25519 key>`, which the site shows once and does not keep.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::SigningKey;

/// A game's id, as the network's services take it.
pub fn id_ok(id: &str) -> bool {
    (3..=24).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Whether an app's secret is in it, however much of one. No log shows such a text.
pub fn has_secret(text: &str) -> bool {
    text.to_ascii_lowercase().contains("secret_")
}

/// A text that is no good, for a log: nothing of a secret.
pub fn shown(text: &str) -> String {
    if has_secret(text) { "an app's secret".into() } else { format!("{text:?}") }
}
/// A game's App ID. A network without apps, as `infinity-dev`, takes the id alone too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppKey {
    id: String,
    text: String,
}

impl AppKey {
    /// Err: what is wrong with it, for the game's log.
    pub fn read(text: &str) -> Result<AppKey, String> {
        let text = text.trim();
        if has_secret(text) {
            return Err(
                "that is the app's secret, and everybody who has the game can read it there. End it on the \
                        app's page, and give the game its App ID"
                    .into(),
            );
        }
        let more_ok = |m: &str| (1..=64).contains(&m.len()) && m.bytes().all(|b| b.is_ascii_alphanumeric());
        let id = match text.strip_prefix("app_") {
            Some(rest) => rest.split_once('_').filter(|(_, more)| more_ok(more)).map(|(id, _)| id),
            None => Some(text),
        };
        match id.filter(|id| id_ok(id)) {
            Some(id) => Ok(AppKey { id: id.into(), text: text.into() }),
            // Not all of it: it may be somebody's key to something else.
            None => {
                let start: String = text.chars().take(12).collect();
                Err(format!("{start:?} is no App ID: app_<id>_..., as the app's page shows it"))
            }
        }
    }

    /// The game's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// The game that a secret is of, and the key in it. Err: what is wrong, without the key.
pub fn server_key(text: &str) -> Result<(String, SigningKey), String> {
    let mut parts = text.trim().splitn(3, '_');
    let (kind, id, seed) = (parts.next(), parts.next(), parts.next());
    let seed = seed.and_then(|s| <[u8; 32]>::try_from(URL_SAFE_NO_PAD.decode(s).ok()?).ok());
    match (kind, id.filter(|id| id_ok(id)), seed) {
        (Some("secret"), Some(id), Some(seed)) => Ok((id.into(), SigningKey::from_bytes(&seed))),
        _ => Err("that is no app's secret: secret_<id>_..., as the app's page showed it".into()),
    }
}

/// Why the network does nothing for this game or this server, for the player. None: the code says something else.
pub fn refused(code: &str) -> Option<&'static str> {
    Some(match code {
        "APP_REQUIRED" | "APP_KEY_ENDED" => "This version of the game is too old to play online. Update it.",
        "APP_UNKNOWN" => "This game isn't registered with Infinity. An update of it may help.",
        "APP_PAUSED" => "This game is paused on Infinity for now.",
        "APP_BANNED" => "This game may not use Infinity any more.",
        "APP_TEST_ONLY" => "This game is still being tested. Its developer can send you a test link.",
        "SERVER_NOT_REGISTERED" => "This server isn't one of the game's own, so Infinity signs nobody in there.",
        "APP_HAS_NO_SECRET" => "This game has no servers at the moment. Its developer has to give them a new secret.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_key_says_the_game() {
        let key = AppKey::read(" app_examplegame_0123456789abcdef01234567\n").unwrap();
        assert_eq!((key.id(), key.text()), ("examplegame", "app_examplegame_0123456789abcdef01234567"));
        let id = AppKey::read("examplegame").unwrap();
        assert_eq!((id.id(), id.text()), ("examplegame", "examplegame"));
        for bad in [
            "",
            "app_",
            "app_examplegame",
            "app_examplegame_",
            "app_Example_01",
            "app__01",
            "app_game_b_c",
            "Example",
            "example-game",
            "ab",
            "agamewithanamethatistoolong",
        ] {
            assert!(AppKey::read(bad).unwrap_err().contains("is no App ID"), "{bad}");
        }
        // What stands there may be a key all the same, with a letter too many.
        let said = AppKey::read("app_examplegame_0123456789abcdef-01234567").unwrap_err();
        assert!(said.starts_with("\"app_exampleg\" is"), "{said}");
    }

    #[test]
    fn a_secret_key_is_never_taken_for_an_app_key_nor_shown() {
        // A seed may have both of the other signs in it.
        let seed = [0xFB, 0xEF, 0xBE, 0xFF].repeat(8);
        let text = format!("secret_examplegame_{}", URL_SAFE_NO_PAD.encode(&seed));
        assert!(text[19..].contains('_') && text[19..].contains('-'), "{text}");
        let (id, key) = server_key(&format!("{text}\r\n")).unwrap();
        assert_eq!((id.as_str(), key.to_bytes().to_vec()), ("examplegame", seed));
        for wrong in [text.clone(), text.to_uppercase(), format!("app_{text}"), format!("\"{text}\"")] {
            let said = AppKey::read(&wrong).unwrap_err();
            assert!(said.contains("the app's secret") && !said.contains(&wrong[24..30]), "{said}");
            assert_eq!(shown(&wrong), "an app's secret");
        }
        for bad in [
            "",
            "secret_",
            "secret_examplegame",
            &text[..40],
            &text.replace("secret", "app"),
            &text.replace("game", "Game"),
        ] {
            let said = server_key(bad).unwrap_err();
            assert!(
                said.contains("no app's secret") && (bad.is_empty() || !said.contains(bad) || bad == "secret_"),
                "{bad}"
            );
        }
    }

    #[test]
    fn every_refusal_is_a_sentence() {
        for code in [
            "APP_REQUIRED",
            "APP_KEY_ENDED",
            "APP_UNKNOWN",
            "APP_PAUSED",
            "APP_BANNED",
            "APP_TEST_ONLY",
            "SERVER_NOT_REGISTERED",
            "APP_HAS_NO_SECRET",
        ] {
            assert!(refused(code).is_some_and(|w| w.ends_with('.') && !w.contains('_')), "{code}");
        }
        assert_eq!(refused("PIN_WRONG"), None);
    }
}
