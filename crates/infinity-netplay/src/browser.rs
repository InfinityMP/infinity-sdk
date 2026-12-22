// SPDX-License-Identifier: MIT
//! Opens a page in the player's browser.

/// Only a page: never a file or a program.
pub fn open(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        start(url);
    }
}

#[cfg(windows)]
fn start(url: &str) {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            window: *mut c_void,
            what: *const u16,
            file: *const u16,
            arguments: *const u16,
            folder: *const u16,
            show: i32,
        ) -> *mut c_void;
    }
    let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (what, url) = (wide("open"), wide(url));
    // SAFETY: texts that end and live until it returns; the rest may be null. 1: a normal window.
    unsafe { ShellExecuteW(null_mut(), what.as_ptr(), url.as_ptr(), null(), null(), 1) };
}

#[cfg(not(windows))]
fn start(url: &str) {
    use std::process::{Command, Stdio};
    let quiet = Stdio::null;
    if let Ok(mut c) = Command::new("xdg-open").arg(url).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn() {
        std::thread::spawn(move || c.wait());
    }
}
