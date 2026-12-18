//! Settings (`config.json`) and the data folder. The daemon and the window process both read this file.

use crate::hotkey::Hotkey;
use crate::theme::ThemeMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `%APPDATA%\Copyra` (`~/.config/Copyra` on Linux), or the folder from `COPYRA_DATA_DIR` (tests and screenshots).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("COPYRA_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("Copyra")
}

/// Held by every test that sets, removes or depends on `COPYRA_DATA_DIR`, because the environment is shared by all test threads.
#[cfg(test)]
pub static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Is a data-dir override active? A test instance never watches the real clipboard, never registers the real
/// shortcut, never installs the hook and never touches the real autostart entry.
pub fn is_test_instance() -> bool {
    std::env::var_os("COPYRA_DATA_DIR").is_some_and(|d| !d.is_empty())
}

/// `paused_until` value for "until I resume".
pub const PAUSE_FOREVER: i64 = i64::MAX;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Interface language code (`en`, `ru`, `uk`); `None` until first resolved.
    pub language: Option<String>,
    pub theme: ThemeMode,
    /// The global shortcut, e.g. `Win+V`.
    pub hotkey: String,
    /// The history keeps at most this many items (saved items are not counted).
    pub max_items: usize,
    /// Items older than this many days are removed; 0 = never.
    pub max_age_days: u32,
    pub record_images: bool,
    /// Wanted state of "start with the system"; the real state is read from the system.
    pub autostart: bool,
    pub check_updates: bool,
    /// Recording is paused until this time (ms since the epoch); 0 = recording, `PAUSE_FOREVER` = until resumed.
    pub paused_until: i64,
    /// The first-run card at the top of the window was dismissed.
    pub first_run_done: bool,
    /// Set when the file was missing, unreadable or broken (not saved).
    #[serde(skip)]
    pub notice: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: None,
            theme: ThemeMode::System,
            hotkey: Hotkey::default().to_string(),
            max_items: 200,
            max_age_days: 0,
            record_images: true,
            autostart: false,
            check_updates: true,
            paused_until: 0,
            first_run_done: false,
            notice: None,
        }
    }
}

impl Config {
    /// Is recording paused at `now_ms`?
    pub fn paused(&self, now_ms: i64) -> bool {
        self.paused_until > now_ms
    }
}

/// Writes a file in one step: a temporary file next to it, then a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        // Flushed to the disk before the rename: a power cut must not leave an empty file under the real name.
        f.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

/// Creates a folder (and its parents); on Linux the new folder is readable by the owner only.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Moves a broken file aside (`name.bad-<unix time>`) so the user can look at it, and returns the new file name.
pub fn keep_aside(path: &Path) -> Option<String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name()?.to_string_lossy().to_string();
    let new_name = format!("{name}.bad-{stamp}");
    std::fs::rename(path, path.with_file_name(&new_name)).ok().map(|_| new_name)
}

impl Config {
    pub fn load_from(dir: &Path) -> Self {
        let path = dir.join("config.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        match serde_json::from_str::<Config>(text.trim_start_matches('\u{feff}')) {
            Ok(mut c) => {
                if Hotkey::parse(&c.hotkey).is_none() {
                    c.hotkey = Hotkey::default().to_string();
                }
                c.max_items = c.max_items.clamp(10, 100_000);
                c
            }
            Err(_) => {
                let kept = keep_aside(&path);
                Self { notice: Some(kept.unwrap_or_default()), ..Self::default() }
            }
        }
    }

    /// Writes the settings. `false` if they could not be written.
    pub fn save_to(&self, dir: &Path) -> bool {
        match serde_json::to_vec_pretty(self) {
            Ok(json) => write_atomic(&dir.join("config.json"), &json).is_ok(),
            Err(_) => false,
        }
    }

    pub fn hotkey(&self) -> Hotkey {
        Hotkey::parse(&self.hotkey).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Lang};

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("copyra-cfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn missing_config_has_defaults() {
        let dir = tmp("fresh");
        let c = Config::load_from(&dir);
        assert_eq!((c.theme, c.hotkey.as_str(), c.max_items, c.max_age_days), (ThemeMode::System, "Win+V", 200, 0));
        assert!(c.record_images && !c.autostart && c.notice.is_none() && !c.paused(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tmp("rt");
        let c = Config { language: Some("uk".into()), theme: ThemeMode::Dark, hotkey: "Ctrl+Shift+V".into(), max_items: 500, max_age_days: 30, paused_until: PAUSE_FOREVER, ..Config::default() };
        assert!(c.save_to(&dir));
        let l = Config::load_from(&dir);
        assert_eq!(l, c);
        assert!(l.paused(i64::MAX - 1), "until resumed survives a restart");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bom_unknown_fields_and_bad_values_are_tolerated() {
        let dir = tmp("bom");
        std::fs::write(dir.join("config.json"), "\u{feff}{\"theme\":\"light\",\"future_key\":1,\"hotkey\":\"nonsense\",\"max_items\":1}").unwrap();
        let c = Config::load_from(&dir);
        assert_eq!((c.theme, c.hotkey.as_str(), c.max_items), (ThemeMode::Light, "Win+V", 10));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_file_is_kept_aside_with_a_notice() {
        let dir = tmp("broken");
        std::fs::write(dir.join("config.json"), "{ this is not json").unwrap();
        let c = Config::load_from(&dir);
        assert!(c.notice.as_deref().is_some_and(|n| n.starts_with("config.json.bad-")));
        assert!(!dir.join("config.json").exists());
        assert!(std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("config.json.bad-")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn language_order_config_then_marker_then_english() {
        assert_eq!(i18n::resolve(Some("ru")), Lang::Ru);
        assert_eq!(i18n::resolve(Some("uk")), Lang::Uk);
        if i18n::marker_language().is_none() {
            assert_eq!(i18n::resolve(None), Lang::En);
        }
    }
}
