//! The daemon's Windows message loop: the global shortcut (`RegisterHotKey`, and for Win+V alone the keyboard hook),
//! the clipboard listener, sleep/resume and unlock, the tray refresh and a clean shutdown. One hidden top-level
//! window receives it all; nothing polls.

use crate::hotkey::Hotkey;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, MSG, WNDCLASSW,
};

const WM_HOTKEY: u32 = 0x0312;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
const WM_POWERBROADCAST: u32 = 0x0218;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WM_APP: u32 = 0x8000;
const WM_QUIT_REQUEST: u32 = WM_APP + 1;
const WM_TRAY_REFRESH: u32 = WM_APP + 2;
const WM_REBIND: u32 = WM_APP + 3;
const WM_HOOK_OPEN: u32 = WM_APP + 4;
const WM_RECORD: u32 = WM_APP + 5;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const WTS_SESSION_UNLOCK: usize = 0x8;
const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;

/// How the shortcut is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    None,
    /// `RegisterHotKey` with this id.
    Registered(u32),
    /// The keyboard hook (Win+V only).
    Hook,
}

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static MODE: Mutex<Mode> = Mutex::new(Mode::None);
/// Alternates between 1 and 2: a new shortcut is registered before the old one is let go.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);
/// The shortcut that is bound now.
static CURRENT: Mutex<Option<Hotkey>> = Mutex::new(None);
static REBIND: Mutex<Option<(Hotkey, Sender<Result<(), String>>)>> = Mutex::new(None);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Gets hold of `h`: `RegisterHotKey` first; for exactly Win+V, when Windows refuses with 1409, the hook.
fn bind(hwnd: HWND, h: &Hotkey) -> Result<Mode, String> {
    let Some(vk) = h.vk() else { return Err("unknown key".into()) };
    let id = NEXT_ID.load(Ordering::Relaxed);
    // SAFETY: plain Win32 call with a window of this thread.
    if unsafe { RegisterHotKey(hwnd, id as i32, h.win_modifiers() | MOD_NOREPEAT, vk) } != 0 {
        NEXT_ID.store(3 - id, Ordering::Relaxed);
        return Ok(Mode::Registered(id));
    }
    // SAFETY: plain Win32 call.
    let err = unsafe { GetLastError() };
    if err != ERROR_HOTKEY_ALREADY_REGISTERED {
        return Err(format!("error {err}"));
    }
    if h.is_win_v() {
        return crate::hook::start().map(|_| Mode::Hook).map_err(|_| "taken".to_string());
    }
    Err("taken".into())
}

/// Choosing the shortcut that is already held changes nothing (and must not fail with our own 1409).
fn is_same(current: &Option<Hotkey>, held: Mode, new: &Hotkey) -> bool {
    held != Mode::None && current.as_ref() == Some(new)
}

/// After the new shortcut was bound: should the old hold be let go? Not when both are the one hook (there is a single
/// hook, letting the old go would stop the new), and not when there was nothing.
fn release_old(old: Mode, new: Mode) -> bool {
    !matches!((old, new), (Mode::None, _) | (Mode::Hook, Mode::Hook))
}

fn release(hwnd: HWND, m: Mode) {
    match m {
        // SAFETY: plain Win32 call.
        Mode::Registered(id) => unsafe {
            UnregisterHotKey(hwnd, id as i32);
        },
        Mode::Hook => {
            if !crate::daemon::recording() {
                crate::hook::stop()
            }
        }
        Mode::None => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            crate::daemon::hotkey_pressed();
            0
        }
        WM_HOOK_OPEN => {
            if crate::daemon::recording() {
                crate::daemon::hook_recorded();
            } else {
                crate::daemon::hotkey_pressed();
            }
            0
        }
        WM_CLIPBOARDUPDATE => {
            crate::daemon::clipboard_changed();
            0
        }
        WM_POWERBROADCAST => {
            if wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND {
                crate::hook::reinstall();
            }
            1
        }
        WM_WTSSESSION_CHANGE => {
            if wp == WTS_SESSION_UNLOCK {
                crate::hook::reinstall();
            }
            0
        }
        WM_TRAY_REFRESH => {
            crate::tray::apply_pending();
            0
        }
        WM_RECORD => {
            // The window records a shortcut: Win+V must not open the Windows panel meanwhile, so the hook runs.
            if wp == 1 {
                let _ = crate::hook::start();
            } else if *MODE.lock().unwrap_or_else(|e| e.into_inner()) != Mode::Hook {
                crate::hook::stop();
            }
            0
        }
        WM_REBIND => {
            if let Some((h, reply)) = REBIND.lock().ok().and_then(|mut g| g.take()) {
                let old = *MODE.lock().unwrap_or_else(|e| e.into_inner());
                let same = is_same(&CURRENT.lock().unwrap_or_else(|e| e.into_inner()), old, &h);
                let r = if same { Ok(old) } else { bind(hwnd, &h) };
                if let (Ok(new), false) = (&r, same) {
                    let new = *new;
                    if release_old(old, new) {
                        release(hwnd, old);
                    }
                    *MODE.lock().unwrap_or_else(|e| e.into_inner()) = new;
                    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(h.clone());
                }
                let _ = reply.send(r.map(|_| ()));
            }
            0
        }
        WM_QUIT_REQUEST => {
            // SAFETY: plain Win32 call.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: default handling for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Runs the message loop until a quit is requested. `hotkey` is bound first (`None`: not at all, in a test run);
/// `watch` starts the clipboard listener (`false` in a test run); `setup` runs on this thread once the window
/// exists (it creates the tray) and learns whether the shortcut was taken.
pub fn run(hotkey: Option<Hotkey>, watch: bool, setup: impl FnOnce(Result<crate::hotkey::Via, String>)) {
    // SAFETY: standard window creation on this thread; the class and title are NUL-terminated.
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("CopyraDaemonWindow");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        let title = wide("Copyra");
        // A hidden top-level window (never shown), so it receives the power broadcasts too.
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
        if hwnd.is_null() {
            setup(Err("no window".into()));
            return;
        }
        MAIN_HWND.store(hwnd as isize, Ordering::Relaxed);
        let result = match &hotkey {
            Some(h) => bind(hwnd, h),
            None => Ok(Mode::None),
        };
        if let Ok(m) = result {
            *MODE.lock().unwrap_or_else(|e| e.into_inner()) = m;
            *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = hotkey.clone();
        }
        if watch {
            AddClipboardFormatListener(hwnd);
            WTSRegisterSessionNotification(hwnd, 0);
        }
        setup(result.map(|m| if m == Mode::Hook { crate::hotkey::Via::Hook } else { crate::hotkey::Via::Key }));
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let m = std::mem::replace(&mut *MODE.lock().unwrap_or_else(|e| e.into_inner()), Mode::None);
        release(hwnd, m);
        crate::hook::stop();
        if watch {
            RemoveClipboardFormatListener(hwnd);
        }
        MAIN_HWND.store(0, Ordering::Relaxed);
        DestroyWindow(hwnd);
    }
}

fn post(msg: u32, wp: usize) {
    let h = MAIN_HWND.load(Ordering::Relaxed);
    if h != 0 {
        // SAFETY: posting to a window of this process; failure is harmless.
        unsafe { PostMessageW(h as HWND, msg, wp, 0) };
    }
}

pub fn post_quit() {
    post(WM_QUIT_REQUEST, 0);
}

pub fn request_tray_refresh() {
    post(WM_TRAY_REFRESH, 0);
}

/// Called by the hook thread: Win+V was pressed.
pub fn post_hook_open() {
    post(WM_HOOK_OPEN, 0);
}

/// The window starts or stops recording a shortcut.
pub fn set_recording(on: bool) {
    post(WM_RECORD, on as usize);
}

/// Binds a new shortcut and lets the old one go only when that worked. Any thread.
pub fn rebind(h: &Hotkey) -> Result<(), String> {
    if MAIN_HWND.load(Ordering::Relaxed) == 0 {
        return Err("not running".into());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    if let Ok(mut g) = REBIND.lock() {
        *g = Some((h.clone(), tx));
    }
    post(WM_REBIND, 0);
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or_else(|_| Err("timeout".into()))
}

/// How the shortcut is held now.
pub fn mode() -> Mode {
    *MODE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The hidden window, for the self-test.
#[allow(dead_code)]
pub fn hwnd() -> isize {
    MAIN_HWND.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_is_not_let_go_when_the_new_shortcut_is_the_hook_too() {
        assert!(!release_old(Mode::Hook, Mode::Hook), "Win+V again while the hook runs");
        assert!(!release_old(Mode::None, Mode::Hook));
        assert!(!release_old(Mode::None, Mode::Registered(1)));
        assert!(release_old(Mode::Hook, Mode::Registered(1)));
        assert!(release_old(Mode::Registered(1), Mode::Hook));
        assert!(release_old(Mode::Registered(1), Mode::Registered(2)));
    }

    #[test]
    fn choosing_the_held_shortcut_again_is_not_a_conflict() {
        let a = Hotkey::parse("Ctrl+Alt+K").unwrap();
        let b = Hotkey::parse("Ctrl+Alt+L").unwrap();
        assert!(is_same(&Some(a.clone()), Mode::Registered(1), &a));
        assert!(is_same(&Some(Hotkey::default()), Mode::Hook, &Hotkey::default()));
        assert!(!is_same(&Some(a.clone()), Mode::Registered(1), &b));
        assert!(!is_same(&Some(a.clone()), Mode::None, &a), "nothing is held (it failed at start): try again");
        assert!(!is_same(&None, Mode::None, &a));
    }
}
