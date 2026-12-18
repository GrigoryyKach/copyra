//! Notification-area icon on Linux (StatusNotifier / AppIndicator): the same menu as on Windows.
//!
//! `tray-icon` needs a GTK main loop, so the icon lives on its own GTK thread and the daemon talks to it through a
//! channel. The AppIndicator protocol has no click events: the icon only opens its menu. GNOME needs the
//! "AppIndicator and KStatusNotifierItem Support" extension; without a tray host the daemon still runs, only
//! without an icon (the shortcut and `copyra --show` keep working).

use crate::tray_common::{labels, perform, Action, TrayState};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIconBuilder};

enum Msg {
    State(TrayState),
    Remove,
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);

/// Is a StatusNotifier host running? Without one the icon would be invisible.
fn tray_host_present() -> bool {
    let out = Command::new("gdbus")
        .args(["call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.NameHasOwner", "org.kde.StatusNotifierWatcher"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).contains("true"),
        // gdbus is missing or the bus is unreachable: assume the best.
        _ => true,
    }
}

/// Creates the icon on its own GTK thread. `false` if there is no tray to show it in.
pub fn create(state: &TrayState, icon_png: &[u8]) -> bool {
    let (tx, rx) = channel::<Msg>();
    let (ready_tx, ready_rx) = channel::<bool>();
    let png = icon_png.to_vec();
    let state = state.clone();
    if std::thread::Builder::new().name("copyra-tray".into()).spawn(move || run(state, png, rx, ready_tx)).is_err() {
        return false;
    }
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => {
            if let Ok(mut g) = TX.lock() {
                *g = Some(tx);
            }
            true
        }
        _ => false,
    }
}

/// Hands a new state to the tray (any thread).
pub fn update(state: TrayState) {
    if let Ok(g) = TX.lock() {
        if let Some(tx) = g.as_ref() {
            let _ = tx.send(Msg::State(state));
        }
    }
}

pub fn remove() {
    if let Ok(g) = TX.lock() {
        if let Some(tx) = g.as_ref() {
            let _ = tx.send(Msg::Remove);
        }
    }
}

struct Items {
    open: MenuItem,
    pause: Submenu,
    pause15: MenuItem,
    pause60: MenuItem,
    pause_inf: MenuItem,
    resume: MenuItem,
    clear: MenuItem,
    settings: MenuItem,
    support: MenuItem,
    exit: MenuItem,
}

fn run(state: TrayState, icon_png: Vec<u8>, rx: std::sync::mpsc::Receiver<Msg>, ready: Sender<bool>) {
    let built = (|| {
        gtk::init().ok()?;
        let data = eframe::icon_data::from_png_bytes(&icon_png).ok()?;
        let icon = Icon::from_rgba(data.rgba.clone(), data.width, data.height).ok()?;
        let l = labels(&state);
        let open = MenuItem::new(&l.open, true, None);
        let pause15 = MenuItem::new(l.pause15, true, None);
        let pause60 = MenuItem::new(l.pause60, true, None);
        let pause_inf = MenuItem::new(l.pause_inf, true, None);
        let resume = MenuItem::new(l.resume, state.paused, None);
        let pause = Submenu::with_items(l.pause, true, &[&pause15, &pause60, &pause_inf, &PredefinedMenuItem::separator(), &resume]).ok()?;
        let clear = MenuItem::new(l.clear, true, None);
        let settings = MenuItem::new(l.settings, true, None);
        let support = MenuItem::new(l.support, true, None);
        let exit = MenuItem::new(l.exit, true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &pause, &clear, &settings, &PredefinedMenuItem::separator(), &support, &exit]).ok()?;
        let tray = TrayIconBuilder::new().with_icon(icon).with_tooltip(&l.tooltip).with_menu(Box::new(menu)).build().ok()?;
        Some((tray, Items { open, pause, pause15, pause60, pause_inf, resume, clear, settings, support, exit }))
    })();
    let Some((tray, it)) = built else {
        let _ = ready.send(false);
        return;
    };
    if !tray_host_present() {
        let _ = ready.send(false);
        return;
    }

    let ids: Vec<(MenuId, Action)> = vec![
        (it.open.id().clone(), Action::Open),
        (it.pause15.id().clone(), Action::Pause15),
        (it.pause60.id().clone(), Action::Pause60),
        (it.pause_inf.id().clone(), Action::PauseUntilResumed),
        (it.resume.id().clone(), Action::Resume),
        (it.clear.id().clone(), Action::Clear),
        (it.settings.id().clone(), Action::Settings),
        (it.support.id().clone(), Action::Support),
        (it.exit.id().clone(), Action::Exit),
    ];
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if let Some((_, a)) = ids.iter().find(|(id, _)| *id == e.id) {
            perform(*a);
        }
    }));
    let _ = ready.send(true);

    let mut last = Some(state);
    gtk::glib::timeout_add_local(Duration::from_millis(500), move || {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::State(s) => {
                    if last.as_ref() == Some(&s) {
                        continue;
                    }
                    let l = labels(&s);
                    it.open.set_text(&l.open);
                    it.pause.set_text(l.pause);
                    it.pause15.set_text(l.pause15);
                    it.pause60.set_text(l.pause60);
                    it.pause_inf.set_text(l.pause_inf);
                    it.resume.set_text(l.resume);
                    it.resume.set_enabled(s.paused);
                    it.clear.set_text(l.clear);
                    it.settings.set_text(l.settings);
                    it.support.set_text(l.support);
                    it.exit.set_text(l.exit);
                    let _ = tray.set_tooltip(Some(&l.tooltip));
                    last = Some(s);
                }
                Msg::Remove => {
                    let _ = tray.set_visible(false);
                    gtk::main_quit();
                    return gtk::glib::ControlFlow::Break;
                }
            }
        }
        gtk::glib::ControlFlow::Continue
    });
    gtk::main();
}
