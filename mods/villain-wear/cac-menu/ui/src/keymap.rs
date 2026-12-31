//! The keyboard and controller map, as pure functions the DLL calls (so it is host-tested here, not only on
//! Windows). Virtual-key codes are Windows VK values; pad bits are XInput `wButtons` masks.
//!
//! Keys that already mean something and must stay free of anything new: the open key F3, the compare key C
//! (held), the pad chord RB + D-pad Left (opens and closes; LB + D-pad Down until 12-12), and everything `key_of` and `pad_keys` map below.
//!
//! `Key::StudioFocus` (moves the focus between the studio panel, the camera buttons and the browser) is mapped to
//! V on the keyboard and to a tap of L3 (left stick click) on the pad (on release: see `TapHold`). V is unused by every other mapping and is the first
//! letter of "view"; it is ignored while the search box has the focus (the search box types it). L3 (left stick
//! click) is a pad button nothing else uses; R3 is left alone on purpose because the right stick orbits and a
//! stick click is easy to hit by accident while orbiting.
//!
//! Camera keys (held; they act only while the camera buttons have the focus, see `App`): numpad 4 / 6 / 8 / 2
//! orbit left / right / up / down and numpad + / - zoom in / out. The arrow keys stay navigation (they choose a
//! camera button while the camera has the focus). With NumLock off those numpad keys send the arrow / Home / End
//! codes instead and act as navigation, which is harmless.
//!
//! Section camera on / off (owner 12-10 run 12: hair partly missing while our camera draws; the switch shows the
//! game's own camera for comparison, live, menu open): Numpad * (`VK_MULTIPLY`) and a hold of L3 past
//! `A_HOLD_MS`. Numpad * is the same with NumLock on or off and nothing else of ours, ViceHook (Insert, backtick),
//! Kerosene (F4 F5 F8 F11 F12, Pause, Scroll Lock), larp (F10) or Menyoo (F7) uses it. On the pad every button
//! already has a meaning, so L3 became a tap / hold pair like Start: a tap is StudioFocus, a hold the camera switch.
//! L3 is in no chord of ours or of the tools beside us (RB + D-pad Left opens and closes, LB + RB is Menyoo, LB the
//! Manual 6 clutch, Start Save / Wear). Neither raises a `Key`: the DLL handles them (`section_cam` lives there).

use cac_core::camera::CameraKeys;

use crate::app::Key;

pub const VK_F3: u16 = 0x72;
pub const VK_C: u16 = 0x43;
pub const VK_V: u16 = 0x56;
pub const VK_NUMPAD4: u16 = 0x64;
pub const VK_NUMPAD6: u16 = 0x66;
pub const VK_NUMPAD8: u16 = 0x68;
pub const VK_NUMPAD2: u16 = 0x62;
pub const VK_ADD: u16 = 0x6B;
pub const VK_SUBTRACT: u16 = 0x6D;
/// Numpad *: the section camera on / off.
pub const VK_MULTIPLY: u16 = 0x6A;

pub fn is_section_cam_toggle_vk(vk: u16) -> bool {
    vk == VK_MULTIPLY
}

pub const PAD_L3: u16 = 0x40;
/// Pad buttons that are not a `Key`: X is the compare hold (see `RawFrame::compare_held`).
pub const PAD_X: u16 = 0x4000;
/// A: not in `PAD_MAP` (the DLL tells a tap, Keep, from a hold, Combine). R3: the compare hold.
pub const PAD_A: u16 = 0x1000;
pub const PAD_R3: u16 = 0x80;
/// Start (Menu / Options): not in `PAD_MAP` either. A tap saves the look (on release), a hold past `A_HOLD_MS` asks to
/// Wear it on the player (`StartTapHold`). Chosen because every other button already has a meaning (D-pad, A, B, X, Y,
/// LB, RB, View, L3, R3, triggers) and Start is in no chord of ours or of the tools beside us: RB + D-pad Left opens and
/// closes, Menyoo opens on LB + RB, Manual 6 holds LB as the clutch. A hold (not a tap) for Wear, and a confirm card
/// after it, because Wear changes the player.
pub const PAD_START: u16 = 0x10;
/// How long A is held before it combines instead of keeping.
pub const A_HOLD_MS: u64 = 500;

/// A key press (down edge) as the interface's `Key`. `None` = not a studio key.
pub fn key_of(vk: u16, shift: bool) -> Option<Key> {
    Some(match vk {
        0x26 => Key::Up,
        0x28 => Key::Down,
        0x25 => Key::Left,
        0x27 => Key::Right,
        0x0D => Key::Accept,
        0x1B => Key::Back,
        0xBF => Key::Search,
        0x09 if shift => Key::TabPrev,
        0x09 => Key::TabNext,
        0x21 => Key::CatPrev,
        0x22 => Key::CatNext,
        0xBC => Key::VarPrev,
        0xBE => Key::VarNext,
        0x08 => Key::Backspace,
        0xDB => Key::Undo,
        0xDD => Key::Redo,
        0xDC if shift => Key::Wear,
        0xDC => Key::Save,
        0x24 => Key::Reset,
        0x2E => Key::ClearKind,
        VK_V => Key::StudioFocus,
        _ => return None,
    })
}

/// Pad button edges (and the trigger edges) as keys. `lt` / `rt` are (previous, current) trigger values.
pub fn pad_keys(prev: u16, cur: u16, lt: (u8, u8), rt: (u8, u8)) -> Vec<Key> {
    let edge = |bit: u16| cur & bit != 0 && prev & bit == 0;
    let mut k = Vec::new();
    for (bit, key) in PAD_MAP {
        if edge(bit) {
            k.push(key);
        }
    }
    // the triggers zoom the camera (owner, 2026-12-10); categories stay on the chip row and PgUp / PgDn
    let _ = (lt, rt);
    k
}

/// Held navigation repeats like a list in a console menu: the press itself moves once (an edge, from `pad_keys` or
/// the key event), then after `REPEAT_DELAY_MS` the held direction repeats, faster the longer it is held
/// (owner, 2026-12-10: "when I hold dpad down or up it should start to speed up").
pub const REPEAT_DELAY_MS: u64 = 350;
pub const NAV_DIRS: [Key; 4] = [Key::Up, Key::Down, Key::Left, Key::Right];

/// The gap between repeats after `held_ms` of holding.
pub fn repeat_gap_ms(held_ms: u64) -> u64 {
    match held_ms {
        0..=1200 => 110,
        1201..=2400 => 60,
        _ => 30,
    }
}

#[derive(Default)]
pub struct HoldRepeat {
    /// Per direction (Up, Down, Left, Right): when the hold began and when the next repeat is due.
    state: [Option<(u64, u64)>; 4],
}

impl HoldRepeat {
    /// `held` = which of `NAV_DIRS` is held now; returns the repeats due (at most one per direction per call).
    pub fn step(&mut self, now: u64, held: [bool; 4]) -> Vec<Key> {
        let mut out = Vec::new();
        for i in 0..4 {
            if !held[i] {
                self.state[i] = None;
                continue;
            }
            match self.state[i] {
                None => self.state[i] = Some((now, now + REPEAT_DELAY_MS)),
                Some((start, next)) if now >= next => {
                    out.push(NAV_DIRS[i]);
                    self.state[i] = Some((start, now + repeat_gap_ms(now - start)));
                }
                Some(_) => {}
            }
        }
        out
    }
}

/// Pad button mask to key. Public so a test can check the whole table for collisions. L3 is not here: its tap is
/// StudioFocus and its hold the section camera switch (`TapHold`, `l3_key`).
pub const PAD_MAP: [(u16, Key); 10] = [
    (0x1, Key::Up),
    (0x2, Key::Down),
    (0x4, Key::Left),
    (0x8, Key::Right),
    (0x2000, Key::Back),
    (0x100, Key::TabPrev),
    (0x200, Key::TabNext),
    (PAD_X, Key::Undo),
    (0x8000, Key::Redo),
    (0x20, Key::Categories),
];

/// What a tap / hold button did this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapHoldEv {
    /// Released before `A_HOLD_MS`.
    Tap,
    /// Held past `A_HOLD_MS` (once per hold; its release does nothing).
    Hold,
}

/// A button whose tap and hold mean two things (L3: StudioFocus / section camera switch).
#[derive(Clone, Copy, Debug, Default)]
pub struct TapHold {
    down_at: Option<u64>,
    fired: bool,
}

impl TapHold {
    pub fn step(&mut self, now: u64, held: bool) -> Option<TapHoldEv> {
        if held {
            let since = *self.down_at.get_or_insert(now);
            if !self.fired && now.saturating_sub(since) >= A_HOLD_MS {
                self.fired = true;
                return Some(TapHoldEv::Hold);
            }
            None
        } else if self.down_at.take().is_some() {
            let tap = !self.fired;
            self.fired = false;
            tap.then_some(TapHoldEv::Tap)
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        *self = TapHold::default();
    }
}

/// L3's tap as a key (StudioFocus); its hold is the DLL's section camera switch, not a key.
pub fn l3_key(ev: Option<TapHoldEv>) -> Option<Key> {
    (ev == Some(TapHoldEv::Tap)).then_some(Key::StudioFocus)
}

/// Start: a tap is Save (on release, so a hold never saves first), a hold past `A_HOLD_MS` is Wear (once, while held).
#[derive(Clone, Copy, Debug, Default)]
pub struct StartTapHold {
    down_at: Option<u64>,
    fired: bool,
}

impl StartTapHold {
    /// `held` = Start is down this tick. Returns the key due now, if any.
    pub fn step(&mut self, now: u64, held: bool) -> Option<Key> {
        if held {
            let since = *self.down_at.get_or_insert(now);
            if !self.fired && now.saturating_sub(since) >= A_HOLD_MS {
                self.fired = true;
                return Some(Key::Wear);
            }
            None
        } else if self.down_at.take().is_some() {
            let tap = !self.fired;
            self.fired = false;
            tap.then_some(Key::Save)
        } else {
            None
        }
    }

    /// The studio closed: a hold in progress is forgotten (never fires on the next open).
    pub fn clear(&mut self) {
        *self = StartTapHold::default();
    }
}

/// Outcome of one tick of [`ClickHold`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickHoldEv<T> {
    /// Normal left-click: pass `click = true` to the UI.
    Click,
    /// Left button was held on `T` for at least `A_HOLD_MS`: combine `T`.
    Combine(T),
}

/// Left-click tap / hold separator for combinable clothing/item cards.
///
/// Only presses that start over a combinable target (`target.is_some()`) are deferred to release
/// or `A_HOLD_MS`; presses anywhere else (tabs, buttons, sliders, colour wheels, scrollbars,
/// stage drag, modals) pass through as `ClickHoldEv::Click` immediately on press.
#[derive(Clone, Copy, Debug)]
pub struct ClickHold<T> {
    pending: Option<(u64, T)>,
    fired: bool,
}

impl<T> Default for ClickHold<T> {
    fn default() -> Self {
        Self { pending: None, fired: false }
    }
}

impl<T: Copy + PartialEq> ClickHold<T> {
    /// Advance by one tick.
    /// - `click`: fresh left-button down edge this tick.
    /// - `down`: left button is currently held.
    /// - `target`: combinable UI target currently under the pointer, if any.
    pub fn step(&mut self, now: u64, click: bool, down: bool, target: Option<T>) -> Option<ClickHoldEv<T>> {
        if click {
            self.pending = None;
            self.fired = false;
            if down {
                if let Some(t) = target {
                    self.pending = Some((now, t));
                    return None;
                }
            }
            // Non-combinable target, or press+release completed within one tick: instant click.
            return Some(ClickHoldEv::Click);
        }
        if down {
            if let Some((since, orig)) = self.pending {
                if target != Some(orig) {
                    self.pending = None;
                    self.fired = false;
                    return None;
                }
                if !self.fired && now.saturating_sub(since) >= A_HOLD_MS {
                    self.fired = true;
                    return Some(ClickHoldEv::Combine(orig));
                }
            }
            None
        } else if let Some((_, orig)) = self.pending.take() {
            let tap = !self.fired && target == Some(orig);
            self.fired = false;
            tap.then_some(ClickHoldEv::Click)
        } else {
            self.fired = false;
            None
        }
    }

    pub fn clear(&mut self) {
        self.pending = None;
        self.fired = false;
    }
}

/// The camera keys `CamKeyTracker` acts on, with the text the hint shows for each (key label, what it does). The hint is
/// built from this table, so it cannot name a key the tracker does not act on (a test walks both).
pub const CAMERA_KEYS: [(u16, &str, &str); 6] = [
    (VK_NUMPAD4, "4", "orbit"),
    (VK_NUMPAD6, "6", "orbit"),
    (VK_NUMPAD8, "8", "orbit"),
    (VK_NUMPAD2, "2", "orbit"),
    (VK_ADD, "+", "zoom"),
    (VK_SUBTRACT, "-", "zoom"),
];

/// The orbit and zoom keys of the real key map as one hint phrase, for `App::set_camera_key_hint`
/// ("Numpad 4 6 8 2 orbit, Numpad + - zoom"). Never a key that is not in `CAMERA_KEYS`.
pub fn camera_key_hint() -> String {
    let group = |what: &str| CAMERA_KEYS.iter().filter(|k| k.2 == what).map(|k| k.1).collect::<Vec<_>>().join(" ");
    format!("Numpad {} orbit, Numpad {} zoom", group("orbit"), group("zoom"))
}

/// Which camera key a virtual-key code is, if any.
pub fn is_camera_vk(vk: u16) -> bool {
    matches!(vk, VK_NUMPAD4 | VK_NUMPAD6 | VK_NUMPAD8 | VK_NUMPAD2 | VK_ADD | VK_SUBTRACT)
}

/// Tracks which camera keys are held from the key down / up stream. Feed it every key event while the studio is
/// open; `clear` it when the studio opens or closes (a key released while it was closed is never seen).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CamKeyTracker {
    held: CameraKeys,
}

impl CamKeyTracker {
    pub fn apply(&mut self, vk: u16, down: bool) {
        let h = &mut self.held;
        match vk {
            VK_NUMPAD4 => h.orbit_left = down,
            VK_NUMPAD6 => h.orbit_right = down,
            VK_NUMPAD8 => h.orbit_up = down,
            VK_NUMPAD2 => h.orbit_down = down,
            VK_ADD => h.zoom_in = down,
            VK_SUBTRACT => h.zoom_out = down,
            _ => {}
        }
    }

    pub fn keys(&self) -> CameraKeys {
        self.held
    }

    pub fn clear(&mut self) {
        self.held = CameraKeys::default();
    }
}

/// The studio actions a key binding (`key_binds` in villain-wear-render.txt) can run, by config name.
pub const BIND_ACTIONS: [(&str, Key); 15] = [
    ("tab_next", Key::TabNext),
    ("tab_prev", Key::TabPrev),
    ("cat_next", Key::CatNext),
    ("cat_prev", Key::CatPrev),
    ("var_next", Key::VarNext),
    ("var_prev", Key::VarPrev),
    ("undo", Key::Undo),
    ("redo", Key::Redo),
    ("save", Key::Save),
    ("wear", Key::Wear),
    ("reset", Key::Reset),
    ("clear_kind", Key::ClearKind),
    ("fits", Key::Fits),
    ("categories", Key::Categories),
    ("focus", Key::StudioFocus),
];

pub fn bind_action(name: &str) -> Option<Key> {
    BIND_ACTIONS.iter().find(|(n, _)| *n == name).map(|&(_, k)| k)
}

/// A key a binding must not take: the keymap, the camera keys, the open, compare and section camera keys already
/// mean something while the studio is open.
pub fn bind_reserved(vk: u16) -> bool {
    key_of(vk, false).is_some()
        || key_of(vk, true).is_some()
        || matches!(vk, 0x08 | 0x0D | 0x1B | 0x25..=0x28) // Backspace, Enter, Esc, arrows
        || [VK_F3, VK_C, VK_V, VK_NUMPAD4, VK_NUMPAD6, VK_NUMPAD8, VK_NUMPAD2, VK_ADD, VK_SUBTRACT, VK_MULTIPLY].contains(&vk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn bind_actions_are_unique_and_keys_reserved() {
        for (i, (n, k)) in BIND_ACTIONS.iter().enumerate() {
            assert!(BIND_ACTIONS[..i].iter().all(|(m, j)| m != n && j != k), "{n}");
            assert_eq!(bind_action(n), Some(*k));
        }
        assert_eq!(bind_action("nope"), None);
        assert!(bind_reserved(VK_F3) && bind_reserved(0x09) && bind_reserved(VK_NUMPAD4) && bind_reserved(0xDC));
        assert!(!bind_reserved(0x75), "F6 is free");
    }

    #[test]
    fn studio_focus_has_a_key_and_a_pad_button() {
        assert_eq!(key_of(VK_V, false), Some(Key::StudioFocus));
        assert_eq!(key_of(VK_V, true), Some(Key::StudioFocus));
        // L3: a tap (on release) is StudioFocus, no pad edge raises it
        assert!(pad_keys(0, PAD_L3, (0, 0), (0, 0)).is_empty());
        let mut l3 = TapHold::default();
        assert_eq!(l3_key(l3.step(0, true)), None);
        assert_eq!(l3_key(l3.step(100, false)), Some(Key::StudioFocus));
        assert_eq!(l3_key(l3.step(200, false)), None, "once per tap");
    }

    #[test]
    fn section_camera_switch_has_a_free_key_and_the_l3_hold() {
        // Numpad *: no studio key, no camera key, not the open or compare key
        assert!(is_section_cam_toggle_vk(VK_MULTIPLY));
        assert_eq!(key_of(VK_MULTIPLY, false), None);
        assert_eq!(key_of(VK_MULTIPLY, true), None);
        assert!(!is_camera_vk(VK_MULTIPLY));
        assert!(![VK_F3, VK_C, VK_V].contains(&VK_MULTIPLY));
        // L3 held past A_HOLD_MS switches once; the release after it is no StudioFocus
        let mut l3 = TapHold::default();
        assert_eq!(l3.step(0, true), None);
        assert_eq!(l3.step(A_HOLD_MS - 1, true), None);
        assert_eq!(l3.step(A_HOLD_MS, true), Some(TapHoldEv::Hold));
        assert_eq!(l3.step(A_HOLD_MS + 900, true), None, "once per hold");
        assert_eq!(l3_key(l3.step(A_HOLD_MS + 950, false)), None);
        // a hold cut by the menu closing never fires later
        assert_eq!(l3.step(5000, true), None);
        l3.clear();
        assert_eq!(l3.step(9000, false), None);
        // L3 is in no pad chord of ours or of the tools beside us: not LB (0x100), RB (0x200), D-pad, Start, A, R3
        assert_eq!(PAD_L3 & (0x100 | 0x200 | 0xF | PAD_START | PAD_A | PAD_R3), 0);
        assert!(PAD_MAP.iter().all(|(bit, _)| *bit != PAD_L3), "L3 raises no edge key");
    }

    #[test]
    fn no_two_keys_share_a_vk_or_a_pad_bit_and_nothing_new_collides() {
        // every vk maps to at most one Key and no Key is reachable from two different vks (shift aside)
        let mut by_key: HashMap<String, Vec<(u16, bool)>> = HashMap::new();
        for vk in 0u16..=255 {
            for shift in [false, true] {
                if let Some(k) = key_of(vk, shift) {
                    by_key.entry(format!("{k:?}")).or_default().push((vk, shift));
                }
            }
        }
        for (k, v) in &by_key {
            let vks: std::collections::HashSet<u16> = v.iter().map(|x| x.0).collect();
            assert_eq!(vks.len(), 1, "{k} is reachable from several keys: {v:?}");
        }
        assert!(by_key.contains_key("StudioFocus"));
        // StudioFocus from the pad: L3's tap (TapHold), not a PAD_MAP edge
        // reserved keys: open (F3), compare (C), and the camera keys are never studio keys
        for vk in [VK_F3, VK_C, VK_NUMPAD4, VK_NUMPAD6, VK_NUMPAD8, VK_NUMPAD2, VK_ADD, VK_SUBTRACT, VK_MULTIPLY] {
            assert_eq!(key_of(vk, false), None, "vk {vk:#x} is reserved");
        }
        // pad: each bit once, no bit is the compare button or part of the open chord with a second meaning
        let mut bits = 0u16;
        for (bit, _) in PAD_MAP {
            assert_eq!(bit.count_ones(), 1);
            assert_eq!(bits & bit, 0, "pad bit {bit:#x} used twice");
            bits |= bit;
        }
        assert_eq!(bits & (PAD_A | PAD_R3 | PAD_START | PAD_L3), 0, "A, Start and L3 are the DLL's tap / hold, R3 the compare hold");
        let keys: std::collections::HashSet<String> = PAD_MAP.iter().map(|(_, k)| format!("{k:?}")).collect();
        assert_eq!(keys.len(), PAD_MAP.len(), "a Key on two pad buttons");
        // the triggers are the camera's zoom: they raise no menu key
        assert!(pad_keys(0, 0, (0, 255), (0, 255)).is_empty());
    }

    #[test]
    fn start_tap_saves_and_hold_wears_once() {
        let mut s = StartTapHold::default();
        assert_eq!(s.step(0, true), None, "nothing on the press itself");
        assert_eq!(s.step(100, true), None);
        assert_eq!(s.step(120, false), Some(Key::Save), "a tap saves on release");
        assert_eq!(s.step(130, false), None);
        assert_eq!(s.step(200, true), None);
        assert_eq!(s.step(200 + A_HOLD_MS, true), Some(Key::Wear), "a hold asks to Wear");
        assert_eq!(s.step(1000 + A_HOLD_MS, true), None, "once per hold");
        assert_eq!(s.step(1100 + A_HOLD_MS, false), None, "the release after a hold does not save");
        // a hold cut by the studio closing never fires later
        assert_eq!(s.step(5000, true), None);
        s.clear();
        assert_eq!(s.step(9000, false), None);
        // Start is no PAD_MAP key: no edge raises Save or Wear
        assert!(pad_keys(0, PAD_START, (0, 0), (0, 0)).is_empty());
        // the keyboard: Shift + backslash is Wear, backslash alone Save
        assert_eq!(key_of(0xDC, true), Some(Key::Wear));
        assert_eq!(key_of(0xDC, false), Some(Key::Save));
    }

    #[test]
    fn camera_keys_are_tracked_held_and_cleared() {
        let mut t = CamKeyTracker::default();
        assert_eq!(t.keys(), CameraKeys::default());
        t.apply(VK_NUMPAD4, true);
        t.apply(VK_ADD, true);
        t.apply(0x41, true); // an unrelated key changes nothing
        let k = t.keys();
        assert!(k.orbit_left && k.zoom_in && !k.orbit_right && !k.zoom_out && !k.orbit_up && !k.orbit_down);
        t.apply(VK_NUMPAD4, false);
        assert!(!t.keys().orbit_left && t.keys().zoom_in);
        t.apply(VK_NUMPAD8, true);
        t.apply(VK_NUMPAD2, true);
        t.apply(VK_NUMPAD6, true);
        t.apply(VK_SUBTRACT, true);
        t.clear();
        assert_eq!(t.keys(), CameraKeys::default());
        for vk in 0u16..=255 {
            assert_eq!(is_camera_vk(vk), matches!(vk, 0x64 | 0x66 | 0x68 | 0x62 | 0x6B | 0x6D));
        }
    }
    #[test]
    fn held_navigation_repeats_and_speeds_up() {
        let mut r = HoldRepeat::default();
        let down = [false, true, false, false];
        assert!(r.step(0, down).is_empty(), "the press itself is the edge's");
        assert!(r.step(300, down).is_empty(), "no repeat before the delay");
        assert_eq!(r.step(350, down), vec![Key::Down]);
        assert!(r.step(400, down).is_empty());
        assert_eq!(r.step(460, down), vec![Key::Down]);
        // after a long hold the gap shrinks
        let mut n = 0;
        let mut t = 460;
        while t < 3000 {
            t += 10;
            n += r.step(t, down).len();
        }
        assert!(n > 40, "{n} repeats in 2.5 s");
        assert_eq!(repeat_gap_ms(3000), 30);
        // releasing stops it and the next hold waits the delay again
        assert!(r.step(3010, [false; 4]).is_empty());
        assert!(r.step(3020, down).is_empty());
        assert!(r.step(3300, down).is_empty());
    }

    #[test]
    fn click_hold_separates_quick_click_hold_combine_and_instant_controls() {
        let mut h = ClickHold::<usize>::default();
        // Non-combinable target (slider, tab, button, drag): instant click on press, never delayed.
        assert_eq!(h.step(100, true, true, None), Some(ClickHoldEv::Click));
        assert_eq!(h.step(700, false, true, None), None);
        assert_eq!(h.step(750, false, false, None), None);

        // Quick click on a combinable card: suppressed on press, fires Click on release before A_HOLD_MS.
        assert_eq!(h.step(1000, true, true, Some(3)), None);
        assert_eq!(h.step(1200, false, true, Some(3)), None);
        assert_eq!(h.step(1250, false, false, Some(3)), Some(ClickHoldEv::Click));

        // Same-tick press+release on a combinable card: fires Click immediately.
        assert_eq!(h.step(2000, true, false, Some(3)), Some(ClickHoldEv::Click));

        // Hold on a combinable card past A_HOLD_MS: fires Combine once while held, no Click on release.
        assert_eq!(h.step(3000, true, true, Some(7)), None);
        assert_eq!(h.step(3000 + A_HOLD_MS - 1, false, true, Some(7)), None);
        assert_eq!(h.step(3000 + A_HOLD_MS, false, true, Some(7)), Some(ClickHoldEv::Combine(7)));
        assert_eq!(h.step(3000 + A_HOLD_MS + 200, false, true, Some(7)), None);
        assert_eq!(h.step(3000 + A_HOLD_MS + 250, false, false, Some(7)), None);

        // Press on a combinable card then drag off before A_HOLD_MS: cancels both Combine and Click.
        assert_eq!(h.step(5000, true, true, Some(2)), None);
        assert_eq!(h.step(5100, false, true, Some(4)), None);
        assert_eq!(h.step(5600, false, true, Some(4)), None);
        assert_eq!(h.step(5650, false, false, Some(4)), None);

        // Menu close clears an in-progress hold so it never fires later.
        assert_eq!(h.step(6000, true, true, Some(5)), None);
        h.clear();
        assert_eq!(h.step(6100, false, false, Some(5)), None);
    }

}
