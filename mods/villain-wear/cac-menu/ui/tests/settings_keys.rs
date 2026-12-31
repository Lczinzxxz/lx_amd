//! The Settings page's Keys section (its own process: the live keys are shared state).

use cac_core::hotkey_cfg::{self, Action, Hotkeys};
use cac_ui::app::Key;
use cac_ui::canvas::Rect;
use cac_ui::settings_panel::{Row, SettingsPanel};

#[test]
fn a_key_row_waits_for_its_new_key() {
    let view = Rect::new(0.0, 0.0, 700.0, 1000.0);
    let mut p = SettingsPanel::new();
    assert!(!p.rows().contains(&Row::Keys), "no keys installed, no section");

    hotkey_cfg::install(Hotkeys::default(), &Action::IN_HOTKEY_EDITOR);
    assert_eq!(p.focus(), Row::Keys, "first on the page");
    assert!(p.key(view, Key::Accept));
    p.key(view, Key::Down);
    assert_eq!(p.focus(), Row::Key(Action::Studio));
    p.key(view, Key::Accept);
    assert!(!hotkey_cfg::capturing(), "the Hotkey Editor's key");
    while p.focus() != Row::Key(Action::Restore) {
        p.key(view, Key::Down);
    }
    p.key(view, Key::Accept);

    assert_eq!(hotkey_cfg::with_live(|l| l.capture), Some(Some(Action::Restore)));
}
