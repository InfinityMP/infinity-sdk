// SPDX-License-Identifier: AGPL-3.0-or-later
//! The examples in C, compiled as the README says and run as programs of their own.

mod browser;

use infinity_dev::{Lists, Network, Ports, accounts};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const GAME: &str = "examplegame";

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("examples").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Where cargo puts the libraries it builds for a test.
fn libraries() -> PathBuf {
    let library = if cfg!(windows) { "infinity.dll" } else { "libinfinity.so" };
    libraries_of(&std::env::current_exe().unwrap(), library)
}

/// Beside the test; since cargo 1.101 each package has a folder of its own, `build/<package>/<hash>/out`, with one hash for each
/// set of features. The one that was built last is this test's.
fn libraries_of(test: &Path, library: &str) -> PathBuf {
    let beside = test.parent().unwrap();
    if beside.join(library).exists() {
        return beside.into();
    }
    let all = test.ancestors().find(|a| a.ends_with("build")).and_then(|b| b.join("infinity").read_dir().ok());
    let built = all.into_iter().flatten().filter_map(|f| {
        let out = f.ok()?.path().join("out");
        Some((out.join(library).metadata().ok()?.modified().ok()?, out))
    });
    built.max().unwrap_or_else(|| panic!("no {library} for {}", test.display())).1
}

#[test]
fn the_library_is_found_as_each_cargo_leaves_it() {
    let dir = folder("layouts");
    let put = |file: &str| {
        let file = dir.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        file
    };
    let test = put("old/deps/examples-1");
    put("old/deps/lib");
    assert_eq!(libraries_of(&test, "lib"), dir.join("old/deps"));
    let test = put("new/build/infinity-dev/1a/out/examples-1a");
    put("new/build/infinity/2b/out/lib");
    std::thread::sleep(Duration::from_millis(50));
    put("new/build/infinity/1c/out/lib");
    put("new/build/infinity/3d/out/another");
    assert_eq!(libraries_of(&test, "lib"), dir.join("new/build/infinity/1c/out"));
}

fn compile(sources: &[&str], with_infinity: bool, name: &str) -> PathBuf {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let dir = folder("programs");
    let target = if cfg!(windows) { "x86_64-pc-windows-msvc" } else { "x86_64-unknown-linux-gnu" };
    let mut build = cc::Build::new();
    build.cargo_metadata(false).host(target).target(target).opt_level(0).out_dir(&dir);
    build.std("c11").include(examples.join("../include")).warnings_into_errors(true).extra_warnings(true);
    let mut c = build.get_compiler().to_command();
    let out = dir.join(name).with_extension(std::env::consts::EXE_EXTENSION);
    c.args(sources.iter().map(|s| examples.join(s))).current_dir(folder(name));
    if cfg!(windows) {
        c.arg("ws2_32.lib");
        if with_infinity {
            c.arg(libraries().join("infinity.dll.lib"));
        }
        c.arg("/link").arg(format!("/OUT:{}", out.display()));
    } else {
        c.args(["-pedantic", "-o"]).arg(&out).arg("-ldl");
        if with_infinity {
            c.arg("-L").arg(libraries()).arg("-linfinity");
        }
    }
    let r = c.output().unwrap();
    let words = [r.stdout, r.stderr].concat();
    assert!(r.status.success(), "{sources:?}: {}", String::from_utf8_lossy(&words));
    out
}

struct Program {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
    what: String,
}

impl Program {
    fn start(program: &Path, arguments: &[&str], player: &str, network: &Network, accounts_in: &Path) -> Program {
        let path = std::env::join_paths(
            std::iter::once(libraries()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
        );
        let mut child = Command::new(program)
            .args(arguments)
            .current_dir(folder(player))
            .env("PATH", path.unwrap())
            .env("LD_LIBRARY_PATH", libraries())
            .env("INFINITY_ACCOUNTS_DIR", accounts(accounts_in, player))
            .env("INFINITY_IDENTITY", &network.identity)
            .env("INFINITY_BEHOLDER", &network.beholder)
            .env("INFINITY_RECORDS", &network.records)
            .env_remove("NETPLAY_PROVIDER")
            .env_remove("INFINITY_PLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (lines, out) = (Arc::<Mutex<Vec<String>>>::default(), child.stdout.take().unwrap());
        let to = lines.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                to.lock().unwrap().push(l);
            }
        });
        Program { child, lines, what: format!("{program:?} {arguments:?}") }
    }

    fn says(&self, what: &str) -> String {
        let start = Instant::now();
        loop {
            if let Some(l) = self.lines.lock().unwrap().iter().find(|l| l.contains(what)) {
                return l.clone();
            }
            if start.elapsed() > Duration::from_secs(25) {
                panic!("{} never said {what:?}: {:#?}", self.what, self.lines.lock().unwrap());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn ends(&mut self) {
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "{} does not end", self.what);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A network for one test, with an account for each of these players.
fn network(name: &str, lists: Lists) -> (&'static Network, PathBuf) {
    static RUN: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    let run = RUN.get_or_init(|| tokio::runtime::Runtime::new().unwrap());
    let (dir, players) = (folder(name), ["Ann", "Bob"].map(String::from));
    let n = run.block_on(Network::start(GAME, lists, &players, &dir, Ports::default())).unwrap();
    (Box::leak(Box::new(n)), dir)
}

#[test]
fn a_room_in_one_file() {
    let program = compile(&["room.c"], true, "room");
    let (n, at) = network("room", Lists::Rooms);
    let ann = Program::start(&program, &["host"], "Ann", n, &at);
    let code = ann.says("Code: ").rsplit(' ').next().unwrap().to_string();
    let bob = Program::start(&program, &["join", &code], "Bob", n, &at);
    ann.says("Bob is here");
    bob.says("player 1: hello");
    ann.says("player 2: hello");
}

#[test]
fn a_new_player_signs_in_from_the_game() {
    let program = compile(&["room.c"], true, "room-new");
    let (n, at) = network("new", Lists::Rooms);
    let _ = std::fs::remove_dir_all(accounts(&at, "Zoe"));
    let zoe = Program::start(&program, &["host"], "Zoe", n, &at);
    let says = zoe.says("Open http");
    let word = |n: usize| says.split(' ').nth(n).unwrap();
    browser::log_in(word(1), word(6), "Zoe");
    zoe.says("Code: ");
}

#[test]
fn a_server_and_its_players() {
    let (server, client) = (compile(&["server.c"], true, "server"), compile(&["client.c"], true, "client"));
    let (n, at) = network("servers", Lists::Servers);
    let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let address = format!("http://127.0.0.1:{port}");
    // The server has no player's account.
    let server = Program::start(&server, &[&port], "server", n, &at);
    server.says("Open at");
    let ann = Program::start(&client, &[&address], "Ann", n, &at);
    ann.says("In, as Ann");
    let bob = Program::start(&client, &[&address], "Bob", n, &at);
    ann.says("Bob: hello");
    bob.says("Bob: hello");
    server.says("Ann: hello");
    // Their game ends without a word.
    drop(bob);
    ann.says("Bob left");
    // What the server reported then is on the board when he comes back.
    let start = Instant::now();
    loop {
        let bob = Program::start(&client, &[&address], "Bob", n, &at);
        bob.says("Bob: hello");
        std::thread::sleep(Duration::from_millis(500));
        if bob.lines.lock().unwrap().iter().any(|l| l == "1. Bob, 1 said") {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{:#?}", bob.lines.lock().unwrap());
    }
}

#[test]
fn a_server_with_accounts_of_its_own() {
    let (server, client) = (compile(&["server.c"], true, "own-server"), compile(&["client.c"], true, "own-client"));
    let (n, at) = network("own", Lists::Servers);
    let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let address = format!("http://127.0.0.1:{port}");
    let server = Program::start(&server, &[&port, "own"], "keeper", n, &at);
    server.says("Open at");
    // Nobody by these names is known to Infinity.
    let play = |who: &str, more: &[&str]| Program::start(&client, &[&[address.as_str()], more].concat(), who, n, &at);
    let dora = play("guest", &["Dora", "123456", "new"]);
    dora.says("In, as Dora");
    play("other", &["Dora", "654321"]).says("Out: that pass is not good here");
    play("other", &["Nobody", "654321"]).says("Out: there is no account of that name");
    let ann = play("Ann", &[]);
    ann.says("Ann: hello");
    dora.says("Ann: hello");
}

#[test]
fn a_game_that_knows_only_netplay() {
    let program = compile(&["game.c", "game_netplay.c"], false, "game");
    let plugin =
        libraries().join(format!("{}infinity_netplay{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX));
    let (n, at) = network("game", Lists::Rooms);
    let mut ann = Program::start(&program, &["host", plugin.to_str().unwrap()], "Ann", n, &at);
    ann.says("is open");
    let mut bob = Program::start(&program, &["join", plugin.to_str().unwrap()], "Bob", n, &at);
    bob.ends();
    ann.ends();
    bob.says("welcome, Bob");
    ann.says("thanks, bye");
}
