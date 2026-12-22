// SPDX-License-Identifier: MIT
//! A game's list, as Beholder keeps it, and what a room says of itself there: the key of its door, whether it is
//! hidden, and up to [`DATA`] bytes of the game's own. A server's details are there as they are, for others to read too.
//!
//! A room's code is made from its key, so nobody hands codes out and none has to be looked up anywhere but in the list.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use beholder_proto::{Meta, MetaValue};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The most a game may say about its room, and a server's details as JSON.
pub const DATA: usize = 200;
/// Beholder's texts hold 48 characters each.
const TEXT: usize = 48;
const TEXTS: usize = 6;
const FORM: u8 = 1;
const HIDDEN: u8 = 1;
/// No letter that reads like another: no I, L, O or U.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE: usize = 8;

/// The code of the room whose door has this key, as it is shown: `K7Q2-M9XD`.
pub fn code(key: &[u8; 32]) -> String {
    let digest = Sha256::new().chain_update(b"infinity/code\n").chain_update(key).finalize();
    let bits = u64::from_be_bytes(digest[..8].try_into().expect("8 bytes"));
    let letter = |n: usize| LETTERS[(bits >> (59 - 5 * n) & 31) as usize] as char;
    (0..CODE).flat_map(|n| (n == CODE / 2).then_some('-').into_iter().chain([letter(n)])).collect()
}

/// A code as a player may type it: in either case, with or without the dash, with `O` for 0 and `I` or `L` for 1.
pub fn read_code(text: &str) -> Option<String> {
    let mut code: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    if code.len() != CODE || !code.bytes().all(|b| LETTERS.contains(&b)) {
        return None;
    }
    code.insert(CODE / 2, '-');
    Some(code)
}

/// What a room's listing carries for us. None: the game says too much about it.
pub fn meta(key: &[u8; 32], hidden: bool, data: &[u8]) -> Option<Meta> {
    if data.len() > DATA {
        return None;
    }
    let text = B64.encode([&[FORM, if hidden { HIDDEN } else { 0 }], data].concat());
    let mut m = Meta::from([("key".to_string(), MetaValue::Str(B64.encode(key)))]);
    for (n, part) in text.as_bytes().chunks(TEXT).enumerate() {
        m.insert(format!("r{n}"), MetaValue::Str(String::from_utf8_lossy(part).into_owned()));
    }
    Some(m)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Room {
        key: [u8; 32],
        hidden: bool,
        data: Vec<u8>,
    },
    /// `details`: JSON, or empty.
    Server {
        address: String,
        official: bool,
        details: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub id: String,
    pub name: String,
    pub region: String,
    pub version: String,
    pub players: u32,
    pub max: u32,
    pub kind: Kind,
}

fn read_meta(meta: &Value) -> Option<Kind> {
    let key = B64.decode(meta["key"].as_str()?).ok()?.try_into().ok()?;
    let text: String = (0..TEXTS).map_while(|n| meta[format!("r{n}")].as_str()).collect();
    let bytes = B64.decode(text).ok()?;
    let (&[form, flags], data) = bytes.split_first_chunk::<2>()?;
    (form == FORM && data.len() <= DATA).then(|| Kind::Room { key, hidden: flags & HIDDEN != 0, data: data.to_vec() })
}

/// A server's details as the game gets them. What does not fit there is not cut: it would be no JSON any more.
fn details(meta: &Value) -> String {
    let some = meta.as_object().is_some_and(|m| !m.is_empty());
    some.then(|| meta.to_string()).filter(|t| t.len() <= DATA).unwrap_or_default()
}

/// Beholder's answer. What is not a room or server of this kind is left out.
pub fn read(answer: &Value) -> Vec<Listing> {
    let one = |item: &Value| {
        let text = |k: &str, max| crate::clean(item[k].as_str().unwrap_or_default(), max);
        let number = |k: &str| item[k].as_u64().map_or(0, |n| n.min(100_000) as u32);
        let kind = match answer["kind"].as_str()? {
            "room" => read_meta(&item["meta"])?,
            "server" => Kind::Server {
                address: item["endpoint"].as_str().filter(|e| beholder_proto::valid_endpoint(e))?.into(),
                official: item["official"].as_bool() == Some(true),
                details: details(&item["meta"]),
            },
            _ => return None,
        };
        let id = item["id"].as_str().filter(|i| !i.is_empty() && i.len() < 64)?.to_string();
        Some(Listing {
            id,
            name: text("name", 48),
            region: text("region", 16),
            version: text("version", 32),
            players: number("players"),
            max: number("capacity"),
            kind,
        })
    };
    answer["items"].as_array().into_iter().flatten().take(500).filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codes_are_read_as_players_type_them() {
        let c = code(&[7; 32]);
        assert_eq!((c.len(), &c[4..5]), (9, "-"));
        assert_ne!(c, code(&[8; 32]));
        for typed in [c.clone(), c.to_lowercase(), c.replace('-', ""), format!("  {} ", c.replace('-', " "))] {
            assert_eq!(read_code(&typed).as_ref(), Some(&c), "{typed}");
        }
        assert_eq!(read_code("oil1-0000").as_deref(), Some("0111-0000"));
        for bad in ["", "K7Q2-M9X", "K7Q2-M9XDD", "K7Q2-M9XU", "K7Q2-M9X\u{e9}"] {
            assert_eq!(read_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_longest_description_fits_what_beholder_takes() {
        let data: Vec<u8> = (0..DATA).map(|n| n as u8).collect();
        let m = meta(&[9; 32], true, &data).unwrap();
        assert!(beholder_proto::meta_ok(&m), "{m:?}");
        assert_eq!(meta(&[9; 32], true, &[0; DATA + 1]), None);
        let list = |meta: &Meta| {
            let item = json!({"id": "R", "name": "Ann's", "region": "", "version": "1.0", "players": 2, "capacity": 4, "meta": meta});
            read(&json!({"kind": "room", "items": [item]}))
        };
        assert_eq!(list(&m)[0].kind, Kind::Room { key: [9; 32], hidden: true, data });
        assert_eq!(
            list(&meta(&[9; 32], false, &[]).unwrap())[0].kind,
            Kind::Room { key: [9; 32], hidden: false, data: vec![] }
        );
        assert!(list(&Meta::new()).is_empty(), "somebody else's room");
    }

    #[test]
    fn servers_are_read_too() {
        let item = |endpoint: &str, meta: Value| json!({"id": "S", "name": "EU", "region": "eu", "version": "1", "players": 1, "capacity": 9, "endpoint": endpoint, "official": true, "meta": meta});
        let at = "https://play.example.net:8000";
        let long = json!({"a": "x".repeat(DATA)});
        let items =
            [item(at, json!({"port": 9})), item("javascript:x", json!({})), item(at, json!({})), item(at, long)];
        let all = read(&json!({"kind": "server", "items": items}));
        let is = |details: &str| Kind::Server { address: at.into(), official: true, details: details.into() };
        assert_eq!(all.iter().map(|l| l.kind.clone()).collect::<Vec<_>>(), [is("{\"port\":9}"), is(""), is("")]);
        assert!(read(&Value::Null).is_empty());
    }
}
