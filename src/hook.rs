//! Win+V on Windows. `RegisterHotKey` refuses it (Windows owns Win+V), so for exactly this one shortcut a
//! low-level keyboard hook (`WH_KEYBOARD_LL`) takes it over, and nothing in Windows is changed: the hook lives only
//! as long as Copyra, and Win+V is the Windows panel again the moment it exits, crashes or another shortcut is chosen.
//!
//! What the hook looks at: only the key `V`, and only to ask "is a Win key down and Ctrl, Shift, Alt up?". Every other
//! key goes straight to `CallNextHookEx` and is never read, stored, counted or logged. The callback allocates nothing,
//! takes no lock and writes no file (Windows silently removes a slow hook): it compares and posts a message.
//!
//! Windows would open the Start menu when Win is released after a swallowed `V`, so a key with no meaning
//! (`VK 0xE8`, marked with our own tag, ignored by this hook) is injected between them.
//!
//! The decision is a pure function ([`decide`]), tested without any keyboard.

/// Tags the key we inject ourselves (`dwExtraInfo`), so the hook ignores it.
pub const OWN_TAG: usize = 0x434f_5059;
pub const VK_V: u32 = 0x56;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Not ours: Windows and the program in front get the key.
    Pass,
    /// Eat the key.
    Swallow,
    /// Eat the key and open Copyra.
    Open,
}

#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub vk: u32,
    pub down: bool,
    /// Injected by Copyra itself.
    pub own: bool,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Mods {
    pub win: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Is a `V` we swallowed still held? Its repeats and its release are swallowed too, so one press opens once.
#[derive(Default, Debug)]
pub struct State {
    pub swallowing: bool,
}

pub fn decide(st: &mut State, k: Key, m: Mods) -> Verdict {
    if k.own || k.vk != VK_V {
        return Verdict::Pass;
    }
    if k.down {
        if st.swallowing {
            return Verdict::Swallow; // auto-repeat
        }
        if m.win && !m.ctrl && !m.shift && !m.alt {
            st.swallowing = true;
            return Verdict::Open;
        }
        return Verdict::Pass;
    }
    if st.swallowing {
        st.swallowing = false;
        return Verdict::Swallow; // the release, even if Win went up first
    }
    Verdict::Pass
}

#[cfg(windows)]
pub use imp::{reinstall, start, stop};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    const WM_APP: u32 = 0x8000;
    const T_MASK: u32 = WM_APP + 1;
    const T_REINSTALL: u32 = WM_APP + 2;
    const T_STOP: u32 = WM_APP + 3;

    /// The id of the hook thread, 0 when there is none.
    static THREAD: AtomicU32 = AtomicU32::new(0);
    static LIVE: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static STATE: Cell<bool> = const { Cell::new(false) };
        static HOOK: Cell<HHOOK> = const { Cell::new(std::ptr::null_mut()) };
    }

    fn down(vk: u16) -> bool {
        // SAFETY: plain Win32 call.
        unsafe { GetAsyncKeyState(vk as i32) < 0 }
    }

    unsafe extern "system" fn proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == 0 {
            // SAFETY: for `WH_KEYBOARD_LL` with `code == HC_ACTION`, `lp` points at a `KBDLLHOOKSTRUCT`.
            let k = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
            // Only V is looked at; any other key falls through to CallNextHookEx below untouched.
            if k.vkCode == VK_V {
                let is_down = wp as u32 == WM_KEYDOWN || wp as u32 == WM_SYSKEYDOWN;
                let mut st = State { swallowing: STATE.with(Cell::get) };
                let mods = if is_down && !st.swallowing {
                    Mods { win: down(VK_LWIN) || down(VK_RWIN), ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU) }
                } else {
                    Mods::default()
                };
                let v = decide(&mut st, Key { vk: k.vkCode, down: is_down, own: k.dwExtraInfo == OWN_TAG }, mods);
                STATE.with(|s| s.set(st.swallowing));
                match v {
                    Verdict::Open => {
                        crate::winloop::post_hook_open();
                        // SAFETY: posting a message to this very thread.
                        unsafe { PostThreadMessageW(GetCurrentThreadId(), T_MASK, 0, 0) };
                        return 1;
                    }
                    Verdict::Swallow => return 1,
                    Verdict::Pass => {}
                }
            }
        }
        // SAFETY: the standard way to hand an event on.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
    }

    fn install() -> bool {
        // SAFETY: standard hook installation on this thread, which runs a message loop.
        unsafe {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc), GetModuleHandleW(std::ptr::null()), 0);
            HOOK.with(|c| c.set(h));
            STATE.with(|s| s.set(false));
            !h.is_null()
        }
    }

    fn uninstall() {
        let h = HOOK.with(|c| c.replace(std::ptr::null_mut()));
        if !h.is_null() {
            // SAFETY: the handle came from SetWindowsHookExW on this thread.
            unsafe { UnhookWindowsHookEx(h) };
        }
    }

    fn key(up: bool) -> INPUT {
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xE8, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: OWN_TAG } } }
    }

    /// Stops the Start menu from opening when the Win key goes up after the swallowed V.
    fn inject_mask() {
        let inputs = [key(false), key(true)];
        // SAFETY: two valid INPUT structures.
        unsafe { SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    }

    /// Starts the hook thread. `Err` when Windows refused the hook.
    pub fn start() -> Result<(), String> {
        if running() {
            return Ok(());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("copyra-hook".into())
            .spawn(move || {
                // SAFETY: plain Win32 calls on this thread.
                unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                    let mut msg: MSG = std::mem::zeroed();
                    // Make the thread's message queue exist before anybody posts to it.
                    PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 0);
                    if !install() {
                        let _ = tx.send(Err("hook".to_string()));
                        return;
                    }
                    THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
                    LIVE.store(true, Ordering::Relaxed);
                    let _ = tx.send(Ok(()));
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        match msg.message {
                            T_MASK => inject_mask(),
                            T_REINSTALL => {
                                uninstall();
                                install();
                            }
                            T_STOP => break,
                            _ => {}
                        }
                    }
                    uninstall();
                    LIVE.store(false, Ordering::Relaxed);
                    THREAD.store(0, Ordering::Relaxed);
                }
            })
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or_else(|_| Err("timeout".into()))
    }

    use windows_sys::Win32::UI::WindowsAndMessaging::PeekMessageW;

    fn post(m: u32) {
        let t = THREAD.load(Ordering::Relaxed);
        if t != 0 {
            // SAFETY: posting to a thread of this process; failure is harmless.
            unsafe { PostThreadMessageW(t, m, 0, 0) };
        }
    }

    pub fn stop() {
        post(T_STOP);
    }

    /// After sleep or an unlock Windows may have dropped the hook: put it back.
    pub fn reinstall() {
        post(T_REINSTALL);
    }

    pub fn running() -> bool {
        LIVE.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(vk: u32, down: bool) -> Key {
        Key { vk, down, own: false }
    }
    const WIN: Mods = Mods { win: true, ctrl: false, shift: false, alt: false };
    const NONE: Mods = Mods { win: false, ctrl: false, shift: false, alt: false };

    #[test]
    fn v_alone_and_other_keys_pass() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, k(VK_V, true), NONE), Verdict::Pass);
        assert_eq!(decide(&mut st, k(VK_V, false), NONE), Verdict::Pass);
        assert_eq!(decide(&mut st, k(0x41, true), WIN), Verdict::Pass, "Win+A is not ours");
        assert!(!st.swallowing);
    }

    #[test]
    fn win_v_opens_once_and_swallows_repeats_and_release() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, k(VK_V, true), WIN), Verdict::Open);
        for _ in 0..5 {
            assert_eq!(decide(&mut st, k(VK_V, true), WIN), Verdict::Swallow);
        }
        assert_eq!(decide(&mut st, k(VK_V, false), WIN), Verdict::Swallow);
        // The next press opens again.
        assert_eq!(decide(&mut st, k(VK_V, true), WIN), Verdict::Open);
    }

    #[test]
    fn win_released_before_v_still_swallows_the_release() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, k(VK_V, true), WIN), Verdict::Open);
        // Win went up first: V up must still be eaten, or a stray key-up reaches the program.
        assert_eq!(decide(&mut st, k(VK_V, false), NONE), Verdict::Swallow);
        assert_eq!(decide(&mut st, k(VK_V, true), NONE), Verdict::Pass, "V without Win after that is normal typing");
    }

    #[test]
    fn other_modifier_combinations_pass() {
        for m in [Mods { win: true, shift: true, ..NONE }, Mods { win: true, ctrl: true, ..NONE }, Mods { win: true, alt: true, ..NONE }, Mods { ctrl: true, ..NONE }, Mods { shift: true, ..NONE }] {
            let mut st = State::default();
            assert_eq!(decide(&mut st, k(VK_V, true), m), Verdict::Pass, "{m:?}");
            assert_eq!(decide(&mut st, k(VK_V, false), m), Verdict::Pass);
            assert!(!st.swallowing);
        }
    }

    #[test]
    fn our_own_injected_key_is_ignored() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, Key { vk: VK_V, down: true, own: true }, WIN), Verdict::Pass);
        assert!(!st.swallowing);
    }
}
