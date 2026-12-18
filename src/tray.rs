//! Windows notification-area icon: Open Copyra, Pause recording, Clear history, Settings, Support the author, Exit.
//!
//! The icon lives on the daemon's main thread (the one with the message loop). Other threads change it through
//! `update`, which stores the new state and posts a message; the loop then calls `apply_pending`.

use crate::tray_common::{labels, perform, Action, TrayState};
use std::cell::RefCell;
use std::sync::Mutex;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

struct Tray {
    icon: TrayIcon,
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
    last: Option<TrayState>,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

static PENDING: Mutex<Option<TrayState>> = Mutex::new(None);

/// Creates the icon. Call on the message-loop thread.
pub fn create(state: &TrayState, icon_png: &[u8]) -> bool {
    let Ok(data) = eframe::icon_data::from_png_bytes(icon_png) else { return false };
    let Ok(icon_img) = Icon::from_rgba(data.rgba.clone(), data.width, data.height) else { return false };
    let l = labels(state);
    let open = MenuItem::new(&l.open, true, None);
    let pause15 = MenuItem::new(l.pause15, true, None);
    let pause60 = MenuItem::new(l.pause60, true, None);
    let pause_inf = MenuItem::new(l.pause_inf, true, None);
    let resume = MenuItem::new(l.resume, state.paused, None);
    let pause = Submenu::with_items(l.pause, true, &[&pause15, &pause60, &pause_inf, &PredefinedMenuItem::separator(), &resume]);
    let Ok(pause) = pause else { return false };
    let clear = MenuItem::new(l.clear, true, None);
    let settings = MenuItem::new(l.settings, true, None);
    let support = MenuItem::new(l.support, true, None);
    let exit = MenuItem::new(l.exit, true, None);
    let menu = Menu::new();
    if menu.append_items(&[&open, &pause, &clear, &settings, &PredefinedMenuItem::separator(), &support, &exit]).is_err() {
        return false;
    }
    let Ok(icon) = TrayIconBuilder::new().with_icon(icon_img).with_tooltip(&l.tooltip).with_menu(Box::new(menu)).with_menu_on_left_click(false).build() else {
        return false;
    };
    let ids: Vec<(MenuId, Action)> = vec![
        (open.id().clone(), Action::Open),
        (pause15.id().clone(), Action::Pause15),
        (pause60.id().clone(), Action::Pause60),
        (pause_inf.id().clone(), Action::PauseUntilResumed),
        (resume.id().clone(), Action::Resume),
        (clear.id().clone(), Action::Clear),
        (settings.id().clone(), Action::Settings),
        (support.id().clone(), Action::Support),
        (exit.id().clone(), Action::Exit),
    ];
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if let Some((_, a)) = ids.iter().find(|(id, _)| *id == e.id) {
            perform(*a);
        }
    }));
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            perform(Action::Open);
        }
    }));
    TRAY.with(|t| {
        *t.borrow_mut() = Some(Tray { icon, open, pause, pause15, pause60, pause_inf, resume, clear, settings, support, exit, last: Some(state.clone()) });
    });
    true
}

/// Stores a new state and asks the loop to draw it. Safe to call from any thread.
pub fn update(state: TrayState) {
    if let Ok(mut p) = PENDING.lock() {
        *p = Some(state);
    }
    crate::winloop::request_tray_refresh();
}

/// Draws the state stored by `update`. Call on the message-loop thread.
pub fn apply_pending() {
    let Some(state) = PENDING.lock().ok().and_then(|mut p| p.take()) else { return };
    TRAY.with(|t| {
        let mut b = t.borrow_mut();
        let Some(tr) = b.as_mut() else { return };
        if tr.last.as_ref() == Some(&state) {
            return;
        }
        let l = labels(&state);
        tr.open.set_text(&l.open);
        tr.pause.set_text(l.pause);
        tr.pause15.set_text(l.pause15);
        tr.pause60.set_text(l.pause60);
        tr.pause_inf.set_text(l.pause_inf);
        tr.resume.set_text(l.resume);
        tr.resume.set_enabled(state.paused);
        tr.clear.set_text(l.clear);
        tr.settings.set_text(l.settings);
        tr.support.set_text(l.support);
        tr.exit.set_text(l.exit);
        let _ = tr.icon.set_tooltip(Some(&l.tooltip));
        tr.last = Some(state);
    });
}

pub fn remove() {
    TRAY.with(|t| {
        if let Some(tr) = t.borrow().as_ref() {
            let _ = tr.icon.set_visible(false);
        }
        *t.borrow_mut() = None;
    });
}
