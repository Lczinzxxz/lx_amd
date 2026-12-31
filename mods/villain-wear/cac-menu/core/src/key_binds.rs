//! Key bindings: any key (or Ctrl / Alt / Shift + key) runs a studio action. Pure parsing and edge tracking; the
//! host polls the keys (`villain-wear-render.txt` key `key_binds`) and `cac_ui` maps an action name to its `Key`.
//!
//! ```text
//! key_binds = F6:undo, Ctrl+F7:redo, Alt+G:fits   # comma separated, <chord>:<action>
//! ```
//! THIRD-PARTY: the idea (put any menu row on a key or a combination such as Alt+E) is Kerosene's Key Bindings
//! (MIT, ACDevkit/Kerosene, from Gamen0ut's pull request #109); the code here is written for Villain Wear.

use crate::hotkey_cfg::{format_key, parse_key_name};

pub const MOD_CTRL: u8 = 1;
pub const MOD_ALT: u8 = 2;
pub const MOD_SHIFT: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    pub vk: u16,
    pub mods: u8,
    pub action: String,
}

/// Config text for a chord, e.g. `Ctrl+F7`.
pub fn format_chord(vk: u16, mods: u8) -> String {
    let mut s = String::new();
    if mods & MOD_CTRL != 0 {
        s.push_str("Ctrl+");
    }
    if mods & MOD_ALT != 0 {
        s.push_str("Alt+");
    }
    if mods & MOD_SHIFT != 0 {
        s.push_str("Shift+");
    }
    s.push_str(&format_key(vk));
    s
}

/// `Ctrl+Alt+F7` into (key, modifiers). None when the key part is missing, unknown or itself a modifier.
pub fn parse_chord(text: &str) -> Option<(u16, u8)> {
    let mut mods = 0u8;
    let parts: Vec<&str> = text.split('+').collect();
    // a trailing `+` is the key `numpad+` written as such, so only split off known modifier words at the front
    let mut rest = text.trim();
    for _ in 0..parts.len() {
        let lower = rest.to_ascii_lowercase();
        let (bit, len) = if lower.starts_with("ctrl+") {
            (MOD_CTRL, 5)
        } else if lower.starts_with("alt+") {
            (MOD_ALT, 4)
        } else if lower.starts_with("shift+") {
            (MOD_SHIFT, 6)
        } else {
            break;
        };
        mods |= bit;
        rest = rest[len..].trim_start();
    }
    let vk = parse_key_name(rest)?;
    if matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C) {
        return None;
    }
    Some((vk, mods))
}

/// Reads `key_binds`. `known(action)` says the action name exists; `reserved(vk, mods)` says the chord already
/// has a studio meaning. A refused entry adds a warning and is skipped; two entries on one chord keep the first.
pub fn parse(text: &str, known: impl Fn(&str) -> bool, reserved: impl Fn(u16, u8) -> bool) -> (Vec<Bind>, Vec<String>) {
    let mut out: Vec<Bind> = vec![];
    let mut w = vec![];
    let mut value = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("key_binds") {
                value = Some(v.trim());
            }
        }
    }
    let Some(value) = value else { return (out, w) };
    for entry in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let Some((chord, action)) = entry.rsplit_once(':') else {
            w.push(format!("key_binds: {entry:?} is not <key>:<action>; skipped"));
            continue;
        };
        let action = action.trim().to_ascii_lowercase();
        let Some((vk, mods)) = parse_chord(chord) else {
            w.push(format!("key_binds: {chord:?} is not a key (letter, digit, F-key, key name or 0x code, with optional Ctrl+ Alt+ Shift+); skipped"));
            continue;
        };
        if !known(&action) {
            w.push(format!("key_binds: {action:?} is not an action; skipped"));
        } else if reserved(vk, mods) {
            w.push(format!("key_binds: {} already has a studio meaning; skipped", format_chord(vk, mods)));
        } else if out.iter().any(|b| b.vk == vk && b.mods == mods) {
            w.push(format!("key_binds: {} is bound twice; the first stays", format_chord(vk, mods)));
        } else {
            out.push(Bind { vk, mods, action });
        }
    }
    (out, w)
}

/// The inverse of [`parse`]: the config value.
pub fn format_binds(binds: &[Bind]) -> String {
    binds.iter().map(|b| format!("{}:{}", format_chord(b.vk, b.mods), b.action)).collect::<Vec<_>>().join(", ")
}

/// Press edges of the bound chords. Call every tick; a chord fires once per press and only with exactly its modifiers.
#[derive(Default)]
pub struct Tracker {
    down: Vec<bool>,
}

impl Tracker {
    /// Indices into `binds` pressed since the last call. `mods` = the held modifiers (`MOD_*`).
    pub fn step(&mut self, binds: &[Bind], key_down: impl Fn(u16) -> bool, mods: u8) -> Vec<usize> {
        self.down.resize(binds.len(), false);
        let mut fired = vec![];
        for (i, b) in binds.iter().enumerate() {
            let now = b.mods == mods && key_down(b.vk);
            if now && !self.down[i] {
                fired.push(i);
            }
            self.down[i] = now;
        }
        fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(_: &str) -> bool {
        true
    }
    fn free(_: u16, _: u8) -> bool {
        false
    }

    #[test]
    fn chords_round_trip() {
        for t in ["F6", "Ctrl+F7", "Ctrl+Alt+G", "Shift+numpad+", "Alt+0x4E"] {
            let (vk, m) = parse_chord(t).unwrap_or_else(|| panic!("{t}"));
            assert_eq!(parse_chord(&format_chord(vk, m)), Some((vk, m)), "{t}");
        }
        assert_eq!(parse_chord("ctrl+f7"), Some((0x76, MOD_CTRL)));
        assert_eq!(parse_chord("Ctrl+"), None);
        assert_eq!(parse_chord("Ctrl+Shift"), None);
        assert_eq!(parse_chord("nonsense"), None);
    }

    #[test]
    fn parses_list_and_warns() {
        let t = "key_binds = F6:undo, Ctrl+F7:Redo, bad, F8:nope, F6:save, Q:fits # c";
        let known = |a: &str| matches!(a, "undo" | "redo" | "save" | "fits");
        let (b, w) = parse(t, known, |vk, _| vk == 0x51);
        assert_eq!(b, vec![
            Bind { vk: 0x75, mods: 0, action: "undo".into() },
            Bind { vk: 0x76, mods: MOD_CTRL, action: "redo".into() },
        ]);
        assert_eq!(w.len(), 4, "{w:?}");
        assert_eq!(parse(&format!("key_binds = {}", format_binds(&b)), known, free).0, b);
    }

    #[test]
    fn absent_or_empty_is_no_binds() {
        assert_eq!(parse("", ok, free), (vec![], vec![]));
        assert_eq!(parse("key_binds =\n", ok, free), (vec![], vec![]));
    }

    #[test]
    fn same_key_different_modifiers_are_two_binds() {
        let (b, w) = parse("key_binds = F6:undo, Shift+F6:redo", ok, free);
        assert_eq!(b.len(), 2);
        assert!(w.is_empty());
    }

    #[test]
    fn tracker_fires_once_per_press_with_exact_modifiers() {
        let binds = vec![Bind { vk: 0x75, mods: 0, action: "undo".into() }, Bind { vk: 0x75, mods: MOD_SHIFT, action: "redo".into() }];
        let mut t = Tracker::default();
        let down = |held: bool| move |vk: u16| held && vk == 0x75;
        assert_eq!(t.step(&binds, down(true), 0), vec![0]);
        assert!(t.step(&binds, down(true), 0).is_empty(), "held: no repeat");
        assert!(t.step(&binds, down(false), 0).is_empty());
        assert_eq!(t.step(&binds, down(true), MOD_SHIFT), vec![1]);
        assert!(t.step(&binds, down(true), MOD_CTRL).is_empty(), "other modifiers: none");
    }
}
