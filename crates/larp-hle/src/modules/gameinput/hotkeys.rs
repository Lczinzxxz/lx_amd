//! Controller hotkeys (`LARP_PAD_HOTKEYS`): a held combination of pad
//! buttons runs one of Larp's actions instead of reaching the title.
//!
//! The value is a list of `action=button+button`, split by `,` or `;`, for
//! example `first_person=create+touchpad, settings=lb+rb+view`. Unset, `none`
//! or empty: no hotkey (LX keeps the pads as they were; Create and the
//! touchpad click stay the title's Select).
//!
//! Actions: `first_person` (as F7), `settings` (as F10).
//! Buttons: `a`/`cross`, `b`/`circle`, `x`/`square`, `y`/`triangle`,
//! `lb`/`l1`, `rb`/`r1`, `lt`/`l2`, `rt`/`r2` (past half way), `ls`/`l3`,
//! `rs`/`r3`, `view`/`select`/`back`, `menu`/`start`/`options`, `up`,
//! `down`, `left`, `right`, on PlayStation pads `create`/`share` and
//! `touchpad` (its click), and where the pad and its input path give them
//! `guide`, `misc`, `paddle_r1`/`p1`, `paddle_l1`/`p3`, `paddle_r2`/`p2`,
//! `paddle_l2`/`p4` (`super::bindings`, `docs/controls-and-input.md`).
//!
//! A combination fires once when its last button goes down while the
//! others are held. From then until its buttons are let go, they are kept
//! from the title (the touchpad's click with them: no Select, no split-click
//! Menu), so the press that fires an action does not also act in the game.
//! Create also gives the title's View, so a combination that starts with it
//! reaches the title as Select until its last button goes down.

use std::sync::{LazyLock, Mutex};

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VIEW,
    X, Y,
};
use crate::settings as menu;

/// The PlayStation pad's Create (DualShock 4: Share) button, besides the View
/// it gives the title (under SDL, any pad's Back).
pub(crate) const CREATE: u32 = 0x4000_0000;
/// The PlayStation pad's touchpad click, besides the View (or split-click
/// Menu) it gives the title.
pub(crate) const TOUCHPAD: u32 = 0x2000_0000;
/// The triggers past half way, for combinations and bindings only.
pub(super) const LT: u32 = 0x1000_0000;
pub(super) const RT: u32 = 0x0800_0000;
/// The extra buttons some pads have, past the console pad's, as SDL and the
/// PlayStation pads' own reports give them (`super::bindings`); never the
/// title's. Guide: Xbox / PS button. Misc: the Xbox Series pads' Share, the
/// DualSense's mute. The paddles as SDL names them: R1 and L1 the upper (or
/// only) one under each hand (Xbox Elite P1 and P3, DualSense Edge's back
/// buttons), R2 and L2 the lower (Elite P2 and P4, the Edge's Fn buttons).
pub(crate) const GUIDE: u32 = 0x0100_0000;
pub(crate) const MISC: u32 = 0x0200_0000;
pub(crate) const PADDLE_R1: u32 = 0x0001_0000;
pub(crate) const PADDLE_L1: u32 = 0x0002_0000;
pub(crate) const PADDLE_R2: u32 = 0x0004_0000;
pub(crate) const PADDLE_L2: u32 = 0x0008_0000;
pub(crate) const EXTRA: u32 = GUIDE | MISC | PADDLE_R1 | PADDLE_L1 | PADDLE_R2 | PADDLE_L2;
/// Bits of ours in [`PadState::buttons`], taken off before the title reads it.
pub(crate) const OURS: u32 = CREATE | TOUCHPAD | EXTRA;

/// The default: no combination.
const DEFAULT: &str = "none";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    /// Every button of the combination.
    buttons: u32,
    /// The settings-menu action it runs (`crate::settings`'s bits).
    action: u32,
}

fn action(name: &str) -> Option<u32> {
    match name {
        "first_person" | "firstperson" | "first-person" => Some(menu::FIRST_PERSON),
        "settings" | "menu" | "settings_menu" => Some(menu::TOGGLE),
        _ => None,
    }
}

fn button(name: &str) -> Option<u32> {
    Some(match name {
        "a" | "cross" => A,
        "b" | "circle" => B,
        "x" | "square" => X,
        "y" | "triangle" => Y,
        "lb" | "l1" => LEFT_SHOULDER,
        "rb" | "r1" => RIGHT_SHOULDER,
        "lt" | "l2" => LT,
        "rt" | "r2" => RT,
        "ls" | "l3" => LEFT_STICK,
        "rs" | "r3" => RIGHT_STICK,
        "view" | "select" | "back" => VIEW,
        "menu" | "start" | "options" => MENU,
        "up" => UP,
        "down" => DOWN,
        "left" => LEFT,
        "right" => RIGHT,
        "create" | "share" => CREATE,
        "touchpad" | "touch" => TOUCHPAD,
        "guide" | "ps" | "home" => GUIDE,
        "misc" | "mute" => MISC,
        "paddle_r1" | "p1" => PADDLE_R1,
        "paddle_l1" | "p3" => PADDLE_L1,
        "paddle_r2" | "p2" => PADDLE_R2,
        "paddle_l2" | "p4" => PADDLE_L2,
        _ => return None,
    })
}

/// The bindings in `value` (`None`: unset, the default). Entries that do not
/// parse are left out, each with a warning.
fn parse(value: Option<&str>) -> Vec<Binding> {
    let text = value.unwrap_or(DEFAULT).trim().to_ascii_lowercase();
    if text.is_empty() || text == "none" || text == "off" || text == "0" {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entry in text.split([',', ';']).map(str::trim).filter(|e| !e.is_empty()) {
        let parsed = entry.split_once('=').and_then(|(name, combo)| {
            let action = action(name.trim())?;
            let mut buttons = 0;
            for part in combo.split('+').map(str::trim) {
                buttons |= button(part)?;
            }
            // One button alone would take that button from the title for good.
            (buttons.count_ones() >= 2).then_some(Binding { buttons, action })
        });
        match parsed {
            Some(b) => out.push(b),
            None => tracing::warn!(entry, "LARP_PAD_HOTKEYS: left out (action=button+button, two buttons at least)"),
        }
    }
    out
}

/// A pad's buttons with the triggers as bits.
pub(super) fn held(pad: &PadState) -> u32 {
    pad.buttons | if pad.left_trigger > 0.5 { LT } else { 0 } | if pad.right_trigger > 0.5 { RT } else { 0 }
}

/// What the title must not see of a combination's buttons: the triggers stay
/// (analog), the touchpad takes the View and Menu its click gives.
fn kept_from_title(buttons: u32) -> u32 {
    let mut bits = buttons & !(LT | RT);
    if bits & TOUCHPAD != 0 {
        bits |= VIEW | MENU;
    }
    bits
}

#[derive(Default)]
struct Tracker {
    /// Per pad: the buttons held at the last poll.
    before: [u32; PADS],
    /// Per pad: the buttons of combinations that fired and are still held.
    latched: [u32; PADS],
}

impl Tracker {
    /// One poll: the actions fired, and `pads` with the buttons of fired
    /// combinations kept from the title.
    fn step(&mut self, bindings: &[Binding], pads: &mut [Option<PadState>; PADS]) -> u32 {
        let mut actions = 0;
        for (slot, pad) in pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                self.before[slot] = 0;
                self.latched[slot] = 0;
                continue;
            };
            let now = held(pad);
            let newly = now & !self.before[slot];
            for b in bindings {
                if now & b.buttons == b.buttons && newly & b.buttons != 0 {
                    actions |= b.action;
                    self.latched[slot] |= b.buttons;
                }
            }
            // A latch ends once all of its buttons are up.
            if now & self.latched[slot] == 0 {
                self.latched[slot] = 0;
            }
            if self.latched[slot] != 0 {
                pad.buttons &= !kept_from_title(self.latched[slot] & now);
            }
            self.before[slot] = now;
        }
        actions
    }
}

static BINDINGS: LazyLock<Vec<Binding>> = LazyLock::new(|| {
    let value = std::env::var("LARP_PAD_HOTKEYS").ok();
    let bindings = parse(value.as_deref());
    tracing::info!(
        value = value.as_deref().unwrap_or(DEFAULT),
        count = bindings.len(),
        "controller hotkeys (LARP_PAD_HOTKEYS)"
    );
    bindings
});
static TRACKER: LazyLock<Mutex<Tracker>> = LazyLock::new(Mutex::default);

/// One poll of the host's pads: the settings-menu actions the hotkeys fired.
/// The buttons of a fired combination are taken out of `pads`.
pub(super) fn apply(pads: &mut [Option<PadState>; PADS]) -> u32 {
    if BINDINGS.is_empty() {
        return 0;
    }
    super::lock(&TRACKER).step(&BINDINGS, pads)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMBO: &str = "first_person=create+touchpad";

    fn pad(buttons: u32) -> [Option<PadState>; PADS] {
        let mut pads = [None; PADS];
        pads[0] = Some(PadState { buttons, ..Default::default() });
        pads
    }

    #[test]
    fn no_hotkey_unless_one_is_asked_for() {
        assert!(parse(None).is_empty());
        assert_eq!(parse(Some(COMBO)), vec![Binding { buttons: CREATE | TOUCHPAD, action: menu::FIRST_PERSON }]);
        assert!(parse(Some("none")).is_empty());
        assert!(parse(Some("")).is_empty());
    }

    #[test]
    fn a_list_parses_names_and_aliases_and_leaves_out_bad_entries() {
        let got = parse(Some("First_Person = Select + R3; settings=l1+r1+options, bogus=a+b, first_person=a, first_person=a+nope"));
        assert_eq!(
            got,
            vec![
                Binding { buttons: VIEW | RIGHT_STICK, action: menu::FIRST_PERSON },
                Binding { buttons: LEFT_SHOULDER | RIGHT_SHOULDER | MENU, action: menu::TOGGLE },
            ]
        );
    }

    #[test]
    fn create_then_touchpad_fires_once_and_hides_the_touchpads_select() {
        let bindings = parse(Some(COMBO));
        let mut t = Tracker::default();
        // Create alone: nothing fires; Create is ours, taken off later.
        let mut p = pad(CREATE);
        assert_eq!(t.step(&bindings, &mut p), 0);
        // The touchpad clicked (View and the touchpad bit): fires, no View for the title.
        let mut p = pad(CREATE | TOUCHPAD | VIEW);
        assert_eq!(t.step(&bindings, &mut p), menu::FIRST_PERSON);
        assert_eq!(p[0].unwrap().buttons & (VIEW | MENU | TOUCHPAD), 0);
        // Still held: no second fire, still hidden.
        let mut p = pad(CREATE | TOUCHPAD | VIEW);
        assert_eq!(t.step(&bindings, &mut p), 0);
        assert_eq!(p[0].unwrap().buttons & VIEW, 0);
        // Create let go, the touchpad still down: stays hidden until it is up.
        let mut p = pad(TOUCHPAD | VIEW);
        assert_eq!(t.step(&bindings, &mut p), 0);
        assert_eq!(p[0].unwrap().buttons & VIEW, 0);
        // All up, then a touchpad click alone is Select again.
        let mut p = pad(0);
        t.step(&bindings, &mut p);
        let mut p = pad(TOUCHPAD | VIEW);
        assert_eq!(t.step(&bindings, &mut p), 0);
        assert_eq!(p[0].unwrap().buttons & VIEW, VIEW);
    }

    #[test]
    fn a_split_click_menu_under_create_is_hidden_too() {
        let bindings = parse(Some(COMBO));
        let mut t = Tracker::default();
        t.step(&bindings, &mut pad(CREATE));
        let mut p = pad(CREATE | TOUCHPAD | MENU);
        assert_eq!(t.step(&bindings, &mut p), menu::FIRST_PERSON);
        assert_eq!(p[0].unwrap().buttons & MENU, 0);
    }

    #[test]
    fn xbox_view_alone_stays_view_and_triggers_can_be_part_of_a_combo() {
        let bindings = parse(Some("first_person=lt+view"));
        let mut t = Tracker::default();
        let mut p = pad(VIEW);
        assert_eq!(t.step(&bindings, &mut p), 0);
        assert_eq!(p[0].unwrap().buttons, VIEW);
        t.step(&bindings, &mut pad(0));
        let mut p = [None; PADS];
        p[0] = Some(PadState { left_trigger: 1.0, ..Default::default() });
        assert_eq!(t.step(&bindings, &mut p), 0);
        p[0] = Some(PadState { buttons: VIEW, left_trigger: 1.0, ..Default::default() });
        assert_eq!(t.step(&bindings, &mut p), menu::FIRST_PERSON);
        let after = p[0].unwrap();
        assert_eq!(after.buttons & VIEW, 0);
        assert_eq!(after.left_trigger, 1.0, "the trigger stays the title's");
    }

    #[test]
    fn pads_are_tracked_apart() {
        let bindings = parse(Some(COMBO));
        let mut t = Tracker::default();
        let mut p = [None; PADS];
        p[0] = Some(PadState { buttons: CREATE, ..Default::default() });
        p[1] = Some(PadState { buttons: TOUCHPAD | VIEW, ..Default::default() });
        t.step(&bindings, &mut p);
        p[1] = Some(PadState { buttons: TOUCHPAD | VIEW, ..Default::default() });
        assert_eq!(t.step(&bindings, &mut p), 0, "Create on one pad, the touchpad on another");
    }
}
