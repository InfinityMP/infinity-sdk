//! `infinity-apps`: a developer's apps on Infinity, from a terminal, a script or an AI agent (docs/apps-api.md).
//!
//! Two things never show on a screen, so they are in no conversation and no log: the API key, which comes from a file or the
//! environment and never from the command line, and an app's secret, which goes into a file.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

const NETWORK: &str = "https://id.infinitymp.dev";
const PATH: &str = "/api/v1/developer";
/// The most an answer may be.
const MOST: u64 = 8 << 20;
/// How often a call is made again when there were too many.
const TRIES: u32 = 4;

const HELP: &str = "infinity-apps: look after your apps on Infinity

  infinity-apps whoami                       whose key it is
  infinity-apps list                         your apps
  infinity-apps show <app>                   all about one, as JSON
  infinity-apps create <app> --name <name> --contact <address or link> --secret-to <file> [what else you know]
  infinity-apps set <app> [what changes]
      --name, --description, --contact, --form mod|recomp, --steamgriddb <number>, --author \"Ann https://ann.example\" (again for
      each), --rooms yes|no, --servers none|listed|anyone, --game-source <link>, --server-source <link>, --records <address>
      or --from <file>: the same as JSON
  infinity-apps image <app> <file>           its picture: square, 128 to 1024 pixels, at most 256 KB

  infinity-apps manifest <app> <file>        an infinity.json for releases that have none of their own
  infinity-apps manifest-check <app> <file>  only says whether it is right
  infinity-apps manifest-remove <app>
  infinity-apps releases <app> <repository on GitHub> [--windows <file name>] [--linux <file name>]
  infinity-apps look <app>                   looks at the latest release now

  infinity-apps secret <app> --secret-to <file>    a new secret for its servers
  infinity-apps secret-end <app> <number>          the number is in `show`
  infinity-apps app-id <app>                       a new App ID beside the ones it has

  infinity-apps publish <app>                asks for it to be public
  infinity-apps take-back <app>              doesn't ask any more
  infinity-apps archive <app>                nobody signs in to it or plays it online
  infinity-apps resume <app>                 it goes on
  infinity-apps test-link <app>              a new link for testers
  infinity-apps tester-remove <app> <gamertag>
  infinity-apps offer <app> pc|switch on|off
  infinity-apps patch <app> <link>           a patch for the console
  infinity-apps withdraw <app> <version's number> --reason <text>

Your key: make one on the site, under API keys, and save it in a file that only you can read. Then name the file with
--key-file <file> or in INFINITY_API_KEY_FILE. Or put the key itself into INFINITY_API_KEY. Never type it after a command.
On Windows a file is as private as its folder: keep the key, and a new secret, in one under your own user folder.

  --network <address>   another network than https://id.infinitymp.dev, or INFINITY_NETWORK
  --json                the whole answer, without the secret

It ends with 0 when it is done, 1 when it isn't, 2 when the command isn't right, and 3 when it is done but the app's latest release
can't be taken yet: it says why.";

/// What a run comes to: a number for the shell, and a line for whoever reads it.
struct Stop(u8, String);

type Run<T> = Result<T, Stop>;

fn usage(why: impl Into<String>) -> Stop {
    Stop(2, format!("{}\nRun infinity-apps help for all commands.", why.into()))
}

fn failed(why: impl Into<String>) -> Stop {
    Stop(1, why.into())
}

/// The command line: words, and options with what follows them.
#[derive(Default)]
struct Args {
    words: Vec<String>,
    options: Vec<(String, String)>,
    json: bool,
}

/// Options that are the same for every command.
const ALWAYS: [&str; 2] = ["key-file", "network"];
/// What an app says of itself: the option, and its name in the API.
const FIELDS: [(&str, &str); 10] = [
    ("name", "name"),
    ("description", "description"),
    ("contact", "contact"),
    ("form", "form"),
    ("steamgriddb", "steamgriddb"),
    ("rooms", "rooms"),
    ("servers", "servers"),
    ("game-source", "gameSource"),
    ("server-source", "serverSource"),
    ("records", "records"),
];

impl Args {
    fn read(all: impl Iterator<Item = String>) -> Run<Self> {
        let (mut a, mut all) = (Self::default(), all);
        while let Some(word) = all.next() {
            // By mistake, or by somebody's idea: it is in the shell's history now.
            if word.contains("apikey_") {
                return Err(usage("That is an API key itself, and the command line is no place for it: other programs and the shell's history see it. End it on the site, make a new one, save that in a file, and name the file with --key-file."));
            }
            match word.strip_prefix("--") {
                Some("json") => a.json = true,
                Some("help") => a.words.insert(0, "help".into()),
                Some(name) => {
                    let (name, value) = match name.split_once('=') {
                        Some((n, v)) => (n.to_string(), v.to_string()),
                        None => (name.to_string(), all.next().ok_or_else(|| usage(format!("--{name} needs something after it.")))?),
                    };
                    if value.contains("apikey_") {
                        return Err(usage(format!("What follows --{name} is an API key itself. Save it in a file, and name the file with --key-file. End that key on the site: other programs and the shell's history have seen it.")));
                    }
                    a.options.push((name, value));
                }
                None => a.words.push(word),
            }
        }
        Ok(a)
    }

    fn option(&self, name: &str) -> Option<&str> {
        self.options.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// Nothing that would be left unsaid.
    fn only(&self, known: &[&str]) -> Run<()> {
        match self.options.iter().find(|(n, _)| !known.contains(&n.as_str()) && !ALWAYS.contains(&n.as_str())) {
            Some((n, _)) => Err(usage(format!("This command has no --{n}."))),
            None => Ok(()),
        }
    }

    /// What an app is to say, of `--from` and of the options, which come first.
    fn fields(&self) -> Run<Value> {
        let mut out = match self.option("from") {
            Some(file) => serde_json::from_str(&text_of(Path::new(file))?).map_err(|e| failed(format!("{file} isn't JSON: {e}")))?,
            None => json!({}),
        };
        let Some(o) = out.as_object_mut() else { return Err(failed("The file after --from is to have an object: { … }.")) };
        for (option, field) in FIELDS {
            let Some(v) = self.option(option) else { continue };
            let v = match option {
                "steamgriddb" => json!(v.parse::<u64>().map_err(|_| usage("--steamgriddb is a number: the one in the address of the game's page there."))?),
                "rooms" => match v {
                    "yes" | "true" => json!(true),
                    "no" | "false" => json!(false),
                    _ => return Err(usage("--rooms is yes or no.")),
                },
                _ => json!(v),
            };
            o.insert(field.into(), v);
        }
        let authors: Vec<Value> = self.options.iter().filter(|(n, _)| n == "author").map(|(_, v)| author(v)).collect();
        if !authors.is_empty() {
            o.insert("authors".into(), json!(authors));
        }
        Ok(out)
    }
}

/// `Ann https://ann.example`: a link is the last word.
fn author(typed: &str) -> Value {
    match typed.trim().rsplit_once(' ') {
        Some((name, link)) if link.contains("://") => json!({"name": name.trim(), "link": link}),
        _ => json!({"name": typed.trim()}),
    }
}

fn text_of(file: &Path) -> Run<String> {
    std::fs::read_to_string(file).map_err(|e| failed(format!("{} can't be read: {e}", file.display())))
}

fn bytes_of(file: &str, most: u64) -> Run<Vec<u8>> {
    let mut all = Vec::new();
    let read = File::open(file).and_then(|f| f.take(most + 1).read_to_end(&mut all));
    read.map_err(|e| failed(format!("{file} can't be read: {e}")))?;
    if all.len() as u64 > most {
        return Err(failed(format!("{file} has more than {} KB.", most >> 10)));
    }
    Ok(all)
}

/// A file for a secret: made before there is one, so none is lost for want of a place, and never over another file.
struct Place {
    path: PathBuf,
    file: File,
    kept: bool,
}

impl Place {
    fn new(a: &Args) -> Run<Self> {
        let path = PathBuf::from(a.option("secret-to").ok_or_else(|| usage("Say with --secret-to <file> where the secret goes: it is told once, and never shown here."))?);
        let mut how = OpenOptions::new();
        how.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
        let file = how.open(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => failed(format!("{} is there already, and may have a secret in it. Nothing was done. Name another file.", path.display())),
            _ => failed(format!("{} can't be written: {e}. Nothing was done.", path.display())),
        })?;
        Ok(Self { path, file, kept: false })
    }

    fn keep(mut self, answer: &mut Value) -> Run<()> {
        let secret = answer.as_object_mut().and_then(|o| o.remove("secret"));
        let Some(secret) = secret.as_ref().and_then(Value::as_str) else { return Err(failed("The network sent no secret. Look at your app with show.")) };
        self.file.write_all(format!("{secret}\n").as_bytes()).and_then(|()| self.file.sync_all()).map_err(|e| {
            failed(format!("The secret was made, but {} can't be written: {e}. Make another one with infinity-apps secret, and end this one.", self.path.display()))
        })?;
        self.kept = true;
        Ok(())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // It is ours, and nothing is in it.
        if !self.kept {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// The key, and where the network is.
struct Network {
    http: ureq::Agent,
    at: String,
    key: String,
}

impl Network {
    fn new(a: &Args, var: impl Fn(&str) -> Option<String>) -> Run<Self> {
        let from = |file: &str| -> Run<String> { open_to_others(Path::new(file)).and_then(|()| text_of(Path::new(file))) };
        let key = match (a.option("key-file"), var("INFINITY_API_KEY_FILE"), var("INFINITY_API_KEY")) {
            (Some(file), ..) => from(file)?,
            (None, Some(file), _) => from(&file)?,
            (None, None, Some(key)) => key,
            _ => return Err(usage("There is no API key. Make one on the site, under API keys, save it in a file, and name the file with --key-file or in INFINITY_API_KEY_FILE.")),
        };
        // An editor may have put a mark before it.
        let key = key.trim_start_matches('\u{feff}').trim().to_string();
        if !key.starts_with("apikey_") || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)) {
            return Err(failed("What is there isn't an API key: one begins with apikey_, and the file has nothing else in it."));
        }
        let named = a.option("network").map(str::to_string).or_else(|| var("INFINITY_NETWORK")).unwrap_or_else(|| NETWORK.into());
        let named = named.trim().trim_end_matches('/').trim_end_matches(PATH).to_string();
        let own = |rest: &str| ["127.0.0.1", "localhost", "[::1]"].contains(&rest.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(rest, |(host, _)| host));
        match named.split_once("://") {
            Some(("https", rest)) if !rest.is_empty() && !rest.contains(['/', '@']) => {}
            // Only to this computer: anywhere else, whoever is on the way reads the key.
            Some(("http", rest)) if own(rest) => {}
            _ => return Err(usage("The network is an https address without a path, such as https://id.infinitymp.dev.")),
        }
        // To nobody else: a redirect would take the key along.
        let http = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(90)).user_agent(concat!("infinity-apps/", env!("CARGO_PKG_VERSION"))).build();
        Ok(Self { http, at: format!("{named}{PATH}"), key })
    }

    fn call(&self, method: &str, path: &str, body: &[u8]) -> Run<Value> {
        let mut tries = 0;
        loop {
            let to = self.http.request(method, &format!("{}{path}", self.at)).set("authorization", &format!("Bearer {}", self.key));
            let sent = if method == "GET" { to.call() } else { to.set("content-type", "application/octet-stream").send_bytes(body) };
            let (code, r) = match sent {
                Ok(r) => (r.status(), r),
                Err(ureq::Error::Status(code, r)) => (code, r),
                Err(ureq::Error::Transport(t)) => {
                    let told = t.message().unwrap_or("no connection");
                    return Err(failed(format!("{} doesn't answer: {told}. If you changed something, look at it with show before you try again.", self.at)));
                }
            };
            let wait = r.header("retry-after").and_then(|s| s.parse::<u64>().ok());
            let mut text = String::new();
            r.into_reader().take(MOST).read_to_string(&mut text).map_err(|e| failed(format!("The answer didn't come whole: {e}. Look at your app with show before you try again.")))?;
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if (200..300).contains(&code) && v.is_object() {
                return Ok(v);
            }
            tries += 1;
            if let (429, Some(s), true) = (code, wait, tries < TRIES) {
                let s = s.clamp(1, 60);
                eprintln!("Too many calls: on in {s} s.");
                std::thread::sleep(Duration::from_secs(s));
                continue;
            }
            let why = match (v["error"]["message"].as_str(), v["error"]["code"].as_str()) {
                (Some(m), Some(c)) => format!("{m} ({c})"),
                _ => format!("{} answers with {code}, and it isn't this API. Is the address right?", self.at),
            };
            return Err(failed(why));
        }
    }
}

/// On a computer that others use, a file they can read keeps no key.
#[cfg(unix)]
fn open_to_others(file: &Path) -> Run<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(file) {
        Ok(m) if m.is_file() && m.permissions().mode() & 0o077 != 0 => Err(failed(format!("Others can read {0}. Run: chmod 600 {0}", file.display()))),
        _ => Ok(()),
    }
}

#[cfg(not(unix))]
fn open_to_others(_: &Path) -> Run<()> {
    Ok(())
}

/// What a person reads of an answer.
fn tell(v: &Value, whole: bool, out: &mut dyn Write) -> Run<()> {
    let mut line = |s: &str| writeln!(out, "{s}").map_err(|e| failed(e.to_string()));
    if whole {
        line(&serde_json::to_string_pretty(v).unwrap_or_default())?;
    } else if let Some(said) = v["said"].as_str() {
        line(said)?;
    }
    match v["problem"].as_str() {
        Some(why) => Err(Stop(3, format!("Its latest release can't be taken yet: {why}"))),
        None => Ok(()),
    }
}

fn run(a: &Args, var: impl Fn(&str) -> Option<String>, out: &mut dyn Write) -> Run<()> {
    let words: Vec<&str> = a.words.iter().map(String::as_str).collect();
    if matches!(words[..], [] | ["help", ..]) {
        return writeln!(out, "{HELP}").map_err(|e| failed(e.to_string()));
    }
    let app = |id: &str| -> Run<String> {
        let plain = (3..=24).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        plain.then(|| format!("/apps/{id}")).ok_or_else(|| usage("An app's short name has 3 to 24 small letters, digits and hyphens."))
    };
    // A word of the path, whatever is in it.
    let part = |s: &str| -> Run<String> {
        let plain = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        plain.then(|| s.to_string()).ok_or_else(|| usage(format!("There is nothing with the name {s}.")))
    };
    let net = || Network::new(a, &var);
    let none: &[u8] = b"";
    let fields: Vec<&str> = FIELDS.iter().map(|(o, _)| *o).chain(["author", "from"]).collect();
    let v = match words[..] {
        ["whoami"] => {
            a.only(&[])?;
            let v = net()?.call("GET", "", none)?;
            if !a.json {
                let line = format!("{}, with the key \"{}\"", v["player"].as_str().unwrap_or_default(), v["key"]["label"].as_str().unwrap_or_default());
                return writeln!(out, "{line}").map_err(|e| failed(e.to_string()));
            }
            v
        }
        ["list"] => {
            a.only(&[])?;
            let v = net()?.call("GET", "/apps", none)?;
            if !a.json {
                for x in v["apps"].as_array().into_iter().flatten() {
                    let said = |k: &str| x[k].as_str().unwrap_or_default().to_string();
                    writeln!(out, "{:<24}  {:<7}  {}", said("id"), said("state"), said("name")).map_err(|e| failed(e.to_string()))?;
                }
                return Ok(());
            }
            v
        }
        ["show", id] => {
            a.only(&[])?;
            let v = net()?.call("GET", &app(id)?, none)?;
            return tell(&v["app"], true, out);
        }
        ["create", id] => {
            a.only(&[&fields[..], &["secret-to"]].concat())?;
            app(id)?;
            let mut body = a.fields()?;
            body["id"] = json!(id);
            let (net, place) = (net()?, Place::new(a)?);
            let mut v = net.call("POST", "/apps", body.to_string().as_bytes())?;
            place.keep(&mut v)?;
            v
        }
        ["set", id] => {
            a.only(&fields)?;
            let body = a.fields()?;
            if body.as_object().is_none_or(|o| o.is_empty()) {
                return Err(usage("Say what changes, such as --description \"Races for eight\"."));
            }
            net()?.call("PATCH", &app(id)?, body.to_string().as_bytes())?
        }
        ["image", id, file] => {
            a.only(&[])?;
            net()?.call("PUT", &format!("{}/image", app(id)?), &bytes_of(file, 256 << 10)?)?
        }
        ["manifest", id, file] => {
            a.only(&[])?;
            net()?.call("PUT", &format!("{}/manifest", app(id)?), &bytes_of(file, 128 << 10)?)?
        }
        ["manifest-check", id, file] => {
            a.only(&[])?;
            net()?.call("POST", &format!("{}/manifest/check", app(id)?), &bytes_of(file, 128 << 10)?)?
        }
        ["manifest-remove", id] => {
            a.only(&[])?;
            net()?.call("DELETE", &format!("{}/manifest", app(id)?), none)?
        }
        ["releases", id, repository] => {
            a.only(&["windows", "linux"])?;
            let file = |o: &str| a.option(o).unwrap_or_default();
            let body = json!({"repository": repository, "windows": file("windows"), "linux": file("linux")});
            net()?.call("PUT", &format!("{}/releases", app(id)?), body.to_string().as_bytes())?
        }
        ["secret", id] => {
            a.only(&["secret-to"])?;
            let path = format!("{}/secrets", app(id)?);
            let (net, place) = (net()?, Place::new(a)?);
            let mut v = net.call("POST", &path, none)?;
            place.keep(&mut v)?;
            v
        }
        ["secret-end", id, n] => {
            a.only(&[])?;
            net()?.call("DELETE", &format!("{}/secrets/{}", app(id)?, part(n)?), none)?
        }
        ["tester-remove", id, name] => {
            a.only(&[])?;
            net()?.call("DELETE", &format!("{}/testers/{}", app(id)?, part(name)?), none)?
        }
        ["offer", id, platform @ ("pc" | "switch"), on @ ("on" | "off")] => {
            a.only(&[])?;
            net()?.call("PUT", &format!("{}/platforms/{platform}", app(id)?), json!({"on": on == "on"}).to_string().as_bytes())?
        }
        ["patch", id, link] => {
            a.only(&[])?;
            net()?.call("POST", &format!("{}/patches", app(id)?), json!({"link": link}).to_string().as_bytes())?
        }
        ["withdraw", id, n] => {
            a.only(&["reason"])?;
            let reason = a.option("reason").ok_or_else(|| usage("Say why with --reason: whoever has that version reads it."))?;
            net()?.call("POST", &format!("{}/versions/{}/withdraw", app(id)?, part(n)?), json!({"reason": reason}).to_string().as_bytes())?
        }
        [what @ ("look" | "app-id" | "publish" | "take-back" | "archive" | "resume" | "test-link"), id] => {
            a.only(&[])?;
            let call = match what {
                "look" => "releases/look",
                "app-id" => "app-ids",
                "archive" => "pause",
                other => other,
            };
            let v = net()?.call("POST", &format!("{}/{call}", app(id)?), none)?;
            if !a.json {
                match what {
                    "test-link" => writeln!(out, "{}", v["app"]["testLink"].as_str().unwrap_or_default()),
                    "app-id" => writeln!(out, "{}", v["app"]["appIds"].as_array().and_then(|k| k.last()).and_then(|k| k["id"].as_str()).unwrap_or_default()),
                    _ => Ok(()),
                }
                .map_err(|e| failed(e.to_string()))?;
            }
            v
        }
        _ => return Err(usage("There is no such command, or something is missing after it.")),
    };
    tell(&v, a.json, out)
}

fn main() -> ExitCode {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    match Args::read(std::env::args().skip(1)).and_then(|a| run(&a, var, &mut std::io::stdout().lock())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop(code, why)) => {
            eprintln!("{why}");
            ExitCode::from(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &[&str]) -> Args {
        Args::read(line.iter().map(|s| s.to_string())).unwrap_or_else(|s| panic!("{}", s.1))
    }

    fn at(network: &str) -> Result<String, u8> {
        let var = |name: &str| (name == "INFINITY_API_KEY").then(|| "apikey_0123456789abcdef_A-_".to_string());
        Network::new(&args(&["list", "--network", network]), var).map(|n| n.at).map_err(|s| s.0)
    }

    #[test]
    fn the_key_goes_over_https_or_stays_on_this_computer() {
        assert_eq!(at("https://id.example.net/").as_deref(), Ok("https://id.example.net/api/v1/developer"));
        assert_eq!(at("https://id.example.net/api/v1/developer").as_deref(), Ok("https://id.example.net/api/v1/developer"));
        for own in ["http://127.0.0.1:7200", "http://localhost", "http://[::1]:80"] {
            assert!(at(own).is_ok(), "{own}");
        }
        for no in ["http://id.example.net", "http://127.0.0.1.example.net", "http://localhost:80@example.net", "https://you@example.net", "id.example.net", "https://", "https://example.net/x"] {
            assert_eq!(at(no), Err(2), "{no}");
        }
    }

    #[test]
    fn a_key_on_the_command_line_is_refused() {
        for line in [vec!["list", "apikey_0123456789abcdef_A"], vec!["list", "--key-file", "apikey_0123456789abcdef_A"], vec!["list", "--key=apikey_0123456789abcdef_A"]] {
            let why = Args::read(line.iter().map(|s| s.to_string())).err().unwrap();
            assert!(why.0 == 2 && !why.1.contains("0123456789abcdef"), "{}", why.1);
        }
    }

    #[test]
    fn options_say_what_an_app_is() {
        let a = args(&["set", "starblazer", "--name", "Star Blazer", "--rooms=yes", "--steamgriddb", "77", "--author", "Ann Lee https://ann.example.net", "--author", "Bo"]);
        assert_eq!(a.fields().ok().unwrap(), json!({"name": "Star Blazer", "rooms": true, "steamgriddb": 77, "authors": [{"name": "Ann Lee", "link": "https://ann.example.net"}, {"name": "Bo"}]}));
        assert!(args(&["set", "x", "--rooms", "maybe"]).fields().is_err() && args(&["set", "x", "--colour", "red"]).only(&["name"]).is_err());
        assert!(Args::read(["--name".to_string()].into_iter()).is_err());
    }
}
