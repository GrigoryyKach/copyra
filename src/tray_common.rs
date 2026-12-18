//! What the tray menu does, and the state the daemon hands to the tray. Shared by the Windows and Linux trays.

use crate::i18n::Lang;

/// Everything the tray needs to draw itself.
#[derive(Clone, Debug, PartialEq)]
pub struct TrayState {
    pub lang: Lang,
    /// The shortcut as text, shown next to "Open Copyra".
    pub hotkey: String,
    pub paused: bool,
    pub until_resumed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Pause15,
    Pause60,
    PauseUntilResumed,
    Resume,
    Clear,
    Settings,
    Support,
    Exit,
}

pub fn perform(a: Action) {
    use crate::daemon;
    match a {
        Action::Open => daemon::open_async(None),
        Action::Pause15 => drop(daemon::handle("pause 15")),
        Action::Pause60 => drop(daemon::handle("pause 60")),
        Action::PauseUntilResumed => drop(daemon::handle("pause inf")),
        Action::Resume => drop(daemon::handle("resume")),
        Action::Clear => daemon::open_async(Some("clear")),
        Action::Settings => daemon::open_async(Some("settings")),
        Action::Support => crate::support::open(),
        Action::Exit => daemon::request_quit(),
    }
}

pub struct Labels {
    pub open: String,
    pub pause: &'static str,
    pub pause15: &'static str,
    pub pause60: &'static str,
    pub pause_inf: &'static str,
    pub resume: &'static str,
    pub clear: &'static str,
    pub settings: &'static str,
    pub support: &'static str,
    pub exit: &'static str,
    pub tooltip: String,
}

/// Menu labels for a state.
pub fn labels(s: &TrayState) -> Labels {
    let t = crate::strings::TABLE.get(s.lang);
    Labels {
        open: if s.hotkey.is_empty() { t.tray_open.to_string() } else { format!("{}    {}", t.tray_open, s.hotkey) },
        pause: t.tray_pause,
        pause15: t.pause_15,
        pause60: t.pause_60,
        pause_inf: t.pause_inf,
        resume: t.tray_resume,
        clear: t.tray_clear,
        settings: t.tray_settings,
        support: crate::support::tray_label(s.lang),
        exit: t.tray_exit,
        tooltip: if s.paused { format!("Copyra · {}", t.tip_paused) } else { "Copyra".to_string() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_show_the_shortcut_and_the_paused_state() {
        let s = TrayState { lang: Lang::En, hotkey: "Win+V".into(), paused: false, until_resumed: false };
        let l = labels(&s);
        assert_eq!((l.open.as_str(), l.tooltip.as_str(), l.exit), ("Open Copyra    Win+V", "Copyra", "Exit"));
        assert!(l.support.contains('♥'));
        let l = labels(&TrayState { paused: true, lang: Lang::Ru, hotkey: String::new(), until_resumed: true });
        assert_eq!(l.open, "Открыть Copyra");
        assert!(l.tooltip.contains("приостановлена"));
    }
}
