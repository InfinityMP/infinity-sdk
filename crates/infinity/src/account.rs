// SPDX-License-Identifier: MIT
//! The account this device is signed in with, in the file every Infinity game and the Infinity Launcher share
//! (`accounts.dat`). It holds the account a launcher signed in for every game (`acct.*`), and beside it what a game knows
//! alone (`game.*`): the key it got when the player signed in there, which plays that game and no other, or that they signed
//! out there. The player's last word counts: a game's own entry stands until a launcher signs somebody else in, or signs
//! out: that is for every game on this computer.
//!
//! The file is `key=value` lines (`v=1` first). On Windows it is protected for this Windows user (DPAPI); elsewhere it
//! is plain text only its owner may read, and a file others can read is not taken. It is written in one step, by one
//! program at a time (`accounts.lock` beside it), and what this version does not know in it stays as it is.

use crate::{base, canonical};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Another folder for the file (the Launcher reads the same variable, and a game it starts inherits it).
pub const DIR_VAR: &str = "INFINITY_ACCOUNTS_DIR";
pub const FILE: &str = "accounts.dat";
const LOCK: &str = "accounts.lock";
/// The most the file may hold.
const MAX: u64 = 64 * 1024;
/// The version of the file this one writes.
const VERSION: u32 = 1;
/// While another program has the file, or its lock.
const TRY: Duration = Duration::from_millis(50);
/// A lock this old was left behind.
const STALE: Duration = Duration::from_secs(10);

/// What signs the player in: a PIN or this device's key. Never shown, not even by `{:?}`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl Account {
    /// The number of the key the player is signed in with, by which the service knows it. None: it is a PIN.
    pub(crate) fn key_number(&self) -> Option<&str> {
        Some(self.secret.expose().strip_prefix("d.")?.split_once('.')?.0)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The signed-in player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// The gamertag, as registered.
    pub name: String,
    pub secret: Secret,
}

/// What the store says about one Identity Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    SignedIn(Account),
    /// No file, no account for that Identity Provider, or signed out.
    SignedOut,
    /// There is a file, but it cannot be read (why, in plain words).
    Unreadable(String),
}

/// Where the file is.
pub fn path() -> Option<PathBuf> {
    path_from(&|k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from))
}

fn path_from(var: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(d) = var(DIR_VAR) {
        return Some(d.join(FILE));
    }
    if cfg!(windows) {
        return Some(var("APPDATA")?.join("Infinity").join(FILE));
    }
    let base = var("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).or_else(|| Some(var("HOME")?.join(".config")))?;
    Some(base.join("infinity").join(FILE))
}

/// The account for the Identity Provider at `identity` that is signed in for every game, in the file at `path`.
pub fn load_from(path: &Path, identity: &str) -> Lookup {
    look(path, |d| d.account(&store_key(identity)))
}

/// Who plays `game`.
pub fn load_for(path: &Path, identity: &str, game: &str) -> Lookup {
    look(path, |d| d.player(&store_key(identity), game))
}

/// The account that is signed in in `game` alone. None: whoever plays it is signed in for every game, or nobody is.
pub fn load_own(path: &Path, identity: &str, game: &str) -> Option<Account> {
    let k = store_key(identity);
    match look(path, |d| d.own_counts(&k, game).then(|| d.account_at(&own_at(&k, game)))?) {
        Lookup::SignedIn(a) => Some(a),
        _ => None,
    }
}

fn look(path: &Path, find: impl FnOnce(&Doc) -> Option<Account>) -> Lookup {
    match read_twice(path) {
        Ok(Some(t)) => parse(&t, find),
        Ok(None) => Lookup::SignedOut,
        Err(why) => Lookup::Unreadable(why),
    }
}

/// Another program replaces the file by a rename: one that cannot be read at this moment is tried once more.
fn read_twice(path: &Path) -> Result<Option<String>, String> {
    read(path).or_else(|_| {
        std::thread::sleep(TRY);
        read(path)
    })
}

/// The file's text; `None` when there is no file.
fn read(path: &Path) -> Result<Option<String>, String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() || meta.len() > MAX {
        return Err("the account file is not a plain file of the expected size".into());
    }
    // A PS5 has one user, and the drive a title keeps its data on may have no owners and modes.
    #[cfg(all(unix, not(target_vendor = "sie")))]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err("the account file can be read by other users of this computer".into());
        }
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let plain = unprotect(&bytes)?;
    String::from_utf8(plain).map(Some).map_err(|_| "the account file is damaged".into())
}

#[cfg(not(windows))]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(bytes.to_vec())
}

#[cfg(windows)]
#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}

#[cfg(windows)]
#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut core::ffi::c_void,
        prompt: *mut core::ffi::c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *mut core::ffi::c_void,
        prompt: *mut core::ffi::c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(p: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
}

#[cfg(windows)]
const ENTROPY: &[u8] = b"infinity/accounts/v1";
/// CRYPTPROTECT_UI_FORBIDDEN.
#[cfg(windows)]
const NO_UI: u32 = 1;

#[cfg(windows)]
fn blob(b: &[u8]) -> Blob {
    Blob { len: b.len() as u32, data: b.as_ptr() as *mut u8 }
}

/// Takes over a blob the system allocated: a copy of its bytes, the original wiped and freed.
#[cfg(windows)]
fn take(out: Blob) -> Vec<u8> {
    if out.data.is_null() {
        return Vec::new();
    }
    // SAFETY: a successful DPAPI call returned `len` bytes at `data`, owned by the caller and freed with LocalFree.
    unsafe {
        let s = std::slice::from_raw_parts_mut(out.data, out.len as usize);
        let v = s.to_vec();
        s.fill(0);
        LocalFree(out.data.cast());
        v
    }
}

#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::ptr::null_mut;
    let (input, entropy) = (blob(bytes), blob(ENTROPY));
    let mut out = Blob { len: 0, data: null_mut() };
    // SAFETY: both input blobs outlive the call and are only read; `out` is a valid place for the result.
    let ok = unsafe { CryptUnprotectData(&input, null_mut(), &entropy, null_mut(), null_mut(), NO_UI, &mut out) };
    if ok == 0 { Err("the account file belongs to another Windows user".into()) } else { Ok(take(out)) }
}

#[cfg(not(windows))]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(bytes.to_vec())
}

#[cfg(windows)]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::ptr::{null, null_mut};
    let (input, entropy) = (blob(bytes), blob(ENTROPY));
    let mut out = Blob { len: 0, data: null_mut() };
    // SAFETY: as in `unprotect`.
    let ok = unsafe { CryptProtectData(&input, null(), &entropy, null_mut(), null_mut(), NO_UI, &mut out) };
    if ok == 0 { Err("Windows could not protect the account file".into()) } else { Ok(take(out)) }
}

/// The store's key for an Identity Provider: FNV-1a 64 of its address, as 16 hex digits.
fn store_key(identity: &str) -> String {
    let h = canonical(identity)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("{h:016x}")
}

/// What the Identity Provider takes as a gamertag.
pub fn name_ok(n: &str) -> bool {
    (3..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Six digits, or a device key (`d.`, 8 hex digits, `.`, 32 hex digits).
fn secret_ok(s: &str) -> bool {
    let hex = |t: &str, n: usize| t.len() == n && t.bytes().all(|b| b.is_ascii_hexdigit());
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit()))
        || s.strip_prefix("d.").and_then(|r| r.split_once('.')).is_some_and(|(id, key)| hex(id, 8) && hex(key, 32))
}

/// The file's lines in their order, those this version does not know too.
struct Doc {
    version: u32,
    lines: Vec<(String, String)>,
}

impl Doc {
    fn parse(text: &str) -> Option<Doc> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split_once('='));
        let version = lines.next()??;
        let version = Some(version).filter(|v| v.0 == "v")?.1.trim().parse().ok().filter(|v| *v >= 1)?;
        let own = |(k, v): (&str, &str)| (k.to_string(), v.to_string());
        Some(Doc { version, lines: lines.map(|l| l.map(own)).collect::<Option<_>>()? })
    }

    fn get(&self, key: &str) -> &str {
        self.lines.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v)
    }

    /// An empty value: the line goes.
    fn set(&mut self, key: &str, value: &str) {
        match self.lines.iter().position(|(k, _)| k == key) {
            Some(at) if value.is_empty() => _ = self.lines.remove(at),
            Some(at) => self.lines[at].1 = value.into(),
            None if value.is_empty() => {}
            None => self.lines.push((key.into(), value.into())),
        }
    }

    fn text(&self) -> String {
        let lines = self.lines.iter().map(|(k, v)| format!("{k}={v}\n"));
        [format!("v={}\n", self.version)].into_iter().chain(lines).collect()
    }

    fn account_at(&self, at: &str) -> Option<Account> {
        let (name, secret) = (self.get(&format!("{at}.name")), self.get(&format!("{at}.pin")));
        (name_ok(name) && secret_ok(secret)).then(|| Account { name: name.into(), secret: Secret::new(secret) })
    }

    /// The one signed in for every game.
    fn account(&self, k: &str) -> Option<Account> {
        self.account_at(&format!("acct.{k}"))
    }

    /// Whether the game's own entry says who plays it. It does as long as the account for every game is the one it was made
    /// beside; made beside none, as long as no launcher signed anybody in or out since.
    fn own_counts(&self, k: &str, game: &str) -> bool {
        let of = |field: &str| self.get(&format!("{}.{field}", own_at(k, game)));
        let when = |at: &str| at.parse().unwrap_or(0u64);
        match self.account(k) {
            _ if of("beside").is_empty() => false,
            Some(a) => of("beside") == mark(Some(&a)),
            None => of("beside") == NOBODY && when(self.get(&format!("acct.{k}.updated"))) <= when(of("at")),
        }
    }
    fn player(&self, k: &str, game: &str) -> Option<Account> {
        if self.own_counts(k, game) { self.account_at(&own_at(k, game)) } else { self.account(k) }
    }

    /// Writes the game's own entry: this account, or nobody.
    fn set_own(&mut self, k: &str, game: &str, a: Option<&Account>, beside: &str) {
        let (at, now) = (own_at(k, game), unix());
        self.set(&format!("{at}.name"), a.map_or("", |a| &a.name));
        self.set(&format!("{at}.pin"), a.map_or("", |a| a.secret.expose()));
        self.set(&format!("{at}.beside"), beside);
        self.set(&format!("{at}.at"), if beside.is_empty() { "" } else { &now });
    }
}

/// [`mark`] where no account is signed in for every game.
const NOBODY: &str = "-";

/// Where a game's own entry is.
fn own_at(k: &str, game: &str) -> String {
    format!("game.{k}.{game}")
}

/// What a game's own entry remembers the account for every game by. Nothing in it is secret: a key's number, which stays
/// when the player is renamed, or the name.
pub(crate) fn mark(shared: Option<&Account>) -> String {
    let Some(a) = shared else { return NOBODY.into() };
    a.key_number().map_or_else(|| a.name.to_ascii_lowercase(), |n| format!("d.{}", n.to_ascii_lowercase()))
}

fn parse(text: &str, find: impl FnOnce(&Doc) -> Option<Account>) -> Lookup {
    match Doc::parse(text) {
        Some(d) => find(&d).map_or(Lookup::SignedOut, Lookup::SignedIn),
        None => Lookup::Unreadable("the account file is damaged".into()),
    }
}

/// The right to write the file, for as long as it lives.
struct Lock(PathBuf);

impl Lock {
    fn take(path: PathBuf) -> Result<Lock, String> {
        // 5 seconds: on a busy computer six programs one after the other took more than two.
        for _ in 0..100 {
            match File::options().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Lock(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(e.to_string()),
                Err(_) => {}
            }
            let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
            if age.is_some_and(|a| a > STALE) {
                let _ = std::fs::remove_file(&path);
            } else {
                std::thread::sleep(TRY);
            }
        }
        Err("another program is writing the account file".into())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Reads the file, lets `edit` change it (false: nothing to change), and writes it. One that cannot be read is never
/// written over: it may hold the player's other accounts.
fn change(path: &Path, edit: impl FnOnce(&mut Doc) -> bool) -> Result<(), String> {
    let wrong = |e: std::io::Error| e.to_string();
    let dir = path.parent().ok_or("no folder for the account file")?;
    if !dir.is_dir() {
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.recursive(true).create(dir).map_err(wrong)?;
    }
    let _lock = Lock::take(dir.join(LOCK))?;
    let mut doc = match read_twice(path)? {
        Some(text) => Doc::parse(&text).ok_or("the account file is damaged")?,
        None => Doc { version: VERSION, lines: Vec::new() },
    };
    if doc.version > VERSION {
        return Err("a newer Infinity keeps the accounts on this computer: update this game".into());
    }
    if !edit(&mut doc) {
        return Ok(());
    }
    // How another program sees that something changed.
    doc.set("rev", &(doc.get("rev").parse().unwrap_or(0u64) + 1).to_string());
    let text = doc.text();
    if text.len() as u64 > MAX / 2 {
        return Err("the account file is full".into());
    }
    let new = beside(path);
    let _ = std::fs::remove_file(&new);
    let mut open = File::options();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(&new).map_err(wrong)?;
    f.write_all(&protect(text.as_bytes())?).and_then(|()| f.sync_all()).map_err(wrong)?;
    drop(f);
    // A reader may have it open for a moment.
    let mut done = std::fs::rename(&new, path);
    for _ in 0..4 {
        if done.is_err() {
            std::thread::sleep(TRY);
            done = std::fs::rename(&new, path);
        }
    }
    done.map_err(|e| {
        let _ = std::fs::remove_file(&new);
        e.to_string()
    })
}

fn beside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    name.into()
}

fn unix() -> String {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).to_string()
}

/// Signs this account in for every game on this computer, as a launcher does. `discord`: its secret is not one the player
/// knows.
pub fn put(path: &Path, identity: &str, a: &Account, discord: bool) -> Result<(), String> {
    if !name_ok(&a.name) || !secret_ok(a.secret.expose()) {
        return Err("that is no account".into());
    }
    let (k, now) = (store_key(identity), unix());
    change(path, |d| {
        let was = d.account(&k);
        if was.as_ref() == Some(a) {
            return false;
        }
        let mut set = |field: &str, value: &str| d.set(&format!("acct.{k}.{field}"), value);
        set("origin", &base(identity));
        set("identity", "1");
        set("name", &a.name);
        set("pin", a.secret.expose());
        set("discord", if discord { "1" } else { "" });
        set("updated", &now);
        set("out", "");
        set("out_name", "");
        if was.is_none_or(|w| !w.name.eq_ignore_ascii_case(&a.name)) {
            // Somebody else accepted the privacy policy.
            set("consent", "");
            set("privacy", "");
        }
        true
    })
}

/// Signs this account in, in `game` alone.
pub fn put_for(path: &Path, identity: &str, game: &str, a: &Account) -> Result<(), String> {
    if !name_ok(&a.name) || !secret_ok(a.secret.expose()) {
        return Err("that is no account".into());
    }
    let k = store_key(identity);
    change(path, |d| {
        let new = d.player(&k, game).as_ref() != Some(a);
        if new {
            let beside = mark(d.account(&k).as_ref());
            d.set_own(&k, game, Some(a), &beside);
        }
        new
    })
}

/// Signs `name` out, in `game` alone. Not whoever else is signed in by now. The key they had there is not ended by this.
pub fn remove_for(path: &Path, identity: &str, game: &str, name: &str) -> Result<(), String> {
    let k = store_key(identity);
    change(path, |d| {
        let is = d.player(&k, game).is_some_and(|a| a.name.eq_ignore_ascii_case(name));
        if is {
            let beside = d.account(&k).map_or(String::new(), |a| mark(Some(&a)));
            d.set_own(&k, game, None, &beside);
        }
        is
    })
}

/// Forgets the game's own entry once a launcher had the last word, so that it never comes back.
pub fn settle(path: &Path, identity: &str, game: &str) -> Result<(), String> {
    let k = store_key(identity);
    change(path, |d| {
        let over = !d.own_counts(&k, game) && !d.get(&format!("{}.beside", own_at(&k, game))).is_empty();
        if over {
            d.set_own(&k, game, None, "");
        }
        over
    })
}

/// The account that plays `game` is called `name` now. Nothing changes when another is signed in by now.
pub fn renamed(path: &Path, identity: &str, game: &str, a: &Account, name: &str) -> Result<(), String> {
    if !name_ok(name) {
        return Err("that is no gamertag".into());
    }
    let (k, now) = (store_key(identity), unix());
    change(path, |d| {
        let own = d.own_counts(&k, game);
        let same = a.name != name && d.player(&k, game).as_ref() == Some(a);
        match (same, own) {
            (false, _) => {}
            (true, true) => d.set(&format!("{}.name", own_at(&k, game)), name),
            (true, false) => {
                let was = mark(Some(a));
                d.set(&format!("acct.{k}.name"), name);
                d.set(&format!("acct.{k}.updated"), &now);
                // It is the same player still, beside whom other games have entries of their own.
                let its = mark(d.account(&k).as_ref());
                let theirs = format!("game.{k}.");
                let beside =
                    |(at, v): &&mut (String, String)| at.starts_with(&theirs) && at.ends_with(".beside") && *v == was;
                d.lines.iter_mut().filter(beside).for_each(|(_, v)| v.clone_from(&its));
            }
        }
        same
    })
}

/// Signs `name` out, in every game on this computer, whoever plays one of them alone too. Not when somebody else is signed in
/// by now.
pub fn remove(path: &Path, identity: &str, name: &str) -> Result<(), String> {
    let (k, now) = (store_key(identity), unix());
    change(path, |d| {
        if !d.account(&k).is_some_and(|a| a.name.eq_ignore_ascii_case(name)) {
            return false;
        }
        for (field, value) in [
            ("name", ""),
            ("pin", ""),
            ("consent", ""),
            ("privacy", ""),
            ("discord", ""),
            ("updated", &now),
            ("out", &now),
            ("out_name", name),
        ] {
            d.set(&format!("acct.{k}.{field}"), value);
        }
        d.lines.retain(|(at, _)| !at.starts_with(&format!("game.{k}.")));
        true
    })
}

/// Writes a made-up account file into `dir`: for tests, and for infinity-dev.
#[cfg(any(test, feature = "dev"))]
pub fn write_test_store(dir: &Path, identity: &str, name: &str, pin: &str) {
    let _ = std::fs::remove_file(dir.join(FILE));
    let a = Account { name: name.into(), secret: Secret::new(pin) };
    put(&dir.join(FILE), identity, &a, false).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FIRST_IDENTITY, IDENTITY};

    #[test]
    fn the_key_is_fnv1a_of_the_address() {
        // FNV-1a 64 of the empty text is the offset itself; of "a", the published test vector.
        assert_eq!(store_key(""), "cbf29ce484222325");
        assert_eq!(store_key("a"), "af63dc4c8601ec8c");
        assert_eq!(store_key(IDENTITY), store_key(FIRST_IDENTITY));
        assert_ne!(store_key(IDENTITY), store_key("http://127.0.0.1:7999"));
    }

    #[test]
    fn accounts_are_read_by_identity_provider() {
        let k = store_key(IDENTITY);
        let other = "acct.0000000000000000.name=Bob\r\n";
        let t = format!("\u{feff}v=1\r\n# note\r\nrev=4\r\nacct.{k}.name=Ann_1\r\nacct.{k}.pin=123456\r\n{other}");
        let parse = |text: &str, identity: &str| parse(text, |d| d.account(&store_key(identity)));
        let Lookup::SignedIn(a) = parse(&t, FIRST_IDENTITY) else { panic!() };
        assert_eq!((a.name.as_str(), a.secret.expose()), ("Ann_1", "123456"));
        assert_eq!(format!("{a:?}"), "Account { name: \"Ann_1\", secret: Secret(..) }", "the secret is never printed");
        assert_eq!(parse(&t, "https://other.example"), Lookup::SignedOut);
        assert_eq!(parse(&format!("v=2\nacct.{k}.name=Ann\n"), IDENTITY), Lookup::SignedOut, "signed out: no pin");
        assert_eq!(parse(&format!("v=1\nacct.{k}.name=A b\nacct.{k}.pin=123456\n"), IDENTITY), Lookup::SignedOut);
        for bad in ["name=x\n", "", "v=0\n", "v=1\nsomething\n"] {
            assert!(matches!(parse(bad, IDENTITY), Lookup::Unreadable(_)), "{bad:?}");
        }
    }

    #[test]
    fn secrets_are_pins_or_device_keys() {
        assert!(secret_ok("000000") && secret_ok(&format!("d.{}.{}", "0a".repeat(4), "1b".repeat(16))));
        for bad in ["", "12345", "12345a", "d.12.34", "x.00000000.00000000000000000000000000000000"] {
            assert!(!secret_ok(bad), "{bad}");
        }
    }

    #[test]
    fn signing_in_and_out_leaves_everything_else_as_it_was() {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("more").join(FILE);
        let on = |name: &str, secret: &str| Account { name: name.into(), secret: Secret::new(secret) };
        let key = format!("d.{}.{}", "0a".repeat(4), "1b".repeat(16));
        put(&path, "https://other.example", &on("Zed", "654321"), false).unwrap();
        put(&path, IDENTITY, &on("Ann", "123456"), false).unwrap();
        let k = store_key(IDENTITY);
        change(&path, |d| {
            d.set("later.version", "a = b");
            d.set(&format!("acct.{k}.consent"), "1");
            true
        })
        .unwrap();
        // The same player with this computer's key: what they agreed to stays. Another player agreed to nothing.
        let text = || read(&path).unwrap().unwrap();
        put(&path, FIRST_IDENTITY, &on("ann", &key), true).unwrap();
        assert!(text().contains(&format!("acct.{k}.consent=1\n")) && text().contains(&format!("acct.{k}.discord=1\n")));
        put(&path, IDENTITY, &on("Bob", &key), true).unwrap();
        assert!(!text().contains("consent") && text().contains("rev=5\n"), "{}", text());
        put(&path, IDENTITY, &on("Bob", &key), true).unwrap();
        assert!(text().contains("rev=5\n"), "nothing changed, nothing written");
        assert_eq!(load_from(&path, IDENTITY), Lookup::SignedIn(on("Bob", &key)));
        // Bob's new gamertag changes nothing else, and comes too late once somebody else is signed in.
        change(&path, |d| {
            d.set(&format!("acct.{k}.consent"), "1");
            true
        })
        .unwrap();
        renamed(&path, IDENTITY, "a", &on("Bob", &key), "Rob").unwrap();
        assert_eq!(load_from(&path, IDENTITY), Lookup::SignedIn(on("Rob", &key)));
        assert!(text().contains(&format!("acct.{k}.consent=1\n")) && text().contains(&format!("acct.{k}.discord=1\n")));
        renamed(&path, IDENTITY, "a", &on("Bob", &key), "Robert").unwrap();
        assert_eq!(load_from(&path, IDENTITY), Lookup::SignedIn(on("Rob", &key)));
        assert!(renamed(&path, IDENTITY, "a", &on("Rob", &key), "not a name").is_err());
        renamed(&path, IDENTITY, "a", &on("Rob", &key), "Bob").unwrap();
        // Ann is not the one signed in any more.
        remove(&path, IDENTITY, "Ann").unwrap();
        assert_eq!(load_from(&path, IDENTITY), Lookup::SignedIn(on("Bob", &key)));
        remove(&path, IDENTITY, "bob").unwrap();
        assert_eq!(load_from(&path, IDENTITY), Lookup::SignedOut);
        assert!(
            !text().contains(&key) && text().contains("out_name=bob\n") && text().contains("later.version=a = b\n")
        );
        assert_eq!(load_from(&path, "https://other.example"), Lookup::SignedIn(on("Zed", "654321")));
        // What cannot be read, or a newer version wrote, is never written over.
        std::fs::write(&path, protect(b"v=2\nacct.new=1\n").unwrap()).unwrap();
        assert!(put(&path, IDENTITY, &on("Ann", "123456"), false).unwrap_err().contains("newer"));
        std::fs::write(&path, protect(b"rubbish").unwrap()).unwrap();
        assert!(put(&path, IDENTITY, &on("Ann", "123456"), false).is_err());
        assert_eq!(text(), "rubbish");
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A game's own sign-in is that game's, and stands until a launcher signs somebody else in for all of them, or signs out.
    #[test]
    fn a_game_has_a_sign_in_of_its_own() {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FILE);
        let key = |n: &str| format!("d.{}.{}", n.repeat(4), "1b".repeat(16));
        let on = |name: &str, n: &str| Account { name: name.into(), secret: Secret::new(key(n)) };
        let who = |game: &str| match load_for(&path, IDENTITY, game) {
            Lookup::SignedIn(a) => a.name,
            Lookup::SignedOut => "-".into(),
            Lookup::Unreadable(why) => why,
        };
        // No launcher: each game asks once.
        put_for(&path, IDENTITY, "a", &on("Ann", "0a")).unwrap();
        assert_eq!((who("a"), who("b"), load_from(&path, IDENTITY)), ("Ann".into(), "-".into(), Lookup::SignedOut));
        assert!(put_for(&path, IDENTITY, "a", &on("no name", "0a")).is_err());
        // A launcher signs Bob in: every game follows, and the older sign-in never comes back.
        put(&path, IDENTITY, &on("Bob", "0b"), true).unwrap();
        assert_eq!((who("a"), who("b")), ("Bob".into(), "Bob".into()));
        settle(&path, IDENTITY, "a").unwrap();
        settle(&path, IDENTITY, "a").unwrap();
        assert!(!read(&path).unwrap().unwrap().contains("game."), "forgotten");
        // Out of one game alone, whatever Bob is called; and in again there as somebody else.
        remove_for(&path, IDENTITY, "a", "Ann").unwrap();
        assert_eq!(who("a"), "Bob", "Ann is not the one who plays it");
        remove_for(&path, IDENTITY, "a", "bob").unwrap();
        renamed(&path, IDENTITY, "b", &on("Bob", "0b"), "Rob").unwrap();
        settle(&path, IDENTITY, "a").unwrap();
        assert_eq!((who("a"), who("b")), ("-".into(), "Rob".into()));
        put_for(&path, IDENTITY, "a", &on("Cid", "0c")).unwrap();
        renamed(&path, IDENTITY, "a", &on("Cid", "0c"), "Sid").unwrap();
        assert_eq!((who("a"), who("b")), ("Sid".into(), "Rob".into()));
        let own = |game: &str| load_own(&path, IDENTITY, game).map(|a| a.name);
        assert_eq!((own("a").as_deref(), own("b")), (Some("Sid"), None));
        // The launcher signs out: nobody is signed in in any game.
        remove(&path, IDENTITY, "Rob").unwrap();
        assert_eq!((who("a"), who("b")), ("-".into(), "-".into()));
        assert!(!read(&path).unwrap().unwrap().contains("game."));
        // In again in one alone, which goes by itself.
        put_for(&path, IDENTITY, "a", &on("Cid", "0c")).unwrap();
        assert_eq!((who("a"), who("b")), ("Cid".into(), "-".into()));
        remove_for(&path, IDENTITY, "a", "Cid").unwrap();
        assert!(who("a") == "-" && !read(&path).unwrap().unwrap().contains("game."));
        // A launcher that knows nothing of games' own entries signs in and out while the game doesn't run.
        put_for(&path, IDENTITY, "a", &on("Cid", "0c")).unwrap();
        let k = store_key(IDENTITY);
        change(&path, |d| {
            d.set(&format!("acct.{k}.updated"), &(unix().parse::<u64>().unwrap() + 5).to_string());
            true
        })
        .unwrap();
        assert_eq!(who("a"), "-");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An account signed in with a PIN is remembered by its name: a new gamertag is followed everywhere.
    #[test]
    fn a_rename_leaves_other_games_their_own() {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FILE);
        let on = |name: &str| Account { name: name.into(), secret: Secret::new("123456") };
        put(&path, IDENTITY, &on("Ann"), false).unwrap();
        put_for(&path, IDENTITY, "a", &on("Bob")).unwrap();
        remove_for(&path, IDENTITY, "b", "Ann").unwrap();
        renamed(&path, IDENTITY, "c", &on("Ann"), "Anna").unwrap();
        assert_eq!(load_for(&path, IDENTITY, "a"), Lookup::SignedIn(on("Bob")));
        assert_eq!(load_for(&path, IDENTITY, "b"), Lookup::SignedOut);
        assert_eq!(load_for(&path, IDENTITY, "c"), Lookup::SignedIn(on("Anna")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn many_programs_write_it_at_once() {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-many-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FILE);
        std::thread::scope(|s| {
            for n in 0..6 {
                let path = &path;
                s.spawn(move || {
                    let a = Account { name: format!("Ann-{n}"), secret: Secret::new("123456") };
                    put(path, &format!("https://{n}.example"), &a, false).unwrap();
                });
            }
        });
        for n in 0..6 {
            assert!(matches!(load_from(&path, &format!("https://{n}.example")), Lookup::SignedIn(_)), "{n}");
        }
        // A lock left behind by a program that ended is not waited for forever.
        let left = dir.join(LOCK);
        File::create(&left).unwrap().set_modified(SystemTime::now() - STALE * 2).unwrap();
        remove(&path, "https://1.example", "Ann-1").unwrap();
        assert!(!left.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_file_is_found_and_opened() {
        let dir = std::env::temp_dir().join(format!("infinity-sdk-store-{}", std::process::id()));
        assert_eq!(load_from(&dir.join(FILE), IDENTITY), Lookup::SignedOut, "no file");
        write_test_store(&dir, IDENTITY, "Ann", "123456");
        assert!(matches!(load_from(&dir.join(FILE), IDENTITY), Lookup::SignedIn(a) if a.name == "Ann"));
        #[cfg(windows)]
        {
            std::fs::write(dir.join(FILE), b"v=1\n").unwrap();
            assert!(matches!(load_from(&dir.join(FILE), IDENTITY), Lookup::Unreadable(_)), "not protected");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join(FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(matches!(load_from(&dir.join(FILE), IDENTITY), Lookup::Unreadable(_)), "others can read it");
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let only = |k: &'static str, v: &'static str| move |q: &str| (q == k).then(|| PathBuf::from(v));
        assert_eq!(path_from(&only(DIR_VAR, "x")), Some(Path::new("x").join(FILE)));
        assert_eq!(path_from(&|_| None), None);
    }
}
