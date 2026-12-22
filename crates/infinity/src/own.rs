// SPDX-License-Identifier: MIT
//! Accounts of a server's own: a name and a PIN, for this one server and nothing else.
//!
//! Name and PIN make a key on the player's computer, and that key signs passes (`own1.<payload>.<signature>`) which the
//! game sends its server as it sends the network's. The server keeps the public half, so it never sees the PIN. A short
//! PIN can still be guessed from what it keeps: the file is as secret as any list of passwords.
//!
//! A pass is made out to one server and good for ten minutes, by the player's own clock. A server takes clocks that are
//! a quarter of an hour wrong.

use crate::account::{Secret, name_ok};
use crate::token::Player;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PREFIX: &str = "own1";
/// What the ids of these accounts begin with.
pub const ID: &str = "own-";
/// An account is made with a pass from just after its player asked for it, never with a later one: one that its server
/// took away does not come back by itself.
const MAKING: u64 = 600;
const LASTS: u64 = 600;
const CLOCKS: u64 = 900;
/// Wrong PINs for one name at once, and then one more each time this has passed.
const GUESSES: f64 = 10.0;
const GUESS_EVERY: Duration = Duration::from_secs(60);
/// New accounts at once, and then one more each time this has passed.
const NEW: f64 = 60.0;
const NEW_EVERY: Duration = Duration::from_secs(1);
/// The most names whose wrong PINs are remembered.
const NAMES: usize = 10_000;

pub fn pin_ok(pin: &str) -> bool {
    (6..=64).contains(&pin.chars().count()) && !pin.chars().any(char::is_control)
}

/// Whether a pass is one of these, and not the network's.
pub fn is_own(pass: &str) -> bool {
    pass.split('.').next() == Some(PREFIX)
}

/// What name and PIN make for the servers of this game. Slow on purpose: a tenth of a second, and 32 MB.
pub fn key(game: &str, name: &str, pin: &Secret) -> SigningKey {
    let salt = format!("infinity/own\n{game}\n{}", name.to_ascii_lowercase());
    let cost = argon2::Params::new(32 * 1024, 3, 1, Some(32)).expect("good numbers");
    let mut seed = [0; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, cost)
        .hash_password_into(pin.expose().as_bytes(), salt.as_bytes(), &mut seed)
        .expect("a salt that is long enough");
    SigningKey::from_bytes(&seed)
}

/// A pass for the server at `address`. `create`: the account is to be made, when the name is free.
pub fn pass(key: &SigningKey, name: &str, address: &str, create: bool, now: u64) -> String {
    let public = B64.encode(key.verifying_key().to_bytes());
    let payload = json!({"name": name, "key": public, "aud": address, "iat": now, "new": create}).to_string();
    let body = format!("{PREFIX}.{}", B64.encode(payload));
    let signature = B64.encode(key.sign(body.as_bytes()).to_bytes());
    format!("{body}.{signature}")
}

/// What a pass says, once its signature is good. Whose key it is, the accounts know.
struct Said {
    name: String,
    key: [u8; 32],
    since: u64,
    create: bool,
}

fn read(pass: &str, address: &str) -> Option<Said> {
    let (body, signature) = pass.rsplit_once('.').filter(|_| pass.len() <= crate::line::TOKEN)?;
    let c: Value = serde_json::from_slice(&B64.decode(body.strip_prefix(PREFIX)?.strip_prefix('.')?).ok()?).ok()?;
    let key: [u8; 32] = B64.decode(c["key"].as_str()?).ok()?.try_into().ok()?;
    let signature: [u8; 64] = B64.decode(signature).ok()?.try_into().ok()?;
    let public = VerifyingKey::from_bytes(&key).ok()?;
    public.verify_strict(body.as_bytes(), &Signature::from_bytes(&signature)).ok()?;
    let name = c["name"].as_str().filter(|n| name_ok(n))?.to_string();
    let create = c["new"].as_bool().unwrap_or(false);
    (c["aud"].as_str()? == address).then_some(Said { name, key, since: c["iat"].as_u64()?, create })
}

/// Why nobody comes in with a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    /// Not a pass, for another server, or out of date.
    Bad,
    /// There is no account of this name.
    Nobody,
    /// The PIN is wrong, or the name somebody else's.
    Wrong,
    /// Too many wrong PINs for this name, or too many new accounts. Later.
    TooMany,
    /// The account could not be written down.
    Disk,
}

struct Kept {
    name: String,
    id: String,
    /// None: its keeper let the player choose a new PIN. The next one who makes an account of this name has it.
    key: Option<[u8; 32]>,
}

/// So much is left, as of then.
struct Left(f64, Instant);

impl Left {
    /// What is left by now.
    fn now(&self, most: f64, every: Duration, now: Instant) -> f64 {
        (self.0 + now.duration_since(self.1).as_secs_f64() / every.as_secs_f64()).min(most)
    }

    fn take(&mut self, most: f64, every: Duration, now: Instant) -> bool {
        let left = self.now(most, every, now);
        let may = left >= 1.0;
        *self = Left(if may { left - 1.0 } else { left }, now);
        may
    }
}

/// The accounts a server keeps: one line for each thing that happened, in a file that only grows.
pub struct Accounts {
    file: File,
    /// By name, in lower case.
    all: HashMap<String, Kept>,
    wrong: HashMap<String, Left>,
    new: Left,
}

impl Accounts {
    /// Err: why not. The caller sees to it that no second server has the file open.
    pub fn open(path: &Path) -> Result<Accounts, String> {
        let wrong = |e: std::io::Error| format!("{}: {e}", path.display());
        let mut open = File::options();
        open.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let mut file = open.open(path).map_err(wrong)?;
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(wrong)?;
        // The last line may have been cut short, and never counted then. The next one takes its place.
        let whole = text.rfind('\n').map_or(0, |n| n + 1);
        let mut all = HashMap::new();
        for (n, line) in text[..whole].lines().enumerate() {
            let done = serde_json::from_str(line).ok().and_then(|v: Value| replay(&mut all, &v));
            // Whoever wrote something else there wants to know. Nothing is thrown away.
            done.ok_or_else(|| format!("{}, line {}: this is not an account", path.display(), n + 1))?;
        }
        file.set_len(whole as u64).map_err(wrong)?;
        file.seek(SeekFrom::End(0)).map_err(wrong)?;
        Ok(Accounts { file, all, wrong: HashMap::new(), new: Left(NEW, Instant::now()) })
    }

    fn write(&mut self, what: Value) -> bool {
        let at = self.file.stream_position();
        let done = self.file.write_all(format!("{what}\n").as_bytes()).and_then(|()| self.file.sync_data()).is_ok();
        if !done && let Ok(at) = at {
            let _ = self.file.set_len(at).and_then(|()| self.file.seek(SeekFrom::Start(at)));
        }
        done && replay(&mut self.all, &what).is_some()
    }

    /// Who brings this pass. An account that is to be made is made now.
    pub fn check(&mut self, pass: &str, address: &str, unix: u64, now: Instant) -> Result<Player, No> {
        let said = read(pass, address).ok_or(No::Bad)?;
        if said.since.saturating_add(LASTS + CLOCKS) < unix || said.since > unix.saturating_add(CLOCKS) {
            return Err(No::Bad);
        }
        let lower = said.name.to_ascii_lowercase();
        let kept = self.all.get(&lower);
        match kept.map(|k| k.key) {
            Some(Some(key)) => {
                // While there were too many, not even the right one is taken: a guess would show that it was right.
                let left = self.wrong.get(&lower).map_or(GUESSES, |l| l.now(GUESSES, GUESS_EVERY, now));
                if left < 1.0 {
                    return Err(No::TooMany);
                }
                if key != said.key {
                    if self.wrong.len() >= NAMES {
                        self.wrong.retain(|_, l| l.now(GUESSES, GUESS_EVERY, now) < GUESSES);
                    }
                    self.wrong.entry(lower).or_insert(Left(GUESSES, now)).take(GUESSES, GUESS_EVERY, now);
                    return Err(No::Wrong);
                }
            }
            None | Some(None) if !said.create => return Err(No::Nobody),
            known => {
                if !self.new.take(NEW, NEW_EVERY, now) {
                    return Err(No::TooMany);
                }
                let id = match (known, kept) {
                    (Some(_), Some(k)) => k.id.clone(),
                    _ => format!("{ID}{}", crate::social::hex(&crate::line::random::<16>())),
                };
                if !self.write(json!({"name": said.name, "id": id, "key": B64.encode(said.key), "at": unix})) {
                    return Err(No::Disk);
                }
            }
        }
        let k = &self.all[&said.name.to_ascii_lowercase()];
        Ok(Player { name: k.name.clone(), id: k.id.clone(), since: said.since, until: said.since + LASTS })
    }

    /// Whose pass this is, or was.
    pub fn whose(&self, pass: &str, address: &str) -> Option<Player> {
        let said = read(pass, address)?;
        let k = self.all.get(&said.name.to_ascii_lowercase()).filter(|k| k.key == Some(said.key))?;
        Some(Player { name: k.name.clone(), id: k.id.clone(), since: said.since, until: said.since + LASTS })
    }

    /// The next one who makes an account of this name has this one, with a PIN of theirs.
    pub fn reset(&mut self, id: &str) -> Result<(), No> {
        self.end(id, json!({"reset": id}))
    }

    /// Forgets an account.
    pub fn remove(&mut self, id: &str) -> Result<(), No> {
        self.end(id, json!({"gone": id}))
    }

    fn end(&mut self, id: &str, what: Value) -> Result<(), No> {
        if !self.all.values().any(|k| k.id == id) {
            return Err(No::Nobody);
        }
        if self.write(what) { Ok(()) } else { Err(No::Disk) }
    }
}

/// Does what a line of the file says. None: it says nothing.
fn replay(all: &mut HashMap<String, Kept>, v: &Value) -> Option<()> {
    if let Some(id) = v["gone"].as_str() {
        all.retain(|_, k| k.id != id);
        return Some(());
    }
    if let Some(id) = v["reset"].as_str() {
        all.values_mut().filter(|k| k.id == id).for_each(|k| k.key = None);
        return Some(());
    }
    let name = v["name"].as_str().filter(|n| name_ok(n))?;
    let key = B64.decode(v["key"].as_str()?).ok()?.try_into().ok()?;
    let id = v["id"].as_str()?.to_string();
    all.insert(name.to_ascii_lowercase(), Kept { name: name.into(), id, key: Some(key) });
    Some(())
}

/// One of the player's accounts, on one server.
#[derive(Clone)]
struct One {
    name: String,
    key: SigningKey,
    /// Until then its passes ask for the account to be made (Unix seconds).
    making: u64,
}

/// The player's own accounts, by server: name and key, never the PIN. Kept in the game's folder, so that nobody types
/// their PIN at every start, and no game has a reason to keep it.
#[derive(Clone, Default)]
pub struct Mine {
    file: PathBuf,
    all: HashMap<String, One>,
}

impl Mine {
    pub fn open(file: PathBuf) -> Mine {
        let kept: Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let one = |(at, v): (&String, &Value)| {
            let seed: [u8; 32] = B64.decode(v["key"].as_str()?).ok()?.try_into().ok()?;
            let name = v["name"].as_str().filter(|n| name_ok(n))?.to_string();
            Some((at.clone(), One { name, key: SigningKey::from_bytes(&seed), making: 0 }))
        };
        let all = kept.as_object().into_iter().flatten().filter_map(one).collect();
        Mine { file, all }
    }

    /// A pass for this server. None: the Infinity account is used there.
    pub fn pass(&self, address: &str, now: u64) -> Option<String> {
        self.all.get(address).map(|a| pass(&a.key, &a.name, address, now < a.making, now))
    }

    pub fn put(&mut self, address: &str, name: &str, key: SigningKey, create: bool, now: u64) {
        let making = if create { now + MAKING } else { 0 };
        self.all.insert(address.into(), One { name: name.into(), key, making });
    }

    /// False: there was none.
    pub fn remove(&mut self, address: &str) -> bool {
        self.all.remove(address).is_some()
    }

    /// Where the folder cannot be written to, they are there for this run only: false.
    pub fn save(&self) -> bool {
        let one = |(at, a): (&String, &One)| (at.clone(), json!({"name": a.name, "key": B64.encode(a.key.to_bytes())}));
        let all = Value::Object(self.all.iter().map(one).collect()).to_string();
        let mut open = File::options();
        open.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let new = self.file.with_extension("own.new");
        let written = open.open(&new).and_then(|mut f| f.write_all(all.as_bytes()).and_then(|()| f.sync_all()));
        let done = written.and_then(|()| std::fs::rename(&new, &self.file)).is_ok();
        if !done {
            let _ = std::fs::remove_file(&new);
        }
        done
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "https://play.example.net:7000";
    const NOW: u64 = 1_800_000_000;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("infinity-sdk-own-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Made without the slow part.
    fn key_of(n: u8) -> SigningKey {
        SigningKey::from_bytes(&[n; 32])
    }

    #[test]
    fn name_and_pin_make_one_key_for_a_game() {
        let of = |game: &str, name: &str, pin: &str| key(game, name, &Secret::new(pin)).to_bytes();
        let one = of("g", "Ann", "123456");
        assert_eq!(one, of("g", "aNN", "123456"));
        for other in [of("g", "Ann", "123457"), of("g", "Bob", "123456"), of("h", "Ann", "123456")] {
            assert_ne!(one, other);
        }
        assert!(pin_ok("123456") && pin_ok("correct horse") && !pin_ok("12345") && !pin_ok("12345\n6"));
    }

    #[test]
    fn an_account_is_made_once_and_its_pin_is_needed() {
        let f = Folder::new("once");
        let file = f.0.join("accounts");
        let t = Instant::now();
        let mut a = Accounts::open(&file).unwrap();
        let bring =
            |a: &mut Accounts, k: u8, name: &str, create| a.check(&pass(&key_of(k), name, AT, create, NOW), AT, NOW, t);
        assert_eq!(bring(&mut a, 1, "Ann", false), Err(No::Nobody));
        let ann = bring(&mut a, 1, "Ann", true).unwrap();
        assert!(ann.id.starts_with("own-") && ann.name == "Ann" && ann.until == NOW + LASTS);
        assert_eq!(bring(&mut a, 1, "ann", false).unwrap(), ann, "whatever the letters' case");
        assert_eq!(bring(&mut a, 1, "Ann", true).unwrap(), ann, "the pass is brought more than once");
        assert_eq!(bring(&mut a, 2, "Ann", true), Err(No::Wrong), "the name is taken");
        let bob = bring(&mut a, 2, "Bob", true).unwrap();
        // The server starts again, after a line that was cut short.
        drop(a);
        std::fs::write(&file, [std::fs::read(&file).unwrap(), b"{\"name\":\"Ci".to_vec()].concat()).unwrap();
        let mut a = Accounts::open(&file).unwrap();
        assert_eq!(bring(&mut a, 1, "Ann", false).unwrap(), ann);
        // A forgotten PIN: the account stays, and somebody chooses a new one. A removed one is gone.
        assert_eq!((a.reset(&ann.id), a.remove(&bob.id)), (Ok(()), Ok(())));
        assert_eq!((a.remove(&bob.id), a.reset("nobody")), (Err(No::Nobody), Err(No::Nobody)));
        assert_eq!(bring(&mut a, 1, "Ann", false), Err(No::Nobody));
        assert_eq!(bring(&mut a, 3, "Ann", true).unwrap().id, ann.id);
        drop(a);
        let mut a = Accounts::open(&file).unwrap();
        assert_eq!(bring(&mut a, 3, "Ann", false).unwrap().id, ann.id);
        assert_eq!(bring(&mut a, 2, "Bob", false), Err(No::Nobody));
        drop(a);
        std::fs::write(&file, "something else\n").unwrap();
        assert!(Accounts::open(&file).is_err_and(|e| e.contains("line 1")));
        assert_eq!(std::fs::read(&file).unwrap(), b"something else\n", "never written over");
    }

    #[test]
    fn a_pass_is_for_one_server_and_one_time() {
        let f = Folder::new("pass");
        let mut a = Accounts::open(&f.0.join("accounts")).unwrap();
        let t = Instant::now();
        let good = pass(&key_of(1), "Ann", AT, true, NOW);
        assert!(is_own(&good) && !is_own("nplnid1.a.b"));
        assert_eq!(a.check(&good, "https://other.example.net", NOW, t), Err(No::Bad));
        for (unix, ok) in [(NOW - 900, true), (NOW - 901, false), (NOW + 1500, true), (NOW + 1501, false)] {
            assert_eq!(a.check(&good, AT, unix, t).is_ok(), ok, "{unix}");
        }
        let (body, _) = good.rsplit_once('.').unwrap();
        let forged = pass(&key_of(2), "Ann", AT, true, NOW);
        for bad in [body.to_string(), format!("{body}.{}", forged.rsplit_once('.').unwrap().1), "own1..".into()] {
            assert_eq!(a.check(&bad, AT, NOW, t), Err(No::Bad), "{bad}");
        }
        assert!(a.whose(&good, AT).is_some() && a.whose(&forged, AT).is_none());
    }

    #[test]
    fn guessing_ends_soon() {
        let f = Folder::new("guess");
        let mut a = Accounts::open(&f.0.join("accounts")).unwrap();
        let t = Instant::now();
        let bring = |a: &mut Accounts, k: u8, name: &str, secs| {
            let at = t + Duration::from_secs(secs);
            a.check(&pass(&key_of(k), name, AT, name != "Ann" || k == 1, NOW), AT, NOW, at)
        };
        bring(&mut a, 1, "Ann", 0).unwrap();
        assert!((0..10).all(|n| bring(&mut a, 10 + n, "Ann", 0) == Err(No::Wrong)));
        assert_eq!(bring(&mut a, 99, "Ann", 0), Err(No::TooMany));
        assert_eq!(bring(&mut a, 1, "Ann", 0), Err(No::TooMany), "a guess must not show that it was right");
        assert!(bring(&mut a, 1, "Ann", 61).is_ok());
        // New accounts have a limit too.
        let made = (0..200).filter(|n| bring(&mut a, 1, &format!("New-{n}"), 61).is_ok()).count();
        assert!((59..=60).contains(&made), "{made}");
    }

    #[test]
    fn the_players_own_are_remembered_without_the_pin() {
        let f = Folder::new("mine");
        let file = f.0.join("infinity.own");
        let mut m = Mine::open(file.clone());
        assert_eq!(m.pass(AT, NOW), None);
        m.put(AT, "Ann", key_of(1), true, NOW);
        assert_eq!(m.pass(AT, NOW + 599), Some(pass(&key_of(1), "Ann", AT, true, NOW + 599)));
        assert_eq!(m.pass(AT, NOW + 600), Some(pass(&key_of(1), "Ann", AT, false, NOW + 600)), "made by now, or never");
        assert!(m.save());
        let mut again = Mine::open(file.clone());
        assert_eq!(again.pass(AT, NOW), Some(pass(&key_of(1), "Ann", AT, false, NOW)));
        assert!(again.remove(AT) && !again.remove(AT) && again.save());
        assert_eq!(Mine::open(file).pass(AT, NOW), None);
        assert!(!Mine::open(f.0.join("no folder").join("x")).save());
    }
}
