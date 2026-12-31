//! What Windows allows this process on the card, held low for a while after it fell.
//!
//! Another program that takes card memory lowers it at once. What we hold beyond the new limit then leaves while the picture stands
//! still: measured 1.7 to 3 s for 512 MiB, with the card filled up to the limit from before. Programs come and go (a video, a
//! window, an overlay), so a limit that fell counts until it has stayed away for `HOLD`.

use std::time::{Duration, Instant};

/// What we hold beyond the limit. Windows lets it lie for some seconds, then moves it out while every program stands still (1.7 s for
/// 370 MB, nine seconds after another program took 512 MB; measured 30 Dec).
pub(crate) static BEYOND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const HOLD: Duration = Duration::from_secs(120);
/// Smaller falls are Windows' own steps.
const FALL: u64 = 64 << 20;

/// The limit wobbles: it dips by 100 to 250 MB for a fifth of a second and is back (11 times in 110 s at 4K, 30 Dec). A fall is one that
/// lasts: the highest limit of the last two to three of these steps is what counts for it.
const STEP: Duration = Duration::from_millis(500);

pub(crate) struct Allowance {
    /// The highest limit of each of the last steps, and when the newest began.
    steps: [u64; 3],
    began: Option<Instant>,
    level: u64,
    low: Option<(u64, Instant)>,
}

impl Allowance {
    pub(crate) const fn new() -> Self {
        Self { steps: [0; 3], began: None, level: 0, low: None }
    }

    /// The limit without its short dips.
    fn lasting(&mut self, budget: u64, now: Instant) -> u64 {
        match self.began.map(|began| now.saturating_duration_since(began)) {
            Some(passed) if passed < STEP => self.steps[0] = self.steps[0].max(budget),
            Some(passed) if passed < 3 * STEP => {
                self.steps = [budget, self.steps[0], self.steps[1]];
                self.began = Some(now);
            }
            _ => {
                self.steps = [budget; 3];
                self.began = Some(now);
            }
        }
        self.steps.into_iter().max().unwrap_or(budget)
    }

    /// The limit to go by, and whether it has been steady: only then may memory count as free that has yet to leave.
    pub(crate) fn see(&mut self, budget: u64, now: Instant) -> (u64, bool) {
        let level = self.lasting(budget, now);
        let fell = level.saturating_add(FALL) <= self.level;
        self.level = level;
        self.low = match self.low {
            Some((low, _)) if fell => Some((low.min(level), now)),
            None if fell => Some((level, now)),
            Some((low, since)) if now.saturating_duration_since(since) < HOLD => Some((low.min(level), since)),
            _ => None,
        };
        // A dip is heeded while it is there, but not held.
        let dips = budget.saturating_add(FALL) <= level;
        self.low.map_or((budget, !dips), |(low, _)| (low.min(budget), false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn mib(mib: u64) -> u64 {
        mib << 20
    }

    /// Asks every tenth of a second from `from` to `to` (in tenths) and gives the last answer.
    fn ask(allowance: &mut Allowance, start: Instant, from: u64, to: u64, budget: u64) -> (u64, bool) {
        (from..=to).map(|tenth| allowance.see(budget, start + Duration::from_millis(tenth * 100))).last().unwrap()
    }

    #[test]
    fn a_limit_that_fell_counts_until_it_stays_away() {
        let start = Instant::now();
        let mut allowance = Allowance::new();
        assert_eq!(ask(&mut allowance, start, 0, 19, mib(14646)), (mib(14646), true));
        // It is heeded at once, and held once it lasts.
        assert_eq!(ask(&mut allowance, start, 20, 20, mib(14134)), (mib(14134), false));
        assert_eq!(ask(&mut allowance, start, 21, 139, mib(14134)), (mib(14134), false));
        // The other program lets go, and takes it again.
        assert_eq!(ask(&mut allowance, start, 140, 259, mib(14646)), (mib(14134), false));
        assert_eq!(ask(&mut allowance, start, 260, 379, mib(14134)), (mib(14134), false));
        assert_eq!(ask(&mut allowance, start, 380, 1460, mib(14646)), (mib(14134), false));
        assert_eq!(ask(&mut allowance, start, 1461, 1500, mib(14646)), (mib(14646), true));
    }

    #[test]
    fn a_short_dip_is_heeded_but_not_held() {
        let start = Instant::now();
        let mut allowance = Allowance::new();
        ask(&mut allowance, start, 0, 30, mib(13950));
        assert_eq!(ask(&mut allowance, start, 31, 33, mib(13720)), (mib(13720), false));
        assert_eq!(ask(&mut allowance, start, 34, 60, mib(13950)), (mib(13950), true));
    }

    #[test]
    fn a_limit_that_stays_low_is_steady_again() {
        let start = Instant::now();
        let mut allowance = Allowance::new();
        ask(&mut allowance, start, 0, 10, 8 << 30);
        assert_eq!(ask(&mut allowance, start, 11, 40, 6 << 30), (6 << 30, false));
        assert_eq!(ask(&mut allowance, start, 41, 1300, 6 << 30), (6 << 30, true));
    }
}
