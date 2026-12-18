//! Clipboard I/O on Linux. `arboard` reads and writes (X11, and Wayland through the data-control protocol); the
//! watcher is XFixes selection events on X11 and a `wl-paste --watch` child on Wayland.
//!
//! This code could not be run in the place it was written (no Linux machine): the pure parts are covered by tests,
//! the rest is checked by the Linux CI build only. See the README.

use crate::clip::{self, Flags, Raw};
use crate::store::{Kind, NewItem, Payload};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug)]
pub enum WriteError {
    Busy,
    /// Some files of the item no longer exist.
    Missing,
    Failed,
}

static CB: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
/// The hash of what this program wrote last: reading the same content back is our own copy, not a new one.
static OWN: AtomicU64 = AtomicU64::new(0);
static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

fn with_cb<R>(f: impl FnOnce(&mut arboard::Clipboard) -> R) -> Option<R> {
    let mut g = CB.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = arboard::Clipboard::new().ok();
    }
    g.as_mut().map(f)
}

/// Is the copy marked as a secret? The hint of KDE password managers is `secret`; GNOME's is `sensitive`.
pub fn is_secret(password_hint: Option<&str>, clipboard_state: Option<&str>) -> bool {
    password_hint.is_some_and(|v| v.trim() == "secret") || clipboard_state.is_some_and(|v| v.trim() == "sensitive")
}

fn wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland") || (std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none())
}

/// Reads one MIME type of the clipboard with `wl-paste` (Wayland) or `xclip` (X11). `None` when the tool is missing
/// or the type is not offered. Only used for the two privacy markers, which `arboard` cannot see.
fn read_type(mime: &str) -> Option<String> {
    let out = if wayland() {
        Command::new("wl-paste").args(["--no-newline", "-t", mime]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?
    } else {
        Command::new("xclip").args(["-selection", "clipboard", "-t", mime, "-o"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?
    };
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn offered(mime: &str) -> bool {
    let out = if wayland() {
        Command::new("wl-paste").arg("--list-types").stdin(Stdio::null()).stderr(Stdio::null()).output()
    } else {
        Command::new("xclip").args(["-selection", "clipboard", "-t", "TARGETS", "-o"]).stdin(Stdio::null()).stderr(Stdio::null()).output()
    };
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim() == mime))
}

/// Reads what is on the clipboard now: the privacy flags and the raw formats worth recording.
pub fn read_current() -> Option<(Flags, Raw)> {
    let mut flags = Flags::default();
    let hint = if offered("x-kde-passwordManagerHint") { read_type("x-kde-passwordManagerHint") } else { None };
    let state = if offered("CLIPBOARD_STATE") { read_type("CLIPBOARD_STATE") } else { None };
    flags.secret = is_secret(hint.as_deref(), state.as_deref());
    let mut raw = Raw::default();
    if flags.secret {
        return Some((flags, raw));
    }
    with_cb(|cb| {
        raw.text = cb.get().text().ok().filter(|t| t.len() <= crate::store::MAX_TEXT * 3);
        if raw.text.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            raw.html = cb.get().html().ok().map(String::into_bytes);
        } else {
            raw.files = cb.get().file_list().map(|v| v.into_iter().map(|p| p.display().to_string()).collect()).unwrap_or_default();
            if raw.files.is_empty() {
                if let Ok(img) = cb.get().image() {
                    if (img.width as u64) * (img.height as u64) > crate::store::MAX_PIXELS {
                        raw.too_big = true;
                    } else {
                        raw.png = clip::encode_png(img.width as u32, img.height as u32, &img.bytes);
                    }
                }
            }
        }
    })?;
    if let Some(item) = clip::build_item(&raw, true) {
        flags.own = item.hash() == OWN.load(Ordering::Relaxed);
    }
    Some((flags, raw))
}

/// Puts an item back on the clipboard. `plain`: text only, without the HTML.
pub fn write(p: &Payload, plain: bool) -> Result<(), WriteError> {
    if p.kind == Kind::Files && p.files.iter().any(|f| !std::path::Path::new(f).exists()) {
        return Err(WriteError::Missing);
    }
    let html = if plain { None } else { p.html.clone() };
    let own = NewItem { kind: p.kind, text: p.text.clone(), html: html.clone(), png: p.png.clone(), files: p.files.clone(), ..Default::default() }.hash();
    let ok = with_cb(|cb| match p.kind {
        Kind::Text => match &html {
            Some(h) => cb.set().html(String::from_utf8_lossy(h).into_owned(), Some(p.text.clone())).is_ok(),
            None => cb.set().text(p.text.clone()).is_ok(),
        },
        Kind::Image => match p.png.as_deref().and_then(clip::decode_png) {
            Some((w, h, rgba)) => cb.set().image(arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(rgba) }).is_ok(),
            None => false,
        },
        Kind::Files => cb.set().file_list(&p.files).is_ok(),
    })
    .ok_or(WriteError::Busy)?;
    if ok {
        OWN.store(own, Ordering::Relaxed);
        Ok(())
    } else {
        Err(WriteError::Failed)
    }
}

// ───────────────────────── the watcher ─────────────────────────

/// Starts hearing about copies. Wayland: a `wl-paste --watch` child that only pings the daemon (no clipboard data
/// goes through a command line); otherwise (and as a fall back) XFixes selection events through X11 or XWayland.
pub fn start_watcher() -> Result<(), String> {
    STOP.store(false, Ordering::Relaxed);
    if wayland() {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let child = Command::new("wl-paste").arg("--watch").arg(exe).args(["--ipc", "clip_changed"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(c) = child {
            *CHILD.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
            return Ok(());
        }
    }
    x11_watcher()
}

pub fn stop_watcher() {
    STOP.store(true, Ordering::Relaxed);
    if let Some(mut c) = CHILD.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn x11_watcher() -> Result<(), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::protocol::Event;
    let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn.setup().roots.get(screen).ok_or("no screen")?.root;
    conn.xfixes_query_version(5, 0).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    let clipboard = conn.intern_atom(false, b"CLIPBOARD").map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?.atom;
    conn.xfixes_select_selection_input(root, clipboard, SelectionEventMask::SET_SELECTION_OWNER).map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("copyra-xfixes".into())
        .spawn(move || {
            while !STOP.load(Ordering::Relaxed) {
                match conn.wait_for_event() {
                    Ok(Event::XfixesSelectionNotify(_)) => crate::daemon::clipboard_changed(),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_manager_markers_are_recognised() {
        assert!(is_secret(Some("secret"), None));
        assert!(is_secret(Some("secret\n"), None));
        assert!(is_secret(None, Some("sensitive")));
        assert!(!is_secret(Some(""), Some("normal")));
        assert!(!is_secret(None, None));
    }
}
