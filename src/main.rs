#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

//! Copyra: a clipboard history opened with Win+V. Copy as usual; press the shortcut, type to search, click an item.
//!
//! One executable, two kinds of process:
//! - the **daemon** (`--background`, started with the system) is the only writer of the data. It owns the shortcut,
//!   the clipboard watcher and the tray icon and draws nothing;
//! - the **window** (`--window`, opened by the shortcut) shows the history, the saved folders and the settings, reads
//!   the data files read-only and exits when it is closed, so its memory is not held in the background.
//!
//! They talk over a tiny named pipe (Windows) or Unix socket (Linux): one line in, one line out, ids only.

mod app;
mod bus;
mod clip;
mod config;
mod crypt;
mod daemon;
mod fmt;
mod hotkey;
#[allow(dead_code)]
mod i18n;
mod ipc;
mod lucide;
#[allow(dead_code)]
mod nimvoro;
#[allow(dead_code)]
mod selfupdate;
mod store;
mod strings;
mod support;
#[allow(dead_code)]
mod theme;
mod tray_common;
#[allow(dead_code)]
mod update_ui;
#[cfg(windows)]
mod platform;
#[cfg(not(windows))]
#[path = "platform_linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "clip_win.rs"]
mod clipsys;
#[cfg(not(windows))]
#[path = "clip_linux.rs"]
mod clipsys;
#[cfg(windows)]
mod tray;
#[cfg(not(windows))]
#[path = "tray_linux.rs"]
mod tray;
#[cfg(windows)]
mod hook;
#[cfg(windows)]
mod winloop;
#[cfg(unix)]
mod unixloop;
#[cfg(unix)]
mod x11grab;
#[cfg(all(windows, feature = "selftest"))]
mod selftest;

/// The repository, kept in one place (About page and the update check).
pub const REPO_URL: &str = "https://github.com/GrigoryyKach/copyra";
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn main() {
    selfupdate::startup("copyra");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = config::data_dir();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();

    // `--ipc <request>`: asks the running daemon and prints its answer (used by the tests in tools/).
    if let Some(i) = args.iter().position(|a| a == "--ipc") {
        match ipc::request("daemon", &args[i + 1..].join(" ")) {
            Some(r) => println!("{r}"),
            None => println!("not running"),
        }
        return;
    }
    #[cfg(all(windows, feature = "selftest"))]
    {
        if has("--selftest") {
            std::process::exit(selftest::run());
        }
        if let Some(i) = args.iter().position(|a| a == "--make-store") {
            let num = |k: usize| args.get(i + k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            std::process::exit(selftest::make_store(num(1), num(2)));
        }
        if let Some(desktop) = value("--on-desktop") {
            std::process::exit(selftest::run_on_desktop(&desktop, &args));
        }
    }
    if has("--background") || has("--minimized") {
        daemon::run(dir);
        return;
    }
    if has("--window") {
        let prev = value("--prev").and_then(|v| v.parse::<isize>().ok()).unwrap_or(0);
        if let Err(e) = app::window::run(dir, prev, value("--view")) {
            eprintln!("copyra: {e}");
        }
        return;
    }
    // `copyra`, `copyra --show`: make sure the daemon runs and ask it to open the window (a Wayland shortcut runs this).
    if !has("--demo") {
        show(has("--settings"));
    }
}

/// Starts the daemon when it is not running, then asks it to open the window (or focus the open one).
fn show(settings: bool) {
    if !ipc::is_running("daemon") {
        platform::spawn(&["--background"]);
        for _ in 0..50 {
            if ipc::is_running("daemon") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    platform::allow_foreground();
    ipc::request("daemon", if settings { "settings" } else { "show" });
}
