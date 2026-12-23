//! What a card short of memory does to ray tracing and the reserved buffers
//! (`crate::cardmem`'s streaming pressure reaches only streamed textures). Two
//! opt-ins, both off unless set, settled once a second from the host's sweep
//! (`crate::live` may turn either on or off while the game runs):
//!
//! - `LARP_PRESSURE_RELEASE_BUFFERS=1`: at pressure level [`RELEASE_LEVEL`] or
//!   more, and for [`AFTER_SHOP_MS`] after the camera leaves a shop or the
//!   character editor, an idle chunk of a reserved buffer is unmapped after
//!   [`SOON_IDLE_US`] (`crate::sparse`) and an empty card heap kept spare goes
//!   after a second (`crate::heaps`). Only the waits are shorter: what may be
//!   unmapped or released, and behind which submissions, is unchanged.
//! - `LARP_RT_COMPACT_ON_PRESSURE=1`: the layer's prebuilt structures are
//!   compacted (`crate::rt`) while the card is short of memory, with a
//!   hysteresis (xmem 2d98393, `compact_policy`). Not on RX 9000 cards, and not
//!   with `LARP_RT_COMPACT_PREBUILT=0`. Held back in a shop or the character
//!   editor and for [`AFTER_SHOP_MS`] after leaving (the copies; what is built
//!   meanwhile is still made compactable), and paced by
//!   `LARP_RT_COMPACT_MB_PER_S` (`crate::rt`).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The streaming pressure's level from which the buffers are released sooner.
const RELEASE_LEVEL: u32 = 3;
/// How long after the camera leaves a shop or the editor they still are.
const AFTER_SHOP_MS: u64 = 30_000;
/// An idle reserved chunk's wait while releasing, in microseconds.
const SOON_IDLE_US: u64 = 500_000;

static RELEASING: AtomicBool = AtomicBool::new(false);
static COMPACTING: AtomicBool = AtomicBool::new(false);
/// The card short of memory by compaction's hysteresis, the shop's pause aside.
static SHORT: AtomicBool = AtomicBool::new(false);

fn release_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let asked = *ON.get_or_init(|| {
        let on = one(std::env::var("LARP_PRESSURE_RELEASE_BUFFERS").ok().as_deref());
        if on {
            tracing::info!("memory relief: idle buffers released sooner under pressure (LARP_PRESSURE_RELEASE_BUFFERS)");
        }
        on
    });
    crate::live::release().unwrap_or(asked)
}

fn one(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Whether `LARP_RT_COMPACT_ON_PRESSURE` (or `crate::live` over it) holds on this card.
pub(crate) fn compact_on_pressure() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| one(std::env::var("LARP_RT_COMPACT_ON_PRESSURE").ok().as_deref()));
    if !crate::live::compact().unwrap_or(asked) {
        return false;
    }
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        let rdna4 = crate::hwinfo::first_card_is_rdna4();
        let on = compaction_allowed(std::env::var("LARP_RT_COMPACT_PREBUILT").ok().as_deref(), rdna4);
        tracing::info!(on, rdna4, "memory relief: ray tracing compaction under pressure (LARP_RT_COMPACT_ON_PRESSURE)");
        on
    })
}

fn compaction_allowed(prebuilt: Option<&str>, rdna4: bool) -> bool {
    !rdna4 && prebuilt.is_none_or(|v| v.trim() != "0")
}

/// Whether compaction is wanted now ([`compact_on_pressure`] and the card short of memory).
pub(crate) fn compacting() -> bool {
    COMPACTING.load(Relaxed)
}

/// Whether structures built now are to be compactable for [`compacting`]: the card short of
/// memory, in the shop's pause too, which holds back only the copies. What a leave reloads is
/// built inside the pause and would otherwise never be compacted.
pub(crate) fn marking() -> bool {
    SHORT.load(Relaxed)
}

/// Whether idle buffers are to be released sooner now.
pub(crate) fn releasing() -> bool {
    RELEASING.load(Relaxed)
}

/// An idle reserved chunk's wait, `normal` unless releasing.
pub(crate) fn idle_us(normal: u64) -> u64 {
    idle_wait(releasing(), normal)
}

fn idle_wait(releasing: bool, normal: u64) -> u64 {
    if releasing { normal.min(SOON_IDLE_US) } else { normal }
}

/// Whether the card is short of memory for compaction: from 93 % of the budget, or ray
/// tracing's own memory at a seventh of it, and until under 88 % and under an eighth.
fn compact_policy(budget: u64, used: u64, ray_tracing: u64, held: bool) -> bool {
    if budget == 0 {
        return false;
    }
    let (percent, share) = if held { (88, 8) } else { (93, 7) };
    u128::from(used) * 100 >= u128::from(budget) * percent || ray_tracing >= budget / share
}

/// The camera's visits, to say when the buffers are released sooner.
#[derive(Default)]
struct Release {
    inside: bool,
    left_ms: Option<u64>,
}

impl Release {
    /// `shop`: `None` where the camera cannot be told (the last answer holds).
    fn step(&mut self, now: u64, level: u32, shop: Option<bool>) -> bool {
        if let Some(shop) = shop {
            if self.inside && !shop {
                self.left_ms = Some(now);
            } else if shop {
                self.left_ms = None;
            }
            self.inside = shop;
        }
        level >= RELEASE_LEVEL || self.left_ms.is_some_and(|at| now.saturating_sub(at) < AFTER_SHOP_MS)
    }
}

/// Compaction held back while the camera is in a shop or the editor and for
/// [`AFTER_SHOP_MS`] after it left: the world's structures come back then, and the
/// old and the new ranges would be held together.
#[derive(Default)]
struct ShopPause(Release);

impl ShopPause {
    /// `shop` as in [`Release::step`].
    fn step(&mut self, now: u64, shop: Option<bool>) -> bool {
        let just_left = self.0.step(now, 0, shop);
        self.0.inside || just_left
    }
}

/// Once a second, from the host's sweep.
pub(crate) fn second() {
    crate::live::second();
    if release_asked() {
        static STATE: Mutex<Release> = Mutex::new(Release { inside: false, left_ms: None });
        let level = crate::cardmem::pressure_level();
        let shop = crate::vramtrace::camera();
        let on = STATE.lock().unwrap_or_else(|e| e.into_inner()).step(crate::host::now_ms(), level, shop);
        if RELEASING.swap(on, Relaxed) != on {
            tracing::info!(on, level, "memory relief: releasing idle buffers sooner");
        }
    } else if RELEASING.swap(false, Relaxed) {
        tracing::info!(on = false, "memory relief: releasing idle buffers sooner");
    }
    // Whether the card is short (the hysteresis's side), and the shop's pause.
    static STATE: Mutex<Option<(ShopPause, bool)>> = Mutex::new(None);
    if compact_on_pressure() {
        let shop = crate::vramtrace::camera();
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let (pause, short) = state.get_or_insert_with(Default::default);
        let paused = pause.step(crate::host::now_ms(), shop);
        let Some(figures) = crate::cardmem::figures() else { return };
        let ray_tracing = crate::hostmem::card_bytes(crate::hostmem::Pool::RayTracing);
        *short = compact_policy(figures.budget, figures.used, ray_tracing, *short);
        SHORT.store(*short, Relaxed);
        let on = *short && !paused;
        if COMPACTING.swap(on, Relaxed) != on {
            tracing::info!(
                on,
                paused_for_shop = paused,
                used_mb = figures.used >> 20,
                budget_mb = figures.budget >> 20,
                ray_tracing_mb = ray_tracing >> 20,
                "memory relief: ray tracing compaction"
            );
        }
    } else {
        // Turned off while running (`crate::live`): nothing is kept for when it is on again.
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        SHORT.store(false, Relaxed);
        if COMPACTING.swap(false, Relaxed) {
            tracing::info!(on = false, "memory relief: ray tracing compaction");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_on_only_for_one() {
        assert!(one(Some(" 1 ")));
        for off in [None, Some(""), Some("0"), Some("true")] {
            assert!(!one(off), "{off:?}");
        }
    }

    #[test]
    fn compaction_under_pressure_keeps_the_exclusions() {
        assert!(compaction_allowed(None, false));
        assert!(compaction_allowed(Some("1"), false));
        assert!(!compaction_allowed(Some(" 0 "), false));
        assert!(!compaction_allowed(None, true));
    }

    #[test]
    fn compaction_starts_high_and_stops_low() {
        const GIB: u64 = 1 << 30;
        let budget = 100 * GIB;
        assert!(!compact_policy(0, GIB, GIB, true));
        assert!(!compact_policy(budget, 92 * GIB, GIB, false));
        assert!(compact_policy(budget, 93 * GIB, GIB, false));
        assert!(compact_policy(budget, 88 * GIB, GIB, true));
        assert!(!compact_policy(budget, 87 * GIB, GIB, true));
        // ray tracing's share alone: a seventh to start, an eighth to stay
        assert!(compact_policy(budget, GIB, budget / 7, false));
        assert!(!compact_policy(budget, GIB, budget / 8, false));
        assert!(compact_policy(budget, GIB, budget / 8, true));
    }

    #[test]
    fn buffers_are_released_sooner_under_high_pressure_and_after_a_shop() {
        let mut r = Release::default();
        assert!(!r.step(0, 2, Some(false)));
        assert!(r.step(1_000, 3, Some(false)));
        assert!(!r.step(2_000, 0, Some(true)));
        // an unknown camera is not a leave
        assert!(!r.step(3_000, 0, None));
        assert!(r.step(4_000, 0, Some(false)));
        assert!(r.step(4_000 + AFTER_SHOP_MS - 1, 0, None));
        assert!(!r.step(4_000 + AFTER_SHOP_MS, 0, Some(false)));
        // back in: nothing until it leaves again
        assert!(!r.step(100_000, 0, Some(true)));
    }

    #[test]
    fn compaction_pauses_in_a_shop_and_for_a_while_after() {
        let mut p = ShopPause::default();
        assert!(!p.step(0, Some(false)));
        assert!(!p.step(500, None));
        assert!(p.step(1_000, Some(true)));
        // an unknown camera is not a leave, however long
        assert!(p.step(100_000, None));
        assert!(p.step(101_000, Some(false)));
        assert!(p.step(101_000 + AFTER_SHOP_MS - 1, None));
        assert!(!p.step(101_000 + AFTER_SHOP_MS, Some(false)));
        // back in within the wait: paused again, and the wait starts over on leaving
        assert!(p.step(200_000, Some(true)));
        assert!(p.step(201_000, Some(false)));
        assert!(p.step(202_000, Some(true)));
        assert!(p.step(250_000, Some(false)));
        assert!(p.step(250_000 + AFTER_SHOP_MS - 1, Some(false)));
        assert!(!p.step(250_000 + AFTER_SHOP_MS, Some(false)));
    }

    #[test]
    fn only_the_wait_of_an_idle_chunk_is_shortened() {
        assert_eq!(idle_wait(false, 2_000_000), 2_000_000);
        assert_eq!(idle_wait(true, 2_000_000), SOON_IDLE_US);
        assert_eq!(idle_wait(true, 1), 1);
    }
}
