//! The command against a server that writes down what it was asked: what it sends, where the secret goes, and what it shows.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

const KEY: &str = "apikey_0123456789abcdef_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const SECRET: &str = "secret_starblazer_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

struct Site {
    at: String,
    asked: Arc<Mutex<Vec<String>>>,
    dir: PathBuf,
}

/// `answers`: a status line's end, more headers, and a body, one for each call.
fn site(name: &str, answers: Vec<(&'static str, &'static str, String)>) -> Site {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("apps-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("key.txt");
    std::fs::write(&key, format!("\u{feff}{KEY}\r\n")).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let to = TcpListener::bind("127.0.0.1:0").unwrap();
    let (at, asked) = (format!("http://{}", to.local_addr().unwrap()), Arc::new(Mutex::new(Vec::new())));
    let all = asked.clone();
    std::thread::spawn(move || {
        for (code, more, body) in answers {
            let (mut s, _) = to.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut head, mut len) = (String::new(), 0);
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
                head += &line;
            }
            let mut sent = vec![0; len];
            r.read_exact(&mut sent).unwrap();
            all.lock().unwrap().push(format!("{head}\n{}", String::from_utf8_lossy(&sent)));
            write!(s, "HTTP/1.1 {code}\r\ncontent-length: {}\r\nconnection: close\r\n{more}\r\n{body}", body.len()).unwrap();
        }
    });
    Site { at, asked, dir }
}

impl Site {
    fn run(&self, line: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_infinity-apps"));
        c.args(line).current_dir(&self.dir).env_remove("INFINITY_API_KEY").env("INFINITY_API_KEY_FILE", "key.txt").env("INFINITY_NETWORK", &self.at);
        let out = c.output().unwrap();
        for said in [&out.stdout, &out.stderr] {
            let said = String::from_utf8_lossy(said);
            assert!(!said.contains(&KEY[24..]) && !said.contains(&SECRET[18..]), "it shows what nobody is to see: {said}");
        }
        out
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn made() -> String {
    format!(r#"{{"said": "Your app is made.", "secret": "{SECRET}", "app": {{"id": "starblazer"}}}}"#)
}

#[test]
fn a_secret_goes_into_a_file_and_nowhere_else() {
    let s = site("secret", vec![("201 Created", "", made()), ("201 Created", "", made())]);
    let out = s.run(&["create", "starblazer", "--name", "Star Blazer", "--secret-to", "app.secret"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(s.dir.join("app.secret")).unwrap(), format!("{SECRET}\n"));
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(s.dir.join("app.secret")).unwrap().permissions()) & 0o777, 0o600);
    let asked = &s.asked()[0];
    assert!(asked.starts_with("POST /api/v1/developer/apps HTTP/1.1") && asked.contains(&format!("Bearer {KEY}")) && asked.ends_with(r#"{"id":"starblazer","name":"Star Blazer"}"#), "{asked}");
    // Nothing is made when there is no place for it, or something is there already.
    for line in [&["secret", "starblazer"][..], &["secret", "starblazer", "--secret-to", "app.secret"], &["secret", "starblazer", "--secret-to", "no/such/folder"]] {
        assert!(!s.run(line).status.success(), "{line:?}");
    }
    assert_eq!(s.asked().len(), 1);
    assert!(s.run(&["secret", "starblazer", "--secret-to", "two.secret", "--json"]).status.success());
}

#[test]
fn a_refusal_leaves_no_file_and_says_why() {
    let no = r#"{"error": {"code": "APP_ID_TAKEN", "message": "The id starblazer is taken."}}"#;
    let s = site("refused", vec![("409 Conflict", "", no.into()), ("302 Found", "location: http://127.0.0.1:1/\r\n", String::new())]);
    let out = s.run(&["create", "starblazer", "--secret-to", "app.secret"]);
    assert_eq!((out.status.code(), String::from_utf8_lossy(&out.stderr).trim()), (Some(1), "The id starblazer is taken. (APP_ID_TAKEN)"));
    assert!(!s.dir.join("app.secret").exists());
    // Nor does the key follow anybody elsewhere.
    let out = s.run(&["list"]);
    assert!(out.status.code() == Some(1) && String::from_utf8_lossy(&out.stderr).contains("302"));
}

#[test]
fn it_waits_when_told_and_tells_a_release_that_cant_be_taken() {
    let wait = r#"{"error": {"code": "RATE_LIMITED", "message": "Wait."}}"#;
    let done = r#"{"said": "Saved.", "problem": "The release v1 has no files yet.", "app": {}}"#;
    let s = site("wait", vec![("429 Too Many Requests", "retry-after: 1\r\n", wait.into()), ("200 OK", "", done.into())]);
    let out = s.run(&["releases", "starblazer", "dev/starblazer", "--windows", "a-*.zip"]);
    assert_eq!((out.status.code(), String::from_utf8_lossy(&out.stdout).trim()), (Some(3), "Saved."));
    assert!(String::from_utf8_lossy(&out.stderr).contains("The release v1 has no files yet."));
    assert!(s.asked()[1].ends_with(r#"{"linux":"","repository":"dev/starblazer","windows":"a-*.zip"}"#), "{}", s.asked()[1]);
}
