//! The Copyra window: search, History, Saved (folders) and Settings in one borderless, rounded, topmost window.
//! It reads the data files read-only and asks the daemon (ids only) for every change.

use super::{ask, demo, surface, transparent, widgets, Shot};
use crate::bus::{self, Cmd};
use crate::config::{self, Config};
use crate::hotkey::Hotkey;
use crate::i18n::{self, plural, Lang};
use crate::lucide::{self, Icon};
use crate::nimvoro::{self, UpdateState, Updater};
use crate::store::{self, Entry, Kind, Ref, Store};
use crate::strings::{self, S};
use crate::theme::{self, Btn, Pal};
use crate::{daemon, fmt, ipc, platform, support, update_ui};
use eframe::egui::{self, pos2, vec2, Align, Align2, Id, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SIZE: (f32, f32) = (760.0, 560.0);
const ROW_H: f32 = 64.0;
const HEAD_H: f32 = 30.0;
const TILE: f32 = 44.0;
const ACT: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Main,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    History,
    Saved,
}

/// One line of the list: a group heading or an item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Vis {
    /// `true`: the "Saved" group above the history in a search.
    Head(bool),
    Item(Ref),
}

struct Row {
    r: Ref,
    /// The lowercase text a search looks at.
    hay: String,
}

#[derive(Debug)]
enum Dialog {
    Save { hid: u64, folder: u64, name: String, new_folder: String },
    RenameSaved { id: u64, name: String },
    RenameFolder { id: u64, name: String },
    NewFolder { name: String },
    Move { id: u64, folder: u64 },
    DeleteSaved { id: u64 },
    DeleteFolder { id: u64, name: String, n: usize },
    Clear { n: usize },
    Limit { n: usize, max_items: usize, max_age: u32 },
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct DState {
    hotkey: String,
    hotkey_error: Option<String>,
    via_hook: bool,
    notices: Vec<String>,
    count: usize,
    bytes: u64,
}

/// What a click on a row asked for. Handled after the list is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowAct {
    Copy(Ref),
    Save(u64),
    Delete(Ref),
    Rename(u64),
    Move(u64),
}

/// Set when the window closes for a reason that should hand the focus back to the previous program.
static RESTORE: AtomicBool = AtomicBool::new(false);

pub struct Window {
    cfg: Config,
    lang: Lang,
    dir: PathBuf,
    store: Store,
    hist: Vec<Row>,
    saved: Vec<Row>,
    vis: Vec<Vis>,
    /// The items of `vis` in order (what the arrow keys walk).
    order: Vec<Ref>,
    view: View,
    tab: Tab,
    folder: Option<u64>,
    query: String,
    sel: usize,
    scroll_to_sel: bool,
    dialog: Option<Dialog>,
    error: Option<(String, Instant)>,
    dstate: DState,
    thumbs: HashMap<Ref, Option<egui::TextureHandle>>,
    updater: Updater,
    autostart: bool,
    autostart_failed: bool,
    recording: bool,
    hk_msg: Option<(String, bool)>,
    hk_pending: String,
    demo: bool,
    /// Demo and test runs: the requests that would have gone to the daemon.
    pub sent: Vec<String>,
    shot: Option<Shot>,
    frames: u32,
    had_focus: bool,
    lost_focus_at: Option<Instant>,
    first_run: bool,
    scroll_bottom: bool,
    /// Tests: the Settings page is scrolled to this offset.
    scroll_y: Option<f32>,
    timing: Option<PathBuf>,
    timing_done: bool,
    /// Rectangles of the rows drawn last frame (the click tests aim at them).
    pub drawn: Vec<(Ref, Rect)>,
    #[cfg_attr(not(windows), allow(dead_code))]
    placed: bool,
}

fn epoch_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

impl Window {
    /// Builds the window state. Everything that needs a window (fonts, the context) is done by [`Window::new`].
    pub fn build(mut cfg: Config, lang: Lang, dir: PathBuf, mut store: Store, view: Option<String>, demo_mode: bool) -> Self {
        if demo_mode {
            if store.items.is_empty() && std::env::var("COPYRA_EMPTY").is_err() {
                demo::fill(&mut store, lang, daemon::now_ms());
            }
            if std::env::var("COPYRA_PAUSED").is_ok() {
                cfg.paused_until = config::PAUSE_FOREVER;
            }
        }
        let test_env = |k: &str| if demo_mode { std::env::var(k).ok() } else { None };
        let first_run = if demo_mode { test_env("COPYRA_FIRST_RUN").is_some() } else { !cfg.first_run_done };
        let updater = Updater::new("copyra", crate::REPO_URL.trim_start_matches("https://github.com/"), env!("CARGO_PKG_VERSION")).relaunch_args(&["--background"]).before_restart(stop_daemon);
        let mut w = Window {
            cfg,
            lang,
            dir,
            store,
            hist: Vec::new(),
            saved: Vec::new(),
            vis: Vec::new(),
            order: Vec::new(),
            view: View::Main,
            tab: Tab::History,
            folder: None,
            query: String::new(),
            sel: 0,
            scroll_to_sel: false,
            dialog: None,
            error: None,
            dstate: DState::default(),
            thumbs: HashMap::new(),
            updater,
            autostart: platform::autostart_enabled(),
            autostart_failed: false,
            recording: false,
            hk_msg: None,
            hk_pending: String::new(),
            demo: demo_mode,
            sent: Vec::new(),
            shot: if demo_mode { Shot::from_env() } else { None },
            frames: 0,
            had_focus: false,
            lost_focus_at: None,
            first_run,
            scroll_bottom: false,
            scroll_y: None,
            timing: if config::is_test_instance() { std::env::var_os("COPYRA_TIMING").map(PathBuf::from) } else { None },
            timing_done: false,
            drawn: Vec::new(),
            placed: false,
        };
        w.rebuild_rows();
        if let Some(v) = view.as_deref() {
            w.open_view(v);
        }
        if demo_mode {
            if test_env("COPYRA_VIEW").as_deref() == Some("settings") {
                w.view = View::Settings;
                w.scroll_bottom = test_env("COPYRA_SCROLL").as_deref() == Some("bottom");
                if test_env("COPYRA_SCROLL").as_deref() == Some("middle") {
                    w.scroll_y = Some(480.0);
                }
            }
            if test_env("COPYRA_TAB").as_deref() == Some("saved") {
                w.tab = Tab::Saved;
            }
            if let Some(i) = test_env("COPYRA_FOLDER").and_then(|v| v.parse::<usize>().ok()) {
                w.folder = w.store.folders.get(i).map(|f| f.id);
            }
            if let Some(q) = test_env("COPYRA_QUERY") {
                w.query = q;
            }
            match test_env("COPYRA_DIALOG").as_deref() {
                Some("save") => w.dialog = w.store.items.iter().find(|e| e.kind == Kind::Text).map(|e| Dialog::Save { hid: e.id, folder: w.store.folders.first().map(|f| f.id).unwrap_or(0), name: String::new(), new_folder: String::new() }),
                Some("folder_delete") => w.dialog = w.store.folders.get(1).map(|f| Dialog::DeleteFolder { id: f.id, name: f.name.clone(), n: w.store.saved.iter().filter(|e| e.folder == f.id).count() }),
                Some("clear") => w.dialog = Some(Dialog::Clear { n: w.store.items.len() }),
                Some("limit") => w.dialog = Some(Dialog::Limit { n: 9, max_items: 50, max_age: 0 }),
                _ => {}
            }
            w.dstate = DState { hotkey: "Win+V".into(), via_hook: cfg!(windows), count: w.store.items.len(), bytes: 3_400_000, ..Default::default() };
        }
        w.rebuild_vis();
        w
    }

    pub fn new(cc: &eframe::CreationContext<'_>, mut cfg: Config, dir: PathBuf, store: Store, view: Option<String>) -> Self {
        let lang = super::setup(cc, &mut cfg);
        bus::init(cc.egui_ctx.clone());
        let demo_mode = super::demo_allowed();
        let mut w = Window::build(cfg, lang, dir, store, view, demo_mode);
        if !w.demo {
            if w.cfg.language.as_deref() != Some(lang.code()) {
                w.update_cfg(|c| c.language = Some(lang.code().to_string()));
            }
            w.refresh_state();
            if w.cfg.check_updates && !config::is_test_instance() {
                let ctx = cc.egui_ctx.clone();
                w.updater.check(move || ctx.request_repaint());
            }
        }
        w
    }

    fn s(&self) -> &'static S {
        strings::TABLE.get(self.lang)
    }

    fn open_view(&mut self, v: &str) {
        match v {
            "settings" => self.view = View::Settings,
            "clear" => self.dialog = Some(Dialog::Clear { n: self.store.items.len() }),
            _ => {}
        }
    }

    // ───────────── data ─────────────

    fn rebuild_rows(&mut self) {
        self.hist = self.store.items.iter().map(|e| Row { r: Ref::Hist(e.id), hay: store::haystack(e, "") }).collect();
        self.saved = self
            .store
            .saved
            .iter()
            .map(|e| {
                let folder = self.store.folders.iter().find(|f| f.id == e.folder).map(|f| f.name.as_str()).unwrap_or("");
                Row { r: Ref::Saved(e.id), hay: store::haystack(e, folder) }
            })
            .collect();
    }

    /// The list for the current tab, folder and query.
    fn rebuild_vis(&mut self) {
        let words = store::query_words(&self.query);
        let found = |rows: &[Row]| -> Vec<Ref> { rows.iter().filter(|r| store::matches(&r.hay, &words)).map(|r| r.r).collect() };
        let mut vis = Vec::new();
        match self.tab {
            Tab::History => {
                let hist = found(&self.hist);
                if words.is_empty() {
                    vis.extend(hist.into_iter().map(Vis::Item));
                } else {
                    let saved = found(&self.saved);
                    if !saved.is_empty() {
                        vis.push(Vis::Head(true));
                        vis.extend(saved.into_iter().map(Vis::Item));
                        if !hist.is_empty() {
                            vis.push(Vis::Head(false));
                        }
                    }
                    vis.extend(hist.into_iter().map(Vis::Item));
                }
            }
            Tab::Saved => {
                let folder = self.folder;
                let in_folder: Vec<&Row> = self.saved.iter().filter(|r| folder.is_none_or(|f| matches!(r.r, Ref::Saved(id) if self.store.saved.iter().any(|e| e.id == id && e.folder == f)))).collect();
                vis.extend(in_folder.into_iter().filter(|r| store::matches(&r.hay, &words)).map(|r| Vis::Item(r.r)));
            }
        }
        self.order = vis.iter().filter_map(|v| if let Vis::Item(r) = v { Some(*r) } else { None }).collect();
        self.vis = vis;
        self.sel = self.sel.min(self.order.len().saturating_sub(1));
    }

    fn reload(&mut self) {
        if self.demo {
            return;
        }
        let fresh = Store::load(&self.dir, false);
        // A file that cannot be read right now (locked) must not empty the list the window already shows.
        if !fresh.notes.iter().any(|n| matches!(n, store::LoadNote::Unreadable(_))) {
            self.store = fresh;
        }
        self.cfg = Config::load_from(&self.dir);
        self.rebuild_rows();
        self.rebuild_vis();
        self.dialog_still_valid();
    }

    /// An item or folder a dialog points at may have gone: close the dialog then.
    fn dialog_still_valid(&mut self) {
        let gone = match &self.dialog {
            Some(Dialog::Save { hid, .. }) => self.store.find(Ref::Hist(*hid)).is_none(),
            Some(Dialog::RenameSaved { id, .. } | Dialog::Move { id, .. } | Dialog::DeleteSaved { id }) => self.store.find(Ref::Saved(*id)).is_none(),
            Some(Dialog::RenameFolder { id, .. } | Dialog::DeleteFolder { id, .. }) => !self.store.folders.iter().any(|f| f.id == *id),
            _ => false,
        };
        if gone {
            self.dialog = None;
        }
    }

    /// Changes the settings: reads the file again first (the daemon writes the pause state there), applies `f`, saves.
    fn update_cfg(&mut self, f: impl FnOnce(&mut Config)) {
        if self.demo {
            f(&mut self.cfg);
            return;
        }
        let mut c = Config::load_from(&self.dir);
        f(&mut c);
        c.save_to(&self.dir);
        self.cfg = c;
        self.act("reload".into());
    }

    fn paused(&self) -> bool {
        self.cfg.paused(daemon::now_ms())
    }

    // ───────────── talking to the daemon ─────────────

    /// Sends a request on a background thread; the reply comes back as `Cmd::Reply`. Demo and test runs only log it.
    fn act(&mut self, msg: String) {
        if self.demo {
            self.sent.push(msg);
            return;
        }
        std::thread::spawn(move || {
            let word = msg.split(' ').next().unwrap_or("").to_string();
            let reply = ask(&msg).unwrap_or_default();
            bus::push(Cmd::Reply(word, reply));
        });
    }

    fn refresh_state(&self) {
        if !self.demo {
            std::thread::spawn(|| bus::push(Cmd::Reply("state".into(), ask("state").unwrap_or_default())));
        }
    }

    fn handle_reply(&mut self, cmd: &str, reply: &str) {
        let v: serde_json::Value = serde_json::from_str(reply).unwrap_or_default();
        let ok = v.get("ok").and_then(|o| o.as_bool()) == Some(true);
        let t = self.s();
        match cmd {
            "state" => {
                if let Ok(d) = serde_json::from_str::<DState>(reply) {
                    self.dstate = d;
                }
            }
            "copy" => {
                if ok {
                    self.close_window_now(true);
                    return;
                }
                let msg = match v.get("err").and_then(|e| e.as_str()) {
                    None => t.err_daemon,
                    Some("missing") => t.err_missing,
                    Some("busy") => t.err_busy,
                    Some("gone") => t.err_gone,
                    Some(_) => t.err_failed,
                };
                self.error = Some((msg.to_string(), Instant::now()));
            }
            "hotkey" => {
                self.reload();
                let old = Hotkey::parse(&self.cfg.hotkey).unwrap_or_default().to_string();
                self.hk_msg = Some(if ok { (t.hotkey_saved.to_string(), true) } else { (t.hotkey_taken.replace("{hk}", &self.hk_pending).replace("{old}", &old), false) });
                self.refresh_state();
            }
            _ => {
                if !ok && reply.is_empty() {
                    self.error = Some((t.err_daemon.to_string(), Instant::now()));
                }
                self.reload();
                match v.get("err").and_then(|e| e.as_str()) {
                    Some("gone") => self.error = Some((t.err_gone.to_string(), Instant::now())),
                    Some("failed") => self.error = Some((t.err_save.to_string(), Instant::now())),
                    _ => {}
                }
                self.refresh_state();
            }
        }
    }

    fn copy(&mut self, r: Ref, plain: bool) {
        self.act(format!("copy {r}{}", if plain { " plain" } else { "" }));
        if self.demo {
            self.error = None;
        }
    }

    /// Closes the window. `restore`: give the focus back to the program that was in front.
    fn close_window_now(&mut self, restore: bool) {
        RESTORE.store(restore, Ordering::Relaxed);
        if self.recording {
            self.recording = false;
            let _ = ask("record_off");
        }
        if let Some(ctx) = CLOSE_CTX.lock().ok().and_then(|g| g.clone()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // ───────────── thumbnails ─────────────

    fn thumb(&mut self, ctx: &egui::Context, r: Ref) -> Option<egui::TextureId> {
        let store = &self.store;
        let slot = self.thumbs.entry(r).or_insert_with(|| {
            let png = store.read_blob(r, "thumb")?;
            let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?.into_rgba8();
            let color = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            Some(ctx.load_texture(format!("thumb-{r}"), color, egui::TextureOptions::LINEAR))
        });
        slot.as_ref().map(|t| t.id())
    }
}

static CLOSE_CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

fn stop_daemon() {
    if ipc::request("daemon", "quit").is_some() {
        for _ in 0..30 {
            if !ipc::is_running("daemon") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

// ───────────────────────── small drawing helpers ─────────────────────────

/// A square icon button in a given rect, with a hover fill and a tooltip.
fn icon_btn(ui: &mut Ui, rect: Rect, id: Id, ic: Icon, tip: &str, active: bool, p: &Pal) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    reg!(rect, "icon:{tip}");
    let t = theme::fade(ui, id.with("hover"), resp.hovered());
    ui.painter().rect_filled(rect, theme::R_CONTROL, theme::alpha(p.raised, (t * 255.0) as u8));
    let col = if active { p.accent } else { theme::mix(p.muted, p.text, t) };
    lucide::paint(ui.painter(), ic, rect.center(), 16.0, col);
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The first two non-empty lines of a text, trimmed (what a row shows).
fn preview_lines(text: &str) -> String {
    let head: String = text.chars().take(400).collect();
    head.lines().map(str::trim).filter(|l| !l.is_empty()).take(2).collect::<Vec<_>>().join("\n")
}

fn layout(ui: &Ui, text: &str, font: egui::FontId, color: egui::Color32, width: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width.max(20.0));
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = true;
    ui.painter().layout_job(job)
}

fn kind_icon(k: Kind) -> Icon {
    match k {
        Kind::Text => Icon::FileText,
        Kind::Image => Icon::Image,
        Kind::Files => Icon::Folder,
    }
}

/// The action buttons of a row, right to left: (rect, which).
fn action_rects(rect: Rect, saved: bool) -> Vec<(Rect, &'static str)> {
    let names: &[&str] = if saved { &["delete", "move", "rename"] } else { &["delete", "save"] };
    let mut x = rect.right() - 10.0 - ACT;
    names
        .iter()
        .map(|n| {
            let r = Rect::from_min_size(pos2(x, rect.center().y - ACT / 2.0), vec2(ACT, ACT));
            x -= ACT + 4.0;
            (r, *n)
        })
        .collect()
}

fn actions_width(saved: bool) -> f32 {
    if saved { 3.0 * (ACT + 4.0) + 6.0 } else { 2.0 * (ACT + 4.0) + 6.0 }
}

impl Window {
    /// Draws one row and returns what was clicked in it.
    fn paint_row(&mut self, ui: &mut Ui, rect: Rect, r: Ref, selected: bool, show_folder: bool, p: &Pal) -> Option<RowAct> {
        let e: Entry = self.store.find(r)?.clone();
        let saved = matches!(r, Ref::Saved(_));
        let id = Id::unique(("row", r));
        let hovered = ui.rect_contains_pointer(rect);
        let resp = ui.interact(rect, id, Sense::click());
        let t = theme::fade(ui, id.with("hover"), hovered);
        let fill = if selected { p.raised } else { theme::alpha(p.raised, (t * 150.0) as u8) };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 10.0, fill);
        if selected {
            painter.rect_filled(Rect::from_min_size(pos2(rect.left() + 1.0, rect.center().y - 14.0), vec2(3.0, 28.0)), 1.5, p.accent);
        }
        // The tile: a thumbnail or the icon of the kind.
        let tile = Rect::from_min_size(pos2(rect.left() + 14.0, rect.center().y - TILE / 2.0), vec2(TILE, TILE));
        painter.rect(tile, 8.0, p.input, Stroke::new(1.0, p.line), StrokeKind::Inside);
        let tex = self.thumb(ui.ctx(), r);
        let painter = ui.painter_at(rect);
        match tex {
            Some(tex) => {
                // Keep the proportions inside the tile.
                let (w, h) = (e.w.max(1) as f32, e.h.max(1) as f32);
                let scale = ((TILE - 4.0) / w).min((TILE - 4.0) / h);
                let img = Rect::from_center_size(tile.center(), vec2(w * scale, h * scale));
                painter.image(tex, img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
            None => lucide::paint(&painter, kind_icon(e.kind), tile.center(), 20.0, p.muted),
        }
        // The text.
        let tx = tile.right() + 12.0;
        let tw = rect.right() - tx - 14.0 - actions_width(saved);
        let t_ = self.s();
        let mut lines: Vec<(Arc<egui::Galley>, f32)> = Vec::new();
        let lang = self.lang;
        let body = match e.kind {
            Kind::Text => preview_lines(&e.text),
            Kind::Image => t_.kind_image.to_string(),
            Kind::Files => e.files.iter().map(|f| store::file_name(f)).collect::<Vec<_>>().join(", "),
        };
        if saved {
            let title = if e.name.is_empty() { body.lines().next().unwrap_or("").to_string() } else { e.name.clone() };
            lines.push((layout(ui, &title, theme::medium(14.0), p.text, tw, 1), 4.0));
            let second = if e.name.is_empty() { if e.kind == Kind::Image { format!("{} × {}  ·  {}", e.w, e.h, fmt::bytes(e.size, lang)) } else { fmt::detail(&e, lang) } } else { body.lines().next().unwrap_or("").to_string() };
            lines.push((layout(ui, &second, theme::reg(13.0), p.text2, tw, 1), 0.0));
            if show_folder {
                let folder = self.store.folders.iter().find(|f| f.id == e.folder).map(|f| f.name.as_str()).unwrap_or("");
                lines.push((layout(ui, folder, theme::reg(11.5), p.muted, tw, 1), 0.0));
            }
        } else {
            lines.push((layout(ui, &body, theme::reg(13.5), p.text, tw, 2), 4.0));
            let detail = if e.kind == Kind::Image { format!("{} × {}  ·  {}", e.w, e.h, fmt::bytes(e.size, lang)) } else { fmt::detail(&e, lang) };
            let meta = format!("{}  ·  {}", fmt::when(e.at, daemon::now_ms(), lang), detail);
            lines.push((layout(ui, &meta, theme::reg(11.5), p.muted, tw, 1), 0.0));
        }
        let total: f32 = lines.iter().map(|(g, gap)| g.size().y + gap).sum();
        let mut y = rect.center().y - total / 2.0;
        for (g, gap) in lines {
            let h = g.size().y;
            painter.galley(pos2(tx, y), g, p.text);
            y += h + gap;
        }
        // The action buttons, only while the row is hovered or selected. They are added after the row, so a click on
        // one reaches that one only and never the row itself.
        let mut act = None;
        if hovered || selected {
            let bg = if selected { p.raised } else { theme::mix(p.bg, p.raised, 0.6) };
            let strip = Rect::from_min_max(pos2(rect.right() - actions_width(saved) - 4.0, rect.top() + 2.0), pos2(rect.right() - 4.0, rect.bottom() - 2.0));
            painter.rect_filled(strip, 8.0, bg);
            for (r_, which) in action_rects(rect, saved) {
                let (ic, tip) = match which {
                    "delete" => (Icon::Trash2, t_.row_delete),
                    "save" => (Icon::FolderInput, t_.row_save),
                    "move" => (Icon::FolderInput, t_.row_move),
                    _ => (Icon::Pencil, t_.row_rename),
                };
                let sid = match r {
                    Ref::Hist(n) | Ref::Saved(n) => n,
                };
                if icon_btn(ui, r_, id.with(which), ic, tip, false, p).clicked() {
                    act = Some(match which {
                        "delete" => RowAct::Delete(r),
                        "save" => RowAct::Save(sid),
                        "move" => RowAct::Move(sid),
                        _ => RowAct::Rename(sid),
                    });
                }
            }
        }
        self.drawn.push((r, rect));
        act.or(if resp.clicked() { Some(RowAct::Copy(r)) } else { None })
    }

    fn do_row_act(&mut self, a: RowAct) {
        match a {
            RowAct::Copy(r) => self.copy(r, false),
            RowAct::Save(hid) => self.open_save(hid),
            RowAct::Delete(Ref::Hist(id)) => self.act(format!("delete h{id}")),
            RowAct::Delete(Ref::Saved(id)) => self.dialog = Some(Dialog::DeleteSaved { id }),
            RowAct::Rename(id) => {
                let name = self.store.find(Ref::Saved(id)).map(|e| e.name.clone()).unwrap_or_default();
                self.dialog = Some(Dialog::RenameSaved { id, name });
            }
            RowAct::Move(id) => {
                let folder = self.store.find(Ref::Saved(id)).map(|e| e.folder).unwrap_or(0);
                self.dialog = Some(Dialog::Move { id, folder });
            }
        }
    }

    fn open_save(&mut self, hid: u64) {
        let folder = self.folder.or(self.store.folders.first().map(|f| f.id)).unwrap_or(0);
        self.dialog = Some(Dialog::Save { hid, folder, name: String::new(), new_folder: String::new() });
    }
}

// ───────────────────────── the main view ─────────────────────────

impl Window {
    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.view != View::Main {
            return;
        }
        let n = self.order.len();
        let page = 6usize;
        let key = |ctx: &egui::Context, m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if key(ctx, Modifiers::NONE, Key::Escape) {
            self.close_window_now(true);
            return;
        }
        // Keys are looked for by position as well, so Ctrl+S and Ctrl+1 work in a Cyrillic layout too.
        let chord = |ctx: &egui::Context, k: Key| {
            ctx.input_mut(|i| {
                let hit = i.events.iter().position(|e| matches!(e, egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } if modifiers.ctrl && !modifiers.alt && (*key == k || *physical_key == Some(k))));
                if let Some(pos) = hit {
                    i.events.remove(pos);
                }
                hit.is_some()
            })
        };
        if key(ctx, Modifiers::NONE, Key::ArrowDown) && n > 0 {
            self.sel = (self.sel + 1).min(n - 1);
            self.scroll_to_sel = true;
        }
        if key(ctx, Modifiers::NONE, Key::ArrowUp) {
            self.sel = self.sel.saturating_sub(1);
            self.scroll_to_sel = true;
        }
        if key(ctx, Modifiers::NONE, Key::PageDown) && n > 0 {
            self.sel = (self.sel + page).min(n - 1);
            self.scroll_to_sel = true;
        }
        if key(ctx, Modifiers::NONE, Key::PageUp) {
            self.sel = self.sel.saturating_sub(page);
            self.scroll_to_sel = true;
        }
        // Shift+Enter first: it must not be taken for a plain Enter.
        let plain = key(ctx, Modifiers::SHIFT, Key::Enter);
        let enter = !plain && key(ctx, Modifiers::NONE, Key::Enter);
        if (plain || enter) && n > 0 {
            let r = self.order[self.sel.min(n - 1)];
            self.copy(r, plain);
        }
        if key(ctx, Modifiers::SHIFT, Key::Delete) && n > 0 {
            let r = self.order[self.sel.min(n - 1)];
            self.do_row_act(RowAct::Delete(r));
        }
        if chord(ctx, Key::Tab) {
            self.tab = if self.tab == Tab::History { Tab::Saved } else { Tab::History };
            self.sel = 0;
            self.rebuild_vis();
        }
        if chord(ctx, Key::S) && n > 0 {
            if let Ref::Hist(id) = self.order[self.sel.min(n - 1)] {
                self.open_save(id);
            }
        }
        for (i, k) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9].into_iter().enumerate() {
            if chord(ctx, k) && i < n {
                let r = self.order[i];
                self.copy(r, false);
            }
        }
    }

    fn main_view(&mut self, ui: &mut Ui, outer: Rect, p: &Pal) {
        let ctx = ui.ctx().clone();
        let t = self.s();
        self.handle_keys(&ctx);
        let (pad, top, bar_h) = (16.0, outer.top() + 14.0, 40.0);
        // Top bar, right to left: Settings, Pause, tabs; the search field takes the rest.
        let settings_r = Rect::from_min_size(pos2(outer.right() - pad - 40.0, top), vec2(40.0, bar_h));
        let pause_r = settings_r.translate(vec2(-44.0, 0.0));
        let segs = [theme::Seg { label: t.tab_history, icon: None }, theme::Seg { label: t.tab_saved, icon: None }];
        let tabs_w = theme::segmented_width(ui, &segs, p);
        let tabs_r = Rect::from_min_size(pos2(pause_r.left() - 10.0 - tabs_w, top), vec2(tabs_w, bar_h));
        let field = Rect::from_min_max(pos2(outer.left() + pad, top), pos2(tabs_r.left() - 10.0, top + bar_h));
        // Search.
        ui.painter().rect(field, 10.0, p.input, Stroke::new(1.0, p.line_hi), StrokeKind::Inside);
        lucide::paint(ui.painter(), Icon::Search, pos2(field.left() + 20.0, field.center().y), 16.0, p.muted);
        let edit_rect = Rect::from_min_max(pos2(field.left() + 38.0, field.top() + 2.0), pos2(field.right() - 10.0, field.bottom() - 2.0));
        let before = self.query.clone();
        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(Layout::left_to_right(Align::Center)));
        let resp = edit_ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .id_salt("search")
                .hint_text(RichText::new(t.search_hint).color(p.muted))
                .font(theme::reg(15.0))
                .text_color(p.text)
                .desired_width(edit_rect.width())
                .frame(egui::Frame::NONE)
                .margin(Margin::symmetric(0, 9)).align(Align2::LEFT_CENTER),
        );
        if self.dialog.is_none() && self.view == View::Main && (self.frames < 30 || (!resp.has_focus() && ctx.input(|i| i.focused) && !ctx.egui_wants_keyboard_input())) {
            resp.request_focus();
        }
        if self.query != before {
            self.sel = 0;
            self.scroll_to_sel = true;
            self.rebuild_vis();
        }
        // Tabs.
        reg!(Rect::from_center_size(pos2(tabs_r.left() + tabs_r.width() * 0.25, tabs_r.center().y), vec2(20.0, 20.0)), "tab:history");
        reg!(Rect::from_center_size(pos2(tabs_r.left() + tabs_r.width() * 0.75, tabs_r.center().y), vec2(20.0, 20.0)), "tab:saved");
        let mut tabs_ui = ui.new_child(egui::UiBuilder::new().id_salt("tabs").max_rect(tabs_r));
        if let Some(i) = theme::segmented(&mut tabs_ui, &segs, if self.tab == Tab::History { 0 } else { 1 }, p) {
            self.tab = if i == 0 { Tab::History } else { Tab::Saved };
            self.sel = 0;
            self.rebuild_vis();
        }
        let paused = self.paused();
        if icon_btn(ui, pause_r.shrink2(vec2(2.0, 2.0)), Id::unique("pause"), if paused { Icon::Play } else { Icon::Pause }, if paused { t.tip_resume } else { t.tip_pause }, paused, p).clicked() {
            self.act(if paused { "resume".into() } else { "pause inf".into() });
            if self.demo {
                self.cfg.paused_until = if paused { 0 } else { config::PAUSE_FOREVER };
            }
        }
        if icon_btn(ui, settings_r.shrink2(vec2(2.0, 2.0)), Id::unique("settings"), Icon::Settings, t.tip_settings, false, p).clicked() {
            self.view = View::Settings;
        }

        // Footer.
        let foot = Rect::from_min_max(pos2(outer.left() + 1.0, outer.bottom() - 36.0), pos2(outer.right() - 1.0, outer.bottom() - 1.0));
        ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0, p.line));
        let mut foot_ui = ui.new_child(egui::UiBuilder::new().id_salt("footer").max_rect(foot.shrink2(vec2(pad, 0.0))).layout(Layout::left_to_right(Align::Center)));
        foot_ui.spacing_mut().item_spacing.x = 6.0;
        let hint = |ui: &mut Ui, caps: &[&str], text: &str| {
            for (i, c) in caps.iter().enumerate() {
                if i > 0 {
                    theme::hint(ui, "+", p);
                }
                theme::keycap(ui, c, p);
            }
            theme::hint(ui, text, p);
            ui.add_space(8.0);
        };
        hint(&mut foot_ui, &["Enter"], t.key_copy);
        hint(&mut foot_ui, &["Shift", "Enter"], t.key_plain);
        if self.tab == Tab::History {
            hint(&mut foot_ui, &["Ctrl", "S"], t.key_save);
        }
        hint(&mut foot_ui, &["Esc"], t.key_close);

        // Below the bar: the first-run card, the paused banner, then the list.
        let mut list_top = top + bar_h + 10.0;
        let list_left = outer.left() + 8.0;
        let list_right = outer.right() - 8.0;
        if self.first_run {
            let area = Rect::from_min_max(pos2(outer.left() + pad, list_top), pos2(outer.right() - pad, outer.bottom() - 40.0));
            let mut card_ui = ui.new_child(egui::UiBuilder::new().id_salt("first-run").max_rect(area));
            let shown = self.first_run_card(&mut card_ui, p);
            list_top = shown.bottom() + 8.0;
        }
        if paused && self.tab == Tab::History && !self.order.is_empty() {
            let band = Rect::from_min_max(pos2(outer.left() + pad, list_top), pos2(outer.right() - pad, list_top + 30.0));
            ui.painter().rect(band, 8.0, theme::alpha(p.warning, 28), Stroke::new(1.0, theme::alpha(p.warning, 90)), StrokeKind::Inside);
            ui.painter().text(pos2(band.left() + 12.0, band.center().y), Align2::LEFT_CENTER, t.paused_banner, theme::medium(12.5), p.warning);
            let btn = Rect::from_min_size(pos2(band.right() - 88.0, band.top() + 3.0), vec2(80.0, 24.0));
            let r = ui.interact(btn, Id::unique("band-resume"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            reg!(btn, "band-resume");
            ui.painter().text(btn.center(), Align2::CENTER_CENTER, t.resume_btn, theme::medium(12.5), p.text);
            if r.clicked() {
                self.act("resume".into());
                if self.demo {
                    self.cfg.paused_until = 0;
                }
            }
            list_top = band.bottom() + 8.0;
        }
        let list_bottom = foot.top() - 4.0;
        if list_top > list_bottom - 60.0 {
            return;
        }
        let area = Rect::from_min_max(pos2(list_left, list_top), pos2(list_right, list_bottom));
        if self.tab == Tab::Saved {
            let side = Rect::from_min_max(area.min, pos2(area.left() + 190.0, area.bottom()));
            self.folders_side(ui, side, p);
            self.list(ui, Rect::from_min_max(pos2(side.right() + 8.0, area.top()), area.max), p);
        } else {
            self.list(ui, area, p);
        }
    }

    fn first_run_card(&mut self, ui: &mut Ui, p: &Pal) -> Rect {
        let t = self.s();
        let hk = Hotkey::parse(&self.cfg.hotkey).unwrap_or_default();
        let text = if cfg!(windows) && hk.is_win_v() { t.first_run_win } else { t.first_run_other }.replace("{hk}", &hk.parts().join("+"));
        let mut done = false;
        let mut change = false;
        let out = theme::card(p).fill(theme::mix(p.card, p.accent, 0.07)).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).font(theme::reg(13.0)).color(p.text)).wrap());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if widgets::btn(ui, t.got_it, Btn::Primary, p).clicked() {
                    done = true;
                }
                if widgets::btn(ui, t.change_shortcut, Btn::Secondary, p).clicked() {
                    change = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut auto = self.autostart;
                    let sw = theme::switch(ui, &mut auto, p);
                    reg!(sw.rect, "switch:first-run");
                    if sw.changed() {
                        self.set_autostart(auto);
                    }
                    ui.label(RichText::new(if cfg!(windows) { t.autostart } else { t.autostart_os }).font(theme::reg(13.0)).color(p.text2));
                });
            });
        });
        if done || change {
            self.first_run = false;
            self.update_cfg(|c| c.first_run_done = true);
        }
        if change {
            self.view = View::Settings;
            self.recording = false;
        }
        out.response.rect
    }

    fn set_autostart(&mut self, on: bool) {
        if self.demo {
            self.autostart = on;
            return;
        }
        let ok = platform::set_autostart(on);
        self.autostart = platform::autostart_enabled();
        self.autostart_failed = !ok || self.autostart != on;
        let a = self.autostart;
        self.update_cfg(|c| c.autostart = a);
    }

    /// Saved tab: "All" and the folders, each with its count; rename and delete on hover; "New folder" below.
    fn folders_side(&mut self, ui: &mut Ui, side: Rect, p: &Pal) {
        let t = self.s();
        ui.painter().rect(side, 12.0, p.sidebar, Stroke::new(1.0, p.line), StrokeKind::Inside);
        ui.painter().text(pos2(side.left() + 14.0, side.top() + 18.0), Align2::LEFT_CENTER, t.folders_title, theme::medium(12.5), p.text2);
        let mut y = side.top() + 36.0;
        let entries: Vec<(Option<u64>, String, usize)> = std::iter::once((None, t.all_folders.to_string(), self.store.saved.len()))
            .chain(self.store.folders.iter().map(|f| (Some(f.id), f.name.clone(), self.store.saved.iter().filter(|e| e.folder == f.id).count())))
            .collect();
        let mut do_open = None;
        let mut do_rename = None;
        let mut do_delete = None;
        for (fid, name, count) in entries {
            let rect = Rect::from_min_size(pos2(side.left() + 6.0, y), vec2(side.width() - 12.0, 34.0));
            y += 36.0;
            if rect.bottom() > side.bottom() - 48.0 {
                break;
            }
            let id = Id::unique(("folder", fid.unwrap_or(0)));
            let hovered = ui.rect_contains_pointer(rect);
            let resp = ui.interact(rect, id, Sense::click());
            reg!(rect, "folder:{}", fid.unwrap_or(0));
            let on = self.folder == fid;
            let k = theme::fade(ui, id.with("hover"), hovered);
            let fill = if on { p.raised } else { theme::alpha(p.raised, (k * 150.0) as u8) };
            ui.painter().rect_filled(rect, 8.0, fill);
            lucide::paint(ui.painter(), if on { Icon::FolderOpen } else { Icon::Folder }, pos2(rect.left() + 16.0, rect.center().y), 15.0, if on { p.accent } else { p.muted });
            let show_acts = fid.is_some() && hovered;
            let max_w = rect.width() - 36.0 - 30.0 - if show_acts { 56.0 } else { 0.0 };
            let shown = widgets::fit_text(ui.painter(), &name, &theme::reg(13.5), max_w);
            ui.painter().text(pos2(rect.left() + 32.0, rect.center().y), Align2::LEFT_CENTER, shown, theme::reg(13.5), if on { p.text } else { p.text2 });
            if show_acts {
                let (del, ren) = (Rect::from_min_size(pos2(rect.right() - 30.0, rect.center().y - 12.0), vec2(24.0, 24.0)), Rect::from_min_size(pos2(rect.right() - 58.0, rect.center().y - 12.0), vec2(24.0, 24.0)));
                ui.painter().rect_filled(Rect::from_min_max(pos2(ren.left() - 4.0, rect.top() + 2.0), pos2(rect.right() - 2.0, rect.bottom() - 2.0)), 6.0, fill);
                if icon_btn(ui, ren, id.with("rename"), Icon::Pencil, t.row_rename, false, p).clicked() {
                    do_rename = fid;
                }
                if icon_btn(ui, del, id.with("delete"), Icon::Trash2, t.row_delete, false, p).clicked() {
                    do_delete = fid;
                }
            } else {
                ui.painter().text(pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, count.to_string(), theme::mono(11.5), p.muted);
            }
            if resp.clicked() && do_rename.is_none() && do_delete.is_none() {
                do_open = Some(fid);
            }
        }
        // New folder.
        let nb = Rect::from_min_size(pos2(side.left() + 8.0, side.bottom() - 42.0), vec2(side.width() - 16.0, 34.0));
        let mut nb_ui = ui.new_child(egui::UiBuilder::new().id_salt("new-folder").max_rect(nb).layout(Layout::left_to_right(Align::Center)));
        let w = nb.width();
        let (rect, _) = nb_ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
        reg!(rect, "btn:{}", t.new_folder);
        if theme::button_at(&mut nb_ui, rect, Id::unique("new-folder-btn"), t.new_folder, Btn::Secondary, p).clicked() {
            self.dialog = Some(Dialog::NewFolder { name: String::new() });
        }
        if let Some(f) = do_open {
            self.folder = f;
            self.sel = 0;
            self.rebuild_vis();
        }
        if let Some(id) = do_rename {
            let name = self.store.folders.iter().find(|f| f.id == id).map(|f| f.name.clone()).unwrap_or_default();
            self.dialog = Some(Dialog::RenameFolder { id, name });
        }
        if let Some(id) = do_delete {
            let name = self.store.folders.iter().find(|f| f.id == id).map(|f| f.name.clone()).unwrap_or_default();
            let n = self.store.saved.iter().filter(|e| e.folder == id).count();
            self.dialog = Some(Dialog::DeleteFolder { id, name, n });
        }
    }

    /// The virtualised list: only the rows that are visible are laid out.
    fn list(&mut self, ui: &mut Ui, area: Rect, p: &Pal) {
        let t = self.s();
        self.drawn.clear();
        if self.vis.is_empty() {
            self.empty_state(ui, area, p);
            return;
        }
        let ys: Vec<f32> = self
            .vis
            .iter()
            .scan(0.0f32, |y, v| {
                let at = *y;
                *y += if matches!(v, Vis::Head(_)) { HEAD_H } else { ROW_H };
                Some(at)
            })
            .collect();
        let total = self.vis.iter().map(|v| if matches!(v, Vis::Head(_)) { HEAD_H } else { ROW_H }).sum::<f32>();
        let sel_item = self.order.get(self.sel).copied();
        let show_folder = self.tab == Tab::Saved && self.folder.is_none() || self.tab == Tab::History;
        let mut acts: Vec<RowAct> = Vec::new();
        let mut list_ui = ui.new_child(egui::UiBuilder::new().id_salt(("list", self.tab == Tab::Saved)).max_rect(area));
        list_ui.set_clip_rect(area);
        egui::ScrollArea::vertical().auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded).show_viewport(&mut list_ui, |ui, viewport| {
            ui.set_height(total);
            ui.set_width(area.width() - 10.0);
            let origin = ui.max_rect().min;
            let w = ui.max_rect().width();
            for (i, v) in self.vis.clone().into_iter().enumerate() {
                let y = ys[i];
                let h = if matches!(v, Vis::Head(_)) { HEAD_H } else { ROW_H };
                let rect = Rect::from_min_size(origin + vec2(0.0, y), vec2(w, h));
                if Some(v) == sel_item.map(Vis::Item) && self.scroll_to_sel {
                    ui.scroll_to_rect(rect, None);
                    self.scroll_to_sel = false;
                }
                if y + h < viewport.min.y - 2.0 || y > viewport.max.y + 2.0 {
                    continue;
                }
                match v {
                    Vis::Head(saved) => {
                        let label = if saved { t.group_saved } else { t.group_history };
                        ui.painter().text(pos2(rect.left() + 16.0, rect.center().y + 4.0), Align2::LEFT_CENTER, label, theme::medium(12.5), p.text2);
                    }
                    Vis::Item(r) => {
                        let selected = Some(r) == sel_item;
                        let row = rect.shrink2(vec2(0.0, 1.0));
                        if let Some(a) = ui.push_id(r, |ui| self.paint_row(ui, row, r, selected, show_folder, p)).inner {
                            acts.push(a);
                        }
                    }
                }
            }
        });
        for a in acts {
            self.do_row_act(a);
        }
    }

    fn empty_state(&mut self, ui: &mut Ui, area: Rect, p: &Pal) {
        let t = self.s();
        let searching = !self.query.trim().is_empty();
        let (icon, title, hint, resume) = if searching {
            (Icon::Search, t.empty_search, t.empty_search_hint, false)
        } else if self.tab == Tab::Saved {
            (Icon::Folder, t.empty_saved, t.empty_saved_hint, false)
        } else if self.paused() {
            (Icon::Pause, t.empty_paused, t.empty_paused_hint, true)
        } else {
            (Icon::Clipboard, t.empty_history, t.empty_history_hint, false)
        };
        let c = area.center() - vec2(0.0, 14.0);
        lucide::paint(ui.painter(), icon, c - vec2(0.0, 44.0), 32.0, p.muted);
        ui.painter().text(c, Align2::CENTER_CENTER, title, theme::medium(16.0), p.text);
        let g = layout(ui, hint, theme::reg(13.0), p.muted, area.width().min(420.0), 3);
        ui.painter().galley(pos2(c.x - g.size().x / 2.0, c.y + 20.0), g.clone(), p.muted);
        if resume {
            let r = Rect::from_center_size(pos2(c.x, c.y + 24.0 + g.size().y + 22.0), vec2(120.0, 32.0));
            reg!(r, "empty-resume");
            if theme::button_at(ui, r, Id::unique("empty-resume"), t.resume_btn, Btn::Primary, p).clicked() {
                self.act("resume".into());
                if self.demo {
                    self.cfg.paused_until = 0;
                }
            }
        }
    }
}

// ───────────────────────── dialogs ─────────────────────────

impl Window {
    fn dialogs(&mut self, ctx: &egui::Context, full: Rect, p: &Pal) {
        let Some(mut d) = self.dialog.take() else { return };
        let t = self.s();
        let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        // The dimmed backdrop swallows clicks, so nothing behind the dialog reacts.
        egui::Area::new(Id::unique("dlg-backdrop")).order(egui::Order::Foreground).fixed_pos(full.min).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(full.size(), Sense::click_and_drag());
            ui.painter().rect_filled(rect, theme::R_WINDOW as f32, egui::Color32::from_black_alpha(if p.dark { 150 } else { 90 }));
        });
        let mut close = esc;
        let mut confirm = false;
        let (title, body_hint): (String, Option<String>) = match &d {
            Dialog::Save { .. } => (t.save_title.into(), None),
            Dialog::RenameSaved { .. } => (t.rename_title.into(), None),
            Dialog::RenameFolder { .. } => (t.rename_folder_title.into(), None),
            Dialog::NewFolder { .. } => (t.new_folder.into(), None),
            Dialog::Move { .. } => (t.move_title.into(), None),
            Dialog::DeleteSaved { .. } => (t.confirm_delete_saved.into(), Some(t.confirm_delete_saved_hint.into())),
            Dialog::DeleteFolder { name, n, .. } => {
                let text = if *n == 0 { t.confirm_folder_empty.replace("{name}", name) } else { plural(self.lang, *n, &[t.confirm_folder_1, t.confirm_folder_2, t.confirm_folder_5]).replace("{name}", name) };
                (text, Some(t.confirm_delete_saved_hint.into()))
            }
            Dialog::Clear { n } => (t.confirm_clear.into(), Some(plural(self.lang, *n, &[t.confirm_clear_1, t.confirm_clear_2, t.confirm_clear_5]))),
            Dialog::Limit { n, .. } => (t.lower_limit_title.into(), Some(plural(self.lang, *n, &[t.lower_limit_1, t.lower_limit_2, t.lower_limit_5]))),
        };
        let folder_like = matches!(d, Dialog::NewFolder { .. } | Dialog::RenameFolder { .. });
        let folders: Vec<(u64, String)> = self.store.folders.iter().map(|f| (f.id, f.name.clone())).collect();
        egui::Area::new(Id::unique("dlg")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            theme::card(p).inner_margin(Margin::same(20)).shadow(theme::shadow_for(p)).stroke(Stroke::new(1.0, p.line_hi)).show(ui, |ui| {
                ui.set_width(380.0);
                ui.add(egui::Label::new(RichText::new(&title).font(theme::medium(16.0)).color(p.text)).wrap());
                if let Some(h) = &body_hint {
                    ui.add_space(4.0);
                    theme::hint(ui, h, p);
                }
                ui.add_space(12.0);
                match &mut d {
                    Dialog::Save { folder, name, new_folder, .. } => {
                        let r1 = widgets::input(ui, name, t.save_name_hint, ui.available_width());
                        ui.add_space(10.0);
                        // The first folder is created with the default name when the user has none yet.
                        let list = if folders.is_empty() { vec![(0, t.folder_default.to_string())] } else { folders.clone() };
                        folder_picker(ui, &list, folder, p);
                        ui.add_space(8.0);
                        let r2 = widgets::input(ui, new_folder, t.new_folder, ui.available_width());
                        if !r1.has_focus() && !r2.has_focus() {
                            r1.request_focus();
                        }
                    }
                    Dialog::RenameSaved { name, .. } | Dialog::RenameFolder { name, .. } | Dialog::NewFolder { name } => {
                        let r = widgets::input(ui, name, if folder_like { t.folder_name_hint } else { t.save_name_hint }, ui.available_width());
                        r.request_focus();
                    }
                    Dialog::Move { folder, .. } => folder_picker(ui, &folders, folder, p),
                    _ => {}
                }
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (label, danger) = match &d {
                        Dialog::Save { .. } => (t.save_btn, false),
                        Dialog::RenameSaved { .. } | Dialog::RenameFolder { .. } => (t.save_btn, false),
                        Dialog::NewFolder { .. } => (t.create_btn, false),
                        Dialog::Move { .. } => (t.move_btn, false),
                        Dialog::DeleteSaved { .. } | Dialog::DeleteFolder { .. } => (t.delete_btn, true),
                        Dialog::Clear { .. } => (t.clear_btn, true),
                        Dialog::Limit { .. } => (t.apply_btn, false),
                    };
                    let clicked = if danger { widgets::danger_button(ui, label, p).clicked() } else { widgets::btn(ui, label, Btn::Primary, p).clicked() };
                    confirm = clicked || enter;
                    if widgets::btn(ui, t.cancel, Btn::Secondary, p).clicked() {
                        close = true;
                    }
                });
            });
        });
        if confirm {
            self.confirm_dialog(d);
            return;
        }
        if !close {
            self.dialog = Some(d);
        }
    }

    fn confirm_dialog(&mut self, d: Dialog) {
        match d {
            Dialog::Save { hid, folder, name, new_folder } => self.save_into(hid, folder, &name, &new_folder),
            Dialog::RenameSaved { id, name } => self.act(format!("rename {id} {}", store::clean_name(&name))),
            Dialog::RenameFolder { id, name } => {
                if !store::clean_name(&name).is_empty() {
                    self.act(format!("folder_rename {id} {}", store::clean_name(&name)));
                }
            }
            Dialog::NewFolder { name } => {
                if !store::clean_name(&name).is_empty() {
                    self.act(format!("folder_new {}", store::clean_name(&name)));
                }
            }
            Dialog::Move { id, folder } => self.act(format!("move {id} {folder}")),
            Dialog::DeleteSaved { id } => self.act(format!("delete s{id}")),
            Dialog::DeleteFolder { id, .. } => {
                self.act(format!("folder_delete {id}"));
                if self.folder == Some(id) {
                    self.folder = None;
                }
            }
            Dialog::Clear { .. } => self.act("clear_history".into()),
            Dialog::Limit { max_items, max_age, .. } => self.update_cfg(|c| {
                c.max_items = max_items;
                c.max_age_days = max_age;
            }),
        }
    }

    /// Saves a history item into a folder; a typed new folder name is created first.
    fn save_into(&mut self, hid: u64, folder: u64, name: &str, new_folder: &str) {
        let name = store::clean_name(name);
        let new_folder = store::clean_name(new_folder);
        if self.demo {
            self.sent.push(if new_folder.is_empty() { format!("save {hid} {folder} {name}") } else { format!("folder_new {new_folder}") });
            return;
        }
        std::thread::spawn(move || {
            let mut folder = folder;
            if !new_folder.is_empty() {
                let r = ask(&format!("folder_new {new_folder}")).unwrap_or_default();
                folder = serde_json::from_str::<serde_json::Value>(&r).ok().and_then(|v| v["id"].as_u64()).unwrap_or(folder);
            }
            let reply = ask(&format!("save {hid} {folder} {name}")).unwrap_or_default();
            bus::push(Cmd::Reply("save".into(), reply));
        });
    }
}

/// A list of folders; the clicked one becomes `selected`. Each row has its own id (the folder's).
fn folder_picker(ui: &mut Ui, folders: &[(u64, String)], selected: &mut u64, p: &Pal) {
    for (id, name) in folders {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        let resp = ui.interact(rect, Id::unique(("pick", *id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        reg!(rect, "pick:{id}");
        let on = *selected == *id;
        if on || resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, if on { p.raised } else { theme::alpha(p.raised, 120) });
        }
        lucide::paint(ui.painter(), if on { Icon::FolderOpen } else { Icon::Folder }, pos2(rect.left() + 16.0, rect.center().y), 15.0, if on { p.accent } else { p.muted });
        let shown = widgets::fit_text(ui.painter(), name, &theme::reg(13.5), rect.width() - 44.0);
        ui.painter().text(pos2(rect.left() + 34.0, rect.center().y), Align2::LEFT_CENTER, shown, theme::reg(13.5), if on { p.text } else { p.text2 });
        if resp.clicked() {
            *selected = *id;
        }
    }
}

// ───────────────────────── settings ─────────────────────────

fn group<R>(ui: &mut Ui, p: &Pal, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(20.0);
    theme::section(ui, title, p);
    ui.add_space(8.0);
    theme::card(p)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn switch_row(ui: &mut Ui, p: &Pal, title: &str, hint: &str, value: &mut bool) -> bool {
    let mut changed = false;
    let w = ui.available_width();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(w - 56.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(theme::reg(14.0)).color(p.text));
            if !hint.is_empty() {
                theme::hint(ui, hint, p);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let sw = theme::switch(ui, value, p);
            reg!(sw.rect, "switch:{title}");
            changed = sw.changed();
        });
    });
    ui.add_space(8.0);
    changed
}

fn combo_row<T: PartialEq + Copy>(ui: &mut Ui, p: &Pal, title: &str, hint: &str, id: &str, current: T, options: &[(T, String)], width: f32) -> Option<T> {
    let mut picked = None;
    let w = ui.available_width();
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(w - width - 24.0, 36.0), Layout::top_down(Align::Min).with_main_align(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if hint.is_empty() {
                ui.add_space(8.0);
            }
            ui.label(RichText::new(title).font(theme::reg(14.0)).color(p.text));
            if !hint.is_empty() {
                theme::hint(ui, hint, p);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = options.iter().find(|o| o.0 == current).map(|o| o.1.as_str()).unwrap_or("");
            let shown = widgets::combo(id, label, width).show_ui(ui, |ui| {
                for (i, (v, name)) in options.iter().enumerate() {
                    let r = ui.selectable_label(*v == current, RichText::new(name).font(theme::reg(13.5)));
                    reg!(r.rect, "opt:{id}:{i}");
                    let _ = i;
                    if r.clicked() {
                        picked = Some(*v);
                    }
                }
            });
            reg!(shown.response.rect, "combo:{id}");
            let _ = &shown;
        });
    });
    ui.add_space(8.0);
    picked
}

impl Window {
    fn settings_view(&mut self, ui: &mut Ui, outer: Rect, p: &Pal) {
        let ctx = ui.ctx().clone();
        let t = self.s();
        let lang = self.lang;
        if self.dialog.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.recording {
                self.stop_recording();
            } else {
                self.close_window_now(true);
            }
        }
        // Header: back and the title.
        let back = Rect::from_min_size(pos2(outer.left() + 14.0, outer.top() + 14.0), vec2(36.0, 36.0));
        if icon_btn(ui, back, Id::unique("back"), Icon::ArrowLeft, t.tip_back, false, p).clicked() {
            self.view = View::Main;
            self.stop_recording();
        }
        ui.painter().text(pos2(back.right() + 10.0, back.center().y), Align2::LEFT_CENTER, t.settings_title, theme::medium(20.0), p.text);
        let body = Rect::from_min_max(pos2(outer.left() + 20.0, back.bottom() + 8.0), pos2(outer.right() - 14.0, outer.bottom() - 10.0));
        let mut body_ui = ui.new_child(egui::UiBuilder::new().id_salt("settings-body").max_rect(body));
        body_ui.set_clip_rect(body);
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(y) = self.scroll_y {
            scroll = scroll.vertical_scroll_offset(y);
        }
        let to_bottom = self.scroll_bottom && self.frames < 30;
        scroll.show(&mut body_ui, |ui| {
            ui.set_width(body.width() - 14.0);
            for n in self.dstate.notices.clone() {
                ui.add(egui::Label::new(RichText::new(n).font(theme::reg(12.5)).color(p.warning)).wrap());
                ui.add_space(6.0);
            }
            group(ui, p, t.group_general, |ui| {
                let langs: Vec<(Lang, String)> = Lang::ALL.iter().map(|l| (*l, l.native_name().to_string())).collect();
                if let Some(l) = combo_row(ui, p, i18n::language_label(lang), "", "language", lang, &langs, 150.0) {
                    self.lang = l;
                    self.update_cfg(|c| c.language = Some(l.code().to_string()));
                }
                let themes: Vec<(theme::ThemeMode, String)> = theme::ThemeMode::ALL.iter().map(|m| (*m, i18n::theme_name(*m, lang).to_string())).collect();
                if let Some(m) = combo_row(ui, p, i18n::theme_label(lang), "", "theme", self.cfg.theme, &themes, 150.0) {
                    theme::apply(&ctx, m);
                    self.update_cfg(|c| c.theme = m);
                }
                theme::divider(ui, p);
                self.hotkey_block(ui, p);
                theme::divider(ui, p);
                let mut auto = self.autostart;
                if switch_row(ui, p, if cfg!(windows) { t.autostart } else { t.autostart_os }, t.autostart_hint, &mut auto) {
                    self.set_autostart(auto);
                }
                if self.autostart_failed {
                    ui.label(RichText::new(t.autostart_failed).font(theme::reg(12.0)).color(p.negative));
                }
            });
            group(ui, p, t.group_history, |ui| {
                let items: Vec<(usize, String)> = [50usize, 100, 200, 500, 1000, 2000].iter().map(|n| (*n, n.to_string())).collect();
                if let Some(n) = combo_row(ui, p, t.max_items, t.max_items_hint, "max-items", self.cfg.max_items, &items, 110.0) {
                    self.change_limits(n, self.cfg.max_age_days);
                }
                let ages: Vec<(u32, String)> = [0u32, 1, 7, 30, 90].iter().map(|d| (*d, if *d == 0 { t.age_never.to_string() } else { plural(lang, *d as usize, &[t.age_1, t.age_2, t.age_5]) })).collect();
                if let Some(d) = combo_row(ui, p, t.max_age, "", "max-age", self.cfg.max_age_days, &ages, 150.0) {
                    self.change_limits(self.cfg.max_items, d);
                }
                theme::divider(ui, p);
                let mut img = self.cfg.record_images;
                if switch_row(ui, p, t.record_images, t.record_images_hint, &mut img) {
                    self.update_cfg(|c| c.record_images = img);
                }
                theme::divider(ui, p);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(t.storage).font(theme::reg(14.0)).color(p.text));
                        theme::meta(ui, &format!("{}  ·  {}", fmt::bytes(self.dstate.bytes.max(self.store.bytes_used()), lang), plural(lang, self.store.items.len(), &[t.items_1, t.items_2, t.items_5])), p);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::btn(ui, t.clear_history, Btn::Secondary, p).clicked() {
                            self.dialog = Some(Dialog::Clear { n: self.store.items.len() });
                        }
                    });
                });
            });
            let u = nimvoro::strings(lang);
            group(ui, p, u.updates, |ui| {
                let mut v = self.cfg.check_updates;
                if switch_row(ui, p, u.check_on_start, u.check_on_start_hint, &mut v) {
                    self.update_cfg(|c| c.check_updates = v);
                }
                if !update_ui::progress(ui, &self.updater, lang, p) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(self.updater.status_text(lang)).font(theme::reg(13.0)).color(p.text2));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let UpdateState::Available { .. } = self.updater.state() {
                                if widgets::btn(ui, u.update_btn, Btn::Primary, p).clicked() && self.updater.apply_if(true) {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            }
                            if widgets::btn(ui, u.check_now, Btn::Secondary, p).clicked() {
                                let c = ctx.clone();
                                if self.demo {
                                    self.sent.push("update_check".into());
                                } else {
                                    self.updater.check(move || c.request_repaint());
                                }
                            }
                        });
                    });
                }
            });
            ui.add_space(20.0);
            support::support_section(ui, lang);
            group(ui, p, t.about, |ui| {
                ui.horizontal(|ui| {
                    theme::mark(ui, 32.0, widgets::mark_glyph, p);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Copyra").font(theme::medium(15.0)).color(p.text));
                        theme::meta(ui, &format!("{} {}", t.version, env!("CARGO_PKG_VERSION")), p);
                    });
                });
                ui.add_space(8.0);
                theme::hint(ui, t.privacy_note, p);
                ui.add_space(4.0);
                theme::hint(ui, if cfg!(windows) { t.privacy_files_win } else { t.privacy_files_linux }, p);
                ui.add_space(8.0);
                if widgets::btn(ui, crate::REPO_URL, Btn::Link, p).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(crate::REPO_URL));
                }
            });
            ui.add_space(8.0);
            if to_bottom {
                ui.scroll_to_cursor(Some(Align::BOTTOM));
            }
        });
    }

    /// Changes the limits; when that would remove history items now, asks once first.
    fn change_limits(&mut self, max_items: usize, max_age: u32) {
        let n = self.store.would_remove(daemon::now_ms(), max_items, max_age).len();
        let now_n = self.store.would_remove(daemon::now_ms(), self.cfg.max_items, self.cfg.max_age_days).len();
        if n > now_n {
            self.dialog = Some(Dialog::Limit { n, max_items, max_age });
        } else {
            self.update_cfg(|c| {
                c.max_items = max_items;
                c.max_age_days = max_age;
            });
        }
    }

    fn stop_recording(&mut self) {
        if self.recording {
            self.recording = false;
            self.act("record_off".into());
        }
    }

    /// The shortcut row: key caps, Change (record), Reset, the result, and the hints.
    fn hotkey_block(&mut self, ui: &mut Ui, p: &Pal) {
        let t = self.s();
        let ctx = ui.ctx().clone();
        let current = Hotkey::parse(&self.cfg.hotkey).unwrap_or_default();
        let default = Hotkey::default();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 270.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(t.hotkey).font(theme::reg(14.0)).color(p.text));
                theme::hint(ui, if self.recording { t.hotkey_recording } else { t.hotkey_hint }, p);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if self.recording {
                    if widgets::btn(ui, t.cancel, Btn::Secondary, p).clicked() {
                        self.stop_recording();
                    }
                    theme::hint(ui, t.hotkey_cancel_hint, p);
                } else {
                    if current != default && widgets::btn(ui, t.hotkey_reset, Btn::Link, p).clicked() {
                        self.set_hotkey(default.to_string());
                    }
                    if widgets::btn(ui, t.hotkey_change, Btn::Secondary, p).clicked() {
                        self.recording = true;
                        self.hk_msg = None;
                        self.act("record_on".into());
                    }
                    for part in current.parts().iter().rev() {
                        theme::keycap(ui, part, p);
                    }
                }
            });
        });
        if self.recording {
            let events = ctx.input(|i| i.events.clone());
            for ev in events {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                    if key == Key::Escape && !modifiers.any() {
                        self.stop_recording();
                        break;
                    }
                    if let Some(mut h) = Hotkey::from_input(modifiers, key) {
                        h.win |= platform::win_key_down();
                        self.stop_recording();
                        self.set_hotkey(h.to_string());
                        break;
                    }
                }
            }
            ctx.request_repaint();
        }
        if let Some((msg, ok)) = &self.hk_msg {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(msg).font(theme::reg(12.5)).color(if *ok { p.positive } else { p.negative })).wrap());
        }
        if self.dstate.hotkey_error.is_some() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(if cfg!(windows) { t.hotkey_down } else { t.hotkey_x11_taken }).font(theme::reg(12.5)).color(p.warning)).wrap());
        }
        if cfg!(windows) && current.is_win_v() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(t.hotkey_hint_win).font(theme::reg(12.0)).color(p.text2)).wrap());
            if self.dstate.via_hook {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(t.hotkey_hook).font(theme::reg(12.0)).color(p.muted)).wrap());
            }
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(t.hotkey_admin).font(theme::reg(12.0)).color(p.muted)).wrap());
        }
        if cfg!(unix) && std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland") {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(t.hotkey_wayland).font(theme::reg(12.5)).color(p.text2)).wrap());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("copyra --show").font(theme::mono(13.0)).color(p.text));
                if widgets::btn(ui, t.copy_btn, Btn::Small, p).clicked() {
                    ctx.copy_text("copyra --show".to_string());
                }
            });
        }
    }

    fn set_hotkey(&mut self, spec: String) {
        self.hk_pending = spec.clone();
        if self.demo {
            self.hk_msg = Some((self.s().hotkey_saved.to_string(), true));
            self.sent.push(format!("hotkey {spec}"));
            return;
        }
        self.act(format!("hotkey {spec}"));
    }
}

// ───────────────────────── the app ─────────────────────────

impl Window {
    /// All drawing, apart from the eframe plumbing (the tests call this directly).
    pub fn draw(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.visuals().dark_mode);
        let outer = surface(ui, &p);
        match self.view {
            View::Main => self.main_view(ui, outer, &p),
            View::Settings => self.settings_view(ui, outer, &p),
        }
        if let Some((msg, at)) = self.error.clone() {
            if at.elapsed() > Duration::from_secs(4) {
                self.error = None;
            } else {
                // A toast above the footer.
                let g = ui.painter().layout_no_wrap(msg, theme::medium(13.0), p.text);
                let r = Rect::from_center_size(pos2(outer.center().x, outer.bottom() - 56.0), g.size() + vec2(28.0, 16.0));
                ui.painter().rect(r, 10.0, p.raised, Stroke::new(1.0, p.negative), StrokeKind::Inside);
                ui.painter().galley(r.center() - g.size() / 2.0, g, p.text);
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        }
        self.dialogs(&ui.ctx().clone(), outer, &p);
    }

    fn close_if_unfocused(&mut self, ctx: &egui::Context) {
        if self.shot.is_some() || self.demo {
            return;
        }
        let focused = ctx.input(|i| i.viewport().focused);
        if focused == Some(true) {
            self.had_focus = true;
            self.lost_focus_at = None;
        } else if self.had_focus && focused == Some(false) && self.frames > 10 {
            // A click outside: the focus left after it had been ours. A short grace period swallows flicker.
            let since = *self.lost_focus_at.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(200) {
                self.close_window_now(false);
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }
}

impl eframe::App for Window {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        transparent()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frames += 1;
        if let Ok(mut g) = CLOSE_CTX.lock() {
            if g.is_none() {
                *g = Some(ctx.clone());
            }
        }
        for cmd in bus::drain() {
            match cmd {
                Cmd::Focus => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    #[cfg(windows)]
                    if let Some(h) = platform::own_window() {
                        platform::force_foreground(h);
                    }
                }
                Cmd::Close => self.close_window_now(true),
                Cmd::Reload => self.reload(),
                Cmd::View(v) => {
                    self.open_view(&v);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Cmd::Recorded(spec) => {
                    if self.recording {
                        self.stop_recording();
                        self.set_hotkey(spec);
                    }
                }
                Cmd::Reply(word, reply) => self.handle_reply(&word, &reply),
            }
        }
        // Put the window in the centre of the monitor with the cursor and take the keyboard, in the first frames.
        #[cfg(windows)]
        if !self.demo && self.frames <= 60 {
            if let Some(h) = platform::own_window() {
                if !self.placed {
                    platform::place(h, SIZE);
                    self.placed = true;
                }
                if !self.had_focus {
                    platform::force_foreground(h);
                }
            }
        }
        self.close_if_unfocused(ctx);
        if let Some(s) = &mut self.shot {
            s.drive(ctx);
        }
        if let Some(path) = self.timing.clone() {
            // `paint`: the start of the second frame (the first one is on screen); `focus`: the first frame with the focus.
            // Both are milliseconds after the daemon started the window (`COPYRA_T0`).
            let t0: u128 = std::env::var("COPYRA_T0").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            let note = |what: &str| {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                    let _ = writeln!(f, "{what} {}", epoch_ms().saturating_sub(t0));
                }
            };
            if self.frames == 2 {
                note("paint");
            }
            if !self.timing_done && ctx.input(|i| i.viewport().focused) == Some(true) {
                note("focus");
                self.timing_done = true;
            }
        }
        if self.frames < 12 {
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if self.recording {
            let _ = ask("record_off");
        }
    }
}

/// Opens the window. A second one is never opened: the first one is told to come forward.
pub fn run(dir: PathBuf, prev: isize, view: Option<String>) -> eframe::Result<()> {
    let demo_mode = super::demo_allowed();
    if !demo_mode {
        let served = ipc::serve("window", |m| {
            let (cmd, rest) = m.split_once(' ').unwrap_or((m, ""));
            match cmd {
                "focus" => bus::push(Cmd::Focus),
                "close" => bus::push(Cmd::Close),
                "reload" => bus::push(Cmd::Reload),
                "view" => bus::push(Cmd::View(rest.to_string())),
                "recorded" => bus::push(Cmd::Recorded(rest.to_string())),
                _ => {}
            }
            "ok".into()
        });
        if !served {
            platform::allow_foreground();
            ipc::request("window", "focus");
            return Ok(());
        }
    }
    // Everything the first frame needs is read before the window exists.
    super::mark("main");
    let cfg = Config::load_from(&dir);
    let store = Store::load(&dir, false);
    super::mark("store");
    let pos = super::initial_position(SIZE);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Copyra")
        .with_app_id("local.copyra")
        .with_inner_size([SIZE.0, SIZE.1])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_icon(std::sync::Arc::new(super::app_icon()));
    if let Some(p) = pos {
        viewport = viewport.with_position(p);
    }
    let options = eframe::NativeOptions { viewport, centered: pos.is_none(), ..Default::default() };
    let result = eframe::run_native("Copyra", options, Box::new(move |cc| {
        super::mark("context");
        let w = Window::new(cc, cfg, dir, store, view);
        super::mark("app");
        Ok(Box::new(w))
    }));
    if RESTORE.load(Ordering::Relaxed) && !demo_mode {
        platform::restore_foreground(prev);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> (Window, egui::Context) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("copyra-window-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let ctx = egui::Context::default();
        theme::install(&ctx, theme::ThemeMode::Dark);
        let mut w = Window::build(Config::default(), Lang::En, dir.clone(), Store::empty(&dir), None, true);
        w.first_run = false;
        (w, ctx)
    }

    /// One frame with an optional pointer event; returns nothing, the window keeps what it drew.
    fn frame(w: &mut Window, ctx: &egui::Context, pos: Option<egui::Pos2>, click: bool) {
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(SIZE.0, SIZE.1))), ..Default::default() };
        if let Some(pos) = pos {
            input.events.push(egui::Event::PointerMoved(pos));
            if click {
                for pressed in [true, false] {
                    input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
                }
            }
        }
        widgets::clear_hits();
        let mut out = ctx.run_ui(input, |ui| w.draw(ui));
        out.textures_delta.clear();
    }

    /// Moves the pointer over `pos` for two frames (the buttons of a row appear on hover), then clicks it.
    fn click(w: &mut Window, ctx: &egui::Context, pos: egui::Pos2) {
        frame(w, ctx, Some(pos), false);
        frame(w, ctx, Some(pos), false);
        frame(w, ctx, Some(pos), true);
        frame(w, ctx, None, false);
    }

    fn rows(w: &mut Window, ctx: &egui::Context) -> Vec<(Ref, Rect)> {
        frame(w, ctx, None, false);
        w.drawn.clone()
    }

    #[test]
    fn history_rows_have_separate_buttons() {
        let (mut w, ctx) = window();
        for i in 0..3 {
            let (r, rect) = rows(&mut w, &ctx)[i];
            let Ref::Hist(id) = r else { panic!("history row expected") };
            let acts = action_rects(rect, false);
            // Delete.
            w.sent.clear();
            click(&mut w, &ctx, acts[0].0.center());
            assert_eq!(w.sent, vec![format!("delete h{id}")], "delete in row {i}");
            // Save: opens the dialog for this row only.
            w.sent.clear();
            click(&mut w, &ctx, acts[1].0.center());
            assert!(matches!(w.dialog, Some(Dialog::Save { hid, .. }) if hid == id), "save in row {i}");
            assert!(w.sent.is_empty());
            w.dialog = None;
            // The row itself copies it (and only it).
            w.sent.clear();
            click(&mut w, &ctx, pos2(rect.left() + 120.0, rect.center().y));
            assert_eq!(w.sent, vec![format!("copy h{id}")], "copy of row {i}");
        }
    }

    #[test]
    fn saved_rows_have_separate_buttons() {
        let (mut w, ctx) = window();
        w.tab = Tab::Saved;
        w.rebuild_vis();
        for i in 0..3 {
            let (r, rect) = rows(&mut w, &ctx)[i];
            let Ref::Saved(id) = r else { panic!("saved row expected") };
            let acts = action_rects(rect, true);
            assert_eq!(acts.iter().map(|a| a.1).collect::<Vec<_>>(), ["delete", "move", "rename"]);
            w.sent.clear();
            click(&mut w, &ctx, acts[0].0.center());
            assert!(matches!(w.dialog, Some(Dialog::DeleteSaved { id: d }) if d == id), "delete in row {i}");
            w.dialog = None;
            click(&mut w, &ctx, acts[1].0.center());
            assert!(matches!(w.dialog, Some(Dialog::Move { id: d, .. }) if d == id), "move in row {i}");
            w.dialog = None;
            click(&mut w, &ctx, acts[2].0.center());
            assert!(matches!(w.dialog, Some(Dialog::RenameSaved { id: d, .. }) if d == id), "rename in row {i}");
            w.dialog = None;
            assert!(w.sent.is_empty(), "the buttons must not copy: {:?}", w.sent);
        }
    }

    #[test]
    fn search_shows_a_saved_group_above_the_history_group() {
        let (mut w, _ctx) = window();
        w.query = "e".into();
        w.rebuild_vis();
        assert_eq!(w.vis.first(), Some(&Vis::Head(true)));
        assert!(w.vis.contains(&Vis::Head(false)));
        w.query = "zzzz-no-such".into();
        w.rebuild_vis();
        assert!(w.vis.is_empty());
        // The folder name is searched too, and every word must match.
        w.query = "work install".into();
        w.rebuild_vis();
        assert_eq!(w.order.len(), 1);
    }

    #[test]
    fn keys_copy_the_selected_row_and_number_keys_pick_rows() {
        let (mut w, ctx) = window();
        let key = |k: Key, m: Modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers: m };
        let run = |w: &mut Window, ev: egui::Event| {
            let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(SIZE.0, SIZE.1))), ..Default::default() };
            input.events.push(ev);
            let mut out = ctx.run_ui(input, |ui| w.draw(ui));
            out.textures_delta.clear();
        };
        run(&mut w, key(Key::ArrowDown, Modifiers::NONE));
        run(&mut w, key(Key::Enter, Modifiers::NONE));
        let Ref::Hist(second) = w.order[1] else { panic!() };
        assert_eq!(w.sent.pop(), Some(format!("copy h{second}")));
        run(&mut w, key(Key::Enter, Modifiers::SHIFT));
        assert_eq!(w.sent.pop(), Some(format!("copy h{second} plain")));
        let Ref::Hist(third) = w.order[2] else { panic!() };
        run(&mut w, key(Key::Num3, Modifiers::CTRL));
        assert_eq!(w.sent.pop(), Some(format!("copy h{third}")));
        // A Cyrillic layout reports a different logical key but the same physical one.
        run(&mut w, egui::Event::Key { key: Key::Q, physical_key: Some(Key::S), pressed: true, repeat: false, modifiers: Modifiers::CTRL });
        assert!(matches!(w.dialog, Some(Dialog::Save { .. })));
    }

    // ───────────── every other button ─────────────

    type Snap = Vec<(&'static str, String)>;

    fn snap(w: &Window) -> Snap {
        vec![
            ("view", format!("{:?}", w.view)),
            ("tab", format!("{:?}", w.tab)),
            ("folder", format!("{:?}", w.folder)),
            ("dialog", format!("{:?}", w.dialog)),
            ("sent", format!("{:?}", w.sent)),
            ("max_items", w.cfg.max_items.to_string()),
            ("max_age", w.cfg.max_age_days.to_string()),
            ("images", w.cfg.record_images.to_string()),
            ("updates", w.cfg.check_updates.to_string()),
            ("autostart", w.autostart.to_string()),
            ("theme", format!("{:?}", w.cfg.theme)),
            ("lang", format!("{:?}", w.lang)),
            ("language", format!("{:?}", w.cfg.language)),
            ("first_run", w.first_run.to_string()),
            ("first_run_done", w.cfg.first_run_done.to_string()),
            ("recording", w.recording.to_string()),
            ("paused", w.cfg.paused_until.to_string()),
            ("hotkey", w.cfg.hotkey.clone()),
            ("hk_msg", format!("{:?}", w.hk_msg)),
            ("query", w.query.clone()),
        ]
    }

    fn changed(a: &Snap, b: &Snap) -> Vec<&'static str> {
        a.iter().zip(b).filter(|(x, y)| x.1 != y.1).map(|(x, _)| x.0).collect()
    }

    /// Clicks the first control of this name, or the one for which `pick` holds; returns what changed.
    fn press(w: &mut Window, ctx: &egui::Context, name: &str) -> Vec<&'static str> {
        // A dialog needs a couple of frames to find its size and place.
        for _ in 0..3 {
            frame(w, ctx, None, false);
        }
        let rect = *widgets::hits(name).first().unwrap_or_else(|| panic!("no control {name:?} on screen"));
        let before = snap(w);
        click(w, ctx, rect.center());
        changed(&before, &snap(w))
    }

    /// Settings: scrolls until the control is on screen.
    fn reveal(w: &mut Window, ctx: &egui::Context, name: &str) {
        for _ in 0..4 {
            frame(w, ctx, None, false);
            let r = *widgets::hits(name).first().unwrap_or_else(|| panic!("no control {name:?} on screen"));
            if r.center().y > 80.0 && r.center().y < 500.0 {
                return;
            }
            w.scroll_y = Some((w.scroll_y.unwrap_or(0.0) + r.center().y - 250.0).max(0.0));
            frame(w, ctx, None, false);
        }
    }

    fn settings() -> (Window, egui::Context) {
        let (mut w, ctx) = window();
        w.view = View::Settings;
        (w, ctx)
    }

    #[test]
    fn top_bar_buttons_each_do_their_own_thing() {
        let (mut w, ctx) = window();
        let t = w.s();
        assert_eq!(press(&mut w, &ctx, &format!("icon:{}", t.tip_pause)), ["sent", "paused"]);
        assert_eq!(w.sent, ["pause inf"]);
        assert_eq!(press(&mut w, &ctx, &format!("icon:{}", t.tip_resume)), ["sent", "paused"]);
        assert_eq!(w.sent, ["pause inf", "resume"]);
        assert_eq!(press(&mut w, &ctx, "tab:saved"), ["tab"]);
        assert_eq!(press(&mut w, &ctx, "tab:history"), ["tab"]);
        assert_eq!(press(&mut w, &ctx, &format!("icon:{}", t.tip_settings)), ["view"]);
        assert_eq!(w.view, View::Settings);
        assert_eq!(press(&mut w, &ctx, &format!("icon:{}", t.tip_back)), ["view"]);
        // The paused banner and the empty state both resume, and only that.
        w.cfg.paused_until = config::PAUSE_FOREVER;
        w.sent.clear();
        assert_eq!(press(&mut w, &ctx, "band-resume"), ["sent", "paused"]);
        assert_eq!(w.sent, ["resume"]);
    }

    #[test]
    fn the_first_run_card_buttons_and_switch() {
        let t = |w: &Window| w.s();
        let (mut w, ctx) = window();
        w.first_run = true;
        let got = t(&w).got_it;
        assert_eq!(press(&mut w, &ctx, &format!("btn:{got}")), ["first_run", "first_run_done"]);
        let (mut w, ctx) = window();
        w.first_run = true;
        let change = t(&w).change_shortcut;
        assert_eq!(press(&mut w, &ctx, &format!("btn:{change}")), ["view", "first_run", "first_run_done"]);
        let (mut w, ctx) = window();
        w.first_run = true;
        assert_eq!(press(&mut w, &ctx, "switch:first-run"), ["autostart"]);
        assert!(w.first_run, "the switch alone does not dismiss the card");
    }

    fn folder_rect(w: &mut Window, ctx: &egui::Context, id: u64) -> Rect {
        frame(w, ctx, None, false);
        widgets::hits(&format!("folder:{id}"))[0]
    }

    #[test]
    fn folder_buttons_act_on_their_own_folder() {
        let (mut w, ctx) = window();
        w.tab = Tab::Saved;
        w.rebuild_vis();
        let ids: Vec<u64> = w.store.folders.iter().map(|f| f.id).collect();
        assert!(ids.len() >= 3);
        let t = w.s();
        for &id in &ids[1..3] {
            for (icon, want) in [(t.row_rename, "RenameFolder"), (t.row_delete, "DeleteFolder")] {
                let row = folder_rect(&mut w, &ctx, id);
                // Hover the row so its buttons appear, then click the one that sits inside this row.
                frame(&mut w, &ctx, Some(row.center()), false);
                frame(&mut w, &ctx, Some(row.center()), false);
                let btn = widgets::hits(&format!("icon:{icon}")).into_iter().find(|r| row.contains(r.center())).unwrap_or_else(|| panic!("{icon} not shown in folder {id}"));
                let before = snap(&w);
                click(&mut w, &ctx, btn.center());
                assert_eq!(changed(&before, &snap(&w)), ["dialog"], "{icon} in folder {id}");
                let d = format!("{:?}", w.dialog);
                assert!(d.contains(want) && d.contains(&format!("id: {id}")), "{d}");
                // Cancel closes it and nothing else happens.
                let cancel = format!("btn:{}", t.cancel);
                assert_eq!(press(&mut w, &ctx, &cancel), ["dialog"]);
                assert!(w.dialog.is_none() && w.sent.is_empty());
            }
        }
        // Confirming the deletion sends exactly that folder.
        let row = folder_rect(&mut w, &ctx, ids[2]);
        frame(&mut w, &ctx, Some(row.center()), false);
        frame(&mut w, &ctx, Some(row.center()), false);
        let del = widgets::hits(&format!("icon:{}", t.row_delete)).into_iter().find(|r| row.contains(r.center())).unwrap();
        click(&mut w, &ctx, del.center());
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.delete_btn)), ["folder_delete"].map(|_| "dialog").to_vec().into_iter().chain(["sent"]).collect::<Vec<_>>());
        assert_eq!(w.sent, [format!("folder_delete {}", ids[2])]);
        // "All" and a folder open their list; New folder opens its dialog.
        w.sent.clear();
        let row = folder_rect(&mut w, &ctx, ids[1]);
        click(&mut w, &ctx, pos2(row.left() + 30.0, row.center().y));
        assert_eq!(w.folder, Some(ids[1]));
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.new_folder)), ["dialog"]);
        assert!(matches!(w.dialog, Some(Dialog::NewFolder { .. })));
    }

    #[test]
    fn dialog_confirm_and_cancel_buttons() {
        let (mut w, ctx) = window();
        let t = w.s();
        let hid = w.store.items.iter().find(|e| e.kind == Kind::Text).unwrap().id;
        let f2 = w.store.folders[1].id;
        // Save: pick the second folder, then confirm.
        w.dialog = Some(Dialog::Save { hid, folder: w.store.folders[0].id, name: String::new(), new_folder: String::new() });
        assert_eq!(press(&mut w, &ctx, &format!("pick:{f2}")), ["dialog"]);
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.save_btn)), ["dialog", "sent"]);
        assert_eq!(w.sent, [format!("save {hid} {f2} ")]);
        // Cancel sends nothing.
        w.sent.clear();
        w.dialog = Some(Dialog::Move { id: w.store.saved[0].id, folder: f2 });
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.cancel)), ["dialog"]);
        assert!(w.sent.is_empty());
        let sid = w.store.saved[0].id;
        w.dialog = Some(Dialog::Move { id: sid, folder: f2 });
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.move_btn)), ["dialog", "sent"]);
        assert_eq!(w.sent, [format!("move {sid} {f2}")]);
        w.sent.clear();
        w.dialog = Some(Dialog::DeleteSaved { id: sid });
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.delete_btn)), ["dialog", "sent"]);
        assert_eq!(w.sent, [format!("delete s{sid}")]);
        w.sent.clear();
        w.dialog = Some(Dialog::Clear { n: 3 });
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.clear_btn)), ["dialog", "sent"]);
        assert_eq!(w.sent, ["clear_history"]);
        w.sent.clear();
        w.dialog = Some(Dialog::Limit { n: 3, max_items: 50, max_age: 7 });
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.apply_btn)), ["dialog", "max_items", "max_age"]);
        assert_eq!((w.cfg.max_items, w.cfg.max_age_days), (50, 7));
        w.dialog = Some(Dialog::Limit { n: 3, max_items: 500, max_age: 0 });
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.cancel)), ["dialog"]);
        assert_eq!(w.cfg.max_items, 50);
    }

    /// Opens a dropdown on the Settings page and picks the `index`-th option.
    fn pick_option(w: &mut Window, ctx: &egui::Context, id: &str, index: usize) -> Vec<&'static str> {
        reveal(w, ctx, &format!("combo:{id}"));
        let before = snap(w);
        let r = widgets::hits(&format!("combo:{id}"))[0];
        click(w, ctx, r.center());
        frame(w, ctx, None, false);
        frame(w, ctx, None, false);
        let o = *widgets::hits(&format!("opt:{id}:{index}")).first().unwrap_or_else(|| panic!("option {index} of {id} not shown"));
        click(w, ctx, o.center());
        frame(w, ctx, None, false);
        changed(&before, &snap(w))
    }

    #[test]
    fn settings_dropdowns_change_only_their_own_setting() {
        let (mut w, ctx) = settings();
        assert_eq!(pick_option(&mut w, &ctx, "language", 1), ["lang", "language"]);
        assert_ne!(w.lang, Lang::En);
        let (mut w, ctx) = settings();
        let other = if w.cfg.theme == theme::ThemeMode::Light { 1 } else { 2 };
        assert_eq!(pick_option(&mut w, &ctx, "theme", other), ["theme"]);
        let (mut w, ctx) = settings();
        assert_eq!(pick_option(&mut w, &ctx, "max-items", 4), ["max_items"]);
        assert_eq!(w.cfg.max_items, 1000);
        assert_eq!(pick_option(&mut w, &ctx, "max-age", 4), ["max_age"]);
        assert_eq!(w.cfg.max_age_days, 90);
        // A limit below what is stored asks first and changes nothing until it is confirmed.
        let (mut w, ctx) = settings();
        for i in 0..60 {
            w.store.add(daemon::now_ms() + i, store::NewItem { kind: Kind::Text, text: format!("extra {i}"), ..Default::default() }, 1000, 0).unwrap();
        }
        w.rebuild_rows();
        w.rebuild_vis();
        assert_eq!(pick_option(&mut w, &ctx, "max-items", 0), ["dialog"]);
        assert_eq!(w.cfg.max_items, 200);
        let apply = format!("btn:{}", w.s().apply_btn);
        assert_eq!(press(&mut w, &ctx, &apply), ["dialog", "max_items"]);
        assert_eq!(w.cfg.max_items, 50);
    }

    #[test]
    fn settings_switches_and_buttons_each_do_their_own_thing() {
        let (mut w, ctx) = settings();
        let t = w.s();
        let u = nimvoro::strings(w.lang);
        reveal(&mut w, &ctx, &format!("switch:{}", t.record_images));
        assert_eq!(press(&mut w, &ctx, &format!("switch:{}", t.record_images)), ["images"]);
        assert!(!w.cfg.record_images);
        reveal(&mut w, &ctx, &format!("switch:{}", u.check_on_start));
        assert_eq!(press(&mut w, &ctx, &format!("switch:{}", u.check_on_start)), ["updates"]);
        let auto = if cfg!(windows) { t.autostart } else { t.autostart_os };
        reveal(&mut w, &ctx, &format!("switch:{auto}"));
        assert_eq!(press(&mut w, &ctx, &format!("switch:{auto}")), ["autostart"]);
        reveal(&mut w, &ctx, &format!("btn:{}", t.clear_history));
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.clear_history)), ["dialog"]);
        assert!(matches!(w.dialog, Some(Dialog::Clear { .. })));
        w.dialog = None;
        reveal(&mut w, &ctx, &format!("btn:{}", u.check_now));
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", u.check_now)), ["sent"]);
        assert_eq!(w.sent, ["update_check"]);
    }

    #[test]
    fn shortcut_change_cancel_and_reset() {
        let (mut w, ctx) = settings();
        let t = w.s();
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.hotkey_change)), ["sent", "recording"]);
        assert_eq!(w.sent, ["record_on"]);
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.cancel)), ["sent", "recording"]);
        assert_eq!(w.sent, ["record_on", "record_off"]);
        assert!(!w.recording);
        // Reset only exists when the shortcut is not the default.
        assert!(widgets::hits(&format!("btn:{}", t.hotkey_reset)).is_empty());
        w.cfg.hotkey = "Ctrl+Alt+K".into();
        w.sent.clear();
        assert_eq!(press(&mut w, &ctx, &format!("btn:{}", t.hotkey_reset)), ["sent", "hk_msg"]);
        assert_eq!(w.sent, ["hotkey Win+V"]);
    }
}
