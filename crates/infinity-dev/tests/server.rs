// SPDX-License-Identifier: AGPL-3.0-or-later
//! A game's own server and its players, with the network's real services on this computer.

use infinity::code;
use infinity::listing::Kind;
use infinity::rooms::Event;
use infinity::run::{Infinity, Settings, Sign, Told};
use infinity::scores::{Heard, Line, Row, Which};
use infinity::server::{Config, Info, Meta, MetaValue, Server};
use infinity::token::Got;
use infinity_dev::{Lists, Network, Ports};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const GAME: &str = "servergame";
/// Never connected to: the list takes no address on this computer.
const AT: &str = "https://play.example.net:7000";

/// One network for all the tests: each has players of its own.
fn network() -> &'static Network {
    static ONE: OnceLock<(tokio::runtime::Runtime, Network)> = OnceLock::new();
    let start = || {
        let run = tokio::runtime::Runtime::new().unwrap();
        let players = ["Ann", "Bob", "Cid", "Eve", "Fay", "Gil"].map(String::from);
        let folder = folder("network");
        let network = run.block_on(Network::start(GAME, Lists::Servers, &players, &folder, Ports::default())).unwrap();
        (run, network)
    };
    &ONE.get_or_init(start).1
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("server").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

type Lines = Arc<Mutex<Vec<String>>>;

fn server(name: &str, address: &str) -> (Server, Lines) {
    let lines = Lines::default();
    let to = lines.clone();
    let config = Config {
        secret_key: String::new(),
        game: GAME.into(),
        version: "1.0.0".into(),
        address: address.into(),
        key_file: folder(name).join("server.key"),
        identity: network().identity.clone(),
        beholder: network().beholder.clone(),
        records: network().records.clone(),
        own_accounts: name == "own",
        log: infinity::Log::new(move |l| to.lock().unwrap().push(l.into())),
    };
    (Server::open(config).unwrap(), lines)
}

fn until<T>(what: &str, get: impl FnMut() -> Option<T>) -> T {
    until_in(20, what, get)
}

fn until_in<T>(seconds: u64, what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(t) = get() {
            return t;
        }
        assert!(start.elapsed() < Duration::from_secs(seconds), "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn player(name: &str) -> Infinity {
    let inf = Infinity::open(network().settings(GAME, name, &folder(name))).unwrap();
    until("the sign-in", || (inf.me().sign == Sign::In && inf.me().online).then_some(()));
    inf
}

fn pass(inf: &Infinity, address: &str) -> String {
    until("the pass", || match inf.server_pass(address) {
        Got::Pass(p) => Some(p),
        Got::Wait => None,
        Got::Failed(e, why) => panic!("{e}: {why}"),
    })
}

#[test]
fn a_player_comes_in_until_they_are_banned() {
    let ((s, log), ann) = (server("ban", AT), player("Ann"));
    let p = pass(&ann, AT);
    let who = until("the keys", || match s.check(&p) {
        Err(code::WAIT) => None,
        r => Some(r.unwrap()),
    });
    assert_eq!((who.name.as_str(), &who.id, who.platform), ("Ann", &ann.me().id, infinity::token::PC));
    let (elsewhere, _) = server("elsewhere", "https://other.example.net");
    let r = until("its keys", || Some(elsewhere.check(&p)).filter(|r| *r != Err(code::WAIT)));
    assert_eq!(r, Err(code::REFUSED), "another server cannot use it");

    assert!(network().ban("Ann", true) && !network().ban("Nobody", true));
    assert!(s.check(&p).is_ok(), "the server cannot know yet");
    assert_eq!(s.entered(&p), code::OK);
    let gone = until("the network's word", || s.gone());
    assert_eq!((gone.name.as_str(), &gone.id), ("Ann", &who.id));
    assert_eq!(s.check(&p), Err(code::REFUSED));
    let log = log.lock().unwrap().join("\n");
    assert!(log.contains("Ann may no longer play: BANNED") && !log.contains("nplnid1"), "{log}");
}

#[test]
fn a_server_knows_which_of_its_players_are_friends() {
    let ((s, _), [eve, fay, gil]) = (server("friends", AT), ["Eve", "Fay", "Gil"].map(player));
    assert!(network().befriend("Eve", "Fay") && network().befriend("Eve", "Gil"));
    let enter = |inf: &Infinity| {
        let p = pass(inf, AT);
        until("the keys", || s.check(&p).ok());
        assert_eq!(s.entered(&p), code::OK);
        inf.me().id
    };
    let friends = |id: &str| s.friends(id).unwrap().into_iter().map(|p| p.name).collect::<Vec<_>>();
    let eve = enter(&eve);
    let fay = enter(&fay);
    until("the network's word", || (friends(&eve) == ["Fay"] && friends(&fay) == ["Eve"]).then_some(()));
    let gil = enter(&gil);
    until("the network's word", || (friends(&gil) == ["Eve"]).then_some(()));
    assert_eq!((friends(&eve), friends(&fay)), (vec!["Fay".into(), "Gil".into()], vec!["Eve".into()]));
    let ticket = s.ticket(&eve).unwrap();
    assert_eq!(s.ticket_check(&ticket).unwrap().name, "Eve");
    assert_eq!(s.left(&eve), code::OK);
    assert!(friends(&fay).is_empty() && s.ticket_check(&ticket).is_none());
}

#[test]
fn a_servers_results_are_on_its_board() {
    let ((s, log), cid) = (server("scores", AT), player("Cid"));
    let p = pass(&cid, AT);
    let who = until("the keys", || s.check(&p).ok());
    let line = |id: &str, score| Line { id: id.into(), name: String::new(), score, also: [3, 0, 0, 0], info: vec![] };
    // Sent twice, it counts once. The next match is another one.
    for (the_match, score) in [("1", 7), ("1", 7), ("2", 4)] {
        assert_eq!(s.report("ranked", the_match, vec![line(&who.id, score), line("nobody", 99)]), code::WAIT);
    }
    until("both matches", || {
        assert_eq!(cid.scores_ask("ranked", Which::All, 1, 10), code::WAIT);
        until("the rows", || match cid.poll()? {
            Told::Scores(Heard::Rows { error, text, .. }) => {
                (error == code::OK).then_some(()).or_else(|| panic!("{text}"))
            }
            _ => None,
        });
        let (rows, total) = cid.scores();
        let is = |r: &Row| (r.place, r.line.name.as_str(), r.line.score, r.line.also[0]) == (1, "Cid", 11, 6);
        (total == 1 && is(&rows[0])).then_some(())
    });
    assert_eq!(s.report("best", "1", vec![line(&who.id, 5)]), code::WAIT);
    until("the board that is not a server's", || {
        log.lock().unwrap().join("\n").contains("NOT_THE_SERVERS").then_some(())
    });
}

#[test]
fn a_server_is_found_in_the_list_while_it_is_open() {
    let ((s, _), bob) = (server("list", AT), player("Bob"));
    let look = |inf: &Infinity| {
        inf.with(|r, now| r.browse(now));
        until("the list", || {
            let told = inf.poll()?;
            assert!(!matches!(told, Told::Room(Event::Listings { error, .. }) if error != 0), "{told:?}");
            matches!(told, Told::Room(Event::Listings { .. }))
                .then(|| inf.with(|r, _| r.listings().into_iter().cloned().collect::<Vec<_>>()))
        })
    };
    let details = Meta::from([("lobbyPort".into(), MetaValue::Int(39421))]);
    let info = Info { name: "Bob's place".into(), region: "eu-west".into(), players: 3, max: 16, details };
    assert_eq!(s.announce(info), code::OK);
    // The list is fetched at most every ten seconds, and the server may not have been in it the first time.
    let l = until_in(30, "the server in the list", || look(&bob).into_iter().next());
    let Kind::Server { address, official, details } = &l.kind else { panic!("{l:?}") };
    assert_eq!((address.as_str(), official, details.as_str()), (AT, &false, r#"{"lobbyPort":39421}"#));
    assert_eq!((l.name.as_str(), l.region.as_str(), l.players, l.max), ("Bob's place", "eu-west", 3, 16));
    drop(s);
    until_in(30, "an empty list", || look(&bob).is_empty().then_some(()));
}

/// Nobody is signed in to Infinity here, and nobody has to be.
#[test]
fn a_player_without_infinity_comes_in_with_the_servers_own_account() {
    let (s, log) = server("own", AT);
    let game = || {
        let at = folder("guest");
        let s = Settings { accounts: Some(at.clone()), own_accounts: true, ..network().settings(GAME, "x", &at) };
        let inf = Infinity::open(s).unwrap();
        until("the first look", || inf.looked().then_some(()));
        inf
    };
    let inf = game();
    assert!(matches!(inf.server_pass(AT), Got::Failed(code::SIGNED_OUT, _)));
    for (name, pin) in [("Al", "123456"), ("A name", "123456"), ("Guest", "1234")] {
        assert_eq!(inf.own_sign_in(AT, name, pin, true), code::ARGUMENT);
    }
    let sign_in = |inf: &Infinity, pin: &str, create| {
        let start = Instant::now();
        assert_eq!(inf.own_sign_in(AT, "Guest", pin, create), code::WAIT);
        assert!(start.elapsed() < Duration::from_millis(50), "the game does not wait for the key");
        assert_eq!(inf.server_pass(AT), Got::Wait);
        until("the key", || match inf.poll()? {
            Told::Room(Event::Pass { server, error: code::OK, .. }) => (server == AT).then_some(()),
            _ => None,
        });
        pass(inf, AT)
    };
    assert_eq!(s.check(&sign_in(&inf, "123456", false)), Err(code::GONE), "there is none yet");
    let guest = s.check(&sign_in(&inf, "123456", true)).unwrap();
    assert!(guest.own() && guest.name == "Guest");
    assert_eq!(s.check(&sign_in(&inf, "654321", true)), Err(code::REFUSED), "the name is taken");
    assert_eq!(s.check(&sign_in(&inf, "123456", false)).unwrap().id, guest.id);
    // The game starts again: nobody types a PIN, and none is kept.
    drop(inf);
    let kept = std::fs::read_to_string(folder("guest").join("infinity.own")).unwrap();
    assert!(kept.contains("Guest") && !kept.contains("123456"), "{kept}");
    let inf = game();
    let p = pass(&inf, AT);
    assert_eq!(s.check(&p).unwrap().id, guest.id);
    assert_eq!(s.entered(&p), code::OK);
    assert_eq!((s.own_remove(&guest.id), s.gone().map(|p| p.id)), (code::OK, Some(guest.id)));
    assert_eq!(s.check(&pass(&inf, AT)), Err(code::GONE), "it does not come back by itself");
    assert_eq!(inf.own_sign_out(AT), code::OK);
    assert!(matches!(inf.server_pass(AT), Got::Failed(code::SIGNED_OUT, _)), "back to Infinity");
    // A game that did not ask for them has none, and a server's own pass is nothing to another server.
    let plain = Infinity::open(network().settings(GAME, "x", &folder("plain"))).unwrap();
    assert_eq!(plain.own_sign_in(AT, "Guest", "123456", false), code::ARGUMENT);
    let (other, _) = server("not own", "https://other.example.net");
    assert_eq!(other.check(&p), Err(code::REFUSED));
    assert!(!log.lock().unwrap().join("\n").contains("own1."), "no pass is in the log");
}
