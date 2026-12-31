//! The Keyboard tab: what each key does, changed by choosing a row and pressing the new key. The rows
//! are drawn by the Mods tab's hotkey rows ([`super::mods`]), the input layer reads the key
//! ([`pengvin_runtime::rebind`]), and the title's bindings change while the game runs
//! ([`rico::keyboard_events::rebind`]).

use super::*;
use crate::key_rows::{self, KeyRow};
use pengvin_runtime::mods::{HotkeyDevice, ModHotkeyRow, ModSettingsSection};
use pengvin_runtime::rebind::{self, Pick};
use rico::keyboard_events::DEFAULT_KEY_BINDS;
use rico::settings::KeyBinds;
use std::path::{Path, PathBuf};

/// One of its own: PengVIn gave its Quality of Life tab the number this had, and the page opened that instead.
pub(super) const TAB_ID: u32 = 0x5056_1011;

/// This tab's rows among the hotkey rows' action ids: mods count theirs up from 1.
const FIRST_ROW: u32 = 0x3000;

/// The bindings' text as changed so far in this run.
static TEXT: Mutex<Option<String>> = Mutex::new(None);
/// The row waiting for its key.
static ASKED: Mutex<Option<usize>> = Mutex::new(None);

pub(super) fn shown() -> bool {
    ACTIVE_TAB_ID.load(Ordering::Acquire) == TAB_ID
}

pub(super) fn is_row(action_id: u32) -> bool {
    row_index(action_id).is_some()
}

fn row_index(action_id: u32) -> Option<usize> {
    let index = action_id.checked_sub(FIRST_ROW)? as usize;
    (index < key_rows::rows().count()).then_some(index)
}

fn row(index: usize) -> Option<&'static KeyRow> {
    key_rows::rows().nth(index)
}

fn text() -> String {
    let mut text = TEXT.lock().unwrap_or_else(|e| e.into_inner());
    text.get_or_insert_with(|| match &crate::settings::get().input.key_binds {
        KeyBinds::BuiltIn => DEFAULT_KEY_BINDS.to_owned(),
        KeyBinds::File(file) => crate::settings::binding_file(file).unwrap_or_else(|why| {
            super::super::log(&format!("[PengVIn] key bindings: {why}; the built-in ones are shown"));
            DEFAULT_KEY_BINDS.to_owned()
        }),
        KeyBinds::Keys(keys) => keys.actions(),
    })
    .clone()
}

fn asked() -> Option<usize> {
    *ASKED.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn sections() -> Vec<ModSettingsSection> {
    let text = text();
    let asked = asked();
    let mut index = 0;
    key_rows::GROUPS
        .iter()
        .map(|group| ModSettingsSection {
            mod_id: group.title.to_owned(),
            mod_name: group.title.to_owned(),
            configs: Vec::new(),
            hotkeys: group
                .rows
                .iter()
                .map(|row| {
                    let at = index;
                    index += 1;
                    shown_row(&text, row, at, asked == Some(at))
                })
                .collect(),
        })
        .collect()
}

fn shown_row(text: &str, row: &KeyRow, at: usize, capturing: bool) -> ModHotkeyRow {
    let keys = key_rows::keys(text, row);
    let names = keys.iter().map(|key| key_rows::shown(key)).collect::<Vec<_>>().join("  or  ");
    let mut help = vec![row.help.to_owned()];
    if capturing {
        help = vec!["Press the new key, mouse button or wheel direction. Esc keeps the old one.".to_owned()];
    } else {
        let also = keys.first().map(|key| key_rows::others(text, row, key)).unwrap_or_default();
        if !also.is_empty() {
            help.push(format!("Same key: {}. The game picks what fits the moment.", also.join(", ")));
        }
        help.push("Select to change the key. Reset Key gives this row its usual key.".to_owned());
    }
    ModHotkeyRow {
        id: FIRST_ROW + at as u32,
        action_id: row.label.to_owned(),
        label: row.label.to_owned(),
        description: help.join("\n"),
        key_display: names,
        pad_display: String::new(),
        pad_icons: Vec::new(),
        key_conflicts: Vec::new(),
        pad_conflicts: Vec::new(),
        capturing: capturing.then_some(HotkeyDevice::Keyboard),
    }
}

pub(super) fn ask(action_id: u32) -> bool {
    let Some(index) = row_index(action_id) else { return false };
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(index);
    rebind::begin();
    true
}

/// The page or the tab closes: a question still open is dropped.
pub(super) fn leave() {
    if ASKED.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
        rebind::cancel();
    }
}

/// Each frame of the page: takes the pressed key. Whether a row changed what it shows.
pub(super) fn poll() -> bool {
    let Some(index) = asked() else { return false };
    let Some(pick) = rebind::take() else { return false };
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let (Pick::Key(vk), Some(row)) = (pick, row(index)) else { return true };
    let Some(key) = rico::keyboard_events::key_name(vk) else {
        notice("That key can't be used. The old one stays.");
        return true;
    };
    match key_rows::rebound(&text(), row, &key) {
        Ok(changed) => {
            if apply(changed) {
                super::super::log(&format!("[PengVIn] key bindings: {} is now {key}", row.label));
            }
        }
        Err(why) => notice(&why),
    }
    true
}

pub(super) fn reset_row(action_id: u32) -> bool {
    let Some(row) = row_index(action_id).and_then(row) else { return false };
    match key_rows::reset(&text(), row) {
        Ok(changed) => apply(changed),
        Err(why) => {
            notice(&why);
            false
        }
    }
}

pub(super) fn reset_all() {
    let is_changed = apply(DEFAULT_KEY_BINDS.to_owned());
    super::super::log(&format!("[PengVIn] key bindings: all back to the usual ones (changed={is_changed})"));
}

fn notice(text: &str) {
    pengvin_runtime::mods::notice(text, 5000);
}

/// Saves `changed` and gives it to the running game.
fn apply(changed: String) -> bool {
    if changed == text() {
        return false;
    }
    if let Err(why) = save(&changed) {
        super::super::log(&format!("[PengVIn] key bindings not saved: {why}"));
        notice("The new key could not be saved, so it lasts until you quit.");
    }
    if !rico::keyboard_events::rebind(&changed) {
        notice("The new key works the next time you start the game.");
    }
    *TEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(changed);
    true
}

fn save(text: &str) -> Result<(), String> {
    let Some(run) = crate::settings::written() else { return Ok(()) };
    let profile = run.profile.as_deref();
    if text == DEFAULT_KEY_BINDS {
        let built_in = toml::Value::String("built-in".to_owned());
        return crate::settings::write(&run.file, profile, "input.key_binds", Some(&built_in)).map_err(|e| e.to_string());
    }
    let file = binds_file(&run.file, profile)?;
    // Written whole beside it and moved over, so a crash leaves the old file or the new one.
    let fresh = file.with_extension("new");
    std::fs::write(&fresh, text).and_then(|()| std::fs::rename(&fresh, &file)).map_err(|e| format!("{}: {e}", file.display()))?;
    let value = toml::Value::String(crate::key_rows::place(&file)?);
    crate::settings::write(&run.file, profile, "input.key_binds", Some(&value)).map_err(|e| e.to_string())
}

/// The one file the game's menu writes for a profile. A file the player chose is never changed.
fn binds_file(config: &Path, profile: Option<&str>) -> Result<PathBuf, String> {
    let folder = config.parent().ok_or("no configuration folder")?.join("bindings");
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let name = profile.map_or_else(|| "game-menu.txt".to_owned(), |profile| format!("game-menu-{profile}.txt"));
    Ok(folder.join(name))
}
