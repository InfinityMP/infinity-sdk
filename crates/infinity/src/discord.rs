// SPDX-License-Identifier: MIT
//! What the player does, on their Discord: the program that runs on this computer is told, and nobody else. Infinity
//! hears nothing of it.
//!
//! [`Talk`] is the conversation, as pure logic: it is fed time and bytes, and says what to send. Around it is one thread,
//! which starts with the first thing there is to show.
//!
//! A frame is two numbers and a JSON text: what it is, and how long the text is.

use crate::line::random;
use crate::social::hex;
use crate::{Log, clean};
use serde_json::{Value, json};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Infinity's application at Discord, the one players sign in with. Its number is no secret.
pub const APPLICATION: &str = "1581658293745745922";
/// The game's picture as Infinity's site has it, for a game that names none; the site gives its own for an app it doesn't
/// know. Discord keeps what an address gave it, so there is another one each day.
fn image_of(app: &str, unix: u64) -> String {
    format!("https://infinitymp.dev/a/art/apps/{app}?v={}", unix / 86400)
}

/// How often the thread looks.
const LOOK: Duration = Duration::from_millis(500);
/// Discord takes five updates in 20 seconds.
const BETWEEN: Duration = Duration::from_secs(4);
/// How long an answer may take.
const ANSWER: Duration = Duration::from_secs(10);
/// When it is tried again: Discord isn't there, or it did not want us.
const RETRY: Duration = Duration::from_secs(15);
const REFUSED: Duration = Duration::from_secs(300);
/// The longest frame that is believed.
const FRAME: usize = 1 << 16;
/// The longest text, picture's address, button's label and address.
const TEXT: usize = 128;
const PICTURE: usize = 256;
const LABEL: usize = 32;
const LINK: usize = 512;

const HELLO: u32 = 0;
const SAY: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// What is shown. [`Activity::good`] makes it something that Discord takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    pub application: String,
    pub name: String,
    pub image: String,
    pub details: String,
    pub state: String,
    pub image_text: String,
    pub start: i64,
    pub end: i64,
    /// How many play together, and how many can.
    pub party: (u32, u32),
    /// What the list of members shows: the name, the state or the details.
    pub show: u32,
    /// Each with its address.
    pub buttons: Vec<(String, String)>,
}

/// A text as Discord takes it: 2 to 128 bytes, or none. For one wrong field it drops the whole update.
fn fit(text: &str, max: usize) -> String {
    let mut t = clean(&text.replace(char::is_control, " "), max);
    while t.len() > max {
        t.pop();
    }
    t.truncate(t.trim_end().len());
    if t.chars().count() == 1 {
        t.push('\u{200b}'); // a space at the end would be cut off
    }
    t
}

fn link(address: &str, max: usize) -> bool {
    address.len() <= max
        && address.strip_prefix("https://").is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
        && !address.contains(|c: char| c.is_whitespace() || c.is_control())
}

impl Activity {
    /// For this app. None: an address, a button, the application or a number is no good.
    pub fn good(mut self, app: &str) -> Option<Activity> {
        for t in [&mut self.name, &mut self.details, &mut self.state, &mut self.image_text] {
            *t = fit(t, TEXT);
        }
        if self.application.is_empty() {
            self.application = APPLICATION.into();
        }
        if self.image.is_empty() {
            let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            self.image = image_of(app, unix);
        }
        for (label, _) in &mut self.buttons {
            *label = fit(label, LABEL);
        }
        let number = |a: &str| (15..=20).contains(&a.len()) && a.bytes().all(|b| b.is_ascii_digit());
        let ok = number(&self.application)
            && link(&self.image, PICTURE)
            && self.show <= 2
            && [self.start, self.end].iter().all(|t| (0..1 << 40).contains(t))
            && self.buttons.len() <= 2
            && self.buttons.iter().all(|(label, to)| !label.is_empty() && link(to, LINK));
        ok.then_some(self)
    }

    fn json(&self, party: &str) -> Value {
        let mut a = json!({"type": 0, "status_display_type": self.show, "assets": {"large_image": self.image}});
        for (key, text) in [("name", &self.name), ("details", &self.details), ("state", &self.state)] {
            if !text.is_empty() {
                a[key] = json!(text);
            }
        }
        if !self.image_text.is_empty() {
            a["assets"]["large_text"] = json!(self.image_text);
        }
        for (key, when) in [("start", self.start), ("end", self.end)] {
            if when > 0 {
                a["timestamps"][key] = json!(when);
            }
        }
        let (now, most) = self.party;
        if now > 0 && most > 0 {
            a["party"] = json!({"id": party, "size": [now.min(most), most]});
        }
        if !self.buttons.is_empty() {
            a["buttons"] = self.buttons.iter().map(|(label, to)| json!({"label": label, "url": to})).collect();
        }
        a
    }
}

fn frame(what: u32, text: &str) -> Vec<u8> {
    [&what.to_le_bytes()[..], &(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
}

/// Why a conversation is over.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Discord went away, or does not answer.
    Gone,
    /// It said so itself, and why.
    Refused(String),
}

/// One conversation with Discord, from the first word on.
struct Talk {
    application: String,
    party: String,
    log: Log,
    /// Bytes of a frame that is not whole yet.
    part: Vec<u8>,
    /// It took our greeting.
    ready: bool,
    /// What it was told last.
    shown: Option<Activity>,
    told: Option<Instant>,
    /// It owes an answer since then. Until it is there nothing more is sent, so nothing piles up in front of a Discord
    /// that hangs.
    owes: Option<Instant>,
    count: u64,
}

impl Talk {
    /// And the greeting to send.
    fn new(application: &str, party: &str, log: &Log, now: Instant) -> (Talk, Vec<u8>) {
        let talk = Talk {
            application: application.into(),
            party: party.into(),
            log: log.clone(),
            part: Vec::new(),
            ready: false,
            shown: None,
            told: None,
            owes: Some(now),
            count: 0,
        };
        (talk, frame(HELLO, &json!({"v": 1, "client_id": application}).to_string()))
    }

    fn update(&mut self, what: Option<Activity>) -> Vec<u8> {
        self.count += 1;
        let activity = what.as_ref().map(|a| a.json(&self.party));
        self.shown = what;
        let args = json!({"pid": std::process::id(), "activity": activity});
        frame(SAY, &json!({"cmd": "SET_ACTIVITY", "args": args, "nonce": self.count.to_string()}).to_string())
    }

    /// What Discord said. Ok: what to answer.
    fn came(&mut self, bytes: &[u8]) -> Result<Vec<u8>, End> {
        self.part.extend_from_slice(bytes);
        let mut answer = Vec::new();
        while let Some((head, rest)) = self.part.split_at_checked(8) {
            let number = |n: usize| u32::from_le_bytes([head[n], head[n + 1], head[n + 2], head[n + 3]]);
            let (what, length) = (number(0), number(4) as usize);
            if length > FRAME {
                return Err(End::Gone);
            }
            let Some(text) = rest.get(..length) else { break };
            match what {
                SAY => {
                    // It says who the player is on Discord too, which is none of our business.
                    let said: Value = serde_json::from_slice(text).unwrap_or_default();
                    let event = said["evt"].as_str().unwrap_or_default();
                    if event == "READY" {
                        self.ready = true;
                    } else if event == "ERROR" {
                        self.log.line(&format!("discord: not shown: {}", words(&said["data"]["message"])));
                    }
                    self.owes = None;
                }
                CLOSE => {
                    let said: Value = serde_json::from_slice(text).unwrap_or_default();
                    return Err(End::Refused(words(&said["message"])));
                }
                PING => answer.extend(frame(PONG, &String::from_utf8_lossy(text))),
                _ => {}
            }
            self.part.drain(..8 + length);
        }
        Ok(answer)
    }

    /// What to send now, if anything.
    fn next(&mut self, want: Option<&Activity>, now: Instant) -> Result<Option<Vec<u8>>, End> {
        if let Some(since) = self.owes {
            return if now.duration_since(since) < ANSWER { Ok(None) } else { Err(End::Gone) };
        }
        let soon = self.told.is_some_and(|t| now.duration_since(t) < BETWEEN);
        if !self.ready || soon || want == self.shown.as_ref() {
            return Ok(None);
        }
        (self.told, self.owes) = (Some(now), Some(now));
        Ok(Some(self.update(want.cloned())))
    }

    /// The last words. Discord takes down what it shows when the line ends, too.
    fn goodbye(&mut self) -> Vec<u8> {
        if self.owes.is_some() {
            return Vec::new();
        }
        let mut all = if self.shown.is_some() { self.update(None) } else { Vec::new() };
        all.extend(frame(CLOSE, "{}"));
        all
    }
}

fn words(v: &Value) -> String {
    clean(v.as_str().unwrap_or("it does not say why"), 200)
}

/// The line to the Discord on this computer.
trait Line: Send {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// What is there already; it waits for nothing.
    fn read(&mut self) -> io::Result<Vec<u8>>;
}

type Connect = Box<dyn Fn() -> Option<Box<dyn Line>> + Send>;

#[cfg(windows)]
mod line {
    use super::*;
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CancelSynchronousIo(thread: *mut c_void) -> i32;
        fn PeekNamedPipe(
            pipe: *mut c_void,
            buffer: *mut c_void,
            size: u32,
            read: *mut u32,
            waits: *mut u32,
            left: *mut u32,
        ) -> i32;
    }

    /// Whoever has the pipe learns who we are, and can't act as us.
    const IDENTIFICATION: u32 = 1 << 16;

    impl Line for File {
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.write_all(bytes)
        }

        fn read(&mut self) -> io::Result<Vec<u8>> {
            let (none, mut waits) = (std::ptr::null_mut(), 0);
            // SAFETY: our own open pipe; only the count is asked for.
            if unsafe { PeekNamedPipe(self.as_raw_handle(), none, 0, none.cast(), &mut waits, none.cast()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut bytes = vec![0; (waits as usize).min(FRAME)];
            if !bytes.is_empty() {
                let n = Read::read(self, &mut bytes)?;
                bytes.truncate(n);
            }
            Ok(bytes)
        }
    }

    /// Ends a write that nobody takes: a pipe has no time limit of its own.
    pub fn unblock(thread: &JoinHandle<()>) {
        // SAFETY: a thread that nobody has joined yet, so its handle is open.
        unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
    }

    pub fn connect() -> Option<Box<dyn Line>> {
        at(r"\\.\pipe\discord-ipc-")
    }

    pub fn at(name: &str) -> Option<Box<dyn Line>> {
        let mut how = File::options();
        how.read(true).write(true).security_qos_flags(IDENTIFICATION);
        (0..10).find_map(|n| how.open(format!("{name}{n}")).ok()).map(|f| Box::new(f) as _)
    }
}

#[cfg(all(unix, not(target_vendor = "sie")))]
mod line {
    use super::*;
    use std::io::{ErrorKind, Read};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};

    impl Line for UnixStream {
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            // Not through Write, whose signal would end a game when Discord goes at that moment.
            let mut rest = bytes;
            while !rest.is_empty() {
                let (to, start) = (self.as_raw_fd(), rest.as_ptr().cast());
                // SAFETY: our own socket, and as many bytes as there are.
                let n = unsafe { libc::send(to, start, rest.len(), libc::MSG_NOSIGNAL) };
                match usize::try_from(n) {
                    Ok(n) => rest = &rest[n..],
                    Err(_) if io::Error::last_os_error().kind() == ErrorKind::Interrupted => {}
                    Err(_) => return Err(io::Error::last_os_error()),
                }
            }
            Ok(())
        }

        fn read(&mut self) -> io::Result<Vec<u8>> {
            let mut bytes = vec![0; FRAME];
            match Read::read(self, &mut bytes) {
                Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    bytes.truncate(n);
                    Ok(bytes)
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                    Ok(Vec::new())
                }
                Err(e) => Err(e),
            }
        }
    }

    pub fn connect() -> Option<Box<dyn Line>> {
        let set = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let folder = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].into_iter().find_map(set);
        at(&folder.unwrap_or_else(|| "/tmp".into()))
    }

    /// Discord itself, or in a Flatpak or a Snap.
    pub fn at(folder: &Path) -> Option<Box<dyn Line>> {
        let homes = ["", "app/com.discordapp.Discord", "snap.discord"];
        let open = |place: PathBuf| {
            let s = UnixStream::connect(place).ok()?;
            s.set_read_timeout(Some(Duration::from_millis(1))).ok()?;
            s.set_write_timeout(Some(Duration::from_secs(1))).ok()?;
            Some(s)
        };
        let all = homes.iter().flat_map(|h| (0..10).map(move |n| folder.join(h).join(format!("discord-ipc-{n}"))));
        all.into_iter().find_map(open).map(|s| Box::new(s) as _)
    }
}

/// A console has no Discord.
#[cfg(not(any(windows, all(unix, not(target_vendor = "sie")))))]
mod line {
    pub fn connect() -> Option<Box<dyn super::Line>> {
        None
    }
}

#[derive(Default)]
struct Wanted {
    activity: Option<Activity>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    stopped: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The thread, once there was something to show.
pub struct Discord {
    log: Log,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Discord {
    pub fn new(log: Log) -> Discord {
        Discord { log, shared: Arc::default(), thread: Mutex::default() }
    }

    /// Shows this from now on; None: nothing. A game may say it each frame.
    pub fn show(&self, what: Option<Activity>) {
        self.show_by(what, || Box::new(line::connect));
    }

    fn show_by(&self, what: Option<Activity>, connect: impl FnOnce() -> Connect) {
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if thread.is_none() && what.is_none() {
            return;
        }
        self.shared.lock().activity = what;
        if thread.is_none() {
            let (shared, log, connect) = (self.shared.clone(), self.log.clone(), connect());
            let run = move || run(&shared, &log, &connect);
            *thread = std::thread::Builder::new().name("infinity-discord".into()).spawn(run).ok();
        }
    }
}

impl Drop for Discord {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.stopped.notify_all();
        if let Some(t) = self.thread.get_mut().unwrap_or_else(|e| e.into_inner()).take() {
            #[cfg(windows)]
            for n in 0.. {
                if t.is_finished() {
                    break;
                }
                if n > 100 {
                    line::unblock(&t);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = t.join();
        }
    }
}

fn run(shared: &Shared, log: &Log, connect: &Connect) {
    // Discord shows a count only with a party's id, and puts players with the same one together. Which of them play
    // together on a server only the game knows, so each has one of their own, which tells nobody anything.
    let party = hex(&random::<16>());
    let mut open: Option<(Talk, Box<dyn Line>)> = None;
    let mut again = Instant::now();
    loop {
        let (want, stop) = {
            let w = shared.lock();
            (w.activity.clone(), w.stop)
        };
        if stop {
            if let Some((mut talk, mut line)) = open {
                let _ = line.send(&talk.goodbye());
            }
            return;
        }
        let now = Instant::now();
        if let Some(a) = &want {
            // Another application is another conversation.
            open = open.filter(|(talk, _)| talk.application == a.application);
            if open.is_none() && again <= now {
                again = now + RETRY;
                open = connect().and_then(|mut line| {
                    let (talk, hello) = Talk::new(&a.application, &party, log, now);
                    line.send(&hello).ok()?;
                    Some((talk, line))
                });
            }
        }
        if let Some((talk, line)) = &mut open
            && let Err(end) = turn(talk, line.as_mut(), want.as_ref(), log)
        {
            let wait = match end {
                End::Gone => RETRY,
                End::Refused(why) => {
                    log.line(&format!("discord: it ended the conversation: {why}"));
                    REFUSED
                }
            };
            (open, again) = (None, now + wait);
        }
        let w = shared.lock();
        if !w.stop {
            let _ = shared.stopped.wait_timeout(w, LOOK);
        }
    }
}

fn turn(talk: &mut Talk, line: &mut dyn Line, want: Option<&Activity>, log: &Log) -> Result<(), End> {
    let heard = line.read().map_err(|_| End::Gone)?;
    let before = talk.ready;
    let mut out = talk.came(&heard)?;
    if talk.ready && !before {
        log.line("discord: connected");
    }
    out.extend(talk.next(want, Instant::now())?.unwrap_or_default());
    if out.is_empty() { Ok(()) } else { line.send(&out).map_err(|_| End::Gone) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    const IMAGE: &str = "https://example.net/a.png";

    fn activity(details: &str) -> Activity {
        Activity { name: "A game".into(), details: details.into(), image: IMAGE.into(), ..Activity::default() }
            .good("a")
            .unwrap()
    }

    /// The frames in there.
    fn frames(mut bytes: &[u8]) -> Vec<(u32, Value)> {
        let mut all = Vec::new();
        while !bytes.is_empty() {
            let number = |n: usize| u32::from_le_bytes(bytes[n..n + 4].try_into().unwrap());
            let end = 8 + number(4) as usize;
            all.push((number(0), serde_json::from_slice(&bytes[8..end]).unwrap()));
            bytes = &bytes[end..];
        }
        all
    }

    fn said(v: Value) -> Vec<u8> {
        frame(SAY, &v.to_string())
    }

    fn ready(now: Instant) -> Talk {
        let (mut talk, hello) = Talk::new(APPLICATION, "party", &Log::default(), now);
        assert_eq!(frames(&hello), [(HELLO, json!({"v": 1, "client_id": APPLICATION}))]);
        assert_eq!(talk.next(Some(&activity("x")), now), Ok(None), "nothing before it is ready");
        assert_eq!(talk.came(&said(json!({"cmd": "DISPATCH", "evt": "READY", "data": {}}))), Ok(vec![]));
        talk
    }

    #[test]
    fn texts_are_as_discord_takes_them() {
        assert_eq!(fit("", TEXT), "");
        assert_eq!(fit(" \n ", TEXT), "");
        assert_eq!(fit("x", TEXT), "x\u{200b}", "one alone is too short");
        assert_eq!(fit(" In a\nrace ", TEXT), "In a race");
        assert_eq!(fit(&"a".repeat(200), TEXT).len(), 128);
        let euros = fit(&"\u{20ac}".repeat(100), TEXT);
        assert_eq!((euros.len(), euros.chars().count()), (126, 42), "cut between characters");
    }

    #[test]
    fn what_discord_would_drop_is_refused_here() {
        let good = |change: fn(&mut Activity)| {
            let mut a = Activity::default();
            change(&mut a);
            a.good("examplegame")
        };
        let usual = good(|_| ()).unwrap();
        assert_eq!(usual.application, APPLICATION);
        assert!(usual.image.starts_with("https://infinitymp.dev/a/art/apps/examplegame?v="));
        assert_eq!(image_of("a", 86400 * 7 - 1), "https://infinitymp.dev/a/art/apps/a?v=6");
        assert!(good(|a| a.buttons = vec![("Get it".into(), "https://example.net".into())]).is_some());
        for (n, bad) in [
            good(|a| a.application = "infinity".into()),
            good(|a| a.image = "http://example.net/a.png".into()),
            good(|a| a.image = "https://".into()),
            good(|a| a.image = format!("https://example.net/{}", "a".repeat(256))),
            good(|a| a.show = 3),
            good(|a| a.start = -1),
            good(|a| a.end = 1 << 40),
            good(|a| a.buttons = vec![(String::new(), "https://example.net".into())]),
            good(|a| a.buttons = vec![("Get it".into(), "example.net".into())]),
        ]
        .iter()
        .enumerate()
        {
            assert!(bad.is_none(), "{n}");
        }
    }

    #[test]
    fn only_what_there_is_goes_in() {
        assert_eq!(
            activity("").json("party"),
            json!({"type": 0, "status_display_type": 0, "name": "A game", "assets": {"large_image": IMAGE}})
        );
        let a = Activity {
            state: "Online".into(),
            image_text: "A place".into(),
            start: 5,
            end: 9,
            party: (30, 24),
            show: 2,
            buttons: vec![("Get it".into(), "https://example.net".into())],
            ..activity("In a \"race\"")
        };
        assert_eq!(
            a.json("party"),
            json!({"type": 0, "status_display_type": 2, "name": "A game", "details": "In a \"race\"", "state": "Online",
                "timestamps": {"start": 5, "end": 9}, "assets": {"large_image": IMAGE, "large_text": "A place"},
                "party": {"id": "party", "size": [24, 24]},
                "buttons": [{"label": "Get it", "url": "https://example.net"}]})
        );
    }

    #[test]
    fn it_hears_of_news_only_and_not_too_often() {
        let mut now = Instant::now();
        let mut talk = ready(now);
        let (one, two) = (activity("one"), activity("two"));
        let sent = frames(&talk.next(Some(&one), now).unwrap().unwrap());
        assert_eq!((sent[0].0, &sent[0].1["cmd"]), (SAY, &json!("SET_ACTIVITY")));
        assert_eq!(sent[0].1["args"]["activity"]["details"], "one");
        assert_eq!(sent[0].1["args"]["pid"], std::process::id());
        now += BETWEEN;
        assert_eq!(talk.next(Some(&two), now), Ok(None), "it did not answer yet");
        talk.came(&said(json!({"cmd": "SET_ACTIVITY", "evt": null}))).unwrap();
        assert_eq!(talk.next(Some(&one), now), Ok(None), "nothing new");
        assert!(talk.next(Some(&two), now).unwrap().is_some());
        talk.came(&said(json!({"cmd": "SET_ACTIVITY", "evt": "ERROR", "data": {"message": "no"}}))).unwrap();
        now += BETWEEN - Duration::from_millis(1);
        assert_eq!(talk.next(None, now), Ok(None), "too soon");
        now += Duration::from_millis(1);
        let gone = frames(&talk.next(None, now).unwrap().unwrap());
        assert_eq!(gone[0].1["args"]["activity"], Value::Null, "nothing takes it down");
        now += ANSWER;
        assert_eq!(talk.next(None, now), Err(End::Gone), "it hangs");
        assert!(talk.goodbye().is_empty(), "and nothing is said to it then");
    }

    #[test]
    fn frames_come_in_parts_and_together() {
        let now = Instant::now();
        let mut talk = ready(now);
        talk.next(Some(&activity("one")), now).unwrap().unwrap();
        let all = [said(json!({"evt": null})), frame(PING, "{\"n\":1}")].concat();
        assert_eq!(talk.came(&all[..5]), Ok(vec![]));
        assert_eq!(talk.came(&all[5..all.len() - 1]), Ok(vec![]));
        assert_eq!(frames(&talk.came(&all[all.len() - 1..]).unwrap()), [(PONG, json!({"n": 1}))]);
        let bye = frames(&talk.goodbye());
        assert_eq!((bye.len(), &bye[0].1["args"]["activity"], bye[1].0), (2, &Value::Null, CLOSE));
        assert_eq!(
            talk.came(&frame(CLOSE, "{\"code\":4000,\"message\":\"Invalid Client ID\"}")),
            Err(End::Refused("Invalid Client ID".into()))
        );
        let mut talk = ready(now);
        assert_eq!(talk.came(&[1, 0, 0, 0, 0, 0, 0, 9]), Err(End::Gone), "no such frame");
    }

    /// A Discord that is made up: what it hears, and what it says to that.
    struct Made(Sender<Vec<u8>>, Vec<u8>);

    impl Line for Made {
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            for (what, _) in frames(bytes) {
                let event = if what == HELLO { json!("READY") } else { Value::Null };
                self.1.extend(said(json!({"evt": event})));
            }
            let _ = self.0.send(bytes.to_vec());
            Ok(())
        }

        fn read(&mut self) -> io::Result<Vec<u8>> {
            Ok(std::mem::take(&mut self.1))
        }
    }

    fn heard(from: &Receiver<Vec<u8>>) -> Vec<(u32, Value)> {
        frames(&from.recv_timeout(Duration::from_secs(5)).unwrap())
    }

    #[test]
    fn the_thread_shows_it_and_takes_it_down() {
        let (to, from) = channel();
        let made = || -> Connect { Box::new(move || Some(Box::new(Made(to.clone(), Vec::new())))) };
        let d = Discord::new(Log::default());
        d.show(None);
        assert!(d.thread.lock().unwrap().is_none(), "nothing to show, and no thread");
        d.show_by(Some(activity("one")), made);
        assert_eq!(heard(&from)[0].0, HELLO);
        assert_eq!(heard(&from)[0].1["args"]["activity"]["details"], "one");
        std::thread::sleep(LOOK * 4);
        drop(d);
        let last = heard(&from);
        assert_eq!((last.len(), &last[0].1["args"]["activity"], last[1].0), (2, &Value::Null, CLOSE));
    }

    /// Discord's end of a pipe, as Windows has it.
    #[cfg(windows)]
    mod pipe {
        use std::ffi::{c_char, c_void};
        use std::fs::File;
        use std::os::windows::io::FromRawHandle;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateNamedPipeA(
                name: *const c_char,
                open: u32,
                mode: u32,
                most: u32,
                out: u32,
                into: u32,
                wait: u32,
                security: *const c_void,
            ) -> *mut c_void;
        }

        pub fn make(name: &str, buffer: u32) -> File {
            let name = std::ffi::CString::new(name).unwrap();
            // SAFETY: a new pipe for both ways, of bytes, which waits; and its handle is nobody else's.
            unsafe {
                let h = CreateNamedPipeA(name.as_ptr(), 3, 0, 1, buffer, buffer, 0, std::ptr::null());
                assert!(h as isize != -1, "{}", std::io::Error::last_os_error());
                File::from_raw_handle(h)
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn discord_is_found_behind_its_pipe() {
        use std::io::{Read, Write};
        let name = format!(r"\\.\pipe\infinity-sdk-discord-{}-", std::process::id());
        assert!(line::at(&name).is_none());
        let mut there = pipe::make(&format!("{name}3"), 4096);
        let mut line = line::at(&name).unwrap();
        assert_eq!(line.read().unwrap(), b"", "nothing there yet, and it does not wait");
        line.send(b"hello").unwrap();
        there.write_all(b"yes").unwrap();
        let mut got = [0; 5];
        there.read_exact(&mut got).unwrap();
        assert_eq!((&got, line.read().unwrap()), (b"hello", b"yes".to_vec()));
        drop(there);
        assert!(line.read().is_err(), "gone");
    }

    /// Somebody has the pipe and never reads it: the greeting waits for ever, and the game still closes.
    #[cfg(windows)]
    #[test]
    fn a_pipe_that_takes_nothing_holds_no_game() {
        let name = format!(r"\\.\pipe\infinity-sdk-stuck-{}-", std::process::id());
        let there = pipe::make(&format!("{name}0"), 0);
        let d = Discord::new(Log::default());
        d.show_by(Some(activity("one")), || Box::new(move || line::at(&name)));
        std::thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        drop(d);
        let took = start.elapsed();
        assert!((400..3000).contains(&took.as_millis()), "it did wait, and not for long: {took:?}");
        drop(there);
    }

    #[cfg(unix)]
    #[test]
    fn discord_is_found_in_a_flatpak_too() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("infinity-sdk-discord-{}", std::process::id()));
        let home = dir.join("app/com.discordapp.Discord");
        std::fs::create_dir_all(&home).unwrap();
        assert!(line::at(&dir).is_none());
        let there = std::os::unix::net::UnixListener::bind(home.join("discord-ipc-3")).unwrap();
        let mut line = line::at(&dir).unwrap();
        let (mut s, _) = there.accept().unwrap();
        assert_eq!(line.read().unwrap(), b"", "nothing there yet, and it does not wait");
        line.send(b"hello").unwrap();
        s.write_all(b"yes").unwrap();
        let mut got = [0; 5];
        s.read_exact(&mut got).unwrap();
        assert_eq!((&got, line.read().unwrap()), (b"hello", b"yes".to_vec()));
        drop(s);
        assert!(line.read().is_err(), "gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
