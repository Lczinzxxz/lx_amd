//! F10's Trainer tab and its key rows (`crate::trainer`
//! does the work): a row per option, a switch or an action that Enter runs,
//! and a key row per option. The switches and keys are kept in
//! `trainer.ini` beside `settings.ini`.

use std::path::{Path, PathBuf};

use crate::modules::gameinput::mouse;
use crate::trainer::{self, ACTIONS, Section};

/// A key row's index as `super::menu`'s rebinding counts it: this plus the
/// option's index (below it are `mouse::CONTROLS`).
pub(super) const KEY_ROW_BASE: usize = 10_000;

fn file(settings: &Path) -> PathBuf {
    settings.with_file_name("trainer.ini")
}

fn t(key: &str) -> String {
    larp_core::i18n::text(key).to_owned()
}

/// Reads `trainer.ini` (none: every switch off, no key bound).
pub(super) fn load(settings: &Path) {
    let path = file(settings);
    if let Ok(text) = std::fs::read_to_string(&path) {
        let (on, keys) = trainer::parse_config(&text, mouse::parse_vk);
        trainer::apply_config(on, &keys);
    }
}

fn save(settings: &Path) -> Result<(), String> {
    let keys: Vec<u8> = (0..ACTIONS.len()).map(trainer::key).collect();
    let text = trainer::config_text(trainer::switches(), &keys, mouse::vk_name);
    super::save(&file(settings), &text).map_err(|e| larp_core::i18n::format("trainer.not_saved", &[&e.to_string()]))
}

/// The tab's sections: each one's locale key and its options' indices.
pub(super) fn sections() -> Vec<(&'static str, Vec<usize>)> {
    Section::ALL
        .iter()
        .map(|&s| (s.locale_key(), (0..ACTIONS.len()).filter(|&i| ACTIONS[i].section == s).collect()))
        .collect()
}

pub(super) fn label(i: usize) -> String {
    t(&format!("trainer.{}.label", ACTIONS[i].key))
}

pub(super) fn about(i: usize) -> String {
    t(&format!("trainer.{}.about", ACTIONS[i].key))
}

pub(super) fn is_toggle(i: usize) -> bool {
    ACTIONS[i].toggle
}

/// A row's values and the one it has: a switch's off and on, an action's run.
pub(super) fn values(i: usize) -> (Vec<String>, usize) {
    if is_toggle(i) {
        (vec![t("menu.choice.off"), t("menu.choice.on")], usize::from(trainer::is_on(i)))
    } else {
        (vec![t("trainer.run")], 0)
    }
}

/// A switch set (and saved): the note to show, if any.
pub(super) fn set(settings: &Path, i: usize, on: bool) -> Option<String> {
    if !is_toggle(i) || trainer::is_on(i) == on {
        return None;
    }
    trainer::set_on(i, on);
    save(settings).err().or_else(|| (!trainer::ready()).then(|| t("trainer.not_ready")))
}

/// An action asked for (it runs at the next script update): the note.
pub(super) fn run(i: usize) -> String {
    if !trainer::ready() {
        return t("trainer.not_ready");
    }
    trainer::fire(i);
    larp_core::i18n::format("trainer.asked", &[&label(i)])
}

/// The notes under a row: the result of the last action and whether the trainer runs.
pub(super) fn notes() -> Vec<String> {
    let mut notes = Vec::new();
    if !trainer::ready() {
        notes.push(t("trainer.not_ready"));
    }
    let last = trainer::last();
    if last.starts_with("trainer.") {
        notes.push(larp_core::i18n::format("trainer.last", &[&t(&last)]));
    }
    notes.push(t("trainer.untested"));
    notes
}

/// A key row's name.
pub(super) fn key_label(i: usize) -> String {
    larp_core::i18n::format("trainer.key.label", &[&label(i)])
}

/// A key row's value: its key, or none.
pub(super) fn key_shown(i: usize) -> String {
    match trainer::key(i) {
        0 => t("trainer.key.none"),
        vk => mouse::vk_name(vk),
    }
}

/// The key pressed for option `i`'s row (Esc cancels, Delete clears): the note.
pub(super) fn bind_key(settings: &Path, i: usize, vk: u8) -> String {
    if i >= ACTIONS.len() {
        return String::new();
    }
    match vk {
        0x1B => return t("trainer.key.cancelled"),
        0x2E => trainer::set_key(i, 0),
        vk => trainer::set_key(i, mouse::normalize_rebind_vk(vk)),
    }
    match save(settings) {
        Ok(()) => larp_core::i18n::format("trainer.key.bound", &[&label(i), &key_shown(i)]),
        Err(e) => e,
    }
}

/// Option `i`'s key taken off (and saved): the note.
pub(super) fn clear_key(settings: &Path, i: usize) -> String {
    bind_key(settings, i, 0x2E)
}
