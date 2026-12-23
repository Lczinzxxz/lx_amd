//! LARP low-end knobs — single source of env parsing for the low-end profile.
//!
//! Each knob defaults to off; the launcher decides which to set before
//! handing control to the loader. Other modules call these helpers instead
//! of re-implementing std::env::var parsing.
//!
//! Env:
//!   LARP_LATE_WAIT_LISTS   late-queue list cap (0 default = feature off).
//!   LARP_SEGMENT_TIGHT     aperture tight threshold %, 0 default = off.
//!   LARP_LOW_EARLY_MB      MiB reserved early in the low address range (0 default = off).
//!   LARP_RELAY_PRIORITY    1 to raise relay thread priority (default 0).
//!   LARP_FRAMEGEN_WAIT     1 to add a fence wait before the FG proxy (default 0).
//!   LARP_PLACED_NORMAL     1 to clear placed-view padding bytes (default 0).
//!   LARP_BVH_BUILDER       1 to enable the compute BVH builder path (default 0).

fn env_u32(key: &str, dflt: u32) -> u32 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(dflt)
}

fn env_flag(key: &str) -> bool { env_u32(key, 0) != 0 }

pub fn late_wait_lists() -> u32   { env_u32("LARP_LATE_WAIT_LISTS", 0) }
pub fn segment_tight_pct() -> u32 { env_u32("LARP_SEGMENT_TIGHT", 0) }
pub fn low_early_mb() -> u32      { env_u32("LARP_LOW_EARLY_MB", 0) }

pub fn relay_priority_on() -> bool { env_flag("LARP_RELAY_PRIORITY") }
pub fn framegen_wait_on() -> bool  { env_flag("LARP_FRAMEGEN_WAIT") }
pub fn placed_normal_on() -> bool  { env_flag("LARP_PLACED_NORMAL") }
pub fn bvh_builder_on() -> bool    { env_flag("LARP_BVH_BUILDER") }

/// Snapshot of every knob at process start, for logging.
pub fn snapshot() -> Snapshot {
    Snapshot {
        late_wait_lists: late_wait_lists(),
        segment_tight_pct: segment_tight_pct(),
        low_early_mb: low_early_mb(),
        relay_priority_on: relay_priority_on(),
        framegen_wait_on: framegen_wait_on(),
        placed_normal_on: placed_normal_on(),
        bvh_builder_on: bvh_builder_on(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub late_wait_lists: u32,
    pub segment_tight_pct: u32,
    pub low_early_mb: u32,
    pub relay_priority_on: bool,
    pub framegen_wait_on: bool,
    pub placed_normal_on: bool,
    pub bvh_builder_on: bool,
}

impl Snapshot {
    pub fn any_on(&self) -> bool {
        self.late_wait_lists != 0
            || self.segment_tight_pct != 0
            || self.low_early_mb != 0
            || self.relay_priority_on
            || self.framegen_wait_on
            || self.placed_normal_on
            || self.bvh_builder_on
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_off_by_default() {
        for k in ["LARP_LATE_WAIT_LISTS", "LARP_SEGMENT_TIGHT", "LARP_LOW_EARLY_MB",
                  "LARP_RELAY_PRIORITY", "LARP_FRAMEGEN_WAIT", "LARP_PLACED_NORMAL",
                  "LARP_BVH_BUILDER"] {
            unsafe { std::env::remove_var(k); }
        }
        assert!(!snapshot().any_on());
    }

    #[test]
    fn one_knob_flips_any_on() {
        unsafe { std::env::set_var("LARP_PLACED_NORMAL", "1"); }
        assert!(snapshot().any_on());
        unsafe { std::env::remove_var("LARP_PLACED_NORMAL"); }
    }
}
