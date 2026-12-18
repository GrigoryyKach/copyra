//! The resident part of Copyra: the only writer of the data. It owns the shortcut, the clipboard watcher and the
//! tray icon, draws nothing, and answers the window process over IPC. Idle, it is blocked in the message loop.
//!
//! The window (`--window`) is a separate short-lived process that reads the data files read-only and sends every
//! change here as a one-line request carrying ids, never clipboard content.

use crate::clip;
use crate::config::{self, Config, PAUSE_FOREVER};
use crate::hotkey::Hotkey;
use crate::i18n::{self, Lang};
use crate::store::{Kind, LoadNote, Ref, Store};
use crate::strings;
use crate::tray_common::TrayState;
use crate::{clipsys, ipc, platform, tray};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

pub struct Daemon {
    pub dir: PathBuf,
    pub cfg: Config,
    pub store: Store,
    pub lang: Lang,
    /// Messages for the window (a broken file was set aside, an old one upgraded).
    pub notices: Vec<String>,
    /// Why the shortcut could not be taken (`None` when it works).
    pub hotkey_error: Option<String>,
    /// The shortcut is held by the keyboard hook (Win+V on Windows).
    pub via_hook: bool,
}

static STATE: OnceLock<Mutex<Daemon>> = OnceLock::new();
static QUIT: AtomicBool = AtomicBool::new(false);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
static CAPTURE: Mutex<Option<Sender<()>>> = Mutex::new(None);
static LAST_SEQ: AtomicU32 = AtomicU32::new(0);
/// A window records a shortcut: until this time (ms), Win+V is reported to it instead of opening a window.
static RECORDING_UNTIL: AtomicI64 = AtomicI64::new(0);
/// Tests and demos run without the real clipboard, shortcut, hook and autostart.
static LIVE: AtomicBool = AtomicBool::new(true);
/// The self-test (feature `selftest`) runs the real watcher in a private window station, with no shortcut and no tray.
#[cfg(feature = "selftest")]
pub static SELFTEST_WATCH: AtomicBool = AtomicBool::new(false);

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn with<R>(f: impl FnOnce(&mut Daemon) -> R) -> Option<R> {
    let m = STATE.get()?;
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut g))
}

/// Wakes the housekeeping thread (a pause started or ended, a limit changed).
pub fn wake() {
    let (lock, cv) = &WAKE;
    if let Ok(mut flag) = lock.lock() {
        *flag = true;
        cv.notify_all();
    }
}

pub fn request_quit() {
    QUIT.store(true, Ordering::Relaxed);
    wake();
    #[cfg(windows)]
    crate::winloop::post_quit();
    #[cfg(unix)]
    crate::unixloop::post_quit();
}

pub fn recording() -> bool {
    RECORDING_UNTIL.load(Ordering::Relaxed) > now_ms()
}

// ───────────────────────── the window ─────────────────────────

#[cfg(not(test))]
fn spawn(args: &[&str]) {
    if config::is_test_instance() {
        // The open-time measurement: the window reports how long after this moment its first frame was shown.
        std::env::set_var("COPYRA_T0", now_ms().to_string());
    }
    platform::spawn(args);
}

/// Tests record what would have been started instead of starting it.
#[cfg(test)]
pub static SPAWNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(test)]
fn spawn(args: &[&str]) {
    SPAWNED.lock().unwrap_or_else(|e| e.into_inner()).push(args.join(" "));
}

fn start_window(extra: &[&str]) {
    let prev = platform::foreground_window().to_string();
    platform::allow_foreground();
    let mut args = vec!["--window", "--prev", prev.as_str()];
    args.extend_from_slice(extra);
    spawn(&args);
}

/// The shortcut: closes the window when it is open, opens it otherwise.
pub fn toggle_window() {
    if ipc::request("window", "close").is_some() {
        return;
    }
    start_window(&[]);
}

/// Opens the window, or brings the open one forward. Never a second one.
pub fn show_window(view: Option<&str>) {
    platform::allow_foreground();
    let msg = view.map(|v| format!("view {v}")).unwrap_or_else(|| "focus".into());
    if ipc::request("window", &msg).is_some() {
        return;
    }
    match view {
        Some(v) => start_window(&["--view", v]),
        None => start_window(&[]),
    }
}

/// Called on the message-loop thread: never waits for a pipe there.
pub fn hotkey_pressed() {
    let prev = platform::foreground_window();
    platform::allow_foreground();
    let _ = std::thread::Builder::new().name("copyra-toggle".into()).spawn(move || {
        if ipc::request("window", "close").is_some() {
            return;
        }
        let prev = prev.to_string();
        spawn(&["--window", "--prev", &prev]);
    });
}

pub fn open_async(view: Option<&'static str>) {
    let _ = std::thread::Builder::new().name("copyra-open".into()).spawn(move || show_window(view));
}

/// Win+V was pressed while a window records a shortcut: tell it.
pub fn hook_recorded() {
    let _ = std::thread::Builder::new().name("copyra-rec".into()).spawn(|| {
        ipc::request("window", "recorded Win+V");
    });
}

fn notify_window(msg: &'static str) {
    let _ = std::thread::Builder::new().name("copyra-notify".into()).spawn(move || {
        ipc::request("window", msg);
    });
}

// ───────────────────────── the clipboard ─────────────────────────

/// The system says the clipboard changed (message loop thread, or the X11 / Wayland watcher): hand it to the worker.
pub fn clipboard_changed() {
    if let Some(tx) = CAPTURE.lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(());
    }
}

fn start_capture_thread() {
    let (tx, rx) = channel::<()>();
    if let Ok(mut g) = CAPTURE.lock() {
        *g = Some(tx);
    }
    let _ = std::thread::Builder::new().name("copyra-capture".into()).spawn(move || {
        while rx.recv().is_ok() {
            // One copy often raises several updates: wait a moment and take them as one.
            std::thread::sleep(Duration::from_millis(60));
            while rx.try_recv().is_ok() {}
            capture_once();
        }
    });
}

/// Reads the clipboard once and records it, unless it is paused, private, ours or over a limit.
pub fn capture_once() {
    let paused = with(|d| d.cfg.paused(now_ms())).unwrap_or(true);
    if paused {
        return;
    }
    #[cfg(windows)]
    {
        let seq = clipsys::sequence();
        if seq != 0 && LAST_SEQ.swap(seq, Ordering::Relaxed) == seq {
            return;
        }
    }
    let Some((flags, raw)) = clipsys::read_current() else { return };
    if !flags.recordable() {
        return;
    }
    record(raw);
}

/// Stores what was read, if it is worth it. Also used by the self-test.
pub fn record(raw: clip::Raw) {
    let Some((images, max_items, max_age)) = with(|d| (d.cfg.record_images, d.cfg.max_items, d.cfg.max_age_days)) else { return };
    let Some(mut item) = clip::build_item(&raw, images) else { return };
    if item.kind == Kind::Files && item.thumb.is_none() {
        item.thumb = item.files.first().and_then(|f| clip::file_thumbnail(f));
    }
    drop(raw);
    let added = with(|d| d.store.add(now_ms(), item, max_items, max_age)).flatten();
    if added.is_some() {
        notify_window("reload");
    }
}

/// Puts an item back on the clipboard. Reply code: `ok`, `gone`, `missing`, `busy`, `failed`.
fn copy_item(r: Ref, plain: bool) -> &'static str {
    let Some(payload) = with(|d| d.store.payload(r)).flatten() else { return "gone" };
    if !LIVE.load(Ordering::Relaxed) {
        // A test instance never touches the real clipboard.
        return "ok";
    }
    match clipsys::write(&payload, plain) {
        Ok(()) => {
            if let Ref::Hist(id) = r {
                with(|d| d.store.touch(id, now_ms()));
            }
            "ok"
        }
        Err(clipsys::WriteError::Busy) => "busy",
        Err(clipsys::WriteError::Missing) => "missing",
        Err(clipsys::WriteError::Failed) => "failed",
    }
}

// ───────────────────────── state ─────────────────────────

impl Daemon {
    fn save_cfg(&self) {
        self.cfg.save_to(&self.dir);
    }

    fn tray_state(&self) -> TrayState {
        TrayState { lang: self.lang, hotkey: self.cfg.hotkey().to_string(), paused: self.cfg.paused(now_ms()), until_resumed: self.cfg.paused_until == PAUSE_FOREVER }
    }

    fn state_json(&self) -> String {
        json!({
            "hotkey": self.cfg.hotkey,
            "hotkey_error": self.hotkey_error,
            "via_hook": self.via_hook,
            "notices": self.notices,
            "paused": self.cfg.paused(now_ms()),
            "count": self.store.items.len(),
            "bytes": self.store.bytes_used(),
        })
        .to_string()
    }

    fn default_folder(&mut self) -> Option<u64> {
        if let Some(f) = self.folders_first() {
            return Some(f);
        }
        let name = strings::TABLE.get(self.lang).folder_default;
        self.store.folder_new(name)
    }

    fn folders_first(&self) -> Option<u64> {
        self.store.folders.first().map(|f| f.id)
    }

    fn cleanup(&mut self) -> usize {
        let n = self.store.cleanup(now_ms(), self.cfg.max_items, self.cfg.max_age_days).len();
        if n > 0 {
            notify_window("reload");
        }
        n
    }
}

pub fn update_tray() {
    if let Some(s) = with(|d| d.tray_state()) {
        tray::update(s);
    }
}

// ───────────────────────── housekeeping ─────────────────────────

/// Sleeps until something needs doing: a pause ends (the tray changes) or an hour passes (clean-up by age).
/// Blocked in a condition variable the rest of the time.
fn housekeeping_loop() {
    while !QUIT.load(Ordering::Relaxed) {
        let now = now_ms();
        let wait = with(|d| {
            if d.cfg.paused_until != 0 && d.cfg.paused_until != PAUSE_FOREVER && d.cfg.paused_until <= now {
                d.cfg.paused_until = 0;
                d.save_cfg();
            }
            if d.cfg.max_age_days > 0 {
                d.cleanup();
            }
            let hour = 3_600_000;
            if d.cfg.paused_until != 0 && d.cfg.paused_until != PAUSE_FOREVER { (d.cfg.paused_until - now).clamp(1000, hour) } else { hour }
        })
        .unwrap_or(3_600_000);
        update_tray();
        let (lock, cv) = &WAKE;
        let mut flag = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !*flag {
            flag = cv.wait_timeout(flag, Duration::from_millis(wait as u64)).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
        }
        *flag = false;
    }
}

// ───────────────────────── IPC ─────────────────────────

fn ok_json() -> String {
    json!({"ok": true}).to_string()
}

fn err_json(code: &str) -> String {
    json!({"ok": false, "err": code}).to_string()
}

/// `failed`: the item is gone, or the index could not be written (the change was rolled back).
fn reply(ok: bool) -> String {
    if ok { ok_json() } else { err_json("failed") }
}

/// A request that arrives while the data is still loading waits for it (a few seconds at most).
fn wait_ready() -> bool {
    for _ in 0..100 {
        if STATE.get().is_some() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// One request line in, one reply line out.
pub fn handle(msg: &str) -> String {
    let (cmd, rest) = msg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((msg, ""));
    let mut parts = rest.splitn(3, ' ');
    let (a, b, c) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if cmd != "ping" && !wait_ready() {
        return err_json("starting");
    }
    match cmd {
        "ping" => "pong".into(),
        // Linux/Wayland: the `wl-paste --watch` child announces a copy (no data travels with it).
        // Measurement helper (self-test builds only): records a generated picture as if it had been copied.
        #[cfg(feature = "selftest")]
        "selftest_image" => {
            if let (Ok(w), Ok(h)) = (a.parse::<u32>(), b.parse::<u32>()) {
                let rgba: Vec<u8> = (0..w * h).flat_map(|i| [(i % 255) as u8, ((i / 7) % 255) as u8, 90, 255]).collect();
                record(clip::Raw { dib: Some(clip::build_dib(w, h, &rgba)), ..Default::default() });
            }
            ok_json()
        }
        "clip_changed" => {
            clipboard_changed();
            ok_json()
        }
        "show" => {
            open_async(None);
            "ok".into()
        }
        "settings" => {
            open_async(Some("settings"));
            "ok".into()
        }
        "clear_ask" => {
            open_async(Some("clear"));
            "ok".into()
        }
        "toggle" => {
            let _ = std::thread::spawn(toggle_window);
            "ok".into()
        }
        "state" => with(|d| d.state_json()).unwrap_or_else(|| "{}".into()),
        "copy" => {
            let Some(r) = Ref::parse(a) else { return err_json("bad") };
            match copy_item(r, b == "plain") {
                "ok" => ok_json(),
                code => err_json(code),
            }
        }
        "delete" => match Ref::parse(a) {
            Some(Ref::Hist(id)) => reply(with(|d| d.store.delete_history(id)).unwrap_or(false)),
            Some(Ref::Saved(id)) => reply(with(|d| d.store.saved_delete(id)).unwrap_or(false)),
            None => err_json("bad"),
        },
        // save <history id> <folder id, 0 = the first folder> <name>
        "save" => {
            let (Ok(hid), Ok(folder)) = (a.parse::<u64>(), b.parse::<u64>()) else { return err_json("bad") };
            let r = with(|d| {
                let folder = if folder == 0 { d.default_folder()? } else { folder };
                d.store.save_item(hid, folder, c).map(|sid| (sid, folder))
            })
            .flatten();
            match r {
                Some((sid, folder)) => json!({"ok": true, "id": sid, "folder": folder}).to_string(),
                None => err_json("failed"),
            }
        }
        "rename" => reply(a.parse().ok().and_then(|id| with(|d| d.store.saved_rename(id, &format!("{b} {c}")))).unwrap_or(false)),
        "move" => reply(a.parse().ok().zip(b.parse().ok()).and_then(|(id, f)| with(|d| d.store.saved_move(id, f))).unwrap_or(false)),
        "folder_new" => match with(|d| d.store.folder_new(rest)).flatten() {
            Some(id) => json!({"ok": true, "id": id}).to_string(),
            None => err_json("failed"),
        },
        "folder_rename" => reply(a.parse().ok().and_then(|id| with(|d| d.store.folder_rename(id, &format!("{b} {c}")))).unwrap_or(false)),
        "folder_delete" => match a.parse().ok().and_then(|id| with(|d| d.store.folder_delete(id))).flatten() {
            Some(n) => json!({"ok": true, "removed": n}).to_string(),
            None => err_json("failed"),
        },
        "clear_history" => reply(with(|d| d.store.clear_history()).unwrap_or(false)),
        "pause" => {
            let until = if a == "inf" { PAUSE_FOREVER } else { now_ms() + a.parse::<i64>().unwrap_or(15).clamp(1, 24 * 60) * 60_000 };
            with(|d| {
                d.cfg.paused_until = until;
                d.save_cfg();
            });
            wake();
            update_tray();
            ok_json()
        }
        "resume" => {
            with(|d| {
                d.cfg.paused_until = 0;
                d.save_cfg();
            });
            wake();
            update_tray();
            ok_json()
        }
        "reload" => {
            with(|d| {
                d.cfg = Config::load_from(&d.dir);
                d.lang = i18n::resolve(d.cfg.language.as_deref());
                d.cleanup();
            });
            wake();
            update_tray();
            ok_json()
        }
        "hotkey" => set_hotkey(rest),
        "record_on" => {
            RECORDING_UNTIL.store(now_ms() + 30_000, Ordering::Relaxed);
            #[cfg(windows)]
            if LIVE.load(Ordering::Relaxed) {
                crate::winloop::set_recording(true);
            }
            ok_json()
        }
        "record_off" => {
            RECORDING_UNTIL.store(0, Ordering::Relaxed);
            #[cfg(windows)]
            if LIVE.load(Ordering::Relaxed) {
                crate::winloop::set_recording(false);
            }
            ok_json()
        }
        "quit" => {
            request_quit();
            "ok".into()
        }
        _ => err_json("unknown"),
    }
}

fn set_hotkey(spec: &str) -> String {
    let Some(h) = Hotkey::parse(spec) else { return err_json("invalid") };
    // The daemon lock is not held while the message loop thread binds the key.
    let result = if LIVE.load(Ordering::Relaxed) { rebind(&h) } else { Ok(()) };
    match result {
        Ok(()) => {
            with(|d| {
                d.cfg.hotkey = h.to_string();
                d.hotkey_error = None;
                d.via_hook = LIVE.load(Ordering::Relaxed) && hook_active();
                d.cfg.save_to(&d.dir);
            });
            update_tray();
            ok_json()
        }
        Err(e) => err_json(if e == "taken" { "taken" } else { "failed" }),
    }
}

fn hook_active() -> bool {
    #[cfg(windows)]
    return crate::winloop::mode() == crate::winloop::Mode::Hook;
    #[cfg(unix)]
    return false;
}

fn rebind(h: &Hotkey) -> Result<(), String> {
    #[cfg(windows)]
    return crate::winloop::rebind(h);
    #[cfg(unix)]
    return crate::unixloop::rebind(h);
}

// ───────────────────────── process entry ─────────────────────────

/// Runs the daemon until Exit. Returns at once when another daemon already runs for this data folder.
pub fn run(dir: PathBuf) {
    // The single-instance lock comes first: a second start must not touch (set aside, clean up) any file the first
    // one is working on. Requests that arrive while the data loads wait in `handle` (see `wait_ready`).
    if !ipc::serve("daemon", handle) {
        return;
    }
    let mut cfg = Config::load_from(&dir);
    let test = config::is_test_instance();
    if test {
        if let Ok(l) = std::env::var("COPYRA_LANG") {
            cfg.language = Some(l);
        }
    }
    let _ = config::create_private_dir(&dir);
    let store = Store::load(&dir, true);
    let lang = i18n::resolve(cfg.language.as_deref());
    if cfg.language.is_none() {
        cfg.language = Some(lang.code().to_string());
        cfg.save_to(&dir);
    }
    let t = strings::TABLE.get(lang);
    let mut notices = Vec::new();
    for n in &store.notes {
        notices.push(match n {
            LoadNote::Corrupt(name) => t.notice_corrupt.replace("{name}", name),
            LoadNote::Newer(name) => t.notice_newer.replace("{name}", name),
            LoadNote::Unreadable(name) => t.notice_unreadable.replace("{name}", name),
        });
    }
    if let Some(n) = &cfg.notice {
        notices.push(t.notice_config_corrupt.replace("{name}", n));
    }
    let hotkey = cfg.hotkey();
    LIVE.store(!test, Ordering::Relaxed);
    let live = !test;
    let _ = STATE.set(Mutex::new(Daemon { dir, cfg, store, lang, notices, hotkey_error: None, via_hook: false }));
    with(|d| d.cleanup());
    start_capture_thread();
    std::thread::Builder::new().name("copyra-housekeeping".into()).spawn(housekeeping_loop).ok();
    let on_ready = move |result: Result<crate::hotkey::Via, String>| {
        with(|d| {
            d.via_hook = matches!(result, Ok(crate::hotkey::Via::Hook));
            d.hotkey_error = result.err();
        });
        if cfg!(feature = "selftest") && !live {
            return;
        }
        if let Some(s) = with(|d| d.tray_state()) {
            tray::create(&s, crate::ICON_PNG);
        }
    };
    #[cfg(windows)]
    {
        #[cfg(feature = "selftest")]
        let watch = live || SELFTEST_WATCH.load(Ordering::Relaxed);
        #[cfg(not(feature = "selftest"))]
        let watch = live;
        crate::winloop::run(live.then_some(hotkey), watch, on_ready);
        tray::remove();
    }
    #[cfg(unix)]
    {
        crate::unixloop::run(live.then_some(hotkey), live, on_ready);
        tray::remove();
    }
    QUIT.store(true, Ordering::Relaxed);
    wake();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The daemon state is one global, so one test walks through everything the window can ask.
    #[test]
    fn requests_end_to_end() {
        let _env = config::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("copyra-daemon-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        LIVE.store(false, Ordering::Relaxed);
        let cfg = Config::load_from(&dir);
        let mut store = Store::load(&dir, true);
        let a = store.add(1, crate::store::NewItem { kind: Kind::Text, text: "alpha".into(), ..Default::default() }, 200, 0).unwrap();
        let _ = STATE.set(Mutex::new(Daemon { dir: dir.clone(), cfg, store, lang: Lang::En, notices: vec![], hotkey_error: None, via_hook: false }));

        assert_eq!(handle("ping"), "pong");
        // The window asks to copy: ids only. A test instance answers ok without touching the clipboard.
        assert_eq!(handle(&format!("copy h{a}")), ok_json());
        assert_eq!(handle("copy h999"), err_json("gone"));
        assert_eq!(handle("copy zzz"), err_json("bad"));
        // Save into the first folder (created with the localised name), with a name made of several words.
        let saved: serde_json::Value = serde_json::from_str(&handle(&format!("save {a} 0 My   first note"))).unwrap();
        assert_eq!(saved["ok"], true);
        let (sid, fid) = (saved["id"].as_u64().unwrap(), saved["folder"].as_u64().unwrap());
        with(|d| {
            assert_eq!(d.store.folders[0].name, "General");
            assert_eq!(d.store.saved[0].name, "My first note");
        });
        assert_eq!(handle(&format!("rename {sid} Better name")), ok_json());
        let f2: serde_json::Value = serde_json::from_str(&handle("folder_new Work stuff")).unwrap();
        let f2 = f2["id"].as_u64().unwrap();
        assert_eq!(handle(&format!("move {sid} {f2}")), ok_json());
        assert_eq!(handle(&format!("move {sid} 999")), err_json("failed"));
        with(|d| assert_eq!((d.store.saved[0].name.as_str(), d.store.saved[0].folder, d.store.folders[1].name.as_str()), ("Better name", f2, "Work stuff")));
        // Delete from the history leaves the saved copy alone.
        assert_eq!(handle(&format!("delete h{a}")), ok_json());
        assert_eq!(handle(&format!("delete h{a}")), err_json("failed"));
        with(|d| assert_eq!(d.store.saved.len(), 1));
        let gone: serde_json::Value = serde_json::from_str(&handle(&format!("folder_delete {f2}"))).unwrap();
        assert_eq!(gone["removed"], 1);
        assert_eq!(handle(&format!("folder_delete {fid}")), ok_json().replace("true}", "true,\"removed\":0}").replace("{\"ok\":true,\"removed\":0}", "{\"ok\":true,\"removed\":0}"));
        // Pause and resume survive in the config file.
        assert_eq!(handle("pause 15"), ok_json());
        assert!(Config::load_from(&dir).paused(now_ms()));
        assert!(!with(|d| d.cfg.paused_until == PAUSE_FOREVER).unwrap());
        assert_eq!(handle("pause inf"), ok_json());
        assert_eq!(Config::load_from(&dir).paused_until, PAUSE_FOREVER);
        assert_eq!(handle("resume"), ok_json());
        assert_eq!(Config::load_from(&dir).paused_until, 0);
        // Nothing is recorded while paused.
        handle("pause 15");
        let before = with(|d| d.store.items.len()).unwrap();
        capture_once();
        assert_eq!(with(|d| d.store.items.len()).unwrap(), before);
        assert_eq!(handle("bogus"), err_json("unknown"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
