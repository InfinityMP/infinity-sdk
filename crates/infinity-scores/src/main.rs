// SPDX-License-Identifier: AGPL-3.0-or-later
//! `infinity-scores`: see the help below.

use infinity::server::{Config, Server};
use infinity_scores::boards::Boards;
use infinity_scores::http::Service;
use infinity_scores::store::Store;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "\
A records server for one game: its leaderboards, and its players' places on them.

  infinity-scores serve <boards.toml> <folder> <public address> [ip:port]
      Runs the service. The folder holds its database and key. The public address is the one on the page of the game's
      app, and players' passes are made out to it. A TLS proxy leads it to ip:port (127.0.0.1:7320 unless you say
      otherwise).

  infinity-scores check <boards.toml>             Says whether the boards can be read.
  infinity-scores export <account> <folder>       Everything kept of a player, as JSON.
  infinity-scores delete <account> <folder>       Forgets a player.
  infinity-scores backup <new file> <folder>      A copy of the database, also while the service runs.
";

fn boards(file: &str) -> Result<Boards, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    Boards::read(&text).map_err(|e| format!("{file}: {e}"))
}

fn store(folder: &str) -> Result<Store, String> {
    let file = Path::new(folder).join("scores.db");
    Store::open(&file).map_err(|e| format!("{}: {e}", file.display()))
}

fn known(folder: &str) -> Result<Store, String> {
    if Path::new(folder).join("scores.db").is_file() { store(folder) } else { Err(format!("nothing is in {folder}")) }
}

fn export(id: &str, folder: &str) -> Result<(), String> {
    let all = known(folder)?.export(id).map_err(|e| e.to_string())?.ok_or("no such player")?;
    println!("{all:#}");
    Ok(())
}

fn delete(id: &str, folder: &str) -> Result<(), String> {
    match known(folder)?.delete(id) {
        Ok(true) => println!("forgotten"),
        Ok(false) => return Err("no such player".into()),
        Err(e) => return Err(e.to_string()),
    }
    Ok(())
}

fn serve(file: &str, folder: &str, address: &str, bind: &str) -> Result<(), String> {
    let set = |name: &str, usual: &str| std::env::var(name).unwrap_or_else(|_| usual.into());
    let (boards, store) = (boards(file)?, store(folder)?);
    for b in boards.all.iter().filter(|b| b.servers.iter().any(|s| s == "*")) {
        println!("board {}: any server may report here, under any gamertag. That is for trying", b.id);
    }
    let identity = set("INFINITY_IDENTITY", infinity::IDENTITY);
    let (gone, friends) = (infinity_scores::gone::identity(&identity), infinity_scores::friends::identity(&identity));
    // The service knows its players as any game's server does.
    let players = Server::open(Config {
        game: boards.game.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        address: address.trim_end_matches('/').into(),
        key_file: PathBuf::from(folder).join("scores.key"),
        identity,
        beholder: set("INFINITY_BEHOLDER", infinity::BEHOLDER),
        records: address.trim_end_matches('/').into(),
        log: infinity::Log::new(|line| println!("{line}")),
        ..Config::default()
    })?;
    let service = Service::new(boards, store, address, Box::new(move |pass| players.check(pass)), friends);
    let game = service.game().to_string();
    let run = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    run.block_on(async {
        let l = tokio::net::TcpListener::bind(bind).await.map_err(|e| format!("{bind}: {e}"))?;
        println!("records of {game}, {address}, on http://{bind}");
        tokio::spawn(service.clone().decide());
        tokio::spawn(service.clone().forget(gone));
        let app = service.router().into_make_service_with_connect_info::<std::net::SocketAddr>();
        axum::serve(l, app).with_graceful_shutdown(stopped()).await.map_err(|e| e.to_string())
    })
}

async fn stopped() {
    #[cfg(unix)]
    if let Ok(mut end) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = end.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    let r = match a[..] {
        ["serve", file, folder, address] => serve(file, folder, address, "127.0.0.1:7320"),
        ["serve", file, folder, address, bind] => serve(file, folder, address, bind),
        ["check", file] => boards(file).map(|_| println!("the boards are good")),
        ["export", id, folder] => export(id, folder),
        ["delete", id, folder] => delete(id, folder),
        ["backup", to, _] if Path::new(to).exists() => Err(format!("{to} is there already")),
        ["backup", to, folder] => known(folder).and_then(|s| s.backup(Path::new(to)).map_err(|e| e.to_string())),
        _ => {
            print!("{HELP}");
            return if a.is_empty() || a == ["--help"] { ExitCode::SUCCESS } else { ExitCode::from(2) };
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("infinity-scores: {e}");
            ExitCode::FAILURE
        }
    }
}
