//! The data: the history (`history.dat`), the saved items and folders (`saved.dat`, a separate file so that a
//! history clean-up can never touch it) and the blobs (`blobs/<key>`: long texts, HTML, PNG, thumbnails).
//!
//! Every file is protected with [`crate::crypt`] and written atomically. A broken or unreadable index file is moved
//! aside, never overwritten. A saved item owns its own copy of the blobs. Only the daemon writes; the window opens
//! the same files read-only.

use crate::config::{create_private_dir, keep_aside, write_atomic};
use crate::crypt;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Schema version of both index files. Older files are upgraded on load, newer ones are set aside.
pub const VERSION: u32 = 1;
/// How much of a text is kept in the index (and searched); the rest lives in a blob.
pub const TEXT_PREVIEW: usize = 16 * 1024;
pub const MAX_TEXT: usize = 5 << 20;
pub const MAX_HTML: usize = 1 << 20;
pub const MAX_PIXELS: u64 = 64_000_000;
pub const MAX_PNG: usize = 32 << 20;
/// All images of the history together; the oldest go first.
pub const MAX_IMAGES_TOTAL: u64 = 500 << 20;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Text,
    Image,
    Files,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    /// When it was copied (ms since the epoch); copying it again moves it to the top with a new time.
    pub at: i64,
    pub hash: u64,
    /// Bytes: the text in UTF-8, the PNG, or 0 for files.
    pub size: u64,
    /// The first 16 KB of a text.
    pub text: String,
    /// The whole text is in the `txt` blob.
    pub long: bool,
    /// An `html` blob holds the `HTML Format` bytes.
    pub html: bool,
    pub w: u32,
    pub h: u32,
    pub thumb: bool,
    pub files: Vec<String>,
    /// Saved items only: the name the user gave, and the folder id.
    pub name: String,
    pub folder: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: u64,
    pub name: String,
}

/// An id that tells the history from the saved items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ref {
    Hist(u64),
    Saved(u64),
}

impl Ref {
    pub fn parse(s: &str) -> Option<Ref> {
        let (head, num) = s.split_at_checked(1)?;
        let n = num.parse().ok()?;
        match head {
            "h" => Some(Ref::Hist(n)),
            "s" => Some(Ref::Saved(n)),
            _ => None,
        }
    }
    fn key(self, ext: &str) -> String {
        match self {
            Ref::Hist(n) => format!("h{n}.{ext}"),
            Ref::Saved(n) => format!("s{n}.{ext}"),
        }
    }
}

impl std::fmt::Display for Ref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ref::Hist(n) => write!(f, "h{n}"),
            Ref::Saved(n) => write!(f, "s{n}"),
        }
    }
}

const EXTS: [&str; 4] = ["txt", "html", "png", "thumb"];

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct HistoryFile {
    v: u32,
    next: u64,
    items: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct SavedFile {
    v: u32,
    next: u64,
    next_folder: u64,
    folders: Vec<Folder>,
    items: Vec<Entry>,
}

/// Something worth telling the user about the files.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadNote {
    /// The file could not be read and was set aside under this name.
    Corrupt(String),
    /// The file comes from a newer Copyra and was set aside under this name.
    Newer(String),
    /// The file exists but could not be read (locked, access denied). Nothing is written to it in this run.
    Unreadable(String),
}

/// What the clipboard held, ready to be stored.
#[derive(Default, Clone)]
pub struct NewItem {
    pub kind: Kind,
    pub text: String,
    pub html: Option<Vec<u8>>,
    pub png: Option<Vec<u8>>,
    pub thumb: Option<Vec<u8>>,
    pub w: u32,
    pub h: u32,
    pub files: Vec<String>,
}

/// What goes back to the clipboard.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Payload {
    pub kind: Kind,
    pub text: String,
    pub html: Option<Vec<u8>>,
    pub png: Option<Vec<u8>>,
    pub files: Vec<String>,
}

fn fnv(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= *b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

impl NewItem {
    /// A content hash that is stable across runs and Rust versions (the same bytes give the same number).
    pub fn hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        fnv(&mut h, &[self.kind as u8]);
        match self.kind {
            Kind::Text => {
                fnv(&mut h, self.text.as_bytes());
                if let Some(html) = &self.html {
                    fnv(&mut h, &[0xff]);
                    fnv(&mut h, html);
                }
            }
            Kind::Image => fnv(&mut h, self.png.as_deref().unwrap_or_default()),
            Kind::Files => {
                for f in &self.files {
                    fnv(&mut h, f.as_bytes());
                    fnv(&mut h, &[0]);
                }
            }
        }
        h
    }
}

pub struct Store {
    pub dir: PathBuf,
    /// Newest first.
    pub items: Vec<Entry>,
    next: u64,
    pub saved: Vec<Entry>,
    pub folders: Vec<Folder>,
    next_saved: u64,
    next_folder: u64,
    pub notes: Vec<LoadNote>,
    /// An index could not be read: changing it would overwrite data that is only unreadable for now.
    locked_history: bool,
    locked_saved: bool,
}

/// `Ok(None)`: there is no such file. `Err`: it exists but cannot be read, even after a few tries.
fn read_file(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    for attempt in 0..5 {
        match std::fs::read(path) {
            Ok(b) => return Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) if attempt < 4 => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => {}
        }
    }
    Err(())
}

/// `Ok(None)`: missing, broken or newer (a note says which). `Err`: unreadable for now.
fn read_index<T: for<'a> Deserialize<'a>>(path: &Path, write: bool, notes: &mut Vec<LoadNote>, version_of: fn(&T) -> u32) -> Result<Option<T>, ()> {
    let name = || path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let bytes = match read_file(path) {
        Ok(Some(b)) => b,
        Ok(None) => return Ok(None),
        Err(()) => {
            notes.push(LoadNote::Unreadable(name()));
            return Err(());
        }
    };
    let parsed = crypt::unprotect(&bytes).and_then(|plain| serde_json::from_slice::<T>(&plain).ok());
    match parsed {
        Some(t) if version_of(&t) <= VERSION => Ok(Some(t)),
        Some(_) => {
            let n = if write { keep_aside(path).unwrap_or_else(name) } else { name() };
            notes.push(LoadNote::Newer(n));
            Ok(None)
        }
        None => {
            let n = if write { keep_aside(path).unwrap_or_else(name) } else { name() };
            notes.push(LoadNote::Corrupt(n));
            Ok(None)
        }
    }
}

impl Store {
    pub fn empty(dir: &Path) -> Store {
        Store { dir: dir.to_path_buf(), items: Vec::new(), next: 1, saved: Vec::new(), folders: Vec::new(), next_saved: 1, next_folder: 1, notes: Vec::new(), locked_history: false, locked_saved: false }
    }

    /// Reads both files. `write = true` is the daemon: broken files are set aside and orphan blobs removed.
    /// The window passes `false` and changes nothing on disk.
    pub fn load(dir: &Path, write: bool) -> Store {
        let mut s = Store::empty(dir);
        let mut notes = Vec::new();
        match read_index::<HistoryFile>(&dir.join("history.dat"), write, &mut notes, |f| f.v) {
            Ok(Some(mut h)) => {
                if h.v < 1 {
                    // Version 0 had no content hash.
                    for e in &mut h.items {
                        if e.hash == 0 {
                            e.hash = NewItem { kind: e.kind, text: e.text.clone(), files: e.files.clone(), ..Default::default() }.hash();
                        }
                    }
                }
                s.next = h.next.max(h.items.iter().map(|e| e.id + 1).max().unwrap_or(1)).max(1);
                s.items = h.items;
            }
            Ok(None) => {}
            Err(()) => s.locked_history = true,
        }
        match read_index::<SavedFile>(&dir.join("saved.dat"), write, &mut notes, |f| f.v) {
            Ok(Some(f)) => {
                s.next_saved = f.next.max(f.items.iter().map(|e| e.id + 1).max().unwrap_or(1)).max(1);
                s.next_folder = f.next_folder.max(f.folders.iter().map(|e| e.id + 1).max().unwrap_or(1)).max(1);
                s.folders = f.folders;
                s.saved = f.items;
            }
            Ok(None) => {}
            Err(()) => s.locked_saved = true,
        }
        // New ids start above every blob on disk: blobs of a file that was set aside (or lost) are never overwritten.
        s.next_above_blobs();
        if write && notes.is_empty() && !s.has_aside_files() {
            s.remove_orphans();
        }
        s.notes = notes;
        s
    }

    fn next_above_blobs(&mut self) {
        let Ok(rd) = std::fs::read_dir(self.blobs()) else { return };
        for f in rd.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            let mut chars = name.chars();
            let Some(kind) = chars.next() else { continue };
            let digits: String = chars.take_while(char::is_ascii_digit).collect();
            let Ok(id) = digits.parse::<u64>() else { continue };
            match kind {
                'h' => self.next = self.next.max(id + 1),
                's' => self.next_saved = self.next_saved.max(id + 1),
                _ => {}
            }
        }
    }

    /// A damaged or newer index was set aside earlier: its blobs may still be wanted, so none is deleted.
    fn has_aside_files(&self) -> bool {
        std::fs::read_dir(&self.dir).is_ok_and(|rd| rd.flatten().any(|f| {
            let n = f.file_name().to_string_lossy().to_string();
            n.starts_with("history.dat.bad-") || n.starts_with("saved.dat.bad-")
        }))
    }

    fn put_index<T: Serialize>(&self, name: &str, value: &T) -> bool {
        if (name == "history.dat" && self.locked_history) || (name == "saved.dat" && self.locked_saved) {
            return false;
        }
        let Ok(json) = serde_json::to_vec(value) else { return false };
        let Some(bytes) = crypt::protect(&json) else { return false };
        write_atomic(&self.dir.join(name), &bytes).is_ok()
    }

    pub fn save_history(&self) -> bool {
        self.put_index("history.dat", &HistoryFile { v: VERSION, next: self.next, items: self.items.clone() })
    }

    pub fn save_saved(&self) -> bool {
        self.put_index("saved.dat", &SavedFile { v: VERSION, next: self.next_saved, next_folder: self.next_folder, folders: self.folders.clone(), items: self.saved.clone() })
    }

    // ───────────── blobs ─────────────

    fn blobs(&self) -> PathBuf {
        self.dir.join("blobs")
    }

    fn write_blob(&self, key: &str, bytes: &[u8]) -> bool {
        let Some(enc) = crypt::protect(bytes) else { return false };
        let _ = create_private_dir(&self.blobs());
        write_atomic(&self.blobs().join(key), &enc).is_ok()
    }

    pub fn read_blob(&self, r: Ref, ext: &str) -> Option<Vec<u8>> {
        crypt::unprotect(&std::fs::read(self.blobs().join(r.key(ext))).ok()?)
    }

    fn remove_blobs(&self, r: Ref) {
        for ext in EXTS {
            let _ = std::fs::remove_file(self.blobs().join(r.key(ext)));
        }
    }

    /// Deletes blobs no entry points at. Called only after both index files were read without a problem.
    fn remove_orphans(&self) {
        let mut keep: HashSet<String> = HashSet::new();
        for (list, mk) in [(&self.items, Ref::Hist as fn(u64) -> Ref), (&self.saved, Ref::Saved as fn(u64) -> Ref)] {
            for e in list {
                for ext in EXTS {
                    keep.insert(mk(e.id).key(ext));
                }
            }
        }
        let Ok(rd) = std::fs::read_dir(self.blobs()) else { return };
        for f in rd.flatten() {
            if !keep.contains(f.file_name().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    // ───────────── history ─────────────

    pub fn find(&self, r: Ref) -> Option<&Entry> {
        match r {
            Ref::Hist(id) => self.items.iter().find(|e| e.id == id),
            Ref::Saved(id) => self.saved.iter().find(|e| e.id == id),
        }
    }

    /// Stores a new copy, or moves the same content to the top. Returns its id. Clean-up runs afterwards.
    pub fn add(&mut self, now: i64, n: NewItem, max_items: usize, max_age_days: u32) -> Option<u64> {
        let hash = n.hash();
        if let Some(pos) = self.items.iter().position(|e| e.hash == hash && e.kind == n.kind) {
            let mut e = self.items.remove(pos);
            let old_at = e.at;
            e.at = now;
            let id = e.id;
            self.items.insert(0, e);
            if !self.save_history() {
                let mut e = self.items.remove(0);
                e.at = old_at;
                self.items.insert(pos, e);
                return None;
            }
            return Some(id);
        }
        let id = self.next;
        let r = Ref::Hist(id);
        if self.locked_history {
            return None;
        }
        let mut e = Entry { id, kind: n.kind, at: now, hash, ..Default::default() };
        let mut ok = true;
        match n.kind {
            Kind::Text => {
                e.size = n.text.len() as u64;
                e.text = truncate_chars(&n.text, TEXT_PREVIEW).to_string();
                if e.text.len() < n.text.len() {
                    e.long = self.write_blob(&r.key("txt"), n.text.as_bytes());
                    ok = e.long;
                }
                if ok {
                    if let Some(h) = &n.html {
                        e.html = self.write_blob(&r.key("html"), h);
                    }
                }
            }
            Kind::Image => match n.png.as_deref() {
                Some(png) => {
                    e.size = png.len() as u64;
                    (e.w, e.h) = (n.w, n.h);
                    ok = self.write_blob(&r.key("png"), png);
                }
                None => ok = false,
            },
            Kind::Files => e.files = n.files.clone(),
        }
        if ok {
            if let Some(t) = &n.thumb {
                e.thumb = self.write_blob(&r.key("thumb"), t);
            }
        }
        if !ok {
            self.remove_blobs(r);
            return None;
        }
        self.items.insert(0, e);
        self.next += 1;
        let gone = self.would_remove(now, max_items, max_age_days);
        let before: Vec<Entry> = if gone.is_empty() { Vec::new() } else { self.items[1..].to_vec() };
        self.items.retain(|e| !gone.contains(&e.id));
        if !self.save_history() {
            if gone.is_empty() {
                self.items.remove(0);
            } else {
                self.items = before;
            }
            self.next -= 1;
            self.remove_blobs(r);
            return None;
        }
        // The index without them is on disk: only now may their blobs go.
        for g in &gone {
            self.remove_blobs(Ref::Hist(*g));
        }
        Some(id)
    }

    /// Moves a history item to the top (it was copied back).
    pub fn touch(&mut self, id: u64, now: i64) -> bool {
        let Some(pos) = self.items.iter().position(|e| e.id == id) else { return false };
        let mut e = self.items.remove(pos);
        let old_at = e.at;
        e.at = now;
        self.items.insert(0, e);
        if !self.save_history() {
            let mut e = self.items.remove(0);
            e.at = old_at;
            self.items.insert(pos, e);
            return false;
        }
        true
    }

    pub fn delete_history(&mut self, id: u64) -> bool {
        let Some(pos) = self.items.iter().position(|e| e.id == id) else { return false };
        let e = self.items.remove(pos);
        if !self.save_history() {
            self.items.insert(pos, e);
            return false;
        }
        self.remove_blobs(Ref::Hist(id));
        true
    }

    /// Which ids a clean-up with these limits would remove (the images over the total budget included).
    pub fn would_remove(&self, now: i64, max_items: usize, max_age_days: u32) -> Vec<u64> {
        let mut gone: Vec<u64> = Vec::new();
        let cutoff = (max_age_days > 0).then(|| now - max_age_days as i64 * 86_400_000);
        for (i, e) in self.items.iter().enumerate() {
            if i >= max_items || cutoff.is_some_and(|c| e.at < c) {
                gone.push(e.id);
            }
        }
        let mut total: u64 = self.items.iter().filter(|e| e.kind == Kind::Image && !gone.contains(&e.id)).map(|e| e.size).sum();
        for e in self.items.iter().rev().filter(|e| e.kind == Kind::Image) {
            if total <= MAX_IMAGES_TOTAL {
                break;
            }
            if !gone.contains(&e.id) {
                gone.push(e.id);
                total -= e.size;
            }
        }
        gone
    }

    /// Removes what the limits no longer allow. Saved items are never touched. Returns the removed ids (none when the
    /// index could not be written: then nothing was removed).
    pub fn cleanup(&mut self, now: i64, max_items: usize, max_age_days: u32) -> Vec<u64> {
        let gone = self.would_remove(now, max_items, max_age_days);
        if gone.is_empty() {
            return gone;
        }
        let before = self.items.clone();
        self.items.retain(|e| !gone.contains(&e.id));
        if !self.save_history() {
            self.items = before;
            return Vec::new();
        }
        for id in &gone {
            self.remove_blobs(Ref::Hist(*id));
        }
        gone
    }

    pub fn clear_history(&mut self) -> bool {
        let before = std::mem::take(&mut self.items);
        if !self.save_history() {
            self.items = before;
            return false;
        }
        for e in &before {
            self.remove_blobs(Ref::Hist(e.id));
        }
        true
    }

    /// Disk used by the blobs and the two index files, in bytes.
    pub fn bytes_used(&self) -> u64 {
        let mut n: u64 = ["history.dat", "saved.dat"].iter().filter_map(|f| std::fs::metadata(self.dir.join(f)).ok()).map(|m| m.len()).sum();
        if let Ok(rd) = std::fs::read_dir(self.blobs()) {
            n += rd.flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum::<u64>();
        }
        n
    }

    // ───────────── what goes back to the clipboard ─────────────

    pub fn payload(&self, r: Ref) -> Option<Payload> {
        let e = self.find(r)?;
        let mut p = Payload { kind: e.kind, ..Default::default() };
        match e.kind {
            Kind::Text => {
                p.text = if e.long { String::from_utf8(self.read_blob(r, "txt")?).ok()? } else { e.text.clone() };
                if e.html {
                    p.html = self.read_blob(r, "html");
                }
            }
            Kind::Image => p.png = Some(self.read_blob(r, "png")?),
            Kind::Files => p.files = e.files.clone(),
        }
        Some(p)
    }

    // ───────────── saved items and folders ─────────────

    pub fn folder_new(&mut self, name: &str) -> Option<u64> {
        let id = self.next_folder;
        self.next_folder += 1;
        self.folders.push(Folder { id, name: clean_name(name) });
        if !self.save_saved() {
            self.folders.pop();
            self.next_folder -= 1;
            return None;
        }
        Some(id)
    }

    pub fn folder_rename(&mut self, id: u64, name: &str) -> bool {
        let Some(f) = self.folders.iter_mut().find(|f| f.id == id) else { return false };
        let old = std::mem::replace(&mut f.name, clean_name(name));
        if !self.save_saved() {
            if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
                f.name = old;
            }
            return false;
        }
        true
    }

    /// Deletes a folder and everything in it. Returns how many items went (`None`: no such folder, or the index could
    /// not be written and nothing changed).
    pub fn folder_delete(&mut self, id: u64) -> Option<usize> {
        let pos = self.folders.iter().position(|f| f.id == id)?;
        let (folders, saved) = (self.folders.clone(), self.saved.clone());
        self.folders.remove(pos);
        let gone: Vec<u64> = self.saved.iter().filter(|e| e.folder == id).map(|e| e.id).collect();
        self.saved.retain(|e| e.folder != id);
        if !self.save_saved() {
            (self.folders, self.saved) = (folders, saved);
            return None;
        }
        for sid in &gone {
            self.remove_blobs(Ref::Saved(*sid));
        }
        Some(gone.len())
    }

    /// Copies a history item (with its own copy of the blobs) into a folder. The original stays in the history.
    pub fn save_item(&mut self, hist_id: u64, folder: u64, name: &str) -> Option<u64> {
        if !self.folders.iter().any(|f| f.id == folder) {
            return None;
        }
        if self.locked_saved {
            return None;
        }
        let src = self.items.iter().find(|e| e.id == hist_id)?.clone();
        let id = self.next_saved;
        let (from, to) = (Ref::Hist(hist_id), Ref::Saved(id));
        for ext in EXTS {
            let p = self.blobs().join(from.key(ext));
            if p.exists() && std::fs::copy(&p, self.blobs().join(to.key(ext))).is_err() {
                self.remove_blobs(to);
                return None;
            }
        }
        self.next_saved += 1;
        self.saved.insert(0, Entry { id, folder, name: clean_name(name), ..src });
        if !self.save_saved() {
            self.saved.remove(0);
            self.next_saved -= 1;
            self.remove_blobs(to);
            return None;
        }
        Some(id)
    }

    pub fn saved_rename(&mut self, id: u64, name: &str) -> bool {
        let Some(e) = self.saved.iter_mut().find(|e| e.id == id) else { return false };
        let old = std::mem::replace(&mut e.name, clean_name(name));
        if !self.save_saved() {
            if let Some(e) = self.saved.iter_mut().find(|e| e.id == id) {
                e.name = old;
            }
            return false;
        }
        true
    }

    pub fn saved_move(&mut self, id: u64, folder: u64) -> bool {
        if !self.folders.iter().any(|f| f.id == folder) {
            return false;
        }
        let Some(e) = self.saved.iter_mut().find(|e| e.id == id) else { return false };
        let old = std::mem::replace(&mut e.folder, folder);
        if !self.save_saved() {
            if let Some(e) = self.saved.iter_mut().find(|e| e.id == id) {
                e.folder = old;
            }
            return false;
        }
        true
    }

    pub fn saved_delete(&mut self, id: u64) -> bool {
        let Some(pos) = self.saved.iter().position(|e| e.id == id) else { return false };
        let e = self.saved.remove(pos);
        if !self.save_saved() {
            self.saved.insert(pos, e);
            return false;
        }
        self.remove_blobs(Ref::Saved(id));
        true
    }
}

/// One line, no control characters, at most 80 characters.
pub fn clean_name(s: &str) -> String {
    let one: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&one, 80).to_string()
}

/// The longest prefix of at most `max_bytes` that ends on a character boundary.
pub fn truncate_chars(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ───────────── search ─────────────

/// The words of a query, lowercased (also for Cyrillic). Every word must match.
pub fn query_words(q: &str) -> Vec<String> {
    q.split_whitespace().map(str::to_lowercase).collect()
}

/// The lowercase text a search looks at: the first 16 KB of a text, the file names, the name and the folder.
pub fn haystack(e: &Entry, folder: &str) -> String {
    let mut s = String::with_capacity(e.text.len() + 64);
    s.push_str(&e.name);
    s.push('\n');
    s.push_str(folder);
    s.push('\n');
    s.push_str(&e.text);
    for f in &e.files {
        s.push('\n');
        s.push_str(file_name(f));
    }
    s.to_lowercase()
}

pub fn matches(hay: &str, words: &[String]) -> bool {
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// The last part of a path, for either kind of separator.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).find(|p| !p.is_empty()).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("copyra-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn text(t: &str) -> NewItem {
        NewItem { kind: Kind::Text, text: t.into(), ..Default::default() }
    }

    fn image(tag: u8, size: usize) -> NewItem {
        NewItem { kind: Kind::Image, png: Some(vec![tag; size]), w: 10, h: 10, thumb: Some(vec![tag; 4]), ..Default::default() }
    }

    const DAY: i64 = 86_400_000;

    #[test]
    fn the_201st_copy_removes_the_oldest() {
        let dir = tmp("limit");
        let mut s = Store::empty(&dir);
        for i in 0..201 {
            s.add(1000 + i, text(&format!("item {i}")), 200, 0).unwrap();
        }
        assert_eq!(s.items.len(), 200);
        assert_eq!(s.items[0].text, "item 200");
        assert!(!s.items.iter().any(|e| e.text == "item 0"), "the oldest one is gone");
        assert!(s.items.iter().any(|e| e.text == "item 1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn age_and_count_work_together_and_saved_items_are_untouched() {
        let dir = tmp("age");
        let mut s = Store::empty(&dir);
        let now = 100 * DAY;
        for (i, days) in [40, 20, 5, 1].iter().enumerate() {
            s.add(now - days * DAY, text(&format!("t{i}")), 200, 0).unwrap();
        }
        let fid = s.folder_new("General").unwrap();
        let old = s.items.iter().find(|e| e.text == "t0").unwrap().id;
        let sid = s.save_item(old, fid, "keep me").unwrap();
        assert_eq!(s.would_remove(now, 200, 30).len(), 1);
        s.cleanup(now, 200, 30);
        assert!(!s.items.iter().any(|e| e.text == "t0"));
        s.cleanup(now, 2, 0);
        assert_eq!(s.items.len(), 2);
        s.clear_history();
        assert!(s.items.is_empty());
        let kept = s.saved.iter().find(|e| e.id == sid).unwrap();
        assert_eq!((kept.text.as_str(), kept.name.as_str()), ("t0", "keep me"));
        assert_eq!(s.payload(Ref::Saved(sid)).unwrap().text, "t0");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_duplicate_moves_to_the_top_with_a_new_time() {
        let dir = tmp("dup");
        let mut s = Store::empty(&dir);
        let a = s.add(10, text("same"), 200, 0).unwrap();
        s.add(20, text("other"), 200, 0).unwrap();
        assert_eq!(s.add(30, text("same"), 200, 0), Some(a));
        assert_eq!((s.items.len(), s.items[0].id, s.items[0].at), (2, a, 30));
        // The same text with other HTML is another item; an image with other bytes too.
        let rich = NewItem { html: Some(b"<b>same</b>".to_vec()), ..text("same") };
        assert_ne!(s.add(40, rich, 200, 0), Some(a));
        assert_ne!(s.add(50, image(1, 8), 200, 0), s.add(60, image(2, 8), 200, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn round_trip_through_the_files_with_long_text_html_and_images() {
        let dir = tmp("rt");
        let long = "x".repeat(TEXT_PREVIEW + 500) + "tail";
        {
            let mut s = Store::empty(&dir);
            s.add(1, NewItem { html: Some(b"Version:0.9\r\n<b>hi</b>".to_vec()), ..text("hi") }, 200, 0).unwrap();
            s.add(2, text(&long), 200, 0).unwrap();
            s.add(3, image(7, 100), 200, 0).unwrap();
            s.add(4, NewItem { kind: Kind::Files, files: vec!["C:\\a\\b.png".into(), "C:\\a\\c.txt".into()], ..Default::default() }, 200, 0).unwrap();
        }
        let s = Store::load(&dir, true);
        assert!(s.notes.is_empty());
        assert_eq!(s.items.len(), 4);
        let files = s.payload(Ref::Hist(4)).unwrap();
        assert_eq!(files.files, vec!["C:\\a\\b.png", "C:\\a\\c.txt"]);
        assert_eq!(s.payload(Ref::Hist(3)).unwrap().png.unwrap(), vec![7; 100]);
        assert_eq!(s.read_blob(Ref::Hist(3), "thumb").unwrap(), vec![7; 4]);
        let l = s.payload(Ref::Hist(2)).unwrap();
        assert_eq!((l.text.len(), s.find(Ref::Hist(2)).unwrap().text.len()), (long.len(), TEXT_PREVIEW));
        assert!(l.text.ends_with("tail"));
        assert_eq!(s.payload(Ref::Hist(1)).unwrap().html.unwrap(), b"Version:0.9\r\n<b>hi</b>");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_saved_item_keeps_its_own_blobs() {
        let dir = tmp("own");
        let mut s = Store::empty(&dir);
        let id = s.add(1, image(9, 50), 200, 0).unwrap();
        let f = s.folder_new("F").unwrap();
        let sid = s.save_item(id, f, "pic").unwrap();
        s.delete_history(id);
        assert_eq!(s.payload(Ref::Saved(sid)).unwrap().png.unwrap(), vec![9; 50]);
        assert!(s.read_blob(Ref::Hist(id), "png").is_none());
        // Folder delete takes its items and their blobs with it, and says how many.
        assert_eq!(s.folder_delete(f), Some(1));
        assert!(s.read_blob(Ref::Saved(sid), "png").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_images_share_a_total_budget_and_the_oldest_go_first() {
        let dir = tmp("budget");
        let mut s = Store::empty(&dir);
        for i in 0..3u64 {
            let mut e = Entry { id: i + 1, kind: Kind::Image, at: 100 - i as i64, size: MAX_IMAGES_TOTAL / 2 + 1, ..Default::default() };
            e.hash = i;
            s.items.push(e);
        }
        // Three images of just over half the budget: the newest fits, the older ones do not both.
        let gone = s.would_remove(100, 200, 0);
        assert_eq!(gone, vec![3, 2]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_finds_names_folders_files_and_cyrillic_with_all_words() {
        let e = Entry { text: "Встреча с Иваном завтра".into(), name: "Контакты".into(), ..Default::default() };
        let hay = haystack(&e, "Работа");
        for q in ["иван", "ВСТРЕЧА завтра", "контакты", "работа"] {
            assert!(matches(&hay, &query_words(q)), "{q}");
        }
        assert!(!matches(&hay, &query_words("иван послезавтра")));
        let f = Entry { kind: Kind::Files, files: vec!["C:\\Users\\me\\Report-2026.PDF".into()], ..Default::default() };
        assert!(matches(&haystack(&f, ""), &query_words("report pdf")));
        assert!(!matches(&haystack(&f, ""), &query_words("users")), "only the file name is searched, not the folders on the way");
        assert!(matches("anything", &query_words("   ")), "an empty query matches all");
    }

    #[test]
    fn a_broken_file_is_set_aside_and_blobs_stay() {
        let dir = tmp("broken");
        {
            let mut s = Store::empty(&dir);
            s.add(1, text(&"y".repeat(TEXT_PREVIEW + 1)), 200, 0).unwrap();
        }
        std::fs::write(dir.join("history.dat"), b"garbage").unwrap();
        let s = Store::load(&dir, true);
        assert!(matches!(s.notes.as_slice(), [LoadNote::Corrupt(n)] if n.starts_with("history.dat.bad-")));
        assert!(s.items.is_empty());
        assert!(!dir.join("history.dat").exists());
        assert!(dir.join("blobs").join("h1.txt").exists(), "blobs are not touched while an index was unreadable");
        // The window opens the files read-only: nothing is moved.
        std::fs::write(dir.join("saved.dat"), b"garbage").unwrap();
        let w = Store::load(&dir, false);
        assert_eq!(w.notes.len(), 1);
        assert!(dir.join("saved.dat").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn orphan_blobs_go_only_after_a_clean_read() {
        let dir = tmp("orphans");
        let mut s = Store::empty(&dir);
        let id = s.add(1, image(3, 20), 200, 0).unwrap();
        std::fs::write(dir.join("blobs").join("h99.png"), b"orphan").unwrap();
        let s = Store::load(&dir, true);
        assert!(!dir.join("blobs").join("h99.png").exists());
        assert!(s.read_blob(Ref::Hist(id), "png").is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn newer_files_are_set_aside_and_version_zero_is_upgraded() {
        let dir = tmp("ver");
        let s = Store::empty(&dir);
        let enc = |json: &str| crypt::protect(json.as_bytes()).unwrap();
        std::fs::write(dir.join("history.dat"), enc(r#"{"v":99,"next":1,"items":[]}"#)).unwrap();
        std::fs::write(dir.join("saved.dat"), enc(r#"{"folders":[{"id":4,"name":"Old"}],"items":[]}"#)).unwrap();
        let l = Store::load(&dir, true);
        assert!(matches!(l.notes.as_slice(), [LoadNote::Newer(n)] if n.starts_with("history.dat.bad-")));
        assert_eq!(l.folders[0].name, "Old");
        assert_eq!(l.folder_new_id_for_test(), 5, "ids continue after the highest one");
        std::fs::write(dir.join("history.dat"), enc(r#"{"items":[{"id":3,"text":"hello","at":5}]}"#)).unwrap();
        let l = Store::load(&dir, true);
        assert_ne!(l.items[0].hash, 0, "version 0 gets its hash");
        assert_eq!(l.items[0].hash, text("hello").hash());
        let _ = s;
        let _ = std::fs::remove_dir_all(dir);
    }

    impl Store {
        fn folder_new_id_for_test(&self) -> u64 {
            self.next_folder
        }
    }

    #[test]
    fn hashes_are_stable_and_names_are_cleaned() {
        assert_eq!(text("a").hash(), text("a").hash());
        assert_ne!(text("a").hash(), text("b").hash());
        assert_eq!(text("a").hash(), 590_647_783_936_702_426, "fixed value: FNV-1a over the kind byte and the text");
        assert_eq!(clean_name("  a\nb\t "), "a b");
        assert_eq!(clean_name(&"я".repeat(100)).chars().count() <= 80, true);
        assert_eq!(Ref::parse("h12"), Some(Ref::Hist(12)));
        assert_eq!(Ref::parse("s7").unwrap().to_string(), "s7");
        assert_eq!(Ref::parse("x1"), None);
        assert_eq!(Ref::parse("h"), None);
        assert_eq!(truncate_chars("ааа", 5), "аа");
    }

    #[test]
    fn an_unreadable_index_is_not_an_empty_one() {
        let dir = tmp("unreadable");
        let mut s = Store::empty(&dir);
        s.add(1, text(&"x".repeat(TEXT_PREVIEW + 1)), 200, 0).unwrap();
        s.folder_new("F").unwrap();
        let hid = s.items[0].id;
        s.save_item(hid, 1, "keep").unwrap();
        // Any read error that is not "not found" (here: the path is a folder) must not look like "no file".
        std::fs::remove_file(dir.join("history.dat")).unwrap();
        std::fs::create_dir(dir.join("history.dat")).unwrap();
        let mut l = Store::load(&dir, true);
        assert!(matches!(l.notes.as_slice(), [LoadNote::Unreadable(n)] if n == "history.dat"));
        assert!(dir.join("blobs").join("h1.txt").exists() && dir.join("blobs").join("s1.txt").exists(), "no orphan removal");
        assert_eq!(l.saved.len(), 1, "the other index is still usable");
        // Nothing may be written to the unreadable index: the change fails and is rolled back.
        assert!(l.add(2, text("new"), 200, 0).is_none());
        assert!(l.items.is_empty());
        assert!(dir.join("history.dat").is_dir());
        assert!(l.saved_rename(1, "renamed"), "the readable index still works");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn after_a_set_aside_nothing_is_deleted_and_ids_start_above_the_blobs() {
        let dir = tmp("aside");
        let mut s = Store::empty(&dir);
        for i in 0..3 {
            s.add(i, text(&format!("{i}{}", "z".repeat(TEXT_PREVIEW))), 200, 0).unwrap();
        }
        std::fs::write(dir.join("history.dat"), b"garbage").unwrap();
        let _ = Store::load(&dir, true); // sets it aside
        let mut next = Store::load(&dir, true); // the next start has no notes
        assert!(next.notes.is_empty());
        for n in ["h1.txt", "h2.txt", "h3.txt"] {
            assert!(dir.join("blobs").join(n).exists(), "{n} must stay for the aside file");
        }
        let id = next.add(9, text(&format!("fresh{}", "q".repeat(TEXT_PREVIEW))), 200, 0).unwrap();
        assert!(id > 3, "a new item must not overwrite old blobs, got id {id}");
        assert!(std::fs::read(dir.join("blobs").join("h1.txt")).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_save_rolls_everything_back() {
        let dir = tmp("failsave");
        let mut s = Store::empty(&dir);
        let id = s.add(1, image(1, 10), 200, 0).unwrap();
        let f = s.folder_new("A").unwrap();
        let sid = s.save_item(id, f, "n").unwrap();
        // Make every index write fail: a folder sits where the rename must land.
        for n in ["history.dat", "saved.dat"] {
            let _ = std::fs::remove_file(dir.join(n));
            std::fs::create_dir(dir.join(n)).unwrap();
        }
        assert!(s.add(2, image(2, 10), 200, 0).is_none());
        assert_eq!(s.items.len(), 1);
        assert!(!dir.join("blobs").join("h2.png").exists(), "no blob left behind");
        assert!(!s.delete_history(id));
        assert_eq!(s.items.len(), 1);
        assert!(dir.join("blobs").join("h1.png").exists(), "blobs go only after the index was written");
        assert!(!s.saved_rename(sid, "other") && s.saved[0].name == "n");
        assert!(!s.saved_move(sid, f) && s.saved[0].folder == f);
        assert!(s.folder_new("B").is_none() && s.folders.len() == 1);
        assert!(!s.folder_rename(f, "Z") && s.folders[0].name == "A");
        assert!(s.folder_delete(f).is_none() && s.folders.len() == 1 && s.saved.len() == 1);
        assert!(dir.join("blobs").join("s1.png").exists());
        assert!(!s.saved_delete(sid) && s.saved.len() == 1);
        assert!(s.save_item(id, f, "again").is_none() && s.saved.len() == 1);
        assert!(!dir.join("blobs").join("s2.png").exists());
        assert!(!s.clear_history() && s.items.len() == 1);
        assert!(s.cleanup(1, 10, 0).is_empty() && s.items.len() == 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_non_ascii_file_name_in_blobs_is_ignored() {
        let dir = tmp("unicode");
        let s = Store::empty(&dir);
        std::fs::create_dir_all(dir.join("blobs")).unwrap();
        std::fs::write(dir.join("blobs").join("\u{00e9}clair.txt"), b"x").unwrap();
        std::fs::write(dir.join("blobs").join("h7.txt"), b"x").unwrap();
        let l = Store::load(&dir, false);
        assert_eq!(l.next, 8);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
