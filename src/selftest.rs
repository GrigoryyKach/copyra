//! Test-only helpers (cargo feature `selftest`, Windows). They never run in a release build.
//!
//! `--selftest`: moves the whole process into a **private window station** (its own clipboard, invisible to the
//! user), starts the real watcher in a test daemon there and copies text, HTML, PNG, DIB, files, secret-marked items
//! and a burst, then checks what was recorded. The user's clipboard is never opened: until the station is verified,
//! every clipboard call in `clip_win` is refused.
//!
//! `--on-desktop <name> <args>`: runs another copy of this program on a hidden desktop of the current station, so
//! timing runs and screenshots never take the user's focus.

use crate::clip::{self, Raw};
use crate::store::{Kind, Payload, Ref};
use crate::{clipsys, daemon};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::{CreateProcessW, GetExitCodeProcess, WaitForSingleObject, INFINITE, PROCESS_INFORMATION, STARTUPINFOW};

const GENERIC_ALL: u32 = 0x1000_0000;
const WINSTA_ALL: u32 = 0x000F_037F;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn fmt(name: &str) -> u32 {
    // SAFETY: NUL-terminated name.
    unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) }
}

/// Puts the given formats on the clipboard of the current (private) station in one go.
fn set(items: &[(u32, Vec<u8>)]) -> bool {
    assert!(clipsys::PRIVATE_STATION.load(std::sync::atomic::Ordering::Relaxed));
    // SAFETY: standard clipboard calls; every handle is handed to the system on success and freed on failure.
    unsafe {
        let mut opened = false;
        for _ in 0..50 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !opened {
            return false;
        }
        EmptyClipboard();
        for (f, data) in items {
            let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            let p = GlobalLock(h) as *mut u8;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(h);
            if SetClipboardData(*f, h as HANDLE).is_null() {
                GlobalFree(h);
            }
        }
        CloseClipboard();
    }
    true
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect()
}

fn dword(v: u32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn count() -> usize {
    daemon::with(|d| d.store.items.len()).unwrap_or(0)
}

/// Waits until `cond` holds (the watcher is asynchronous: events, a 60 ms debounce, then a read).
fn until(what: &str, cond: impl Fn() -> bool) -> Result<(), String> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(4) {
        if cond() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(format!("timed out: {what}"))
}

/// Waits a while and checks that nothing was recorded.
fn stays(what: &str, before: usize) -> Result<(), String> {
    std::thread::sleep(Duration::from_millis(700));
    if count() == before { Ok(()) } else { Err(format!("recorded although it must not be: {what}")) }
}

fn top() -> Option<crate::store::Entry> {
    daemon::with(|d| d.store.items.first().cloned()).flatten()
}

fn step(name: &str, r: Result<(), String>, failed: &mut Vec<String>) {
    match &r {
        Ok(()) => println!("ok    {name}"),
        Err(e) => {
            println!("FAIL  {name}: {e}");
            failed.push(name.to_string());
        }
    }
}

/// Is this the throwaway Windows Sandbox VM? Its clipboard redirection is disabled in the .wsb file and the only
/// user there is WDAGUtilityAccount, so nothing in it can reach the real clipboard.
fn in_sandbox() -> bool {
    std::env::var("USERNAME").is_ok_and(|u| u == "WDAGUtilityAccount") && std::env::var("COPYRA_SELFTEST_SANDBOX").is_ok_and(|v| v == "1")
}

/// Isolates the clipboard from the user's: first a private window station of our own; where Windows refuses to
/// create one (it does for a normal user token on some systems, error 5), only the Windows Sandbox VM is accepted.
/// Returns what isolated us.
fn enter_private_station() -> Result<String, String> {
    match create_station() {
        Ok(name) => {
            clipsys::PRIVATE_STATION.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(format!("private window station {name}"))
        }
        Err(e) if in_sandbox() => {
            clipsys::PRIVATE_STATION.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(format!("Windows Sandbox VM (station refused: {e})"))
        }
        Err(e) => Err(format!("{e}; and this is not the Windows Sandbox, so no clipboard test is run")),
    }
}

fn create_station() -> Result<String, String> {
    let name = format!("copyra-selftest-{}", std::process::id());
    // SAFETY: documented Win32 calls with NUL-terminated names; the handles live as long as the process.
    unsafe {
        let ws = CreateWindowStationW(wide(&name).as_ptr(), 0, WINSTA_ALL, std::ptr::null());
        if ws.is_null() {
            return Err(format!("CreateWindowStationW failed: {}", windows_sys::Win32::Foundation::GetLastError()));
        }
        if SetProcessWindowStation(ws) == 0 {
            return Err("SetProcessWindowStation failed".into());
        }
        // A desktop called "Default": threads that never call SetThreadDesktop find it by the usual name.
        let desk = CreateDesktopW(wide("Default").as_ptr(), std::ptr::null(), std::ptr::null(), 0, GENERIC_ALL, std::ptr::null());
        if desk.is_null() {
            return Err(format!("CreateDesktopW failed: {}", windows_sys::Win32::Foundation::GetLastError()));
        }
        if SetThreadDesktop(desk) == 0 {
            return Err("SetThreadDesktop failed".into());
        }
        let mut buf = [0u16; 128];
        let mut need = 0u32;
        let cur = GetProcessWindowStation();
        if GetUserObjectInformationW(cur, UOI_NAME, buf.as_mut_ptr() as *mut _, (buf.len() * 2) as u32, &mut need) == 0 {
            return Err("cannot read the station name".into());
        }
        let got = String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)]);
        if got != name {
            return Err(format!("station is {got}, not {name}"));
        }
    }
    Ok(name)
}

/// `--make-store <n> <images>`: fills the data folder (`COPYRA_DATA_DIR`) with n invented items, `images` of them pictures.
pub fn make_store(n: usize, images: usize) -> i32 {
    let dir = crate::config::data_dir();
    let _ = crate::config::create_private_dir(&dir);
    let mut store = crate::store::Store::load(&dir, true);
    for i in 0..n {
        let item = if i < images {
            crate::app::demo::picture(640 + (i as u32 % 5) * 100, 400 + (i as u32 % 3) * 50, i as f32 / 10.0)
        } else {
            crate::store::NewItem { kind: Kind::Text, text: format!("Invented note number {i}: the quick brown fox jumps over the lazy dog, again and again."), ..Default::default() }
        };
        store.add(daemon::now_ms() - (n - i) as i64 * 1000, item, 10_000, 0);
    }
    println!("{} items", store.items.len());
    0
}

pub fn run() -> i32 {
    let dir = std::env::temp_dir().join(format!("copyra-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: single-threaded at this point.
    unsafe { std::env::set_var("COPYRA_DATA_DIR", &dir) };
    let station = match enter_private_station() {
        Ok(s) => s,
        Err(e) => {
            println!("FAIL  private station: {e}");
            return 2;
        }
    };
    println!("ok    isolated by: {station}");
    daemon::SELFTEST_WATCH.store(true, std::sync::atomic::Ordering::Relaxed);
    let d2 = dir.clone();
    std::thread::spawn(move || daemon::run(d2));
    if until("daemon", || daemon::with(|_| ()).is_some()).is_err() {
        println!("FAIL  the daemon did not start");
        return 2;
    }
    std::thread::sleep(Duration::from_millis(500));
    let mut failed = Vec::new();
    let f = |n: &str| fmt(n);
    let (png_fmt, html_fmt, exclude, can_include, own) = (f("PNG"), f("HTML Format"), f("ExcludeClipboardContentFromMonitorProcessing"), f("CanIncludeInClipboardHistory"), f("CopyraOwnCopy"));

    // 1. plain text
    let n0 = count();
    set(&[(13, utf16z("hello from the selftest"))]);
    step("text", until("text recorded", || count() == n0 + 1 && top().is_some_and(|e| e.kind == Kind::Text && e.text == "hello from the selftest")), &mut failed);

    // 2. text with HTML
    let n = count();
    let html = b"Version:0.9\r\nStartHTML:0\r\n<html><body><b>bold</b> text</body></html>".to_vec();
    set(&[(13, utf16z("bold text")), (html_fmt, html.clone())]);
    step("html", until("html recorded", || count() == n + 1 && top().is_some_and(|e| e.html && e.text == "bold text")), &mut failed);

    // 3. PNG format
    let n = count();
    let (w, h) = (40u32, 30u32);
    let rgba: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 13) as u8 * 18, 200, 255]).collect();
    let png = clip::encode_png(w, h, &rgba).expect("png");
    set(&[(png_fmt, png.clone())]);
    step("png", until("png recorded", || count() == n + 1 && top().is_some_and(|e| e.kind == Kind::Image && e.w == w && e.h == h)), &mut failed);

    // 4. DIB only (a screenshot tool, Paint)
    let n = count();
    let rgba2: Vec<u8> = (0..24 * 16).flat_map(|i| [10u8, (i % 200) as u8, 90, 255]).collect();
    set(&[(8, clip::build_dib(24, 16, &rgba2))]);
    step("dib", until("dib recorded", || count() == n + 1 && top().is_some_and(|e| e.kind == Kind::Image && e.w == 24 && e.h == 16)), &mut failed);

    // 5. files
    let n = count();
    let (fa, fb) = (dir.join("one.txt"), dir.join("two.txt"));
    let _ = std::fs::write(&fa, "1");
    let _ = std::fs::write(&fb, "2");
    let files = vec![fa.display().to_string(), fb.display().to_string()];
    set(&[(15, clip::build_hdrop(&files)), (f("Preferred DropEffect"), dword(5))]);
    step("files", until("files recorded", || count() == n + 1 && top().is_some_and(|e| e.kind == Kind::Files && e.files.len() == 2)), &mut failed);

    // 6. never recorded: the monitor-exclusion marker, "can include in history = 0", a viewer-ignore marker, blank text
    let n = count();
    set(&[(13, utf16z("secret password 1")), (exclude, dword(1))]);
    step("secret marker (Exclude...Monitor...)", stays("exclude", n), &mut failed);
    set(&[(13, utf16z("secret password 2")), (can_include, dword(0))]);
    step("secret marker (CanIncludeInClipboardHistory=0)", stays("can_include", n), &mut failed);
    set(&[(13, utf16z("secret password 3")), (f("Clipboard Viewer Ignore"), dword(1))]);
    step("secret marker (Clipboard Viewer Ignore)", stays("viewer_ignore", n), &mut failed);
    set(&[(13, utf16z("   \r\n  "))]);
    step("blank text", stays("blank", n), &mut failed);
    set(&[(13, utf16z("own copy")), (own, dword(1))]);
    step("our own copy marker", stays("own", n), &mut failed);

    // 7. our own write: no new item, and what we wrote reads back the same
    let n = count();
    let payload = Payload { kind: Kind::Text, text: "written by copyra".into(), html: Some(html.clone()), png: None, files: vec![] };
    let wrote = clipsys::write(&payload, false);
    step("write text+html", wrote.map_err(|e| format!("{e:?}")), &mut failed);
    let back: Option<Raw> = clipsys::read_with(true).map(|(_, r)| r);
    step("read back the text and the HTML", match back {
        Some(r) if r.text.as_deref() == Some("written by copyra") && r.html.as_deref() == Some(&html[..]) => Ok(()),
        _ => Err("different".into()),
    }, &mut failed);
    step("own write is not recorded again", stays("own write", n), &mut failed);
    let payload = Payload { kind: Kind::Image, text: String::new(), html: None, png: Some(png.clone()), files: vec![] };
    let wrote = clipsys::write(&payload, false);
    step("write image", wrote.map_err(|e| format!("{e:?}")), &mut failed);
    step("image reads back as the same PNG size", match clipsys::read_with(true).map(|(_, r)| r) {
        Some(r) if r.png.as_deref().and_then(clip::png_size) == Some((w, h)) => Ok(()),
        _ => Err("different".into()),
    }, &mut failed);
    let payload = Payload { kind: Kind::Files, text: String::new(), html: None, png: None, files: files.clone() };
    step("write files", clipsys::write(&payload, false).map_err(|e| format!("{e:?}")), &mut failed);
    step("files read back", match clipsys::read_with(true).map(|(_, r)| r) {
        Some(r) if r.files == files => Ok(()),
        _ => Err("different".into()),
    }, &mut failed);

    // 8. a burst: 30 copies 15 ms apart. The watcher may merge some, but must keep the last and must not stall.
    let n = count();
    for i in 0..30 {
        set(&[(13, utf16z(&format!("burst {i}")))]);
        std::thread::sleep(Duration::from_millis(15));
    }
    step("burst keeps the last copy", until("burst", || top().is_some_and(|e| e.text == "burst 29")), &mut failed);
    println!("info  burst of 30 recorded {} item(s)", count() - n);

    // 9. pause: nothing is recorded while paused
    daemon::with(|d| d.cfg.paused_until = crate::config::PAUSE_FOREVER);
    let n = count();
    set(&[(13, utf16z("copied while paused"))]);
    step("pause", stays("paused", n), &mut failed);
    daemon::with(|d| d.cfg.paused_until = 0);

    // 10. a duplicate moves to the top
    set(&[(13, utf16z("hello from the selftest"))]);
    step("duplicate moves to the top", until("dup", || top().is_some_and(|e| e.text == "hello from the selftest")), &mut failed);

    // 11. the 4K picture: recorded within the limits
    let (bw, bh) = (3840u32, 2160u32);
    let big: Vec<u8> = (0..bw * bh).flat_map(|i| [(i % 255) as u8, ((i / 7) % 255) as u8, 90, 255]).collect();
    let before = count();
    set(&[(8, clip::build_dib(bw, bh, &big))]);
    drop(big);
    step("4K image", until("4k", || top().is_some_and(|e| e.kind == Kind::Image && e.w == bw && e.h == bh)), &mut failed);
    println!("info  items before/after the 4K image: {before}/{}", count());
    let _ = Ref::Hist(0);

    if failed.is_empty() {
        println!("SELFTEST OK");
        0
    } else {
        println!("SELFTEST FAILED: {}", failed.join(", "));
        1
    }
}

/// Runs this program again with `args` on a new desktop of the current window station and returns its exit code.
pub fn run_on_desktop(desktop: &str, args: &[String]) -> i32 {
    let rest: Vec<&String> = {
        let i = args.iter().position(|a| a == "--on-desktop").unwrap_or(0);
        args.iter().enumerate().filter(|(j, _)| *j != i && *j != i + 1).map(|(_, a)| a).collect()
    };
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let mut cmd = format!("\"{exe}\"");
    for a in rest {
        cmd.push(' ');
        if a.contains(' ') {
            cmd.push_str(&format!("\"{a}\""));
        } else {
            cmd.push_str(a);
        }
    }
    // SAFETY: documented Win32 calls; the buffers outlive the calls.
    unsafe {
        let desk = CreateDesktopW(wide(desktop).as_ptr(), std::ptr::null(), std::ptr::null(), 0, GENERIC_ALL, std::ptr::null());
        if desk.is_null() {
            println!("cannot create the desktop");
            return 2;
        }
        let mut name = wide(&format!("WinSta0\\{desktop}"));
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = name.as_mut_ptr();
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut cmdw = wide(&cmd);
        if CreateProcessW(std::ptr::null(), cmdw.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, 0, std::ptr::null(), std::ptr::null(), &si, &mut pi) == 0 {
            println!("cannot start the process");
            return 2;
        }
        println!("pid {}", pi.dwProcessId);
        WaitForSingleObject(pi.hProcess, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(pi.hProcess, &mut code);
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        CloseDesktop(desk);
        code as i32
    }
}
