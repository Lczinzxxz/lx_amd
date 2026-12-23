//! What the card's memory pressure sent to the PC's memory goes back to the card once the
//! pressure has passed (`LARP_MEM_RECOVER=1`, off unless set; ported from Clancy 2.0, `87805ade`,
//! its `idle` mode only).
//!
//! A title buffer's host copy is made in the card's memory only while the card has room by the
//! layer's budget (`crate::cardmem::may_place`), and otherwise stays in the PC's memory for as long
//! as the title uses it. Here, once the card's use has stayed at or under [`CALM`] of its budget for
//! [`CALM_FOR_MS`], such copies that nothing but their table holds leave it, [`PER_FRAME`] bytes a
//! frame; the next read makes the copy again, on the card (`crate::shadow::recover`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::cardmem::Figures;

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "idle"))
}

/// `LARP_MEM_RECOVER` (read once).
pub(crate) fn on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = asked(std::env::var("LARP_MEM_RECOVER").ok().as_deref());
        if on {
            tracing::info!("card memory: copies placed in the PC's memory for want of room go back to the card once it is calm (LARP_MEM_RECOVER)");
        }
        on
    });
    *ON
}

/// The share of the budget, in thousandths, the use must stay at or under
/// for the calm to count.
pub(crate) const CALM: u64 = 700;
/// The share of the budget, in thousandths, past which a recovery under way
/// stops and the calm is waited for again.
pub(crate) const HOLD: u64 = 750;
/// How long the use must stay calm before copies go back.
pub(crate) const CALM_FOR_MS: u64 = 5_000;
/// The bytes of copies let go a frame (made again on the card at their next
/// read, each copying its bytes then).
pub(crate) const PER_FRAME: u64 = 32 << 20;

/// The use as thousandths of the budget; a budget of 0 is past any line.
fn milli(f: Figures) -> u64 {
    if f.budget == 0 {
        return u64::MAX;
    }
    (u128::from(f.used) * 1000 / u128::from(f.budget)).min(u128::from(u64::MAX)) as u64
}

/// The recovery's state, stepped once a frame ([`Recover::step`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Recover {
    /// When the use last went to [`CALM`] or under, while it has stayed there.
    calm_since: Option<u64>,
    /// Copies are going back.
    active: bool,
    /// The bytes still to let go this frame; below 0 while a large copy's
    /// overdraft is paid back.
    left: i64,
}

impl Recover {
    /// The frame at `now_ms`, with the card's `figures` (`None`: the system
    /// gave none, or an AMD driver's budget of 0): the bytes of copies that
    /// may be let go this frame (0 for none).
    pub(crate) fn step(&mut self, now_ms: u64, figures: Option<Figures>) -> u64 {
        let Some(f) = figures else {
            *self = Recover::default();
            return 0;
        };
        let use_milli = milli(f);
        if self.active {
            if use_milli > HOLD {
                *self = Recover::default();
                return 0;
            }
        } else if use_milli <= CALM {
            let since = *self.calm_since.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) < CALM_FOR_MS {
                return 0;
            }
            self.active = true;
            self.left = 0;
        } else {
            self.calm_since = None;
            return 0;
        }
        self.left = self.left.saturating_add(PER_FRAME as i64).min(PER_FRAME as i64);
        self.left.max(0) as u64
    }

    /// `bytes` of copies were let go this frame.
    pub(crate) fn spent(&mut self, bytes: u64) {
        self.left = self.left.saturating_sub(i64::try_from(bytes).unwrap_or(i64::MAX));
    }

    /// Whether copies are going back.
    pub(crate) fn active(&self) -> bool {
        self.active
    }
}

/// Of a frame's budget `left`, whether a copy of `bytes` may still be let go
/// with `spent` already let go: the first of the frame always (a copy larger
/// than the frame's budget overdraws it), the others while they fit.
pub(crate) fn takes(left: u64, spent: u64, bytes: u64) -> bool {
    left > 0 && (spent == 0 || spent.saturating_add(bytes) <= left)
}

static RECOVER: Mutex<Recover> = Mutex::new(Recover { calm_since: None, active: false, left: 0 });
/// The title's frame last stepped.
static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// Once a frame, before a submission starts, on the thread that submits: steps the recovery
/// and lets go of the copies it allows.
pub(crate) fn tick() {
    if !on() {
        return;
    }
    let frame = crate::frame::current();
    let last = FRAME.load(Relaxed);
    if last == frame || FRAME.compare_exchange(last, frame, Relaxed, Relaxed).is_err() {
        return;
    }
    let Ok(mut r) = RECOVER.try_lock() else { return };
    // No copy away (nearly always): the state starts over, nothing is looked at.
    if !crate::shadow::any_away() {
        *r = Recover::default();
        return;
    }
    let was = r.active();
    let left = r.step(crate::host::now_ms(), crate::cardmem::figures());
    if r.active() != was {
        tracing::info!(active = r.active(), "card memory: copies going back to the card (LARP_MEM_RECOVER)");
    }
    if left == 0 {
        return;
    }
    r.spent(crate::shadow::recover(left));
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn at(used: u64) -> Option<Figures> {
        Some(Figures { budget: 10 * GB, system: 10 * GB, used })
    }

    #[test]
    fn the_switch_is_off_unless_set() {
        assert!(!asked(None) && !asked(Some("0")) && !asked(Some(" OFF ")) && !asked(Some("")));
        assert!(asked(Some("1")) && asked(Some("idle")));
    }

    #[test]
    fn copies_go_back_only_after_the_use_stays_calm_long_enough() {
        let mut r = Recover::default();
        // Past four fifths: nothing, however long.
        for t in (0..60_000).step_by(16) {
            assert_eq!(r.step(t, at(9 * GB)), 0);
        }
        // Calm, but not long enough yet.
        let calm = 60_000;
        assert_eq!(r.step(calm, at(6 * GB)), 0);
        assert_eq!(r.step(calm + CALM_FOR_MS - 1, at(6 * GB)), 0);
        assert!(!r.active());
        // Long enough: a frame's worth.
        assert_eq!(r.step(calm + CALM_FOR_MS, at(6 * GB)), PER_FRAME);
        assert!(r.active());
    }

    #[test]
    fn a_use_over_the_calm_line_starts_the_wait_again() {
        let mut r = Recover::default();
        assert_eq!(r.step(0, at(6 * GB)), 0);
        assert_eq!(r.step(4_000, at(6 * GB)), 0);
        // Between the calm line and the hold line, before the recovery began:
        // the wait starts again.
        assert_eq!(r.step(4_500, at(7 * GB + GB / 5)), 0);
        assert_eq!(r.step(5_000, at(6 * GB)), 0);
        assert_eq!(r.step(9_999, at(6 * GB)), 0);
        assert_eq!(r.step(10_000, at(6 * GB)), PER_FRAME);
    }

    #[test]
    fn under_way_it_goes_on_to_the_hold_line_and_stops_past_it() {
        let mut r = Recover::default();
        r.step(0, at(6 * GB));
        assert_eq!(r.step(CALM_FOR_MS, at(6 * GB)), PER_FRAME);
        // The copies made on the card raise the use: under the hold line it
        // goes on.
        assert_eq!(r.step(CALM_FOR_MS + 16, at(7 * GB + GB / 5)), PER_FRAME);
        // Past it: stopped, and the calm is waited for again.
        assert_eq!(r.step(CALM_FOR_MS + 32, at(7 * GB + 3 * GB / 5)), 0);
        assert!(!r.active());
        assert_eq!(r.step(CALM_FOR_MS + 48, at(6 * GB)), 0);
        assert_eq!(r.step(2 * CALM_FOR_MS + 47, at(6 * GB)), 0);
        assert_eq!(r.step(2 * CALM_FOR_MS + 48, at(6 * GB)), PER_FRAME);
    }

    #[test]
    fn no_figures_or_a_zero_budget_hold_everything_where_it_is() {
        let mut r = Recover::default();
        r.step(0, at(GB));
        assert_eq!(r.step(CALM_FOR_MS, at(GB)), PER_FRAME);
        assert_eq!(r.step(CALM_FOR_MS + 16, None), 0);
        assert!(!r.active());
        let zero = Some(Figures { budget: 0, system: 0, used: GB });
        for t in 0..20 {
            assert_eq!(r.step(t * 1_000, zero), 0);
        }
    }

    #[test]
    fn a_large_copy_overdraws_the_frame_and_the_next_frames_pay_it_back() {
        let mut r = Recover::default();
        r.step(0, at(GB));
        let left = r.step(CALM_FOR_MS, at(GB));
        // The first copy of a frame goes whatever its size; the next only while
        // they fit.
        assert!(takes(left, 0, 3 * PER_FRAME));
        assert!(!takes(left, 3 * PER_FRAME, 1));
        assert!(takes(left, 0, PER_FRAME / 2));
        assert!(takes(left, PER_FRAME / 2, PER_FRAME / 2));
        assert!(!takes(left, PER_FRAME / 2, PER_FRAME / 2 + 1));
        r.spent(3 * PER_FRAME);
        // Two frames pay the overdraft back: nothing goes in them.
        assert_eq!(r.step(CALM_FOR_MS + 16, at(GB)), 0);
        assert_eq!(r.step(CALM_FOR_MS + 32, at(GB)), 0);
        assert!(!takes(0, 0, 1));
        assert_eq!(r.step(CALM_FOR_MS + 48, at(GB)), PER_FRAME);
    }
}
