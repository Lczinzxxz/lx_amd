//! Admission for optional cold driver calls, using measured Windows commit.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const COMMIT_FLOOR: u64 = 4 << 30;
/// Darner's starting estimate. Commit already charged by an active call
/// can appear in the sample; holding its full reservation is conservative.
const ESTIMATED_COMPILE: u64 = 1 << 30;

struct Gate {
    reserved: AtomicU64,
}

impl Gate {
    const fn new() -> Self {
        Self { reserved: AtomicU64::new(0) }
    }

    fn try_begin(&self, headroom: Option<u64>) -> Option<Permit<'_>> {
        let budget = headroom?.saturating_sub(COMMIT_FLOOR);
        self.reserved
            .fetch_update(Relaxed, Relaxed, |reserved| {
                reserved.checked_add(ESTIMATED_COMPILE).filter(|&next| next <= budget)
            })
            .ok()?;
        Some(Permit(self))
    }
}

static GATE: Gate = Gate::new();

/// Try once using the current sample. Unknown headroom puts off optional
/// work. Required calls and cache hits do not enter this gate.
pub(super) fn try_begin(headroom: Option<u64>) -> Option<Permit<'static>> {
    GATE.try_begin(headroom)
}

pub(super) struct Permit<'a>(&'a Gate);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.reserved.fetch_sub(ESTIMATED_COMPILE, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn charges_the_new_call_as_well_as_calls_already_admitted() {
        let gate = Gate::new();
        let floor_for_one = COMMIT_FLOOR + ESTIMATED_COMPILE;
        assert!(gate.try_begin(None).is_none());
        assert!(gate.try_begin(Some(0)).is_none());
        assert!(gate.try_begin(Some(floor_for_one - 1)).is_none());
        let first = gate.try_begin(Some(floor_for_one)).unwrap();
        assert!(gate.try_begin(Some(floor_for_one)).is_none());
        let second = gate.try_begin(Some(floor_for_one + ESTIMATED_COMPILE)).unwrap();
        assert!(gate.try_begin(Some(floor_for_one + ESTIMATED_COMPILE)).is_none());
        drop(first);
        assert!(gate.try_begin(Some(floor_for_one + ESTIMATED_COMPILE)).is_some());
        drop(second);
        assert!(gate.try_begin(Some(floor_for_one)).is_some());
    }

    #[test]
    fn concurrent_admissions_share_the_same_commit_reservations() {
        let gate = Gate::new();
        let all_attempted = Barrier::new(8);
        let admitted = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|_| {
                scope.spawn(|| {
                    let permit = gate.try_begin(Some(COMMIT_FLOOR + 2 * ESTIMATED_COMPILE));
                    all_attempted.wait();
                    permit.is_some()
                })
            }).collect();
            threads.into_iter().map(|thread| usize::from(thread.join().unwrap())).sum::<usize>()
        });
        assert_eq!(admitted, 2);
        assert!(gate.try_begin(Some(COMMIT_FLOOR + ESTIMATED_COMPILE)).is_some());
    }

    #[test]
    fn unwinding_an_admitted_call_releases_its_reservation() {
        let gate = Gate::new();
        let headroom = Some(COMMIT_FLOOR + ESTIMATED_COMPILE);
        let result = std::panic::catch_unwind(|| {
            let _permit = gate.try_begin(headroom).unwrap();
            panic!("simulated driver panic");
        });
        assert!(result.is_err());
        assert!(gate.try_begin(headroom).is_some());
    }
}
