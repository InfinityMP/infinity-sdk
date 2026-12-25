// SPDX-License-Identifier: MIT
//! What `system-tls` is for: a library that a game under the GPL-2.0-only can take in.
#![cfg(windows)] // as the feature is

use std::process::Command;

/// What everything in it can be taken under. All three go together with the GPL's version 2; the Apache-2.0 doesn't. For
/// another one, look first whether it does, then write it here and in README.md.
const FINE: [&str; 3] = ["MIT", "BSD-3-Clause", "Unicode-3.0"];

/// Everything in this package's library, each as (name, licence).
fn inside(package: &str, features: &[&str]) -> Vec<(String, String)> {
    let mut c = Command::new(env!("CARGO"));
    c.args([
        "tree",
        "--locked",
        "--offline",
        "-p",
        package,
        "-e",
        "normal,no-proc-macro",
        "--prefix",
        "none",
        "-f",
        "{p}|{l}",
    ]);
    let out = c.args(features).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines = String::from_utf8(out.stdout).unwrap();
    let one = |l: &str| {
        let (what, licence) = l.split_once('|')?;
        Some((what.split(' ').next()?.to_string(), licence.trim_end_matches(" (*)").to_string()))
    };
    lines.lines().filter_map(one).collect()
}

/// Whether one can choose licences for it that all are fine: "MIT OR Apache-2.0", "(MIT OR Apache-2.0) AND Unicode-3.0".
fn fine(licence: &str) -> bool {
    let named = |l: &str| FINE.contains(&l.trim_matches(['(', ')', ' ']));
    licence.split(" AND ").all(|all| all.replace('/', " OR ").split(" OR ").any(named))
}

#[test]
fn with_windows_own_https_a_gpl_2_game_can_take_it_in() {
    for package in ["infinity", "infinity-netplay"] {
        let all = inside(package, &["--no-default-features", "--features", "system-tls"]);
        assert!(all.len() > 40 && all.iter().any(|(name, _)| name == "schannel"), "{all:?}");
        let not: Vec<_> = all.iter().filter(|(_, licence)| !fine(licence)).collect();
        assert!(not.is_empty(), "{package}: {not:?}");
    }
    // The reason for it all, and that this test would see it.
    let usual = inside("infinity", &[]);
    assert!(usual.iter().any(|(name, licence)| name == "ring" && !fine(licence)));
}
