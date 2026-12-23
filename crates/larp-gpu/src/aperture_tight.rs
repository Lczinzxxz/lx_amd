//! LARP aperture back-off state — pure helper, caller wires it into the send path.
//!
//! Env knobs:
//!   LARP_APERTURE_TIGHT_PCT   threshold percentage (0 disables, default 0)
//!   LARP_APERTURE_TIGHT_HYST  hysteresis points (default 10)
//!   LARP_APERTURE_TIGHT_MIN_MS minimum milliseconds between D3DKMT queries (default 100)
//!
//! Pure Rust, no OS deps — the caller supplies the usage_pct it measured.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

static TIGHT: AtomicBool = AtomicBool::new(false);
static LAST_USAGE: AtomicU32 = AtomicU32::new(0);
static LAND_AT_SEND_COUNT: AtomicU64 = AtomicU64::new(0);

fn env_u32(key: &str, dflt: u32) -> u32 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(dflt)
}

/// Hi watermark. 0 disables the gate entirely.
pub fn threshold_pct() -> u32 { env_u32("LARP_APERTURE_TIGHT_PCT", 0) }

/// Hysteresis in whole percentage points. Lo = hi - hyst.
pub fn hysteresis_pct() -> u32 { env_u32("LARP_APERTURE_TIGHT_HYST", 10) }

/// Minimum interval (ms) between D3DKMTQueryStatistics calls.
pub fn min_sample_ms() -> u32 { env_u32("LARP_APERTURE_TIGHT_MIN_MS", 100) }

/// Caller-side gate: whole feature is off when the threshold is zero.
pub fn enabled() -> bool { threshold_pct() != 0 }

/// Feed a fresh sample. Returns the new tight state.
pub fn update(usage_pct: u32) -> bool {
    LAST_USAGE.store(usage_pct, Ordering::Relaxed);
    let hi = threshold_pct();
    if hi == 0 {
        TIGHT.store(false, Ordering::Relaxed);
        return false;
    }
    let lo = hi.saturating_sub(hysteresis_pct());
    let was = TIGHT.load(Ordering::Relaxed);
    let now = if was { usage_pct >= lo } else { usage_pct >= hi };
    TIGHT.store(now, Ordering::Relaxed);
    now
}

/// True while the segment is above the hi watermark (with hysteresis).
pub fn is_tight() -> bool { TIGHT.load(Ordering::Relaxed) }

pub fn last_usage_pct() -> u32 { LAST_USAGE.load(Ordering::Relaxed) }

/// Call sites that force the wait-for-land-at-send path bump this counter.
pub fn note_land_at_send() { LAND_AT_SEND_COUNT.fetch_add(1, Ordering::Relaxed); }
pub fn land_at_send_count() -> u64 { LAND_AT_SEND_COUNT.load(Ordering::Relaxed) }

/// Caller policy: port of commit 6fa8ab7 — only force the landing on the
/// submitting thread while the queue still has <= 32 landed flights.
pub const MAX_LANDED_FOR_FORCED_SETTLE: usize = 32;

/// Caller policy: port of commit b084391 — keep at most this many idle host
/// lists while the segment is tight.
pub const IDLE_HOSTLISTS_WHEN_TIGHT: usize = 64;

/// Caller policy: port of commit 47bbbc1 — default LARP_LATE_WAIT_LISTS the
/// tuned low-end scripts land on; motor-amd default stays off.
pub const DEFAULT_LATE_WAIT_LISTS: u32 = 96;

#[cfg(test)]
mod tests {
    use super::*;

    fn reset() {
        TIGHT.store(false, Ordering::Relaxed);
        LAST_USAGE.store(0, Ordering::Relaxed);
    }

    #[test]
    fn off_by_default() {
        reset();
        unsafe { std::env::remove_var("LARP_APERTURE_TIGHT_PCT"); }
        assert!(!enabled());
        assert!(!update(99));
    }

    #[test]
    fn hysteresis_latches() {
        reset();
        unsafe {
            std::env::set_var("LARP_APERTURE_TIGHT_PCT", "80");
            std::env::set_var("LARP_APERTURE_TIGHT_HYST", "10");
        }
        assert!(!update(79));
        assert!(update(81));
        assert!(update(75));
        assert!(!update(69));
        unsafe {
            std::env::remove_var("LARP_APERTURE_TIGHT_PCT");
            std::env::remove_var("LARP_APERTURE_TIGHT_HYST");
        }
    }
}
