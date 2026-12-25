// SPDX-License-Identifier: MIT
//! What `system-tls` and `graviola-tls` are for: a library that a game under the GPL-2.0-only can take in.
#![cfg(any(windows, target_os = "linux"))] // as the features are

use std::process::Command;

/// What everything in it can be taken under. All four go together with the GPL's version 2; the Apache-2.0 doesn't. For
/// another one, look first whether it does, then write it here and in README.md.
const FINE: [&str; 4] = ["MIT", "BSD-3-Clause", "ISC", "Unicode-3.0"];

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
fn without_ring_a_gpl_2_game_can_take_it_in() {
    let (feature, instead) = if cfg!(windows) { ("system-tls", "schannel") } else { ("graviola-tls", "graviola") };
    for package in ["infinity", "infinity-netplay"] {
        let all = inside(package, &["--no-default-features", "--features", feature]);
        assert!(all.len() > 40 && all.iter().any(|(name, _)| name == instead), "{all:?}");
        let not: Vec<_> = all.iter().filter(|(_, licence)| !fine(licence)).collect();
        assert!(not.is_empty(), "{package}: {not:?}");
    }
    // The reason for it all, and that this test would see it.
    let usual = inside("infinity", &[]);
    assert!(usual.iter().any(|(name, licence)| name == "ring" && !fine(licence)));
}

/// The one thing the licences above don't say: a file of graviola, SHA-3 for x86-64, is under the Apache-2.0 alone. Beholder's
/// client doesn't use it (its src/https/linux.rs), so the linker leaves it out. Looked for by the table that all of SHA-3 needs.
#[test]
#[cfg(all(feature = "graviola-tls", target_os = "linux"))]
fn graviolas_sha_3_is_left_out() {
    // From the third of its numbers on, as they lie in memory.
    let numbers = [0x8000_0000_0000_808a_u64, 0x8000_0000_8000_8000, 0x808b, 0x8000_0001];
    let table: Vec<u8> = numbers.iter().flat_map(|n| n.to_ne_bytes()).collect();
    let has = |file: &std::path::Path| std::fs::read(file).unwrap().windows(table.len()).any(|w| w == table);
    let built = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    assert!(!has(&built.join("libinfinity.so")), "SHA-3 is in the library");
    let all = std::fs::read_dir(&built).unwrap().map(|f| f.unwrap().path());
    let graviola =
        all.filter(|f| f.extension().is_some_and(|e| e == "rlib") && f.to_string_lossy().contains("libgraviola-"));
    assert!(graviola.map(|f| has(&f)).max().unwrap(), "graviola's own library has it, so this test would see it");
}
