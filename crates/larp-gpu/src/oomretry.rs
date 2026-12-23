//! A creation the system refuses for want of memory, tried once more.
//!
//! When D3D12 refuses a heap, a texture or a buffer with `E_OUTOFMEMORY`, or the system's
//! `ERROR_NOT_ENOUGH_MEMORY` or `ERROR_COMMITMENT_LIMIT` (the PC's memory and page files used
//! up), the layer may still hold memory it keeps only for speed. Before this module such a
//! refusal ended the creation: a texture with no host copy, a buffer committed instead of
//! placed, a heap kind paused for a second (`crate::heaps`), or the run's end further on.
//!
//! [`once_more`] gives the creation one more try after a pass that lets go, at once and on the
//! calling thread, of what is kept for speed ([`give_back`]):
//! - the empty heaps of placed buffers of every kind (`crate::heaps::let_go_empty_now`);
//! - the empty heaps of placed textures past their floor of two heaps
//!   (`crate::texheap::keep_empty`), as under commit pressure;
//! - the unused mip textures kept (`crate::mips::drop_kept_now`), as under critical commit
//!   pressure.
//!
//! Each step takes its lock only if it is free (`try_lock`), so a creation made under one of
//! them never waits on itself, and none makes anything. The second refusal is the answer:
//! never a third try. A thread in the pass or in the second try is not given another
//! (a creation inside a creation), and a pass within [`PASS_EVERY`] of the last is skipped (the
//! second try still made), so a burst of refusals is not a burst of passes. Nothing is tried
//! on a removed device.
//!
//! What it already had before: `crate::heaps` pauses a heap kind after out of memory and lets
//! one try through a second later; `crate::lowram` cuts the kept mips and empty heaps ahead of
//! a refusal by the commit headroom (`LARP_COMMIT_PRESSURE`); `crate::host::note_out_of_memory`
//! says the first refusal with the memory figures.
//!
//! `LARP_OOM_RETRY=1` (read once, off unless set; ported from Clancy 2.0, `6d134114`). The placed
//! textures' allocator already releases its empty blocks and tries again (`crate::texheap`).

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::core::HRESULT;

/// `E_OUTOFMEMORY`.
const OUT_OF_MEMORY: i32 = 0x8007_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_NOT_ENOUGH_MEMORY)`.
const NOT_ENOUGH_MEMORY: i32 = 0x8007_0008_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_COMMITMENT_LIMIT)`: the PC's memory and page files used up.
const COMMITMENT_LIMIT: i32 = 0x8007_05AF_u32 as i32;

/// The least time between two passes that let go of memory ([`give_back`]), in µs.
const PASS_EVERY: u64 = 250_000;

/// Whether `code` is a refusal for want of memory (never a removed device or a bad argument).
pub(crate) fn short_of_memory(code: HRESULT) -> bool {
    matches!(code.0, OUT_OF_MEMORY | NOT_ENOUGH_MEMORY | COMMITMENT_LIMIT)
}

/// `LARP_OOM_RETRY` (read once, said at info).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("LARP_OOM_RETRY").ok().as_deref());
        tracing::info!(
            on,
            "memory: a creation refused for want of memory is tried once more after letting go of what is kept \
             for speed (LARP_OOM_RETRY)"
        );
        on
    })
}

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

thread_local! {
    /// This thread is in a pass or a second try: a creation inside it is not tried again.
    static TRYING: Cell<bool> = const { Cell::new(false) };
}

/// [`TRYING`] while it lives, cleared when dropped (a panic included).
struct Trying;

impl Trying {
    fn enter() -> Option<Self> {
        // (Made only when entered: a dropped one would clear the mark.)
        (!TRYING.replace(true)).then(|| Self)
    }
}

impl Drop for Trying {
    fn drop(&mut self) {
        TRYING.set(false);
    }
}

/// Refusals for want of memory seen, of them made on the second try, refused again, and passes
/// run ([`counts`]).
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const REFUSED: usize = 0;
const MADE: usize = 1;
const AGAIN: usize = 2;
const PASSES: usize = 3;

/// [`COUNTS`] as they are.
pub(crate) fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|c| c.load(Relaxed))
}

/// `make`, and where it is refused for want of memory (`short`) with `on`, `free` then `make`
/// once more: the second answer is the answer. No second try inside another one's pass or
/// try on this thread.
pub(crate) fn once_more_with<T, E>(
    on: bool,
    short: impl Fn(&E) -> bool,
    free: impl FnOnce(),
    mut make: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let error = match make() {
        Ok(made) => return Ok(made),
        Err(e) => e,
    };
    if !short(&error) {
        return Err(error);
    }
    COUNTS[REFUSED].fetch_add(1, Relaxed);
    let Some(_trying) = on.then(Trying::enter).flatten() else {
        return Err(error);
    };
    free();
    let again = make();
    COUNTS[if again.is_ok() { MADE } else { AGAIN }].fetch_add(1, Relaxed);
    again
}

/// [`once_more_with`] for a D3D12 creation of `what` (`bytes` long, for the log): the pass is
/// [`give_back`], none on a removed device.
pub(crate) fn once_more<T>(
    what: &str,
    bytes: u64,
    make: impl FnMut() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    let before = COUNTS[REFUSED].load(Relaxed);
    let made = once_more_with(
        on(),
        |e: &windows::core::Error| short_of_memory(e.code()),
        give_back,
        make,
    );
    let [refused, again_made, again_refused, passes] = counts();
    if refused > before && said_lately() {
        let error = made.as_ref().err().map(windows::core::Error::code);
        tracing::warn!(
            what,
            mb = ?(bytes > 0).then_some(bytes >> 20),
            ?error,
            refused,
            made_on_the_second_try = again_made,
            refused_again = again_refused,
            passes,
            "memory: a creation refused for want of memory was tried once more (LARP_OOM_RETRY; said at most \
             every 5 s)"
        );
    }
    made
}

/// Whether a line may be said now: at most one every 5 s.
fn said_lately() -> bool {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_us();
    let last = LAST.load(Relaxed);
    (last == 0 || now.saturating_sub(last) >= 5_000_000) && LAST.compare_exchange(last, now, Relaxed, Relaxed).is_ok()
}

/// Whether a pass may run at `now` (µs) after the last at `last` (0: none yet).
fn pass_due(last: u64, now: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= PASS_EVERY
}

/// Lets go at once of what is kept for speed (module comment), unless a pass ran within
/// [`PASS_EVERY`].
fn give_back() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_us().max(1);
    let last = LAST.load(Relaxed);
    if !pass_due(last, now) || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    COUNTS[PASSES].fetch_add(1, Relaxed);
    let heaps = crate::heaps::let_go_empty_now();
    crate::texheap::release_empty_now();
    let mips = crate::mips::drop_kept_now();
    tracing::debug!(
        buffer_heaps = heaps,
        kept_mips_mb = mips >> 20,
        "memory: refused for want of memory: empty heaps and kept mip textures let go before one more try \
         (LARP_OOM_RETRY)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oom() -> HRESULT {
        HRESULT(OUT_OF_MEMORY)
    }

    /// One more try, and only one, after one pass, for a refusal for want of memory alone; none
    /// with the switch off, nor inside another's try.
    #[test]
    fn a_refusal_for_want_of_memory_is_tried_once_more_and_never_again() {
        let short = |e: &HRESULT| short_of_memory(*e);
        // Made at once: no pass.
        let mut passes = 0;
        let r: Result<u32, HRESULT> = once_more_with(true, short, || passes += 1, || Ok(7));
        assert_eq!((r, passes), (Ok(7), 0));
        // Refused, then made.
        let (mut tries, mut passes) = (0, 0);
        let r = once_more_with(true, short, || passes += 1, || {
            tries += 1;
            if tries == 1 { Err(oom()) } else { Ok(tries) }
        });
        assert_eq!((r, tries, passes), (Ok(2), 2, 1));
        // Refused twice: the second answer, no third try.
        let mut tries = 0;
        let r: Result<(), HRESULT> = once_more_with(true, short, || {}, || {
            tries += 1;
            Err(HRESULT(COMMITMENT_LIMIT))
        });
        assert_eq!((r, tries), (Err(HRESULT(COMMITMENT_LIMIT)), 2));
        // Another failure: not tried again.
        let mut tries = 0;
        let invalid = HRESULT(0x8007_0057_u32 as i32);
        let r: Result<(), HRESULT> = once_more_with(true, short, || panic!("no pass"), || {
            tries += 1;
            Err(invalid)
        });
        assert_eq!((r, tries), (Err(invalid), 1));
        // Off: not tried again.
        let mut tries = 0;
        let r: Result<(), HRESULT> = once_more_with(false, short, || panic!("no pass"), || {
            tries += 1;
            Err(oom())
        });
        assert_eq!((r, tries), (Err(oom()), 1));
        // A creation inside the pass and inside the second try gets no try of its own.
        let mut inner = Vec::new();
        let mut tries = 0;
        let r: Result<(), HRESULT> = once_more_with(
            true,
            short,
            || {
                let mut n = 0;
                let _ = once_more_with::<(), HRESULT>(true, short, || panic!("nested pass"), || {
                    n += 1;
                    Err(oom())
                });
                inner.push(n);
            },
            || {
                tries += 1;
                if tries == 2 {
                    let mut n = 0;
                    let _ = once_more_with::<(), HRESULT>(true, short, || panic!("nested pass"), || {
                        n += 1;
                        Err(oom())
                    });
                    assert_eq!(n, 1);
                }
                Err(oom())
            },
        );
        assert_eq!((r, tries, inner), (Err(oom()), 2, vec![1]));
        // The thread may try again afterwards.
        assert!(!TRYING.get());
    }

    /// A creation made by the first try and refused after (a map refused for want of memory):
    /// the second try lets go of what the first made before making its own, as the upload and
    /// shared buffers' do (`buffer = None` first), so nothing is left behind.
    #[test]
    fn what_a_refused_first_try_made_is_let_go_before_the_second() {
        use std::sync::atomic::AtomicUsize;
        static ALIVE: AtomicUsize = AtomicUsize::new(0);
        struct Made;
        impl Made {
            fn new() -> Self {
                ALIVE.fetch_add(1, Relaxed);
                Made
            }
        }
        impl Drop for Made {
            fn drop(&mut self) {
                ALIVE.fetch_sub(1, Relaxed);
            }
        }
        // The out slot as D3D12 fills it: written over without a drop.
        fn create(out: &mut Option<Made>) {
            std::mem::forget(out.replace(Made::new()));
        }
        let mut buffer: Option<Made> = None;
        let mut tries = 0;
        let r = once_more_with(
            true,
            |e: &HRESULT| short_of_memory(*e),
            || {},
            || {
                buffer = None;
                create(&mut buffer);
                tries += 1;
                // The map: refused the first time.
                if tries == 1 { Err(oom()) } else { Ok(()) }
            },
        );
        assert_eq!((r, tries), (Ok(()), 2));
        assert!(buffer.is_some());
        assert_eq!(ALIVE.load(Relaxed), 1);
        drop(buffer);
        assert_eq!(ALIVE.load(Relaxed), 0);
    }

    #[test]
    fn only_refusals_for_want_of_memory_count() {
        assert!(short_of_memory(HRESULT(OUT_OF_MEMORY)));
        assert!(short_of_memory(HRESULT(NOT_ENOUGH_MEMORY)));
        assert!(short_of_memory(HRESULT(COMMITMENT_LIMIT)));
        // DXGI_ERROR_DEVICE_REMOVED, E_INVALIDARG.
        assert!(!short_of_memory(HRESULT(0x887A_0005_u32 as i32)));
        assert!(!short_of_memory(HRESULT(0x8007_0057_u32 as i32)));
    }

    #[test]
    fn passes_are_a_quarter_second_apart_at_least() {
        assert!(pass_due(0, 5));
        assert!(!pass_due(1_000_000, 1_000_000 + PASS_EVERY - 1));
        assert!(pass_due(1_000_000, 1_000_000 + PASS_EVERY));
    }

    #[test]
    fn the_switch_is_off_unless_set() {
        assert!(!asked(None) && !asked(Some("")) && !asked(Some("0")));
        assert!(asked(Some("1")) && asked(Some(" ON ")));
    }
}
