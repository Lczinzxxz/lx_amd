//! Draws and dispatches that run no work (`LARP_SKIP_EMPTY_DRAWS`, AMD only, off).
//!
//! D3D12 defines a `DrawInstanced`/`DrawIndexedInstanced` with no vertices, indices or
//! instances, a `Dispatch` with a group count of 0 in any dimension, and a mesh dispatch of
//! 0 groups as a command that does nothing: no vertex, pixel or thread is run, so nothing is
//! written. The translator workers still bind such a call's tables, root views and
//! descriptors before the host records the empty command. With the switch on, [`skip`] lets
//! the call go before any of that.
//!
//! What it keeps, so that the result is the same as without it:
//! * a title occlusion query open on the list (`crate::query`) is told every draw, so a list
//!   with one open is never cut;
//! * the colour-without-interface pass of FSR frame generation (`crate::hudless`) looks at
//!   every draw into the shown target, so it is never cut while that is wanted.
//!
//! The counters are kept with the switch off too: they tell what the switch would cut.
//! (Idea from Bogdy V2.4.0, adapted; off unless `LARP_SKIP_EMPTY_DRAWS=1`.)

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::host::HostList;

/// The kinds of call counted, in [`COUNTS`] order (seen, then skipped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `DrawInstanced`, `DrawIndexedInstanced`.
    Draw,
    /// `Dispatch`, `DispatchX`.
    Dispatch,
    /// `DispatchMesh`.
    Mesh,
}

const SEEN: usize = 0;
const SKIPPED: usize = 3;

/// Since the start: empty draws, dispatches and mesh dispatches seen; then the same,
/// skipped.
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Whether `value` of `LARP_SKIP_EMPTY_DRAWS` asks for the cut: `1`, `on`, `true`, `yes`.
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// The switch: asked for, and the card is AMD's.
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = asked(std::env::var("LARP_SKIP_EMPTY_DRAWS").ok().as_deref());
        let on = asked && crate::host::host().is_some_and(|h| h.is_amd());
        if on {
            tracing::info!("draws: LARP_SKIP_EMPTY_DRAWS=1, draws and dispatches that run no work are not translated");
        }
        on
    })
}

/// A draw that runs no vertex: no vertices (or indices), or no instances.
pub(crate) fn draw_is_empty(count: u32, instances: u32) -> bool {
    count == 0 || instances == 0
}

/// A dispatch of no thread group (in groups, or in threads: a count of 0 is 0 groups).
pub(crate) fn dispatch_is_empty(groups: [u32; 3]) -> bool {
    groups.contains(&0)
}

/// Whether an empty call is let go: the switch is on, and nothing looks at the call but the
/// host command it would record.
fn may_skip(on: bool, query_open: bool, hudless: bool) -> bool {
    on && !query_open && !hudless
}

/// An empty call of `kind` on `list`: counted, and true if it is not to be translated.
/// Only called for calls [`draw_is_empty`] or [`dispatch_is_empty`] say run no work.
#[inline]
pub(crate) fn skip(list: &HostList, kind: Kind) -> bool {
    COUNTS[SEEN + kind as usize].fetch_add(1, Ordering::Relaxed);
    if !enabled() {
        return false;
    }
    let hudless = kind == Kind::Draw && crate::hudless::wanted();
    if !may_skip(true, list.queries().open(), hudless) {
        return false;
    }
    COUNTS[SKIPPED + kind as usize].fetch_add(1, Ordering::Relaxed);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_exactly_no_work() {
        let counts = [0, 1, 2, 3, 65_535, u32::MAX];
        for &count in &counts {
            for &instances in &counts {
                assert_eq!(
                    draw_is_empty(count, instances),
                    u64::from(count) * u64::from(instances) == 0,
                    "{count} x {instances}"
                );
            }
        }
        for &x in &counts {
            for &y in &counts {
                for &z in &counts {
                    assert_eq!(dispatch_is_empty([x, y, z]), x == 0 || y == 0 || z == 0, "{x} {y} {z}");
                }
            }
        }
    }

    #[test]
    fn only_a_call_nothing_else_looks_at_is_let_go() {
        assert!(may_skip(true, false, false));
        assert!(!may_skip(false, false, false), "switch off");
        assert!(!may_skip(true, true, false), "a query is open on the list");
        assert!(!may_skip(true, false, true), "the hudless copy looks at draws");
    }

    #[test]
    fn the_switch_is_off_unless_asked() {
        for v in [None, Some(""), Some("0"), Some("off"), Some("no"), Some("2"), Some("garbage")] {
            assert!(!asked(v), "{v:?}");
        }
        for v in ["1", "on", "ON", " true ", "Yes"] {
            assert!(asked(Some(v)), "{v:?}");
        }
    }
}
