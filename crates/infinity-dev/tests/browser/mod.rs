// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a player does in their browser to sign in.

use std::io::{Read, Write};

/// What a browser gets: the page, and where it ended.
fn browse(method: &str, host: &str, path: &str, form: &str) -> (String, String) {
    let mut s = std::net::TcpStream::connect(host).unwrap();
    let length = form.len();
    let kind = "application/x-www-form-urlencoded";
    let head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    write!(s, "{head}Content-Type: {kind}\r\nContent-Length: {length}\r\n\r\n{form}").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    match answer.lines().find_map(|l| l.strip_prefix("location: ")) {
        Some(to) => browse("GET", host, to, ""),
        None => (answer.clone(), path.to_string()),
    }
}

fn after<'a>(text: &'a str, mark: &str) -> &'a str {
    let rest = text.split_once(mark).unwrap_or_else(|| panic!("no {mark} in {text}")).1;
    rest.split(['\'', '&', ' ', '>']).next().unwrap()
}

/// Opens the page, logs in to Discord as `who`, sees the code the game shows, and confirms.
pub fn log_in(url: &str, code: &str, who: &str) {
    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let (page, at) = browse("GET", host, &format!("/{path}"), "");
    assert!(page.contains("Who logs in to Discord?"), "{page}");
    let (page, _) = browse("GET", host, &format!("/discord/callback?code={who}&state={}", after(&at, "state=")), "");
    assert!(page.contains(code), "{code} is not there: {page}");
    let form = format!("form={}", after(&page, "name=form value='"));
    let (page, _) = browse("POST", host, "/discord/confirm", &form);
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
}
