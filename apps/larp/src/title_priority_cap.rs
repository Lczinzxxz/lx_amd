//! LARP title thread priority cap.
//!
//! Keeps the title from pushing worker threads above a chosen priority
//! level. The fork reported 5-15 s freezes that disappeared with the cap on
//! an RX 7600 when the title drove worker threads to TIME_CRITICAL.
//!
//! Env:
//!   LARP_TITLE_PRIORITY_MAX  0 = off (default), 1 = clamp to NORMAL,
//!                            2 = clamp to ABOVE_NORMAL. Any other value is
//!                            treated as the raw Win32 priority level.
//!   LARP_RESIDENCY_PRIORITY  1 to raise residency manager priority (default 0 = off).
//!
//! Pure Rust; the caller translates the clamped value into the real
//! SetThreadPriority / D3D12 ResidencyPriority call.

fn env_i32(key: &str, dflt: i32) -> i32 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(dflt)
}

fn env_u32(key: &str, dflt: u32) -> u32 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(dflt)
}

/// Sentinel: cap disabled, caller forwards the requested level untouched.
pub const CAP_OFF: i32 = i32::MAX;

// Win32 THREAD_PRIORITY_* mirror — the constants intentionally duplicate the
// ones in the windows crate so this module stays dependency-free.
pub const PRIO_IDLE: i32 = -15;
pub const PRIO_LOWEST: i32 = -2;
pub const PRIO_BELOW_NORMAL: i32 = -1;
pub const PRIO_NORMAL: i32 = 0;
pub const PRIO_ABOVE_NORMAL: i32 = 1;
pub const PRIO_HIGHEST: i32 = 2;
pub const PRIO_TIME_CRITICAL: i32 = 15;

/// Resolve the configured cap. Returns `CAP_OFF` when the env is 0 or unset.
pub fn max_level() -> i32 {
    match env_u32("LARP_TITLE_PRIORITY_MAX", 0) {
        0 => CAP_OFF,
        1 => PRIO_NORMAL,
        2 => PRIO_ABOVE_NORMAL,
        other => env_i32("LARP_TITLE_PRIORITY_MAX", other as i32),
    }
}

pub fn enabled() -> bool { max_level() != CAP_OFF }

/// Caller-side clamp: forward unchanged while disabled, otherwise floor at the cap.
pub fn clamp(requested: i32) -> i32 {
    let cap = max_level();
    if cap == CAP_OFF { requested } else { requested.min(cap) }
}

/// Residency-priority opt-in from commit 738b5f9. Off by default because the
/// fork measured no gain.
pub fn residency_priority_on() -> bool {
    env_u32("LARP_RESIDENCY_PRIORITY", 0) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_passes_through() {
        unsafe { std::env::remove_var("LARP_TITLE_PRIORITY_MAX"); }
        assert!(!enabled());
        assert_eq!(clamp(PRIO_TIME_CRITICAL), PRIO_TIME_CRITICAL);
    }

    #[test]
    fn cap_to_normal() {
        unsafe { std::env::set_var("LARP_TITLE_PRIORITY_MAX", "1"); }
        assert_eq!(clamp(PRIO_TIME_CRITICAL), PRIO_NORMAL);
        assert_eq!(clamp(PRIO_BELOW_NORMAL), PRIO_BELOW_NORMAL);
        unsafe { std::env::remove_var("LARP_TITLE_PRIORITY_MAX"); }
    }

    #[test]
    fn cap_to_above_normal() {
        unsafe { std::env::set_var("LARP_TITLE_PRIORITY_MAX", "2"); }
        assert_eq!(clamp(PRIO_TIME_CRITICAL), PRIO_ABOVE_NORMAL);
        unsafe { std::env::remove_var("LARP_TITLE_PRIORITY_MAX"); }
    }
}
