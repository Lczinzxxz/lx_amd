//! Pure parts of the nail cards retaken on the player in the nail salon (`card_capture_target = player`, owner 12-17):
//! the nail category test, the player's look with one nail item, the salon camera check and the dress state the
//! capture driver reads instead of the takeover's. No game access here; the game side is `card_player`.

use std::collections::BTreeSet;

/// The categories whose cards are retaken in the salon.
pub fn is_nail_category(cat: &str) -> bool {
    matches!(cat, "Nails" | "Fingernails")
}

/// `original` without any nail item, plus `item` (None: the original nails stay).
pub fn nail_look(original: &[u32], is_nail: &dyn Fn(u32) -> bool, item: Option<u32>) -> Vec<u32> {
    match item {
        None => original.to_vec(),
        Some(i) => original.iter().copied().filter(|x| !is_nail(*x)).chain(std::iter::once(i)).collect(),
    }
}

/// The salon nail camera's fov band (12-11 session: fov 14; other shop cameras and gameplay are far from it).
pub const CAM_FOV_MIN: f32 = 12.0;
pub const CAM_FOV_MAX: f32 = 20.0;
/// How near the camera stands to the player's left hand (the session's focus was about 0.43 m).
pub const CAM_HAND_MAX_M: f32 = 1.0;
/// The camera must stay off this long before the salon camera counts as gone (one bad read must not restore the nails).
pub const CAM_OFF_MS: u64 = 1_500;

/// This one reading looks like the salon nail camera: a narrow lens within `CAM_HAND_MAX_M` of the left hand.
pub fn nail_cam_matches(fov: f32, cam_pos: [f32; 3], hand: Option<[f32; 3]>) -> bool {
    let Some(h) = hand else { return false };
    let d = (0..3).map(|i| (cam_pos[i] - h[i]).powi(2)).sum::<f32>().sqrt();
    fov.is_finite() && (CAM_FOV_MIN..=CAM_FOV_MAX).contains(&fov) && d.is_finite() && d <= CAM_HAND_MAX_M
}

/// The salon camera as the capture sees it: on at the first match, off after `CAM_OFF_MS` without one.
pub struct CamGate {
    on: bool,
    last_match: u64,
}

impl CamGate {
    pub const fn new() -> CamGate {
        CamGate { on: false, last_match: 0 }
    }

    pub fn step(&mut self, now: u64, matched: bool) -> bool {
        if matched {
            self.on = true;
            self.last_match = now;
        } else if self.on && now.saturating_sub(self.last_match) > CAM_OFF_MS {
            self.on = false;
        }
        self.on
    }
}

/// How long the player's worn list may lack the asked look before the card is given up.
pub const DRESS_TIMEOUT_MS: u64 = 5_000;

/// What the driver reads of the dress each tick (the takeover's `Tk` in the player's case).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DressView {
    /// 0 original look worn, 1 a change is under way, 2 the asked item is worn.
    pub kind: u8,
    pub item: u32,
    /// When `(kind, item)` last changed.
    pub since: u64,
}

pub struct DressOut {
    pub view: DressView,
    /// A look to put on the player now (one request per change).
    pub request: Option<Vec<u32>>,
    /// An item the player never wore within `DRESS_TIMEOUT_MS`.
    pub failed: Option<u32>,
}

/// Which nail the player is asked to wear and what they wear, step by step (UI thread, once per tick).
#[derive(Default)]
pub struct PlayerDress {
    original: Option<Vec<u32>>,
    target: Option<u32>,
    requested: bool,
    asked_at: u64,
    view: DressView,
}

impl PlayerDress {
    /// Wear this nail item.
    pub fn pick(&mut self, item: u32) {
        if self.target != Some(item) {
            self.target = Some(item);
            self.requested = false;
        }
    }

    /// Wear the original nails again.
    pub fn restore(&mut self) {
        if self.target.take().is_some() {
            self.requested = false;
        }
    }

    pub fn step(&mut self, now: u64, busy: bool, worn: Option<&[u32]>, is_nail: &dyn Fn(u32) -> bool) -> DressOut {
        let mut out = DressOut { view: self.view, request: None, failed: None };
        let Some(w) = worn.filter(|_| !busy) else {
            // nothing known yet: idle until a first look was read; a busy dress or an unread list holds the picture back
            let kind = if self.original.is_some() || busy { 1 } else { 0 };
            out.view = self.set_view(now, kind, if kind == 1 { self.target.unwrap_or(0) } else { 0 });
            return out;
        };
        let nails = |l: &[u32]| l.iter().copied().filter(|x| is_nail(*x)).collect::<BTreeSet<u32>>();
        if self.original.is_none() {
            self.original = Some(w.to_vec());
        }
        let original = self.original.as_deref().unwrap_or(&[]);
        let done = match self.target {
            Some(i) => w.contains(&i),
            None => nails(w) == nails(original),
        };
        if done {
            out.view = match self.target {
                Some(i) => self.set_view(now, 2, i),
                None => self.set_view(now, 0, 0),
            };
        } else if !self.requested {
            self.requested = true;
            self.asked_at = now;
            out.request = Some(nail_look(original, is_nail, self.target));
            out.view = self.set_view(now, 1, self.target.unwrap_or(0));
        } else if now.saturating_sub(self.asked_at) > DRESS_TIMEOUT_MS {
            // given up: the original nails are put back at once (a late arrival must not stay in the next picture)
            out.failed = self.target.take();
            self.requested = false;
            out.view = self.set_view(now, 1, 0);
        } else {
            out.view = self.set_view(now, 1, self.target.unwrap_or(0));
        }
        out
    }

    fn set_view(&mut self, now: u64, kind: u8, item: u32) -> DressView {
        if (self.view.kind, self.view.item) != (kind, item) {
            self.view = DressView { kind, item, since: now };
        }
        self.view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nail(x: u32) -> bool {
        (0x100..0x200).contains(&x)
    }

    #[test]
    fn categories() {
        assert!(is_nail_category("Nails") && is_nail_category("Fingernails"));
        assert!(!is_nail_category("Toenails") && !is_nail_category("Shirts"));
    }

    #[test]
    fn look_swaps_only_nails() {
        assert_eq!(nail_look(&[1, 0x101, 2], &nail, Some(0x150)), vec![1, 2, 0x150]);
        assert_eq!(nail_look(&[1, 0x101, 2], &nail, None), vec![1, 0x101, 2]);
    }

    #[test]
    fn salon_camera_reading() {
        let hand = Some([10.0, 10.0, 1.0]);
        assert!(nail_cam_matches(14.0, [10.0, 10.0, 1.43], hand));
        assert!(nail_cam_matches(18.0, [10.5, 10.0, 1.0], hand));
        assert!(!nail_cam_matches(49.5, [10.0, 10.0, 1.43], hand), "gameplay lens");
        assert!(!nail_cam_matches(14.0, [10.0, 14.0, 1.0], hand), "too far from the hand");
        assert!(!nail_cam_matches(14.0, [10.0, 10.0, 1.4], None), "no hand read");
        assert!(!nail_cam_matches(f32::NAN, [10.0, 10.0, 1.4], hand));
    }

    #[test]
    fn camera_gate_waits_before_off() {
        let mut g = CamGate::new();
        assert!(!g.step(0, false));
        assert!(g.step(100, true));
        assert!(g.step(100 + CAM_OFF_MS, false), "one miss does not end it");
        assert!(!g.step(101 + CAM_OFF_MS, false), "off after the wait");
        assert!(g.step(10_000, true));
    }

    #[test]
    fn dress_flow_pick_shown_restore() {
        let mut d = PlayerDress::default();
        let orig = [1u32, 0x101, 2];
        // first read: original kept, nothing asked, the original look is shown
        let o = d.step(0, false, Some(&orig), &nail);
        assert!(o.request.is_none() && o.view.kind == 0);
        d.pick(0x150);
        let o = d.step(10, false, Some(&orig), &nail);
        assert_eq!(o.request, Some(vec![1, 2, 0x150]));
        assert_eq!(o.view.kind, 1);
        // job runs, then the item is worn
        assert_eq!(d.step(20, true, Some(&orig), &nail).view.kind, 1);
        let o = d.step(30, false, Some(&[1, 2, 0x150]), &nail);
        assert_eq!((o.view.kind, o.view.item, o.request.is_none()), (2, 0x150, true));
        let since = o.view.since;
        assert_eq!(d.step(40, false, Some(&[1, 2, 0x150]), &nail).view.since, since, "stable while nothing changes");
        // back to the original nails
        d.restore();
        let o = d.step(50, false, Some(&[1, 2, 0x150]), &nail);
        assert_eq!(o.request, Some(vec![1, 0x101, 2]));
        assert_eq!(d.step(60, false, Some(&[1, 2, 0x101]), &nail).view.kind, 0);
    }

    #[test]
    fn item_never_worn_is_given_up_once() {
        let mut d = PlayerDress::default();
        let orig = [1u32, 0x101];
        d.step(0, false, Some(&orig), &nail);
        d.pick(0x160);
        assert!(d.step(1, false, Some(&orig), &nail).request.is_some());
        let o = d.step(2 + DRESS_TIMEOUT_MS, false, Some(&orig), &nail);
        assert_eq!(o.failed, Some(0x160));
        // the original nails are still on: nothing more is asked
        let o = d.step(3 + DRESS_TIMEOUT_MS, false, Some(&orig), &nail);
        assert!(o.failed.is_none() && o.request.is_none() && o.view.kind == 0);
    }

    #[test]
    fn unread_worn_list_asks_nothing() {
        let mut d = PlayerDress::default();
        d.pick(0x160);
        let o = d.step(0, false, None, &nail);
        assert!(o.request.is_none() && o.failed.is_none());
    }
}
