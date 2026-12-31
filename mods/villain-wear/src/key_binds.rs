//! Key bindings and the clean key, the live side shared by the Linux and Windows builds. Keys (villain-wear-render.txt):
//! `key_binds = F6:undo, Ctrl+F7:redo` (`cac_core::key_binds`; the actions are `cac_ui::keymap::BIND_ACTIONS`) and
//! `clean_key` (`cac_core::hotkey_cfg`, F9): hides the studio overlay and pointer for a recording while the studio keeps
//! working. The script thread polls the real keys every tick; the overlay takes the actions with `take_keys` and the
//! clean presses with `take_clean_toggles`.
//!
//! THIRD-PARTY: the idea (any key on any menu row, a clean key for recording) is Kerosene's Key Bindings and Clean
//! mode (MIT, ACDevkit/Kerosene); the code here is written for Villain Wear.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

use cac_core::hotkey_cfg::{self, Action, Captured, Hotkeys};
use cac_core::key_binds::{self as kb, Bind, Tracker};
use cac_core::menu_settings as ms;
use cac_ui::app::Key;
use cac_ui::keymap;

use crate::input::hooks;

struct State {
    hotkeys: Hotkeys,
    binds: Vec<Bind>,
    tracker: Tracker,
    clean_down: bool,
    queue: Vec<Key>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static CLEAN_TOGGLES: AtomicU32 = AtomicU32::new(0);

/// Mod load: the keys from the render config `cfg`, with the Settings page's own choices over them.
pub fn install(cfg: &str) -> Vec<String> {
    let chosen = crate::beside(ms::FILE).and_then(|p| ms::read_existing(&p)).unwrap_or_default();
    let (keys, warnings) = Hotkeys::parse(&format!("{cfg}\n{chosen}"), keymap::bind_reserved);
    let host: &'static [Action] = if crate::hotkeys::HOST_ACTIONS { &Action::IN_HOTKEY_EDITOR } else { &[] };
    hotkey_cfg::install(keys, host);
    warnings
}

/// The keys in use.
pub fn hotkeys() -> Hotkeys {
    let live = || hotkey_cfg::with_live(|l| l.keys);
    live().unwrap_or_else(|| {
        for w in install(&crate::read_render_cfg()) {
            crate::log(&format!("hotkeys: {w}"));
        }
        live().unwrap_or_default()
    })
}

/// A key the open studio received: true when the Settings page's rebinding took it. A new key is kept in the settings
/// file.
pub fn capture(vk: u16, down: bool) -> bool {
    match hotkey_cfg::with_live(|l| l.on_key(vk, down, |k| keymap::bind_reserved(k) || crate::hotkeys::taken(k))).unwrap_or(Captured::Pass) {
        Captured::Pass => false,
        Captured::Used => true,
        Captured::Bound(a, vk) => {
            let line = format!("{} = {}\n", a.name(), hotkey_cfg::format_key(vk));
            let ok = crate::beside(ms::FILE).is_some_and(|p| {
                let _held = ms::FILE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
                ms::read_existing(&p).is_some_and(|old| crate::write_beside_atomic(ms::FILE, &ms::merge(&old, &line)))
            });
            crate::log(&format!("hotkeys: {} ({})", line.trim_end(), if ok { "saved" } else { "NOT saved" }));
            true
        }
    }
}

/// A chord that already has a studio meaning: a keymap, camera or open key, or one of the configured hotkeys.
fn reserved(h: &Hotkeys, vk: u16) -> bool {
    keymap::bind_reserved(vk)
        || h.studio_key == Some(vk)
        || h.clean_key == Some(vk)
        || [h.compare_key, h.section_cam_key, h.focus_key, h.save_key, h.restore_key, h.hold_save_key].contains(&vk)
}

fn load(text: &str, hotkeys: Hotkeys) -> (State, Vec<String>) {
    let (binds, warnings) = kb::parse(text, |a| keymap::bind_action(a).is_some(), |vk, _| reserved(&hotkeys, vk));
    (State { hotkeys, binds, tracker: Tracker::default(), clean_down: false, queue: vec![] }, warnings)
}

fn held_mods() -> u8 {
    let down = |vk| hooks::real_key_down(vk);
    (if down(0x11) { kb::MOD_CTRL } else { 0 }) | (if down(0x12) { kb::MOD_ALT } else { 0 }) | (if down(0x10) { kb::MOD_SHIFT } else { 0 })
}

/// Script thread, every tick.
pub fn tick() {
    let now = hotkeys();
    let Ok(mut guard) = STATE.lock() else { return };
    let st = guard.get_or_insert_with(|| {
        let (st, warnings) = load(&crate::read_render_cfg(), now);
        for w in warnings {
            crate::log(&format!("key_binds: {w}"));
        }
        st
    });
    if st.hotkeys != now {
        // a key the Settings page gave to a hotkey is no longer a binding's
        st.binds.retain(|b| !reserved(&now, b.vk));
        st.tracker = Tracker::default();
        st.hotkeys = now;
    }
    if hotkey_cfg::capturing() {
        return;
    }
    let mods = held_mods();
    let State { binds, tracker, queue, hotkeys, clean_down, .. } = st;
    for i in tracker.step(binds, hooks::real_key_down, mods) {
        if let Some(k) = keymap::bind_action(&binds[i].action) {
            // a studio that is closed has no row to act on: the press is dropped, not kept for later
            if hooks::studio_open() && queue.len() < 16 {
                queue.push(k);
            }
        }
    }
    if let Some(c) = hotkeys.clean_key {
        let down = hooks::real_key_down(c) && mods == 0;
        if down && !*clean_down && hooks::studio_open() {
            CLEAN_TOGGLES.fetch_add(1, Relaxed);
        }
        *clean_down = down;
    }
}

/// The actions pressed since the last call, oldest first.
pub fn take_keys() -> Vec<Key> {
    STATE.lock().ok().and_then(|mut g| g.as_mut().map(|s| std::mem::take(&mut s.queue))).unwrap_or_default()
}

/// How many times the clean key was pressed since the last call (odd = flip).
pub fn take_clean_toggles() -> u32 {
    CLEAN_TOGGLES.swap(0, Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_loads_binds_and_refuses_taken_keys() {
        let text = "key_binds = F6:undo, F3:redo, Tab:save, End:fits, F10:fits, Ctrl+F7:redo\nclean_key = F10\n";
        let (st, w) = load(text, Hotkeys::parse(text, keymap::bind_reserved).0);
        let got: Vec<_> = st.binds.iter().map(|b| (kb::format_chord(b.vk, b.mods), b.action.as_str())).collect();
        assert_eq!(got, [("F6".to_string(), "undo"), ("Ctrl+F7".to_string(), "redo")]);
        assert_eq!(w.len(), 4, "{w:?}");
        assert_eq!(st.hotkeys.clean_key, Some(0x79));
    }

    #[test]
    fn no_config_no_binds_default_clean_key() {
        let (st, w) = load("", Hotkeys::default());
        assert!(st.binds.is_empty() && w.is_empty());
        assert_eq!(st.hotkeys.clean_key, Some(cac_core::hotkey_cfg::DEFAULT_CLEAN_KEY));
    }
}
