//! A line in the log for a frame that took far longer than the frames before it (1.9): when a
//! player says the game stutters, the log says when, how long, and what the card's memory and
//! frame generation were at that moment. `LARP_HITCH_MS` is how long a frame must take to be
//! told (65 ms unless set; 0: none told).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// The frames before one that its own time is set against.
const BEFORE: usize = 30;
/// At least this many of them, or nothing is told (the first frames, after a line was logged).
const FEWEST: usize = 10;
/// Lines told at most this often (a burst of long frames is one line, with a count).
const APART_MS: u64 = 1000;

fn threshold_ms() -> u32 {
    static MS: OnceLock<u32> = OnceLock::new();
    *MS.get_or_init(|| std::env::var("LARP_HITCH_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(65))
}

// Phase timings adapted from Vodka-RDNA #462 to this engine's queue.
#[derive(Clone, Copy)]
pub(crate) enum WaitKind {
    Pipeline,
    Submission,
    Fence,
    Maintenance,
}

static WAIT_US: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn detail_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| threshold_ms() != 0 && std::env::var_os("LARP_HITCH_DETAIL").is_some_and(|v| v == "1"))
}

pub(crate) fn waited(kind: WaitKind, us: u64) {
    if detail_enabled() {
        WAIT_US[kind as usize].fetch_add(us, Relaxed);
    }
}

pub(crate) struct WaitTimer(WaitKind, Instant);

pub(crate) fn measure_wait(kind: WaitKind) -> Option<WaitTimer> {
    detail_enabled().then(|| WaitTimer(kind, Instant::now()))
}

impl Drop for WaitTimer {
    fn drop(&mut self) {
        waited(self.0, self.1.elapsed().as_micros() as u64);
    }
}

/// The median of the frames before (in microseconds) where `gap` is a hitch at `threshold_ms`:
/// as long as the threshold at least, and the frames before it running at under half of it
/// (a loading screen, or a game that is slow throughout, is not a hitch).
pub(crate) fn hitch(gap: u32, before: &[u32], threshold_ms: u32) -> Option<u32> {
    let threshold_us = threshold_ms.saturating_mul(1000);
    if threshold_us == 0 || gap < threshold_us || before.len() < FEWEST {
        return None;
    }
    let mut sorted = before.to_vec();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    (median.saturating_mul(2) < threshold_us).then_some(median)
}

/// Called with the time between presents just measured (the last of `times`, in microseconds).
pub(crate) fn presented(times: &[u32]) {
    let waits = detail_enabled().then(|| WAIT_US.each_ref().map(|sum| sum.swap(0, Relaxed)));
    let Some((&gap, rest)) = times.split_last() else { return };
    let before = &rest[rest.len().saturating_sub(BEFORE)..];
    let Some(median) = hitch(gap, before, threshold_ms()) else { return };
    static START: OnceLock<Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + APART_MS;
    let last = LAST.load(Relaxed);
    if last != 0 && now.saturating_sub(last) < APART_MS {
        HELD.fetch_add(1, Relaxed);
        return;
    }
    LAST.store(now, Relaxed);
    let held = HELD.swap(0, Relaxed);
    let memory = crate::cardmem::last_figures().map_or_else(|| "unknown".to_owned(), |f| format!("{} of {} MB", f.used >> 20, f.budget >> 20));
    let generated = crate::dlssfg::generated_each();
    if let Some([pipeline, submission, fence, maintenance]) = waits {
        tracing::info!(
            frame = crate::frame::current(),
            pipeline_us = pipeline,
            submission_us = submission,
            fence_us = fence,
            maintenance_us = maintenance,
            "hitch: waits completed since the previous present (threads can overlap)"
        );
    }
    tracing::warn!(
        "hitch: a frame of {:.0} ms where the {} before ran at {:.1} ms (median); the card's memory {memory}; frame \
         generation {}; frame {}{}",
        f64::from(gap) / 1e3,
        before.len(),
        f64::from(median) / 1e3,
        if generated == 0 { "off".to_owned() } else { format!("{generated} generated to each") },
        crate::frame::current(),
        if held > 0 { format!(" ({held} more since the last such line, not told)") } else { String::new() },
    );
}

#[cfg(test)]
mod tests {
    use super::hitch;

    #[test]
    fn only_a_long_frame_among_quick_ones_is_a_hitch() {
        let smooth = [16_700u32; 30];
        assert_eq!(hitch(90_000, &smooth, 65), Some(16_700));
        assert_eq!(hitch(50_000, &smooth, 65), None, "under the threshold");
        assert_eq!(hitch(90_000, &smooth[..5], 65), None, "too few frames before it");
        assert_eq!(hitch(90_000, &[40_000u32; 30], 65), None, "slow throughout: not a hitch");
        assert_eq!(hitch(900_000, &smooth, 0), None, "0: off");
    }
}
