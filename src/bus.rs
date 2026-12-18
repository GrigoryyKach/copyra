//! Commands sent to the window from other threads: the daemon asking it to come forward, close or reload, and the
//! answers of requests that were sent from a background thread.

use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Bring the window forward and focus it.
    Focus,
    /// Close the window (the shortcut was pressed again).
    Close,
    /// The data changed: read the files again.
    Reload,
    /// Switch to a view (`settings`, `clear`).
    View(String),
    /// The daemon saw the shortcut recorded by the keyboard hook (Win+V).
    Recorded(String),
    /// A request to the daemon finished: the command word and its reply.
    Reply(String, String),
}

static QUEUE: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

/// Gives the bus the context so a pushed command wakes the window. Commands pushed earlier are kept.
pub fn init(ctx: eframe::egui::Context) {
    let _ = CTX.set(ctx);
}

/// Queues a command and wakes the window if it exists.
pub fn push(cmd: Cmd) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(cmd);
    }
    if let Some(c) = CTX.get() {
        c.request_repaint();
    }
}

pub fn drain() -> Vec<Cmd> {
    QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}
