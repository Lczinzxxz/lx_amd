//! (Test, `PENGVIN_DRAW_CHANGES=1`) What changes between two draws of a list, counted and written to the log every four million draws.

use std::cell::Cell;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub(super) const FIRST: u8 = 1;
pub(super) const PIXEL: u8 = 2;
pub(super) const STATE: u8 = 4;
pub(super) const RASTER: u8 = 8;
pub(super) const WORDS: u8 = 16;
pub(super) const PASS: u8 = 32;
const NAMES: [&str; 6] = ["first", "pixel", "state", "raster", "words", "pass"];
const KINDS: [&str; 3] = ["mesh indirect", "mesh", "other"];

static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("PENGVIN_DRAW_CHANGES").is_some());
static SEEN: [[AtomicU64; 64]; 3] = [const { [const { AtomicU64::new(0) }; 64] }; 3];
static ALL: AtomicU64 = AtomicU64::new(0);
thread_local!(static NOW: Cell<u8> = const { Cell::new(0) });

/// Something was sent to the driver ahead of the next draw of this thread's list.
#[inline]
pub(super) fn note(what: u8) {
    if *ON {
        NOW.with(|now| now.set(now.get() | what));
    }
}

#[inline]
pub(super) fn note_stages(stages: &[u32]) {
    if *ON && !stages.contains(&super::backend::VK_SHADER_STAGE_COMPUTE_BIT) {
        note(stages.iter().fold(0, |all, &stage| all | if stage == super::backend::VK_SHADER_STAGE_FRAGMENT_BIT { PIXEL } else { FIRST }));
    }
}

/// `kind`: 0 an indirect mesh draw, 1 a mesh draw, 2 any other.
#[inline]
pub(super) fn drawn(kind: usize) {
    if !*ON {
        return;
    }
    SEEN[kind][usize::from(NOW.replace(0) & 63)].fetch_add(1, Relaxed);
    let all = ALL.fetch_add(1, Relaxed) + 1;
    if all.is_multiple_of(1 << 22) {
        let share = |n: u64| 100.0 * n as f64 / all as f64;
        for (kind, seen) in KINDS.iter().zip(&SEEN) {
            let mut rows: Vec<_> = seen.iter().enumerate().map(|(bits, n)| (n.load(Relaxed), bits)).collect();
            rows.sort_unstable_by(|a, b| b.cmp(a));
            let told: Vec<_> = rows.iter().take_while(|(n, _)| share(*n) >= 0.3).map(|&(n, bits)| {
                let names: Vec<_> = NAMES.iter().enumerate().filter(|(k, _)| bits >> k & 1 == 1).map(|(_, name)| *name).collect();
                format!("{:.1}% {}", share(n), if names.is_empty() { "nothing".to_owned() } else { names.join("+") })
            }).collect();
            tracing::info!("draw changes: {kind}: {:.1}% of {all}: {}", share(rows.iter().map(|r| r.0).sum()), told.join(", "));
        }
    }
}
