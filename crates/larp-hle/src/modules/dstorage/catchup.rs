//! Catching up on late requests: what the scheduler does while a storage request waits longer than
//! it should (ported from Clancy 2.0, `db84bd02`). Every part is **off unless its variable is set**,
//! and none reads less, later or smaller: they only say who runs, and in which order.
//!
//! - `LARP_DSTORAGE_CATCH_UP`: workers below normal priority (`LARP_DSTORAGE_PRIORITY`
//!   below 0) run at normal while a
//!   request is [`LATE`].
//! - `LARP_DSTORAGE_LATE_BOOST`: that, and while a request is
//!   [`VERY_LATE`] the [`BOOSTED`] workers that hold the oldest ones run above
//!   normal, as the title's own threads do; never higher, so the threads that
//!   record the frame (highest) keep the processor before them.
//! - `LARP_DSTORAGE_HELPERS=<0..16>` (none unset): that many
//!   more workers, which take a request only while more wait than the others
//!   can take soon ([`needs_help`]) or one is late, and hold no buffer while
//!   they sleep.
//! - `LARP_DSTORAGE_URGENT`: among the queues of a class, the one whose
//!   next status entry needs the fewest bytes more goes first, and every
//!   [`OLDEST_EVERY`]th start takes the oldest request. The title gives every
//!   queue of its the same class (real-time), so the classes' weights order
//!   nothing: a few levels of a street's texture took turns with the thousands
//!   of requests of a batch read ahead.
//!
//! A thread that gets no processor cannot raise itself: the look ([`look`]) is
//! taken by whoever comes by, the title's thread at its Submit and at its polls
//! of a status entry, and the workers that do run.

use std::sync::atomic::{AtomicIsize, AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A request not done this long after its Submit is late: a quarter of a
/// frame at 30 a second.
pub(super) const LATE: Duration = Duration::from_millis(8);
/// And very late: most of a frame.
pub(super) const VERY_LATE: Duration = Duration::from_millis(25);
/// A raise lasts this long at least while requests go on, so that priorities
/// are not set thousands of times a second.
const HOLD: Duration = Duration::from_millis(50);
/// Workers raised above normal at most.
pub(super) const BOOSTED: usize = 2;
/// Requests waiting for each worker from which the helpers take some too.
const DEEP: usize = 4;
/// Helpers at most.
const MOST_HELPERS: usize = 16;
/// One start in this many takes the oldest request (`LARP_DSTORAGE_URGENT`),
/// so that no batch waits for good behind smaller ones.
pub(super) const OLDEST_EVERY: u64 = 4;

/// What is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Policy {
    pub(super) catch_up: bool,
    pub(super) boost: bool,
    pub(super) urgent: bool,
    pub(super) helpers: usize,
}

impl Policy {
    /// Whether priorities change while requests are late.
    fn raises(self) -> bool {
        self.catch_up || self.boost
    }
}

/// `LARP_DSTORAGE_HELPERS`' count: none unset or unreadable, at most [`MOST_HELPERS`].
fn helpers_for(value: Option<&str>) -> usize {
    value.and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0).min(MOST_HELPERS)
}

fn asked(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"))
}

/// The priority the workers run at (`LARP_DSTORAGE_PRIORITY`, -2 to 2; normal unset).
pub(super) fn base_priority() -> i32 {
    static BASE: OnceLock<i32> = OnceLock::new();
    *BASE.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_PRIORITY").ok().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).clamp(-2, 2)
    })
}

/// The policy, read once and said where anything is on.
pub(super) fn policy() -> Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    *POLICY.get_or_init(|| {
        let policy = Policy {
            catch_up: asked("LARP_DSTORAGE_CATCH_UP"),
            boost: asked("LARP_DSTORAGE_LATE_BOOST"),
            urgent: asked("LARP_DSTORAGE_URGENT"),
            helpers: helpers_for(std::env::var("LARP_DSTORAGE_HELPERS").ok().as_deref()),
        };
        if policy != Policy::default() {
            tracing::info!(
                catch_up = policy.catch_up,
                late_boost = policy.boost,
                urgent = policy.urgent,
                helpers = policy.helpers,
                "dstorage: late requests (LARP_DSTORAGE_CATCH_UP, _LATE_BOOST, _URGENT, _HELPERS)"
            );
        }
        policy
    })
}

/// Whether the helpers take requests now: `waiting` for a worker, the oldest
/// of them for `age`, with `workers` that always take.
pub(super) fn needs_help(waiting: usize, age: Option<Duration>, workers: usize) -> bool {
    waiting >= workers.max(1) * DEEP || age.is_some_and(|age| age >= LATE)
}

/// How far the workers are raised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    /// Their own priority.
    Base = 0,
    /// At normal, those under it.
    Normal = 1,
    /// That, and [`BOOSTED`] of them above normal.
    Above = 2,
}

impl Level {
    fn of(number: u8) -> Level {
        match number {
            0 => Level::Base,
            1 => Level::Normal,
            _ => Level::Above,
        }
    }
}

/// The level for an oldest request (waiting or running) of `age`.
fn wanted(policy: Policy, age: Option<Duration>) -> Level {
    match age {
        Some(age) if policy.boost && age >= VERY_LATE => Level::Above,
        Some(age) if policy.raises() && age >= LATE => Level::Normal,
        _ => Level::Base,
    }
}

/// Whether to set the priorities for `want`, set for `now` before: up at once;
/// down after [`HOLD`] at the level, or at once with no request left (`age`
/// none); and where raised, again each [`HOLD`]: the oldest requests are other
/// workers' by then, or a worker has started since.
fn moves(now: Level, want: Level, held: Duration, age: Option<Duration>) -> bool {
    want > now || (want < now && age.is_none()) || (now > Level::Base && held >= HOLD)
}

/// Threads the pool may have: 64 workers and the helpers.
const SLOTS: usize = 64 + MOST_HELPERS;
/// Each thread's handle (0: none), kept for the process's life, and since when
/// the request it runs was submitted ([`clock`]; 0: it runs none).
static HANDLES: [AtomicIsize; SLOTS] = [const { AtomicIsize::new(0) }; SLOTS];
static RUNNING: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
/// Since when the oldest waiting request was submitted (0: none waits).
/// Written under the scheduler's lock.
static WAITING: AtomicU64 = AtomicU64::new(0);
/// The level the priorities were set for last, as its number, and when they
/// were ([`clock`]): written under [`SETTING`], held while they are set.
static NOW: AtomicU8 = AtomicU8::new(0);
static SET_AT: AtomicU64 = AtomicU64::new(0);
static SETTING: Mutex<()> = Mutex::new(());

thread_local! {
    /// The calling worker's slot; none on another thread.
    static OWN: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// `at` as microseconds of a clock of this module's own, never 0.
fn clock(at: Instant) -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    1 + at.saturating_duration_since(*START.get_or_init(Instant::now)).as_micros() as u64
}

/// The worker `slot` starts: its handle, for the raises.
pub(super) fn enter(slot: usize) {
    clock(Instant::now());
    if !policy().raises() || slot >= SLOTS {
        return;
    }
    OWN.set(Some(slot));
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThreadId, OpenThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
        };
        let rights = THREAD_SET_LIMITED_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION;
        // SAFETY: a handle of the calling thread, kept for the process's life.
        let handle = unsafe { OpenThread(rights, 0, GetCurrentThreadId()) };
        HANDLES[slot].store(handle as isize, Ordering::Release);
    }
}

/// The worker `slot` took a request submitted at `submitted`, or ended the
/// one it ran (`None`).
pub(super) fn runs(slot: usize, submitted: Option<Instant>) {
    if policy().raises()
        && let Some(running) = RUNNING.get(slot)
    {
        running.store(submitted.map_or(0, clock), Ordering::Relaxed);
    }
}

/// The oldest waiting request's Submit, under the scheduler's lock.
pub(super) fn waits(oldest: Option<Instant>) {
    WAITING.store(oldest.map_or(0, clock), Ordering::Relaxed);
}

/// Whether a waiting request is late and there are helpers to call for it
/// ([`waits`]): asked at the title's polls, where every worker may be busy.
pub(super) fn call_for_help() -> bool {
    if policy().helpers == 0 {
        return false;
    }
    let since = WAITING.load(Ordering::Relaxed);
    since != 0 && clock(Instant::now()).saturating_sub(since) >= LATE.as_micros() as u64
}

/// The slots whose requests are the oldest, at most [`BOOSTED`], oldest first.
fn oldest_running(running: &[u64]) -> Vec<usize> {
    let mut busy: Vec<(u64, usize)> =
        running.iter().enumerate().filter(|(_, since)| **since != 0).map(|(slot, since)| (*since, slot)).collect();
    busy.sort_unstable();
    busy.into_iter().take(BOOSTED).map(|(_, slot)| slot).collect()
}

/// Raises the workers where a request is late, and lets them down after. Any
/// thread; it returns at once where another looks, and with every part off.
pub(super) fn look() {
    let policy = policy();
    if !policy.raises() {
        return;
    }
    // The workers' requests now, and whether that moves the priorities: looked at once without
    // the lock (most looks stop there), and again under it, so that what is set is never what a
    // looker saw before another set the priorities since.
    let snapshot = || {
        let running: [u64; SLOTS] = RUNNING.each_ref().map(|r| r.load(Ordering::Relaxed));
        let oldest = running.iter().copied().chain([WAITING.load(Ordering::Relaxed)]).filter(|&s| s != 0).min();
        let now = clock(Instant::now());
        let age = oldest.map(|since| Duration::from_micros(now.saturating_sub(since)));
        let want = wanted(policy, age);
        let at = Level::of(NOW.load(Ordering::Relaxed));
        let held = Duration::from_micros(now.saturating_sub(SET_AT.load(Ordering::Relaxed)));
        moves(at, want, held, age).then_some((running, now, want, at))
    };
    if snapshot().is_none() {
        return;
    }
    // A looker that panicked holding the lock left nothing half set that the next one does not set again.
    let _setting = match SETTING.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    let Some((running, now, want, _)) = snapshot() else { return };
    NOW.store(want as u8, Ordering::Relaxed);
    SET_AT.store(now, Ordering::Relaxed);
    let boosted = if want == Level::Above { oldest_running(&running) } else { Vec::new() };
    let base = base_priority();
    let own = OWN.get();
    // A worker that looks sets its own last: lowered before the others, it may
    // get no processor to lower them.
    let others = (0..SLOTS).filter(|&slot| Some(slot) != own);
    for slot in others.chain(own) {
        let handle = HANDLES[slot].load(Ordering::Acquire);
        if handle != 0 {
            set_priority(handle, priority_at(want, base, boosted.contains(&slot)));
        }
    }
}

/// Windows' number for a worker's priority at `level` from its own, `base`: the boosted ones go
/// to 1 (above normal) at least, never past it unless they started there; recording runs at 2.
fn priority_at(level: Level, base: i32, boosted: bool) -> i32 {
    match level {
        Level::Base => base,
        Level::Above if boosted => base.max(1),
        _ => base.max(0),
    }
}

fn set_priority(handle: isize, priority: i32) {
    #[cfg(windows)]
    // SAFETY: a worker's handle, open for the process's life ([`enter`]).
    unsafe {
        windows_sys::Win32::System::Threading::SetThreadPriority(handle as _, priority);
    }
    #[cfg(not(windows))]
    let _ = (handle, priority);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn nothing_is_raised_unless_asked_and_only_while_a_request_is_late() {
        let off = Policy { urgent: true, helpers: 4, ..Policy::default() };
        assert_eq!(wanted(off, Some(MS(1000))), Level::Base);
        let catch_up = Policy { catch_up: true, ..Policy::default() };
        assert_eq!([0, 7, 8, 1000].map(|ms| wanted(catch_up, Some(MS(ms)))), [Level::Base, Level::Base, Level::Normal, Level::Normal]);
        let boost = Policy { boost: true, ..Policy::default() };
        assert_eq!([7, 8, 24, 25].map(|ms| wanted(boost, Some(MS(ms)))), [Level::Base, Level::Normal, Level::Normal, Level::Above]);
        assert_eq!(wanted(boost, None), Level::Base);
    }

    #[test]
    fn a_raise_is_at_once_and_a_lowering_after_a_hold_or_with_nothing_left() {
        assert!(moves(Level::Base, Level::Above, MS(0), Some(MS(30))));
        assert!(moves(Level::Normal, Level::Above, MS(0), Some(MS(30))));
        assert!(!moves(Level::Above, Level::Base, MS(49), Some(MS(1))));
        assert!(moves(Level::Above, Level::Base, MS(50), Some(MS(1))));
        assert!(moves(Level::Above, Level::Base, MS(0), None));
        // Nothing to set at the workers' own; where raised, the oldest are looked for again.
        assert!(!moves(Level::Base, Level::Base, MS(900), Some(MS(1))));
        assert!(!moves(Level::Above, Level::Above, MS(49), Some(MS(90))));
        assert!(moves(Level::Above, Level::Above, MS(50), Some(MS(90))));
        for level in [Level::Base, Level::Normal, Level::Above] {
            assert_eq!(Level::of(level as u8), level);
        }
    }

    #[test]
    fn a_raise_never_lowers_a_worker_and_stops_above_normal() {
        for base in [-1, 0] {
            for level in [Level::Base, Level::Normal, Level::Above] {
                for boosted in [false, true] {
                    let p = priority_at(level, base, boosted);
                    assert!((base..=1).contains(&p), "{level:?} {base} {boosted}: {p}");
                }
            }
        }
        assert_eq!(priority_at(Level::Above, 0, true), 1);
        assert_eq!(priority_at(Level::Above, -1, false), 0);
    }

    #[test]
    fn the_oldest_requests_workers_are_the_ones_boosted() {
        assert_eq!(oldest_running(&[0, 50, 0, 20, 30]), [3, 4]);
        assert_eq!(oldest_running(&[0, 50, 0]), [1]);
        assert!(oldest_running(&[0; 4]).is_empty());
    }

    #[test]
    fn helpers_are_a_number_within_bounds_and_needed_when_requests_pile_up_or_wait() {
        assert_eq!([None, Some(""), Some("0"), Some(" 2 "), Some("99"), Some("x")].map(helpers_for), [0, 0, 0, 2, 16, 0]);
        assert!(!needs_help(15, Some(MS(7)), 4));
        assert!(needs_help(16, Some(MS(0)), 4));
        assert!(needs_help(1, Some(MS(8)), 4));
        assert!(!needs_help(0, None, 4));
    }
}
