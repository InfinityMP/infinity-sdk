// SPDX-License-Identifier: AGPL-3.0-or-later
//! `infinity-dev`: see the help below.

use infinity::run::{Infinity, Settings};
use infinity::token::Got;
use infinity_dev::{ATTRIBUTION, Lists, Network, PLAYERS, Ports, accounts, answers};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

const HELP: &str = "\
A whole Infinity on this computer, for testing a game with nobody else and no account.

  infinity-dev network <game> [player ...]
      Starts it for the game with this id, until Ctrl-C. The players are Ann, Bob, Cid and Dan, or those you name.
      Type ban <player>, unban <player> or friends <player> <player> there, to see what your game does.

  infinity-dev servers <game> [player ...]
      The same, for a game that lists servers and not its players' rooms.

  infinity-dev play <player> <program> [argument ...]
      Starts a program as one of the players. Nothing in the program changes: it is signed in to this network.
      Set INFINITY_FORCE_RELAY=1 to try it through the relay.
      As the player new, nobody is signed in: try your sign-in. A page stands in for Discord.

  infinity-dev pass <player> <server's address>
      Prints a pass, for trying a server that has no game yet. The address is the server's own, exactly.

Try it with the SDK's example, in three windows:
  infinity-dev network examplegame
  infinity-dev play Ann room host
  infinity-dev play Bob room join <the code it shows>
";

/// The one who is not signed in yet.
const NOBODY: &str = "new";

/// The players' account files, for `play` to find.
fn folder() -> PathBuf {
    std::env::temp_dir().join("infinity-dev")
}

/// What is typed into the network's window.
fn listen_to_keys(n: Network) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            let done = match line.trim().split_once(' ') {
                Some(("ban", who)) => n.ban(who.trim(), true),
                Some(("unban", who)) => n.ban(who.trim(), false),
                Some(("friends", two)) => two.trim().split_once(' ').is_some_and(|(a, b)| n.befriend(a, b.trim())),
                _ => false,
            };
            println!(
                "{}",
                if done { "done" } else { "no: ban <player>, unban <player>, or friends <player> <player>" }
            );
        }
    });
}

fn network(game: &str, lists: Lists, players: Vec<String>) -> Result<(), String> {
    let players = if players.is_empty() { PLAYERS.map(String::from).to_vec() } else { players };
    if answers(Ports::USUAL.identity).is_some() {
        return Err("it is running already".into());
    }
    let run = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    run.block_on(async {
        let n = Network::start(game, lists, &players, &folder(), Ports::USUAL).await?;
        println!("Infinity on this computer, for {game}.\n  players   {}", players.join(", "));
        println!("  identity  {}\n  beholder  {}\n\n{ATTRIBUTION}\n\nCtrl-C stops it.", n.identity, n.beholder);
        listen_to_keys(n);
        tokio::signal::ctrl_c().await.map_err(|e| e.to_string())
    })?;
    // Only what was made here.
    for p in players.iter().map(String::as_str).chain([NOBODY]) {
        let _ = std::fs::remove_dir_all(accounts(&folder(), p));
    }
    let _ = std::fs::remove_dir(folder());
    Ok(())
}

/// Where the network is, and this player's account file.
fn running(player: &str) -> Result<(String, String, PathBuf), String> {
    let (Some(identity), Some(beholder)) = (answers(Ports::USUAL.identity), answers(Ports::USUAL.beholder)) else {
        return Err("start the network first: infinity-dev network <game>".into());
    };
    let dir = accounts(&folder(), player);
    if player.eq_ignore_ascii_case(NOBODY) {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    if dir.is_dir() { Ok((identity, beholder, dir)) } else { Err(format!("there is no player {player}")) }
}

fn pass(player: &str, server: &str) -> Result<(), String> {
    let (identity, beholder, dir) = running(player)?;
    let s = Settings {
        game: "pass".into(),
        version: "1".into(),
        folder: dir.clone(),
        identity,
        beholder,
        accounts: Some(dir),
        ..Settings::default()
    };
    let inf = Infinity::open(s).ok_or("it cannot be opened")?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if !inf.looked() {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        match inf.with(|r, now| r.server_pass(server.trim_end_matches('/'), now)) {
            Got::Pass(p) => {
                println!("{p}");
                return Ok(());
            }
            Got::Failed(_, why) => return Err(why),
            Got::Wait => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    Err("no pass came".into())
}

fn play(player: &str, program: &str, arguments: &[String]) -> Result<ExitCode, String> {
    let (identity, beholder, dir) = running(player)?;
    let status = Command::new(program)
        .args(arguments)
        .env("INFINITY_ACCOUNTS_DIR", dir)
        .env("INFINITY_IDENTITY", identity)
        .env("INFINITY_BEHOLDER", beholder)
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    Ok(ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8))
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let word = |n: usize| a.get(n).map(String::as_str);
    let r = match (word(0), word(1), word(2)) {
        (Some(what @ ("network" | "servers")), Some(game), _) => {
            let lists = if what == "network" { Lists::Rooms } else { Lists::Servers };
            network(game, lists, a[2..].to_vec()).map(|()| ExitCode::SUCCESS)
        }
        (Some("play"), Some(player), Some(program)) => play(player, program, &a[3..]),
        (Some("pass"), Some(player), Some(server)) => pass(player, server).map(|()| ExitCode::SUCCESS),
        _ => {
            println!("{HELP}\n{ATTRIBUTION}");
            return if a.is_empty() || word(0) == Some("--help") { ExitCode::SUCCESS } else { ExitCode::from(2) };
        }
    };
    r.unwrap_or_else(|e| {
        eprintln!("infinity-dev: {e}");
        ExitCode::FAILURE
    })
}
