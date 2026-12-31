//! Performance throttling & script-thread time-budget helpers (clean-room Rust).
//!
//! 1. `BurstThrottle`: caps NPC outfit streaming requests to `MAX_BURST` (3) per `WINDOW_MS` (250 ms),
//!    prioritizing hovered/previewed items first so tab switches never hitch the script thread
//!    (timing constants from `iMex6K/ExtendedShops` v1.1.2 `npc_outfits.cpp`, GPL-3.0).
//! 2. `RegionCache`: caches resolved memory region bounds `(lo, hi)` so repeated pointer checks in
//!    the same allocation avoid redundant `VirtualQuery` / VMA binary searches.

/// Maximum outfit load requests dispatched within one `WINDOW_MS` burst window.
pub const MAX_BURST: usize = 3;
/// Burst throttle window duration (ms).
pub const WINDOW_MS: u64 = 250;
/// Script-thread time budget for `mesh_patch` incremental model/block walks (microseconds).
pub const MESH_PATCH_BUDGET_US: u128 = 2_000;

#[derive(Clone, Debug, Default)]
pub struct BurstThrottle {
    window_start_ms: u64,
    used_in_window: usize,
}

impl BurstThrottle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` and consumes 1 slot if another outfit request is allowed at `now_ms`.
    pub fn try_take(&mut self, now_ms: u64) -> bool {
        if self.window_start_ms == 0 || now_ms.saturating_sub(self.window_start_ms) >= WINDOW_MS {
            self.window_start_ms = now_ms;
            self.used_in_window = 0;
        }
        if self.used_in_window < MAX_BURST {
            self.used_in_window += 1;
            true
        } else {
            false
        }
    }

    pub fn remaining(&self, now_ms: u64) -> usize {
        if self.window_start_ms == 0 || now_ms.saturating_sub(self.window_start_ms) >= WINDOW_MS {
            MAX_BURST
        } else {
            MAX_BURST.saturating_sub(self.used_in_window)
        }
    }
}

/// Orders wanted items so hovered/previewed items are always requested ahead of warm/look items,
/// deduplicating while preserving priority order.
pub fn prioritize_wants(hover: &[u32], look: &[u32], warm: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(hover.len() + look.len() + warm.len());
    for &item in hover.iter().chain(look.iter()).chain(warm.iter()) {
        if item != 0 && !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// Small bounded cache of `(lo, hi)` memory region bounds to avoid repeated VMA/VirtualQuery lookups.
#[derive(Clone, Debug, Default)]
pub struct RegionCache {
    pub entries: Vec<(usize, usize)>,
}

const MAX_REGION_CACHE: usize = 128;

impl RegionCache {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Looks up `addr` in cached regions first, calling `resolve` on a miss and caching the result.
    pub fn get_or_resolve<F>(&mut self, addr: usize, resolve: F) -> Option<(usize, usize)>
    where
        F: FnOnce(usize) -> Option<(usize, usize)>,
    {
        if let Some(&r) = self.entries.iter().find(|&&(lo, hi)| addr >= lo && addr < hi) {
            return Some(r);
        }
        let r = resolve(addr)?;
        if self.entries.len() >= MAX_REGION_CACHE {
            self.entries.remove(0);
        }
        self.entries.push(r);
        Some(r)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_throttle_caps_to_three_per_250ms_window() {
        let mut t = BurstThrottle::new();
        assert_eq!(t.remaining(1000), 3);
        assert!(t.try_take(1000));
        assert!(t.try_take(1010));
        assert!(t.try_take(1020));
        assert!(!t.try_take(1030)); // 4th in same 250ms window blocked
        assert_eq!(t.remaining(1200), 0);

        // Next window (1250 ms) resets budget.
        assert_eq!(t.remaining(1250), 3);
        assert!(t.try_take(1250));
        assert_eq!(t.remaining(1250), 2);
    }

    #[test]
    fn prioritize_wants_puts_hover_first_and_dedups() {
        let out = prioritize_wants(&[0xAA, 0xBB], &[0xBB, 0xCC], &[0xAA, 0xDD, 0xCC]);
        assert_eq!(out, vec![0xAA, 0xBB, 0xCC, 0xDD]);
    }

    #[test]
    fn region_cache_hits_within_same_allocation_without_requery() {
        let mut cache = RegionCache::default();
        let mut calls = 0usize;
        let r1 = cache.get_or_resolve(0x10050, |_| {
            calls += 1;
            Some((0x10000, 0x20000))
        });
        let r2 = cache.get_or_resolve(0x18000, |_| {
            calls += 1;
            Some((0x10000, 0x20000))
        });
        assert_eq!(r1, Some((0x10000, 0x20000)));
        assert_eq!(r2, Some((0x10000, 0x20000)));
        assert_eq!(calls, 1);
    }
}
