//! The Windows clipboard: reading what was copied (for the watcher) and putting an item back. Short retries on
//! `OpenClipboard`, never held open longer than the copying of the bytes.

use crate::clip::{self, Flags, Raw};
use crate::store::{Kind, Payload, MAX_HTML, MAX_PIXELS, MAX_PNG, MAX_TEXT};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::Foundation::GlobalFree;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

/// A test run may touch a clipboard only after it moved into its own window station (see `selftest.rs`).
/// In `cargo test` and in the self-test build every clipboard call is refused until then, so nothing can ever
/// reach the user's clipboard by accident. A normal build has no such check.
pub static PRIVATE_STATION: AtomicBool = AtomicBool::new(false);

fn allowed() -> bool {
    !cfg!(any(test, feature = "selftest")) || PRIVATE_STATION.load(Ordering::Relaxed)
}

struct Formats {
    png: u32,
    html: u32,
    drop_effect: u32,
    exclude: u32,
    can_include: u32,
    viewer_ignore: u32,
    own: u32,
}

fn formats() -> &'static Formats {
    static F: OnceLock<Formats> = OnceLock::new();
    F.get_or_init(|| {
        let reg = |name: &str| {
            let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: NUL-terminated name.
            unsafe { RegisterClipboardFormatW(w.as_ptr()) }
        };
        Formats {
            png: reg("PNG"),
            html: reg("HTML Format"),
            drop_effect: reg("Preferred DropEffect"),
            exclude: reg("ExcludeClipboardContentFromMonitorProcessing"),
            can_include: reg("CanIncludeInClipboardHistory"),
            viewer_ignore: reg("Clipboard Viewer Ignore"),
            own: reg("CopyraOwnCopy"),
        }
    })
}

pub fn sequence() -> u32 {
    // SAFETY: plain Win32 call.
    unsafe { GetClipboardSequenceNumber() }
}

/// Opens the clipboard, retrying for half a second (another program may hold it for a moment).
fn open() -> bool {
    if !allowed() {
        return false;
    }
    for _ in 0..25 {
        // SAFETY: plain Win32 call; a null owner is allowed.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

fn avail(f: u32) -> bool {
    // SAFETY: plain Win32 call.
    f != 0 && unsafe { IsClipboardFormatAvailable(f) } != 0
}

/// The bytes of a format, or `Err(true)` when it is bigger than `limit` (not read), `Err(false)` when unreadable.
fn bytes_of(f: u32, limit: usize) -> Result<Vec<u8>, bool> {
    // SAFETY: the clipboard is open; the handle belongs to the clipboard and is only read while locked.
    unsafe {
        let h: HANDLE = GetClipboardData(f);
        if h.is_null() {
            return Err(false);
        }
        let size = GlobalSize(h);
        if size > limit {
            return Err(true);
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return Err(false);
        }
        let v = std::slice::from_raw_parts(p, size).to_vec();
        GlobalUnlock(h);
        Ok(v)
    }
}

/// Reads what is on the clipboard now: the privacy flags and the raw formats worth recording. `None` when the
/// clipboard could not be opened. Image formats are read only when there is no text (a spreadsheet copy carries both).
pub fn read_current() -> Option<(Flags, Raw)> {
    read_with(false)
}

/// `all`: read the formats even when a privacy flag says not to record (only the self-test does that, to check what we wrote).
pub fn read_with(all: bool) -> Option<(Flags, Raw)> {
    if !open() {
        return None;
    }
    let f = formats();
    let mut flags = Flags { exclude_monitor: avail(f.exclude), viewer_ignore: avail(f.viewer_ignore), own: avail(f.own), ..Default::default() };
    if avail(f.can_include) {
        flags.no_history = bytes_of(f.can_include, 16).is_ok_and(|b| b.len() >= 4 && b[..4] == [0, 0, 0, 0]);
    }
    let mut raw = Raw::default();
    if all || flags.recordable() {
        if avail(CF_UNICODETEXT) {
            match bytes_of(CF_UNICODETEXT, MAX_TEXT * 3 + 2) {
                Ok(b) => raw.text = Some(clip::utf16_text(&b)),
                Err(big) => raw.too_big |= big,
            }
        }
        if raw.text.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            if avail(f.html) {
                raw.html = bytes_of(f.html, MAX_HTML + 1).ok().map(|mut b| {
                    while b.last() == Some(&0) {
                        b.pop();
                    }
                    b
                });
            }
        } else if avail(CF_HDROP) {
            if let Ok(b) = bytes_of(CF_HDROP, 4 << 20) {
                raw.files = clip::parse_hdrop(&b);
            }
        } else if avail(f.png) {
            match bytes_of(f.png, MAX_PNG) {
                Ok(b) => raw.png = Some(b),
                Err(big) => raw.too_big |= big,
            }
        } else if avail(CF_DIBV5) || avail(CF_DIB) {
            match bytes_of(if avail(CF_DIBV5) { CF_DIBV5 } else { CF_DIB }, MAX_PIXELS as usize * 4 + 4096) {
                Ok(b) => raw.dib = Some(b),
                Err(big) => raw.too_big |= big,
            }
        }
    }
    // SAFETY: plain Win32 call.
    unsafe { CloseClipboard() };
    Some((flags, raw))
}

fn global_from(data: &[u8]) -> Option<HANDLE> {
    // SAFETY: a fresh moveable block, filled while locked.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
        if h.is_null() {
            return None;
        }
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            GlobalFree(h);
            return None;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        GlobalUnlock(h);
        Some(h)
    }
}

fn set(fmt: u32, data: &[u8]) -> bool {
    let Some(h) = global_from(data) else { return false };
    // SAFETY: on success the clipboard owns the block; on failure it is ours to free.
    unsafe {
        if SetClipboardData(fmt, h).is_null() {
            GlobalFree(h);
            return false;
        }
    }
    true
}

#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    Busy,
    /// Some files of the item no longer exist.
    Missing,
    Failed,
}

/// Puts an item on the clipboard, marked as our own copy. `plain`: text only, without HTML.
pub fn write(p: &Payload, plain: bool) -> Result<(), WriteError> {
    if p.kind == Kind::Files && p.files.iter().any(|f| !std::path::Path::new(f).exists()) {
        return Err(WriteError::Missing);
    }
    let png_pixels = if p.kind == Kind::Image { p.png.as_deref().and_then(clip::decode_png) } else { None };
    if !open() {
        return Err(WriteError::Busy);
    }
    let f = formats();
    // SAFETY: plain Win32 call on the open clipboard.
    unsafe { EmptyClipboard() };
    let mut ok = true;
    match p.kind {
        Kind::Text => {
            ok &= set(CF_UNICODETEXT, &clip::text_to_utf16(&p.text));
            if let (Some(h), false) = (&p.html, plain) {
                ok &= set(f.html, h);
            }
        }
        Kind::Image => {
            if let (Some(png), Some((w, h, rgba))) = (&p.png, &png_pixels) {
                ok &= set(CF_DIB, &clip::build_dib(*w, *h, rgba));
                set(f.png, png);
            } else {
                ok = false;
            }
        }
        Kind::Files => {
            ok &= set(CF_HDROP, &clip::build_hdrop(&p.files));
            // Copy, never cut: pasting must not move the originals.
            set(f.drop_effect, &1u32.to_le_bytes());
        }
    }
    set(f.own, &[1]);
    // SAFETY: plain Win32 call.
    unsafe { CloseClipboard() };
    if ok { Ok(()) } else { Err(WriteError::Failed) }
}
