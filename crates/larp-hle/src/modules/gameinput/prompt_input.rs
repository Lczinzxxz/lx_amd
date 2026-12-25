//! The glyphs follow real input activity, independently of the merged virtual pad.

use super::{KeyState, PADS, PadState};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Family {
    Xbox = 0,
    PlayStation = 1,
    #[default]
    Keyboard = 2,
}

static ACTIVE: AtomicU8 = AtomicU8::new(Family::Keyboard as u8);

pub(in crate::modules) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LX_DXR_CONTROL_GLYPHS_AUTO").is_some_and(|v| v == "1"))
}

pub(in crate::modules) fn active() -> Family {
    match ACTIVE.load(Ordering::Relaxed) {
        0 => Family::Xbox,
        1 => Family::PlayStation,
        _ => Family::Keyboard,
    }
}

/// The same family used by the game's native glyphs, including fixed profiles.
pub(crate) fn hint_family() -> Option<Family> {
    if enabled() {
        return Some(active());
    }
    static FIXED: OnceLock<Option<Family>> = OnceLock::new();
    *FIXED.get_or_init(|| {
        // Combined file name hints the family it was built for.
        if let Some(path) = std::env::var_os("LX_DXR_CONTROL_GLYPHS_FILE") {
            if let Some(family) = family_from_file(&path) {
                return Some(family);
            }
        }
        // A per-family override pins that family.
        for (env, family) in [
            ("LX_DXR_CONTROL_GLYPHS_XBOX_FILE", Family::Xbox),
            ("LX_DXR_CONTROL_GLYPHS_PLAYSTATION_FILE", Family::PlayStation),
            ("LX_DXR_CONTROL_GLYPHS_KEYBOARD_FILE", Family::Keyboard),
        ] {
            if std::env::var_os(env).is_some() {
                return Some(family);
            }
        }
        None
    })
}

fn family_from_file(path: &std::ffi::OsStr) -> Option<Family> {
    let profile = std::path::Path::new(path).file_name()?.to_str()?;
    match profile.to_ascii_lowercase().as_str() {
        "lx-controles-playstation.gfx" => Some(Family::PlayStation),
        "lx-controles-xbox.gfx" => Some(Family::Xbox),
        "lx-controles-keyboard.gfx" => Some(Family::Keyboard),
        _ => None,
    }
}

pub(super) fn set_active(family: Family) {
    ACTIVE.store(family as u8, Ordering::Relaxed);
    tracing::info!(?family, "native prompt input device changed");
}

#[derive(Default)]
pub(super) struct Tracker {
    active: Family,
    slot: Option<usize>,
    keys: [u64; 4],
    previous: [Option<(Family, PadState)>; PADS],
    engaged: [u8; PADS],
    observed_input: bool,
}

impl Tracker {
    pub(super) fn observe(
        &mut self,
        pads: [Option<(Family, PadState)>; PADS],
        keys: &[KeyState],
        mouse: bool,
    ) -> Family {
        let mut held = [0u64; 4];
        for key in keys {
            let code = usize::from(key.virtual_key);
            held[code / 64] |= 1 << (code % 64);
        }
        let keyboard = mouse || held.iter().zip(self.keys).any(|(now, before)| now & !before != 0);
        self.keys = held;
        let mut pad_activity = None;
        for (slot, current) in pads.iter().enumerate() {
            let old = self.previous[slot];
            if old.map(|(family, _)| family) != current.map(|(family, _)| family) {
                self.engaged[slot] = 0;
            }
            if let Some((family, pad)) = *current {
                let old_buttons = old.filter(|(previous, _)| *previous == family).map_or(0, |(_, previous)| previous.buttons);
                let new_axis = analog_engaged(pad, &mut self.engaged[slot]);
                if new_axis || pad.buttons & !old_buttons != 0 {
                    pad_activity.get_or_insert((slot, family));
                }
            }
        }
        self.previous = pads;

        if keyboard {
            self.active = Family::Keyboard;
            self.slot = None;
            self.observed_input = true;
        } else if let Some((slot, family)) = pad_activity {
            self.active = family;
            self.slot = Some(slot);
            self.observed_input = true;
        } else if !self.observed_input || self.slot.is_some_and(|slot| {
            pads[slot].is_none_or(|(family, _)| family != self.active)
        }) {
            let connected = pads.iter().enumerate().find_map(|(slot, pad)| pad.map(|(family, _)| (slot, family)));
            (self.slot, self.active) = connected.map_or((None, Family::Keyboard), |(slot, family)| (Some(slot), family));
        }
        self.active
    }
}

/// A stick or trigger already in use cannot change the prompt back after a
/// keyboard action. It must first go through its neutral range.
fn analog_engaged(pad: PadState, engaged: &mut u8) -> bool {
    let mut started = false;
    let axes = [pad.left_trigger, pad.right_trigger, pad.left_x, pad.left_y, pad.right_x, pad.right_y];
    for (index, value) in axes.into_iter().enumerate() {
        let mask = 1 << index;
        if !value.is_finite() || value.abs() <= 0.20 {
            *engaged &= !mask;
        } else if value.abs() >= 0.34 && *engaged & mask == 0 {
            *engaged |= mask;
            started = true;
        }
    }
    started
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_stick_does_not_steal_prompts_back_from_the_keyboard() {
        let mut tracker = Tracker::default();
        let ps = |left_x| Some((Family::PlayStation, PadState { left_x, ..Default::default() }));
        let w = KeyState { virtual_key: b'W', ..Default::default() };

        assert_eq!(tracker.observe([ps(0.68), None, None, None], &[], false), Family::PlayStation);
        assert_eq!(tracker.observe([ps(0.69), None, None, None], &[w], false), Family::Keyboard);
        assert_eq!(tracker.observe([ps(0.86), None, None, None], &[w], false), Family::Keyboard);
        assert_eq!(tracker.observe([ps(0.23), None, None, None], &[], false), Family::Keyboard);
        assert_eq!(tracker.observe([ps(0.66), None, None, None], &[], false), Family::Keyboard);
        assert_eq!(tracker.observe([ps(0.11), None, None, None], &[], false), Family::Keyboard);
        assert_eq!(tracker.observe([ps(0.26), None, None, None], &[], false), Family::Keyboard);
        assert_eq!(tracker.observe([ps(0.50), None, None, None], &[], false), Family::PlayStation);
    }

    #[test]
    fn controls_follow_recent_activity_ignoring_idle_pads_and_stick_drift() {
        let mut tracker = Tracker::default();
        let playstation = Some((Family::PlayStation, PadState::default()));
        let xbox = Some((Family::Xbox, PadState::default()));
        assert_eq!(tracker.observe([None; PADS], &[], false), Family::Keyboard);
        assert_eq!(tracker.observe([playstation, xbox, None, None], &[], false), Family::PlayStation);
        let a = Some((Family::Xbox, PadState { buttons: super::super::A, ..Default::default() }));
        assert_eq!(tracker.observe([playstation, a, None, None], &[], false), Family::Xbox);
        let enter = KeyState { virtual_key: 13, ..Default::default() };
        assert_eq!(tracker.observe([playstation, a, None, None], &[enter], false), Family::Keyboard);
        let drift = Some((Family::PlayStation, PadState { left_x: 0.08, ..Default::default() }));
        assert_eq!(tracker.observe([drift, xbox, None, None], &[], false), Family::Keyboard);
        let tilt = Some((Family::PlayStation, PadState { left_x: 0.65, ..Default::default() }));
        assert_eq!(tracker.observe([tilt, xbox, None, None], &[], false), Family::PlayStation);
        assert_eq!(tracker.observe([None, xbox, None, None], &[], false), Family::Xbox);
        assert_eq!(tracker.observe([None, xbox, None, None], &[], true), Family::Keyboard);
    }
}
