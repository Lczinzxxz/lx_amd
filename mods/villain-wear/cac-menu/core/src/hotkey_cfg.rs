//! Configurable studio hotkeys (the Windows build has no Hotkey Editor; PengVIn's chords play that part on Linux).
//! Pure parsing of the config keys in `villain-wear-render.txt`, with validation: a bad value logs a warning and the
//! default stays. std only, host-tested; Linux could reuse it.
//!
//! ```text
//! studio_key       = F3        # opens / closes the studio; off = no keyboard key
//! studio_pad       = RB+Left   # the pad chord, first button held first; off = no pad chord
//! compare_key      = C         # held: the compare view
//! section_cam_key  = numpad*   # section camera on / off
//! focus_key        = V         # moves the focus between panel, camera buttons and browser
//! save_key         = backslash # saves the look; Shift + it asks to Wear the look
//! restore_key      = End       # Restore Character: puts back the newest good restore point
//! hold_save_key    = Insert      # hold about a second: saves the look to a hold-save slot
//! clean_key        = F9        # hides the studio overlay and pointer for recording (the studio keeps working); off = none
//! ```
//! Keys are a letter, a digit, `F1`..`F24`, a name from [`KEY_NAMES`] or a hex virtual key (`0x4E`). Pad chords are
//! button names joined by `+` (see [`crate::anim_wheel::parse_pad_chord`]).

use std::sync::Mutex;

use crate::anim_wheel::{pad, parse_key, parse_pad_chord, PadChord};

pub const DEFAULT_STUDIO_KEY: u16 = 0x72;
pub const DEFAULT_STUDIO_PAD: PadChord = PadChord { first: pad::RB, mask: pad::RB | pad::LEFT };
pub const DEFAULT_COMPARE_KEY: u16 = 0x43;
pub const DEFAULT_SECTION_CAM_KEY: u16 = 0x6A;
pub const DEFAULT_FOCUS_KEY: u16 = 0x56;
pub const DEFAULT_SAVE_KEY: u16 = 0xDC;
/// Restore Character: End. Hold-save: Insert (held about a second).
pub const DEFAULT_RESTORE_KEY: u16 = 0x23;
pub const DEFAULT_HOLD_SAVE_KEY: u16 = 0x2D;
/// Clean recording: F9.
pub const DEFAULT_CLEAN_KEY: u16 = 0x78;

/// Key names besides letters, digits and F-keys.
pub const KEY_NAMES: [(&str, u16); 31] = [
    ("backslash", 0xDC), ("slash", 0xBF), ("comma", 0xBC), ("period", 0xBE), ("backtick", 0xC0), ("minus", 0xBD),
    ("equals", 0xBB), ("lbracket", 0xDB), ("rbracket", 0xDD), ("semicolon", 0xBA), ("quote", 0xDE), ("space", 0x20),
    ("tab", 0x09), ("home", 0x24), ("end", 0x23), ("pgup", 0x21), ("pgdn", 0x22), ("insert", 0x2D), ("delete", 0x2E),
    ("numpad*", 0x6A), ("numpad+", 0x6B), ("numpad-", 0x6D), ("numpad/", 0x6F), ("numpad.", 0x6E), ("numpad0", 0x60),
    ("numpad1", 0x61), ("numpad2", 0x62), ("numpad3", 0x63), ("numpad4", 0x64), ("numpad5", 0x65), ("numpad6", 0x66),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkeys {
    /// None = no keyboard key opens the studio.
    pub studio_key: Option<u16>,
    /// None = no pad chord opens the studio.
    pub studio_pad: Option<PadChord>,
    pub compare_key: u16,
    pub section_cam_key: u16,
    pub focus_key: u16,
    pub save_key: u16,
    pub restore_key: u16,
    pub hold_save_key: u16,
    /// None = no clean key.
    pub clean_key: Option<u16>,
}

impl Default for Hotkeys {
    fn default() -> Hotkeys {
        Hotkeys {
            studio_key: Some(DEFAULT_STUDIO_KEY),
            studio_pad: Some(DEFAULT_STUDIO_PAD),
            compare_key: DEFAULT_COMPARE_KEY,
            section_cam_key: DEFAULT_SECTION_CAM_KEY,
            focus_key: DEFAULT_FOCUS_KEY,
            save_key: DEFAULT_SAVE_KEY,
            restore_key: DEFAULT_RESTORE_KEY,
            hold_save_key: DEFAULT_HOLD_SAVE_KEY,
            clean_key: Some(DEFAULT_CLEAN_KEY),
        }
    }
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut out = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key) {
            out = Some(v.trim());
        }
    }
    out
}

fn off_word(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "off" | "none" | "0" | "no" | "false")
}

/// A key as written in the config: [`parse_key`]'s forms or a [`KEY_NAMES`] name (case-insensitive).
pub fn parse_key_name(v: &str) -> Option<u16> {
    let l = v.trim().to_ascii_lowercase();
    KEY_NAMES.iter().find(|(n, _)| *n == l).map(|&(_, k)| k).or_else(|| parse_key(v))
}

/// The key as config text: the inverse of [`parse_key_name`].
pub fn format_key(vk: u16) -> String {
    if let Some((n, _)) = KEY_NAMES.iter().find(|&&(_, k)| k == vk) {
        return (*n).to_owned();
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => format!("0x{vk:02X}"),
    }
}

const PAD_ORDER: [(u16, &str); 14] = [
    (pad::A, "A"), (pad::B, "B"), (pad::X, "X"), (pad::Y, "Y"), (pad::LB, "LB"), (pad::RB, "RB"), (pad::L3, "L3"),
    (pad::R3, "R3"), (pad::BACK, "View"), (pad::START, "Menu"), (pad::UP, "Up"), (pad::DOWN, "Down"),
    (pad::LEFT, "Left"), (pad::RIGHT, "Right"),
];

/// The chord's buttons (one bit each) in press order: `first`, then the rest in a fixed order.
pub fn pad_bits_in_order(c: PadChord) -> Vec<u16> {
    let mut v = vec![c.first];
    v.extend(PAD_ORDER.iter().map(|&(b, _)| b).filter(|&b| c.mask & b != 0 && b != c.first));
    v
}

/// The chord as config text, e.g. `RB+Left`.
pub fn format_pad(c: PadChord) -> String {
    pad_bits_in_order(c)
        .into_iter()
        .filter_map(|b| PAD_ORDER.iter().find(|&&(m, _)| m == b).map(|&(_, n)| n))
        .collect::<Vec<_>>()
        .join("+")
}

/// Keys no binding may take: the modifiers.
fn modifier(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

impl Hotkeys {
    /// Reads the keys from the config text. `reserved(vk)` says a key already has a studio meaning (a bad choice for
    /// compare / section camera / focus / save). A refused value keeps its default and adds a warning.
    pub fn parse(text: &str, reserved: impl Fn(u16) -> bool) -> (Hotkeys, Vec<String>) {
        let mut h = Hotkeys::default();
        let mut w: Vec<String> = vec![];

        if let Some(v) = value(text, "studio_key") {
            if off_word(v) {
                h.studio_key = None;
            } else {
                match parse_key_name(v) {
                    Some(k) if modifier(k) => w.push(format!("studio_key = {v:?}: a modifier cannot open the studio; {} used", format_key(DEFAULT_STUDIO_KEY))),
                    Some(k) => h.studio_key = Some(k),
                    None => w.push(format!("studio_key = {v:?}: a letter, digit, F-key, key name or 0x code, or off; {} used", format_key(DEFAULT_STUDIO_KEY))),
                }
            }
        }
        if let Some(v) = value(text, "studio_pad") {
            if off_word(v) {
                h.studio_pad = None;
            } else {
                match parse_pad_chord(v) {
                    Some(p) => h.studio_pad = Some(p),
                    None => w.push(format!("studio_pad = {v:?}: two or more of a b x y lb rb l3 r3 view menu up down left right joined by +, or off; {} used", format_pad(DEFAULT_STUDIO_PAD))),
                }
            }
        }
        if h.studio_key.is_none() && h.studio_pad.is_none() {
            w.push("studio_key and studio_pad are both off: nothing could open the studio; defaults used".to_owned());
            h.studio_key = Some(DEFAULT_STUDIO_KEY);
            h.studio_pad = Some(DEFAULT_STUDIO_PAD);
        }

        let single = |name: &str, dflt: u16, w: &mut Vec<String>| -> u16 {
            let Some(v) = value(text, name) else { return dflt };
            match parse_key_name(v) {
                Some(k) if modifier(k) => w.push(format!("{name} = {v:?}: a modifier cannot be used; {} used", format_key(dflt))),
                Some(k) if k != dflt && reserved(k) => w.push(format!("{name} = {v:?}: already a studio key; {} used", format_key(dflt))),
                Some(k) => return k,
                None => w.push(format!("{name} = {v:?}: a letter, digit, F-key, key name or 0x code; {} used", format_key(dflt))),
            }
            dflt
        };
        h.compare_key = single("compare_key", DEFAULT_COMPARE_KEY, &mut w);
        h.section_cam_key = single("section_cam_key", DEFAULT_SECTION_CAM_KEY, &mut w);
        h.focus_key = single("focus_key", DEFAULT_FOCUS_KEY, &mut w);
        h.save_key = single("save_key", DEFAULT_SAVE_KEY, &mut w);
        h.restore_key = single("restore_key", DEFAULT_RESTORE_KEY, &mut w);
        h.hold_save_key = single("hold_save_key", DEFAULT_HOLD_SAVE_KEY, &mut w);

        if let Some(v) = value(text, "clean_key") {
            if off_word(v) {
                h.clean_key = None;
            } else {
                match parse_key_name(v) {
                    Some(k) if modifier(k) => w.push(format!("clean_key = {v:?}: a modifier cannot be used; {} used", format_key(DEFAULT_CLEAN_KEY))),
                    Some(k) if k != DEFAULT_CLEAN_KEY && reserved(k) => w.push(format!("clean_key = {v:?}: already a studio key; {} used", format_key(DEFAULT_CLEAN_KEY))),
                    Some(k) => h.clean_key = Some(k),
                    None => w.push(format!("clean_key = {v:?}: a letter, digit, F-key, key name or 0x code, or off; {} used", format_key(DEFAULT_CLEAN_KEY))),
                }
            }
        }

        // two actions on one key: every key back to its default (a half-applied map is worse than none)
        if h.clashes() {
            w.push("two actions share a key (studio_key, compare_key, section_cam_key, focus_key, save_key, restore_key, hold_save_key); keys reset to defaults".to_owned());
            let pad = h.studio_pad;
            h = Hotkeys { studio_pad: pad, ..Hotkeys::default() };
        }
        // the clean key gives way: a studio key that is also the clean key keeps its job, the clean key goes
        if let Some(c) = h.clean_key {
            if h.studio_key == Some(c) || [h.compare_key, h.section_cam_key, h.focus_key, h.save_key, h.restore_key, h.hold_save_key].contains(&c) {
                if value(text, "clean_key").is_some() {
                    w.push(format!("clean_key {} is also another studio key; the clean key is off", format_key(c)));
                }
                h.clean_key = None;
            }
        }
        (h, w)
    }

    fn clashes(&self) -> bool {
        let mut keys: Vec<u16> = self.studio_key.into_iter().collect();
        keys.extend([self.compare_key, self.section_cam_key, self.focus_key, self.save_key, self.restore_key, self.hold_save_key]);
        keys.iter().enumerate().any(|(i, k)| keys[..i].contains(k))
    }

    /// A key the overlay receives, as the key the shared keymap knows: the configured focus / save key becomes the
    /// default one (V, backslash) and a default key whose action moved becomes 0 (nothing). Other keys pass through.
    pub fn remap_vk(&self, vk: u16) -> u16 {
        if vk == self.focus_key {
            DEFAULT_FOCUS_KEY
        } else if vk == self.save_key {
            DEFAULT_SAVE_KEY
        } else if vk == DEFAULT_FOCUS_KEY || vk == DEFAULT_SAVE_KEY {
            0
        } else {
            vk
        }
    }

    /// "F3 or RB + D-pad Left opens the studio" for this binding.
    pub fn open_hint(&self) -> String {
        let key = self.studio_key.map(|k| pretty_key(k));
        let pad = self.studio_pad.map(pretty_pad);
        match (key, pad) {
            (Some(k), Some(p)) => format!("{k} or {p} opens the studio"),
            (Some(k), None) => format!("{k} opens the studio"),
            (None, Some(p)) => format!("{p} opens the studio"),
            (None, None) => "no key opens the studio".to_owned(),
        }
    }
}

/// One rebindable key of the Settings page's Keys section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Studio,
    Compare,
    SectionCam,
    Focus,
    Save,
    Restore,
    HoldSave,
    Clean,
}

impl Action {
    pub const ALL: [Action; 8] =
        [Action::Studio, Action::Compare, Action::SectionCam, Action::Focus, Action::Save, Action::Restore, Action::HoldSave, Action::Clean];
    /// The keys PengVIn's Hotkey Editor owns on Linux: shown here, changed there.
    pub const IN_HOTKEY_EDITOR: [Action; 5] = [Action::Studio, Action::Compare, Action::SectionCam, Action::Focus, Action::Save];

    /// The config key.
    pub fn name(self) -> &'static str {
        match self {
            Action::Studio => "studio_key",
            Action::Compare => "compare_key",
            Action::SectionCam => "section_cam_key",
            Action::Focus => "focus_key",
            Action::Save => "save_key",
            Action::Restore => "restore_key",
            Action::HoldSave => "hold_save_key",
            Action::Clean => "clean_key",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Studio => "Open / close studio",
            Action::Compare => "Compare",
            Action::SectionCam => "Section camera",
            Action::Focus => "Move focus",
            Action::Save => "Save look",
            Action::Restore => "Restore character",
            Action::HoldSave => "Quick save",
            Action::Clean => "Hide menu",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Action::Studio => "Opens and closes Villain Wear",
            Action::Compare => "Hold to see the look from before",
            Action::SectionCam => "Turns the section camera on or off",
            Action::Focus => "Moves between the panel, camera buttons and browser",
            Action::Save => "Saves the look; with Shift, wears it",
            Action::Restore => "Puts back the last good look",
            Action::HoldSave => "Hold for a second to save the look",
            Action::Clean => "Hides the menu for recording",
        }
    }
}

impl Hotkeys {
    pub fn key(&self, a: Action) -> Option<u16> {
        match a {
            Action::Studio => self.studio_key,
            Action::Compare => Some(self.compare_key),
            Action::SectionCam => Some(self.section_cam_key),
            Action::Focus => Some(self.focus_key),
            Action::Save => Some(self.save_key),
            Action::Restore => Some(self.restore_key),
            Action::HoldSave => Some(self.hold_save_key),
            Action::Clean => self.clean_key,
        }
    }

    /// These keys with `a` on `vk`, or why it cannot be. Anything accepted here is also accepted by [`Hotkeys::parse`].
    pub fn rebind(&self, a: Action, vk: u16, reserved: impl Fn(u16) -> bool) -> Result<Hotkeys, String> {
        if modifier(vk) {
            return Err(format!("{} cannot be used alone", modifier_name(vk)));
        }
        if let Some(o) = Action::ALL.into_iter().find(|&o| o != a && self.key(o) == Some(vk)) {
            return Err(format!("{} is already used by {}", pretty_key(vk), o.label()));
        }
        if Hotkeys::default().key(a) != Some(vk) && reserved(vk) {
            return Err(format!("{} is already used by the menu", pretty_key(vk)));
        }
        let mut h = *self;
        match a {
            Action::Studio => h.studio_key = Some(vk),
            Action::Compare => h.compare_key = vk,
            Action::SectionCam => h.section_cam_key = vk,
            Action::Focus => h.focus_key = vk,
            Action::Save => h.save_key = vk,
            Action::Restore => h.restore_key = vk,
            Action::HoldSave => h.hold_save_key = vk,
            Action::Clean => h.clean_key = Some(vk),
        }
        Ok(h)
    }
}

fn modifier_name(vk: u16) -> &'static str {
    match vk {
        0x10 | 0xA0 | 0xA1 => "Shift",
        0x11 | 0xA2 | 0xA3 => "Ctrl",
        0x12 | 0xA4 | 0xA5 => "Alt",
        _ => "The Windows key",
    }
}

const VK_BACK: u16 = 0x08;
const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;

/// The keys in use, and the rebinding the Settings page has open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub keys: Hotkeys,
    /// The actions whose key the host owns: shown with its label, not rebound here.
    pub host: &'static [Action],
    /// The host's bindings as text, in the order of `host`.
    pub host_labels: Vec<String>,
    /// Waiting for the new key of this action.
    pub capture: Option<Action>,
    /// Why the last key pressed was refused.
    pub refused: Option<String>,
    /// The key that went down during the capture; it counts when it is released, so no poller sees the new key held.
    pressed: Option<u16>,
}

/// What a key event did to the open rebinding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Captured {
    /// Not the rebinding's key.
    Pass,
    /// The rebinding took it.
    Used,
    /// The action has this key now.
    Bound(Action, u16),
}

impl Live {
    pub fn new(keys: Hotkeys, host: &'static [Action]) -> Live {
        Live { keys, host, host_labels: vec![], capture: None, refused: None, pressed: None }
    }

    pub fn begin(&mut self, a: Action) {
        (self.capture, self.refused, self.pressed) = ((!self.host.contains(&a)).then_some(a), None, None);
    }

    /// The key of `a` for display.
    pub fn shown(&self, a: Action) -> String {
        match self.host.iter().position(|&h| h == a) {
            Some(i) => self.host_labels.get(i).filter(|l| !l.is_empty()).cloned(),
            None => self.keys.key(a).map(pretty_key),
        }
        .unwrap_or_else(|| "Off".to_owned())
    }

    pub fn cancel(&mut self) {
        (self.capture, self.refused, self.pressed) = (None, None, None);
    }

    /// Esc cancels, Backspace asks for the default key, any other key is the new one. Enter is ignored: it opened the
    /// rebinding and may still repeat.
    pub fn on_key(&mut self, vk: u16, down: bool, reserved: impl Fn(u16) -> bool) -> Captured {
        let Some(a) = self.capture else { return Captured::Pass };
        if down {
            if vk != VK_RETURN {
                self.pressed = Some(vk);
            }
            return Captured::Used;
        }
        if self.pressed != Some(vk) {
            return Captured::Pass;
        }
        self.pressed = None;
        let vk = match vk {
            VK_ESCAPE => {
                self.cancel();
                return Captured::Used;
            }
            VK_BACK => match Hotkeys::default().key(a) {
                Some(d) => d,
                None => return Captured::Used,
            },
            k => k,
        };
        match self.keys.rebind(a, vk, reserved) {
            Ok(h) => {
                self.keys = h;
                self.cancel();
                Captured::Bound(a, vk)
            }
            Err(why) => {
                self.refused = Some(why);
                Captured::Used
            }
        }
    }
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// Runs `f` on the keys in use; `None` until the host has installed them.
pub fn with_live<R>(f: impl FnOnce(&mut Live) -> R) -> Option<R> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

pub fn install(keys: Hotkeys, host: &'static [Action]) {
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Live::new(keys, host));
}

/// The Settings page waits for a key.
pub fn capturing() -> bool {
    with_live(|l| l.capture.is_some()).unwrap_or(false)
}

/// A key for display: the config name, upper-cased for names.
pub fn pretty_key(vk: u16) -> String {
    let s = format_key(vk);
    if s.len() > 1 && s.chars().all(|c| c.is_ascii_lowercase()) {
        let mut c = s.chars();
        c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
    } else {
        s
    }
}

/// A chord for display, e.g. `RB + D-pad Left`.
pub fn pretty_pad(c: PadChord) -> String {
    pad_bits_in_order(c)
        .into_iter()
        .filter_map(|b| PAD_ORDER.iter().find(|&&(m, _)| m == b).map(|&(_, n)| n))
        .map(|n| if matches!(n, "Up" | "Down" | "Left" | "Right") { format!("D-pad {n}") } else { n.to_owned() })
        .collect::<Vec<_>>()
        .join(" + ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: u16) -> bool {
        false
    }

    #[test]
    fn a_rebound_key_survives_the_config() {
        for a in Action::ALL {
            let h = Hotkeys::default().rebind(a, 0x7A, none).unwrap();
            let (back, w) = Hotkeys::parse(&format!("{} = F9\n{} = {}\n", a.name(), a.name(), format_key(0x7A)), none);
            assert!(w.is_empty(), "{w:?}");
            assert_eq!(back, h, "{a:?}");
        }
    }

    #[test]
    fn rebind_refuses_taken_reserved_and_modifier_keys() {
        let h = Hotkeys::default();
        assert!(h.rebind(Action::Restore, DEFAULT_HOLD_SAVE_KEY, none).unwrap_err().contains("Quick save"));
        assert!(h.rebind(Action::Restore, 0x51, |k| k == 0x51).is_err());
        assert!(h.rebind(Action::Restore, 0xA0, none).is_err());
        assert!(h.rebind(Action::Compare, DEFAULT_COMPARE_KEY, |_| true).is_ok(), "an action may always have its default");
    }

    #[test]
    fn a_host_key_is_shown_and_not_rebound() {
        let mut l = Live::new(Hotkeys::default(), &Action::IN_HOTKEY_EDITOR);
        assert_eq!(l.shown(Action::Studio), "Off");
        l.host_labels = vec!["F5".to_owned()];
        l.begin(Action::Studio);
        assert_eq!((l.shown(Action::Studio), l.capture), ("F5".to_owned(), None));
        assert_eq!(l.shown(Action::Restore), "End");
    }

    #[test]
    fn capture_binds_on_release_and_esc_and_backspace_work() {
        let mut l = Live::new(Hotkeys::default(), &[]);
        assert_eq!(l.on_key(0x7A, true, none), Captured::Pass);
        l.begin(Action::Restore);
        assert_eq!(l.on_key(0x0D, true, none), Captured::Used, "the Enter that opened it repeats");
        assert_eq!(l.on_key(0x0D, false, none), Captured::Pass);
        assert_eq!(l.on_key(0x7A, true, none), Captured::Used);
        assert_eq!(l.keys.restore_key, DEFAULT_RESTORE_KEY);
        assert_eq!(l.on_key(0x7A, false, none), Captured::Bound(Action::Restore, 0x7A));
        assert_eq!((l.keys.restore_key, l.capture), (0x7A, None));
        l.begin(Action::Restore);
        l.on_key(DEFAULT_HOLD_SAVE_KEY, true, none);
        l.on_key(DEFAULT_HOLD_SAVE_KEY, false, none);
        assert!(l.refused.is_some() && l.capture.is_some(), "a refused key keeps waiting");
        l.on_key(VK_ESCAPE, true, none);
        l.on_key(VK_ESCAPE, false, none);
        assert_eq!((l.keys.restore_key, l.capture), (0x7A, None));
        l.begin(Action::Restore);
        l.on_key(VK_BACK, true, none);
        assert_eq!(l.on_key(VK_BACK, false, none), Captured::Bound(Action::Restore, DEFAULT_RESTORE_KEY));
    }

    #[test]
    fn restore_keys_default_and_parse() {
        let (h, w) = Hotkeys::parse("restore_key = F9\nhold_save_key = 0x4E\n", none);
        assert!(w.is_empty());
        assert_eq!((h.restore_key, h.hold_save_key), (0x78, 0x4E));
        let (h, w) = Hotkeys::parse("restore_key = insert\n", none);
        assert_eq!(w.len(), 1);
        assert_eq!((h.restore_key, h.hold_save_key), (0x23, 0x2D));
    }

    #[test]
    fn empty_config_is_todays_bindings() {
        let (h, w) = Hotkeys::parse("", none);
        assert!(w.is_empty());
        assert_eq!(h, Hotkeys::default());
        assert_eq!(h.studio_key, Some(0x72));
        assert_eq!(h.studio_pad, Some(PadChord { first: pad::RB, mask: pad::RB | pad::LEFT }));
        assert_eq!((h.compare_key, h.section_cam_key, h.focus_key, h.save_key), (0x43, 0x6A, 0x56, 0xDC));
        assert_eq!(h.open_hint(), "F3 or RB + D-pad Left opens the studio");
    }

    #[test]
    fn custom_values() {
        let t = "studio_key = F6\nstudio_pad = lb+up\ncompare_key = g # held\nsection_cam_key = numpad+\nfocus_key = 0x4E\nsave_key = Home\n";
        let (h, w) = Hotkeys::parse(t, none);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(h.studio_key, Some(0x75));
        assert_eq!(h.studio_pad, Some(PadChord { first: pad::LB, mask: pad::LB | pad::UP }));
        assert_eq!((h.compare_key, h.section_cam_key, h.focus_key, h.save_key), (0x47, 0x6B, 0x4E, 0x24));
        assert_eq!(h.open_hint(), "F6 or LB + D-pad Up opens the studio");
    }

    #[test]
    fn chord_order_is_kept() {
        let (h, _) = Hotkeys::parse("studio_pad = Left+RB", none);
        let c = h.studio_pad.unwrap();
        assert_eq!(c.first, pad::LEFT);
        assert_eq!(pad_bits_in_order(c), vec![pad::LEFT, pad::RB]);
        assert_eq!(format_pad(c), "Left+RB");
    }

    #[test]
    fn bad_values_warn_and_default() {
        let t = "studio_key = banana\nstudio_pad = rb\ncompare_key = shift\nfocus_key = 0xFFF\nsave_key =\n";
        let (h, w) = Hotkeys::parse(t, none);
        assert_eq!(h, Hotkeys::default());
        assert_eq!(w.len(), 5, "{w:?}");
    }

    #[test]
    fn reserved_key_refused_but_own_default_allowed() {
        let (h, w) = Hotkeys::parse("compare_key = 0x26", |k| k == 0x26 || k == 0x43);
        assert_eq!(h.compare_key, DEFAULT_COMPARE_KEY);
        assert_eq!(w.len(), 1);
        let (h, w) = Hotkeys::parse("compare_key = c", |k| k == 0x43);
        assert_eq!(h.compare_key, 0x43);
        assert!(w.is_empty());
    }

    #[test]
    fn off_and_both_off() {
        let (h, w) = Hotkeys::parse("studio_key = off", none);
        assert!(w.is_empty());
        assert_eq!(h.studio_key, None);
        assert_eq!(h.open_hint(), "RB + D-pad Left opens the studio");
        let (h, w) = Hotkeys::parse("studio_pad = off", none);
        assert!(w.is_empty());
        assert_eq!(h.open_hint(), "F3 opens the studio");
        let (h, w) = Hotkeys::parse("studio_key = off\nstudio_pad = none", none);
        assert_eq!(w.len(), 1);
        assert_eq!(h, Hotkeys::default());
    }

    #[test]
    fn clash_resets_keys_keeps_pad() {
        let (h, w) = Hotkeys::parse("compare_key = g\nfocus_key = g\nstudio_pad = lb+up", none);
        assert_eq!(w.len(), 1);
        assert_eq!(h.compare_key, DEFAULT_COMPARE_KEY);
        assert_eq!(h.focus_key, DEFAULT_FOCUS_KEY);
        assert_eq!(h.studio_pad, Some(PadChord { first: pad::LB, mask: pad::LB | pad::UP }));
    }

    #[test]
    fn remap() {
        let d = Hotkeys::default();
        for vk in [0x56, 0xDC, 0x41, 0x72] {
            assert_eq!(d.remap_vk(vk), vk);
        }
        let h = Hotkeys { focus_key: 0x47, save_key: 0x56, ..Hotkeys::default() };
        assert_eq!(h.remap_vk(0x47), 0x56);
        assert_eq!(h.remap_vk(0x56), 0xDC);
        assert_eq!(h.remap_vk(0xDC), 0);
        assert_eq!(h.remap_vk(0x41), 0x41);
    }

    #[test]
    fn clean_key_default_off_and_clash() {
        let (h, w) = Hotkeys::parse("", |_| false);
        assert_eq!((h.clean_key, w.len()), (Some(DEFAULT_CLEAN_KEY), 0));
        assert_eq!(Hotkeys::parse("clean_key = off", |_| false).0.clean_key, None);
        assert_eq!(Hotkeys::parse("clean_key = F11", |_| false).0.clean_key, Some(0x7A));
        // a studio key on F9 keeps its job; the clean key goes
        let (h, w) = Hotkeys::parse("studio_key = F9", |_| false);
        assert_eq!((h.studio_key, h.clean_key, w.len()), (Some(0x78), None, 0), "default clean key gives way silently");
        let (h, w) = Hotkeys::parse("studio_key = F11\nclean_key = F11", |_| false);
        assert_eq!((h.studio_key, h.clean_key, w.len()), (Some(0x7A), None, 1));
        let (h, w) = Hotkeys::parse("clean_key = Shift", |_| false);
        assert_eq!((h.clean_key, w.len()), (Some(DEFAULT_CLEAN_KEY), 1));
    }

    #[test]
    fn key_names_round_trip() {
        for vk in [0x72u16, 0x43, 0x36, 0xDC, 0x6A, 0x87, 0x4E, 0xE3] {
            assert_eq!(parse_key_name(&format_key(vk)), Some(vk), "{vk:#x}");
        }
        assert_eq!(format_key(0xE3), "0xE3");
        assert_eq!(pretty_key(0xDC), "Backslash");
        assert_eq!(pretty_key(0x72), "F3");
    }
}
