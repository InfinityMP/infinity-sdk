// SPDX-License-Identifier: AGPL-3.0-or-later
//! A whole Infinity on this computer: the network's own Identity service, Beholder and relay, a records server, and made-up
//! players who are signed in already, and a stand-in for Discord to sign in with. Everything listens on this computer
//! alone, is kept in memory, and is gone when it stops.

mod discord;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Router, middleware};
use beholder_core::http::{AppState, Relay};
use ed25519_dalek::SigningKey;
use identity::http::{Accounts, NoSeats};
use identity::provider::Provider;
use identity::registry::Registry;
use identity::token::Issuer;
use infinity_scores::{boards::Boards, http::Service, store::Store};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, UdpSocket};

/// What a work built on the network's servers shows.
pub const ATTRIBUTION: &str =
    "Built on Infinity's Identity and Beholder, by anarqz: https://github.com/InfinityMP";

/// The players there are, unless others are asked for.
pub const PLAYERS: [&str; 4] = ["Ann", "Bob", "Cid", "Dan"];
/// Every made-up player's PIN. It is worth nothing anywhere else.
pub const PIN: &str = "246810";

/// Where it listens. 0: wherever there is room.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ports {
    pub identity: u16,
    pub beholder: u16,
    pub relay: u16,
    pub records: u16,
}

impl Ports {
    /// The usual ones, so that `infinity-dev play` finds the network without being told.
    pub const USUAL: Ports = Ports { identity: 7461, beholder: 7462, relay: 7463, records: 7464 };
}

/// The leaderboards there are, unless the game has a file with its own: one of each kind. `GAME` is the game's id.
const BOARDS: &str = r#"
game = "GAME"

[[board]]           # the players of a room report who won
id = "wins"
title = "Wins"
word = "players"
keep = "sum"
periods = ["ever", "month", "week"]

[[board]]           # the game's server reports, whichever it is
id = "ranked"
title = "Ranked"
word = "server"
keep = "sum"
servers = ["*"]

[[board]]           # a player's own best, alone
id = "best"
title = "Best"
word = "player"
"#;

/// What the game lists: its players' rooms, or its servers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lists {
    Rooms,
    Servers,
}

pub struct Network {
    pub identity: String,
    pub beholder: String,
    /// The game's records server.
    pub records: String,
    folder: PathBuf,
    accounts: Accounts,
    boards: Arc<Service>,
    run: tokio::runtime::Handle,
    _ports: std::net::UdpSocket,
}

/// Where a player's account file is, in the network's folder.
pub fn accounts(folder: &Path, player: &str) -> PathBuf {
    folder.join(player.to_ascii_lowercase())
}

fn err(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Where the records server keeps its key.
pub fn records_folder(folder: &Path) -> PathBuf {
    folder.join("records")
}

/// FNV-1a 64.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

fn key() -> [u8; 32] {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).expect("the system gives random numbers");
    seed
}

async fn listen(port: u16) -> Result<(TcpListener, String), String> {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.map_err(err(&format!("port {port}")))?;
    let at = format!("http://{}", l.local_addr().map_err(err("the port"))?);
    Ok((l, at))
}

fn serve(l: TcpListener, app: Router) {
    tokio::spawn(async move { axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>()).await });
}

/// In the network the list names the records server of a game whose app is public, from the app's page. There are no apps
/// here: it names ours.
fn tell_records(list: Router, records: &str) -> Router {
    let records = records.to_string();
    list.layer(middleware::from_fn(move |r: Request, next: Next| {
        let (records, listings) = (records.clone(), r.uri().path().ends_with("/listings"));
        async move {
            let answer = next.run(r).await;
            if !listings || !answer.status().is_success() {
                return answer;
            }
            let (mut head, body) = answer.into_parts();
            let Ok(body) = axum::body::to_bytes(body, 1 << 20).await else {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            };
            let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&body) else {
                return Response::from_parts(head, body.into());
            };
            v["records"] = records.into();
            head.headers.remove(axum::http::header::CONTENT_LENGTH);
            Response::from_parts(head, v.to_string().into())
        }
    }))
}

/// Two neighbouring ports for each relay session: a stretch that is free, and a socket just before it, which keeps
/// other networks away for as long as it is there.
fn session_ports() -> Result<((u16, u16), std::net::UdpSocket), String> {
    let bind = |p: u16| std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, p));
    let take = |at: u16| bind(at).ok().filter(|_| (at + 1..at + 17).all(|p| bind(p).is_ok()));
    // Somebody else may have thousands in a row: WSL, for one, keeps a block of them for Linux. And Linux gives any program
    // that asks for no port in particular one from 32768 on, so those come last.
    [29_000, 20_000, 47_000, 38_000]
        .iter()
        .flat_map(|from| (0..40).map(move |n| from + n * 17))
        .find_map(|at| take(at).map(|held| ((at + 1, at + 16), held)))
        .ok_or_else(|| "no free ports for the relay".into())
}

impl Network {
    /// Starts it for the game with this id. It has no apps: the game may come with its id, or with any App ID of that id.
    /// The players' account files go into `folder`, one folder for each.
    pub async fn start(
        game: &str,
        lists: Lists,
        players: &[String],
        folder: &Path,
        ports: Ports,
    ) -> Result<Network, String> {
        Network::with_boards(game, lists, players, folder, ports, &BOARDS.replace("GAME", game)).await
    }

    /// The same with these leaderboards, as `infinity-scores` reads them.
    pub async fn with_boards(
        game: &str,
        lists: Lists,
        players: &[String],
        folder: &Path,
        ports: Ports,
        boards: &str,
    ) -> Result<Network, String> {
        let boards = Boards::read(boards)?;
        if boards.game != game {
            return Err(format!("these are the leaderboards of {}, and the network is for {game}", boards.game));
        }
        let registry = Registry::open(None, &[], 365).map_err(|e| e.to_string())?;
        let clock = identity::http::system_clock();
        for name in players {
            registry
                .register_with(name, Some(PIN), clock() / 1000, false)
                .and_then(|_| registry.link_discord(name, PIN, &discord::account(name), clock() / 1000))
                .map_err(|e| format!("player {name}: {e}"))?;
        }
        let (listener, identity) = listen(ports.identity).await?;
        for name in players {
            infinity::account::write_test_store(&accounts(folder, name), &identity, name, PIN);
        }
        let issuer = Issuer::new(identity.clone(), "dev", SigningKey::from_bytes(&key()), 600);
        let accounts = discord::with(Accounts::new(registry, None, clock, Arc::new(NoSeats)), &identity);
        let service = identity::provider::router(Provider::new(accounts.clone(), issuer, "infinity-dev"));
        serve(listener, discord::route(service, players));

        let passes = SigningKey::from_bytes(&key());
        let control = UdpSocket::bind((Ipv4Addr::LOCALHOST, ports.relay)).await.map_err(err("the relay"))?;
        let at = control.local_addr().map_err(err("the relay"))?;
        let (stretch, held) = session_ports()?;
        let config = beholder_relay::Config::new(at, stretch, passes.verifying_key());
        tokio::spawn(beholder_relay::run(config, control));

        let (kind, most) = if lists == Lists::Rooms { ("room", 64) } else { ("server", 100_000) };
        let kind = format!("[[game]]\nid = \"{game}\"\ntitle = \"{game}\"\nkind = \"{kind}\"\nmax_capacity = {most}\n");
        let games = beholder::games_from_toml(&kind).map_err(|e| format!("the game's id {game:?}: {e}"))?;
        let relay = Relay { addr: at.to_string(), key: passes };
        let state = AppState::new(games, false, beholder_core::http::system_clock()).with_relay(relay);
        let (listener, beholder) = listen(ports.beholder).await?;
        let (records_listener, records) = listen(ports.records).await?;
        serve(listener, tell_records(beholder_core::http::router(state.clone()), &records));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                let now = state.now();
                state.dir().sweep(now);
            }
        });

        std::fs::create_dir_all(records_folder(folder)).map_err(err("the records server's folder"))?;
        let who = infinity::server::Server::open(infinity::server::Config {
            game: game.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            address: records.clone(),
            key_file: records_folder(folder).join("records.key"),
            identity: identity.clone(),
            beholder: beholder.clone(),
            ..Default::default()
        })?;
        let store = Store::in_memory().map_err(|e| e.to_string())?;
        let friends = infinity_scores::friends::identity(&identity);
        let service = Service::new(boards, store, &records, Box::new(move |pass| who.check(pass)), friends);
        tokio::spawn(service.clone().decide());
        serve(records_listener, service.clone().router());
        let (boards, run) = (service, tokio::runtime::Handle::current());
        Ok(Network { identity, beholder, records, folder: folder.into(), accounts, boards, run, _ports: held })
    }

    /// Bans a player, or lets them play again. False: there is no such player, or nothing to change.
    pub fn ban(&self, player: &str, banned: bool) -> bool {
        let (registry, now) = (self.accounts.registry(), identity::http::system_clock()() / 1000);
        if banned {
            registry.exists(player, now) && registry.ban_name(player, "test", "infinity-dev", now).unwrap_or(false)
        } else {
            registry.unban(player).is_ok_and(|n| n > 0)
        }
    }

    /// Deletes a player's account. False: there is no such player.
    pub fn delete(&self, player: &str) -> bool {
        let now = identity::http::system_clock()() / 1000;
        self.accounts.registry().delete_discord(&discord::account(player), player, now).is_ok()
    }

    /// What the records server does every hour, as if this many seconds had passed: how many players whose accounts are gone
    /// it forgot. Not from inside the network's runtime.
    pub fn forget_gone(&self, later: u64) -> Result<u32, String> {
        let ask = infinity_scores::gone::identity(&self.identity);
        self.run.block_on(self.boards.forget_now(&ask, infinity_scores::unix() + later))
    }

    /// Makes two players friends. False: they are, or one of them is nobody.
    pub fn befriend(&self, one: &str, other: &str) -> bool {
        let (registry, now) = (self.accounts.registry(), identity::http::system_clock()() / 1000);
        registry.request_friend(one, other, now).is_ok() && registry.accept_friend(other, one, now).is_ok()
    }

    /// What the SDK is opened with to be this player.
    pub fn settings(&self, game: &str, player: &str, data: &Path) -> infinity::run::Settings {
        infinity::run::Settings {
            app_key: game.into(),
            version: "1.0.0".into(),
            folder: data.into(),
            identity: self.identity.clone(),
            beholder: self.beholder.clone(),
            records: self.records.clone(),
            accounts: Some(accounts(&self.folder, player)),
            ..Default::default()
        }
    }
}

/// The address of a service on this computer, when something answers there.
pub fn answers(port: u16) -> Option<String> {
    let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    std::net::TcpStream::connect_timeout(&at.into(), Duration::from_secs(1)).ok().map(|_| format!("http://{at}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_side_by_side_have_relay_ports_of_their_own() {
        let all: Vec<_> = (0..3).map(|_| session_ports().unwrap()).collect();
        assert!(all[0].0 != all[1].0 && all[1].0 != all[2].0 && all[0].0 != all[2].0, "{all:?}");
    }
}
