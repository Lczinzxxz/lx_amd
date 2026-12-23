//! LARP descriptor kind guard — refuse sampler-in-view-slot and view-in-sampler-slot.
//!
//! Background: on amdxc64 (RX 6600 / 7600), CPU-only view slots store a
//! pointer into descriptor storage. Writing a sampler there overwrites the
//! pointer, and the next copy out reads a non-canonical address → device
//! removed. This module is a pure predicate; the caller (descriptor.rs or
//! its host helper) must call `allow_write` before performing the real
//! CreateSamplerView / CreateShaderResourceView write, and skip the write
//! (writing a null sampler for failed sampler slots) when it returns false.
//!
//! Env:
//!   LARP_DESCRIPTOR_KIND_GUARD  1 enables the check (default 0 = off).

use std::sync::atomic::{AtomicU64, Ordering};

/// Total mismatches since process start. Startup log / stat counters may read it.
pub static KIND_MISMATCHES: AtomicU64 = AtomicU64::new(0);

#[inline]
fn env_flag(key: &str) -> bool {
    match std::env::var(key) {
        Ok(v) => v != "0" && !v.is_empty(),
        Err(_) => false,
    }
}

#[inline]
pub fn enabled() -> bool { env_flag("LARP_DESCRIPTOR_KIND_GUARD") }

/// Returns true when a write may proceed. When enabled, a sampler record
/// being placed into a view slot (or the reverse) is refused and the
/// mismatch is counted.
#[inline]
pub fn allow_write(slot_is_sampler: bool, record_is_sampler: bool) -> bool {
    if !enabled() { return true; }
    if slot_is_sampler == record_is_sampler { return true; }
    KIND_MISMATCHES.fetch_add(1, Ordering::Relaxed);
    false
}

/// Snapshot the counter — intended for log/stat dumps on teardown.
pub fn snapshot_mismatches() -> u64 { KIND_MISMATCHES.load(Ordering::Relaxed) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_allows_all_writes() {
        unsafe { std::env::remove_var("LARP_DESCRIPTOR_KIND_GUARD"); }
        KIND_MISMATCHES.store(0, Ordering::Relaxed);
        assert!(allow_write(true, false));
        assert!(allow_write(false, true));
        assert_eq!(snapshot_mismatches(), 0);
    }

    #[test]
    fn on_refuses_cross_kind_and_counts() {
        unsafe { std::env::set_var("LARP_DESCRIPTOR_KIND_GUARD", "1"); }
        KIND_MISMATCHES.store(0, Ordering::Relaxed);
        assert!(allow_write(true, true));
        assert!(allow_write(false, false));
        assert!(!allow_write(true, false));
        assert!(!allow_write(false, true));
        assert_eq!(snapshot_mismatches(), 2);
        unsafe { std::env::remove_var("LARP_DESCRIPTOR_KIND_GUARD"); }
    }
}
