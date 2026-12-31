//! Pure decision of `card_capture::owner_input`: which part of one menu frame's input means the owner is at the
//! controls. Std only. Unattended capture runs (12-12 05:31:07, 05:45:17) ended photo sessions with
//! `why=owner_input` with nobody present; a pointer that appears or disappears (menu canvas republish, focus change)
//! counted as a move, and so did sub-pixel float noise from the window-to-canvas mapping. Neither is the owner.
//! Real input (keys, pad, buttons, wheel, typing, a move of a whole pixel or more) still fires at once.

/// A pointer step below this many canvas pixels (both axes) is rescaling noise, not a hand on the mouse.
pub const MOVE_PX: f32 = 1.0;
/// One diagnostic line per this many ms at most.
pub const LOG_EVERY_MS: u64 = 1_000;

/// What one frame carried, reduced to what the decision reads.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub pos: Option<(f32, f32)>,
    pub keys: usize,
    pub pad: bool,
    pub compare_held: bool,
    pub click: bool,
    pub button_down: bool,
    pub wheel: bool,
    pub typed: bool,
}

#[derive(Default)]
pub struct Tracker {
    /// The last pointer place the owner could have put it at (updated by real steps and the first sighting).
    last: Option<(f32, f32)>,
    fired_before: bool,
    last_log: Option<u64>,
}

impl Tracker {
    pub const fn new_const() -> Tracker {
        Tracker { last: None, fired_before: false, last_log: None }
    }

    /// The menu is closed: forget the pointer place. The menu or game may warp the cursor (window centre) as it opens,
    /// so the first sample after the next open is a new baseline, not a move. Keys, pad, clicks etc are unaffected.
    pub fn menu_closed(&mut self) {
        self.last = None;
    }

    /// The field that says the owner is there, None = nobody.
    pub fn fired(&mut self, f: &Frame) -> Option<&'static str> {
        let mut moved = false;
        if let Some((x, y)) = f.pos {
            match self.last {
                Some((lx, ly)) if (x - lx).abs() >= MOVE_PX || (y - ly).abs() >= MOVE_PX => {
                    moved = true;
                    self.last = Some((x, y));
                }
                Some(_) => {}
                // first sighting (or back after the pointer was away): where it is, not a move
                None => self.last = Some((x, y)),
            }
        }
        // a pointer that is gone keeps its last place: coming back to the same spot is no move
        if moved {
            Some("pointer_moved")
        } else if f.keys > 0 {
            Some("keys")
        } else if f.pad {
            Some("pad")
        } else if f.compare_held {
            Some("compare_held")
        } else if f.click {
            Some("click")
        } else if f.button_down {
            Some("button_down")
        } else if f.wheel {
            Some("wheel")
        } else if f.typed {
            Some("typed")
        } else {
            None
        }
    }

    /// Whether a diagnostic line is due for this result: on the transition to firing, at most once per `LOG_EVERY_MS`.
    pub fn log_due(&mut self, fired: bool, now: u64) -> bool {
        let rising = fired && !self.fired_before;
        self.fired_before = fired;
        if rising && self.last_log.map_or(true, |t| now.saturating_sub(t) >= LOG_EVERY_MS) {
            self.last_log = Some(now);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(p: Option<(f32, f32)>) -> Frame {
        Frame { pos: p, ..Frame::default() }
    }

    #[test]
    fn pointer_appearing_and_disappearing_is_no_move() {
        let mut t = Tracker::default();
        assert_eq!(t.fired(&at(Some((100.0, 50.0)))), None, "first sighting");
        assert_eq!(t.fired(&at(None)), None, "pointer gone (canvas republish, focus change)");
        assert_eq!(t.fired(&at(Some((100.0, 50.0)))), None, "pointer back on the same spot");
        assert_eq!(t.fired(&at(None)), None);
        assert_eq!(t.fired(&at(None)), None);
    }

    #[test]
    fn subpixel_noise_is_no_move_but_a_pixel_step_is() {
        let mut t = Tracker::default();
        t.fired(&at(Some((100.0, 50.0))));
        assert_eq!(t.fired(&at(Some((100.4, 50.3)))), None);
        assert_eq!(t.fired(&at(Some((99.7, 50.0)))), None);
        assert_eq!(t.fired(&at(Some((101.0, 50.0)))), Some("pointer_moved"));
        // a slow drift adds up: the reference moved with the step
        assert_eq!(t.fired(&at(Some((101.6, 50.0)))), None);
        assert_eq!(t.fired(&at(Some((102.1, 50.0)))), Some("pointer_moved"));
    }

    #[test]
    fn a_real_move_after_the_pointer_returned_elsewhere_still_fires() {
        let mut t = Tracker::default();
        t.fired(&at(Some((100.0, 50.0))));
        t.fired(&at(None));
        assert_eq!(t.fired(&at(Some((400.0, 300.0)))), Some("pointer_moved"));
    }

    #[test]
    fn menu_open_warp_to_centre_is_no_move_but_next_real_move_fires() {
        let mut t = Tracker::default();
        t.fired(&at(Some((300.0, 200.0))));
        // menu closes, game warps the cursor, menu opens again with the pointer at the window centre
        t.menu_closed();
        t.menu_closed();
        assert_eq!(t.fired(&at(Some((1280.0, 683.0)))), None, "warp sample is the new baseline");
        assert_eq!(t.fired(&at(Some((1280.0, 683.0)))), None);
        assert_eq!(t.fired(&at(Some((1290.0, 683.0)))), Some("pointer_moved"));
        // other input is unchanged by a re-baseline
        t.menu_closed();
        assert_eq!(t.fired(&Frame { keys: 1, ..at(Some((5.0, 5.0))) }), Some("keys"));
    }

    #[test]
    fn real_input_always_fires_and_names_its_field() {
        let mut t = Tracker::default();
        let base = at(Some((1.0, 1.0)));
        assert_eq!(t.fired(&Frame { keys: 1, ..base.clone() }), Some("keys"));
        assert_eq!(t.fired(&Frame { pad: true, ..base.clone() }), Some("pad"));
        assert_eq!(t.fired(&Frame { compare_held: true, ..base.clone() }), Some("compare_held"));
        assert_eq!(t.fired(&Frame { click: true, ..base.clone() }), Some("click"));
        assert_eq!(t.fired(&Frame { button_down: true, ..base.clone() }), Some("button_down"));
        assert_eq!(t.fired(&Frame { wheel: true, ..base.clone() }), Some("wheel"));
        assert_eq!(t.fired(&Frame { typed: true, ..base }), Some("typed"));
    }

    #[test]
    fn log_is_on_the_rising_edge_and_rate_limited() {
        let mut t = Tracker::default();
        assert!(t.log_due(true, 5_000));
        assert!(!t.log_due(true, 5_010), "still firing");
        assert!(!t.log_due(false, 5_020));
        assert!(!t.log_due(true, 5_500), "too soon");
        assert!(!t.log_due(false, 5_600));
        assert!(t.log_due(true, 6_100));
    }
}
