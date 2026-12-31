//! Drains pending async script callbacks and multi-pass GC finalizers during session shutdown
//! (`+0x29D_FAF0(8)`, retail `1.0.2.1`) before custom script-object pools are torn down at
//! `+0x3E0_8E30`.
//!
//! **What goes wrong.** During `CGame::ShutdownSession` (`+0x21B_6AB0`), the session shutdown
//! callback `+0x29D_FAF0(8)` runs with GC context 2 active. Between `+0x29D_FB46` and
//! `+0x29D_FB64`, it unregisters script globals/roots (`+0x3E2_1D30`), unloads script programs
//! (`+0x29D_FB90`), clears script tables (`+0x29D_FB50..+0x29D_FB5F`), and destroys every script
//! thread object (`+0x29D_5DE0`). It then calls `+0x404_6C20` (`ShutdownGC`) at `+0x29D_FB69`
//! before calling `+0x3E0_8E30` at `+0x29D_FB6E`, which tears down the five custom script-object
//! pools at `+0x98C_16F0` via `+0x3DE_0510` -> `+0x3DD_E870`. If any slot's allocation bitmap bit
//! is still set in `+0x3DD_E870`, the title zeroes the bitmap and traps with `int3` at
//! `+0x3DD_E8AD` (`STATUS_BREAKPOINT`).
//!
//! Two stock defects in `+0x29D_FAF0(8)` / `+0x3E0_8E30` leave live allocations in those pools:
//!
//! 1. **Single-pass `ShutdownGC` at `+0x29D_FB69`.** `+0x404_6C20` executes
//!    `StartGC(1, 0)` -> `WaitGC()` -> `return RunFinalizers()`. Inside full GC (`+0x508_4AC0`),
//!    `ProcessFinalizers` (`+0x1C_A7B0`, called at `+0x508_4DD8`) runs *before*
//!    `SweepCustomPools` (`+0x1C_A500`, called at `+0x508_4DF9`) and marks every unreachable
//!    finalizable object together with its entire transitive graph so it remains alive while its
//!    finalizer executes. Any custom-pool object reachable from an object finalized after
//!    `+0x29D_FB46..+0x29D_FB64` therefore survives Pass 1 and is skipped by `SweepCustomPools`.
//!    Every other shutdown drain in the binary (`+0x29D_FF17`, `+0x29E_7B76`, `+0x29E_7B9F`,
//!    `+0x29E_7BD1`, `+0x2BC_13A1`, `+0x2BC_13CE`, `+0x3DE_0E7E`, `+0x3EF_9B6A`, `+0x3EF_9D21`)
//!    loops `while (ShutdownGC()) {}` until `RunFinalizers()` returns `0`; `+0x29D_FB69` calls it
//!    only once and discards `al`.
//!
//! 2. **Undrained pending async script-callback queue (`+0xAAD_4540`) and late root
//!    unregistration.** `+0x3E0_8E30` does not unregister the `[+0x98C_1838]` GC root range until
//!    `+0x3E0_8E45` — *after* `+0x3DE_0510` has already checked the five custom pools — and
//!    session shutdown never calls `+0x67_1F60` to drain pending entries from `+0xAAD_4540`. Any
//!    entry queued after the last script frame holds both a strong GC handle at `[entry+0x18]`
//!    (in `GC+0x1588`) and GC pointers in `[+0x98C_1838]`, keeping its object graph rooted through
//!    `+0x29D_FB69`.
//!
//! **What this does.** Verifies the retail bytes of `+0x29D_FB5A..+0x29D_FB7D`, `+0x404_6C20`,
//! `+0x67_1F60`, and `+0x3E0_8E30`, then redirects the single `call +0x404_6C20` at `+0x29D_FB69`
//! to a hook that:
//! 1. Calls `+0x67_1F60` to drain any pending entries in `+0xAAD_4540`. Because `+0x29D_5DE0` at
//!    `+0x29D_FB64` has already destroyed all script threads and removed them from `+0x98C_1848`,
//!    `+0x67_1F60` dispatches nothing and simply calls `+0xD9_7560` on each entry (releasing its
//!    strong handle, freeing its payload, and zeroing its `[+0x98C_1838]` slot) before returning
//!    it to `+0xAAD_4520`.
//! 2. Loops `+0x404_6C20` until `RunFinalizers()` returns `0` (capped at [`MAX_GC_PASSES`]),
//!    sweeping all finalizer-rescued objects from the custom pools before `+0x3E0_8E30` runs.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use pengvin_loader::detour;

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

/// `ShutdownGC()`: `StartGC(1, 0); WaitGC(); return RunFinalizers();`.
const SHUTDOWN_GC_RVA: usize = 0x404_6C20;
/// Drains pending async script-callback entries from `+0xAAD_4540` back to `+0xAAD_4520`.
const DRAIN_ASYNC_QUEUE_RVA: usize = 0x67_1F60;

/// Tail of `+0x29D_FAF0(8)`:
/// `mov ecx, 8; call +0x223_8FE0; call +0x29D_5DE0; call +0x404_6C20; call +0x3E0_8E30;`
/// `call +0x404_6C40; call +0x3E2_1D60`.
const SHUTDOWN_CONTEXT: Site = Site {
    at: 0x29D_FB5A,
    what: "script session shutdown's single-pass ShutdownGC call before pool teardown",
    bytes: &[
        0xB9, 0x08, 0x00, 0x00, 0x00, 0xE8, 0x7C, 0x94, 0x85, 0xFF, 0xE8, 0x77, 0x62, 0xFF, 0xFF,
        0xE8, 0xB2, 0x70, 0x66, 0x01, 0xE8, 0xBD, 0x92, 0x42, 0x01, 0xE8, 0xC8, 0x70, 0x66, 0x01,
        0xE8, 0xE3, 0x21, 0x44, 0x01,
    ],
};
/// `call +0x404_6C20` inside [`SHUTDOWN_CONTEXT`].
const SHUTDOWN_GC_CALL_RVA: usize = 0x29D_FB69;
const SHUTDOWN_GC_CALL_BYTES: [u8; 5] = [0xE8, 0xB2, 0x70, 0x66, 0x01];
const RENEW_HANDLES_RVA: usize = 0x404_6C40;
const RENEW_HANDLES_CALL_RVA: usize = 0x29D_FB73;
const RENEW_HANDLES_CALL_BYTES: [u8; 5] = [0xE8, 0xC8, 0x70, 0x66, 0x01];

/// Full body of `+0x404_6C20` (`ShutdownGC`).
const SHUTDOWN_GC_FN: Site = Site {
    at: SHUTDOWN_GC_RVA,
    what: "script GC ShutdownGC helper",
    bytes: &[
        0x48, 0x83, 0xEC, 0x28, 0xB9, 0x01, 0x00, 0x00, 0x00, 0x31, 0xD2, 0xE8, 0xC0, 0xEB, 0x9B,
        0xFC, 0xE8, 0xBB, 0x64, 0xC9, 0xFC, 0x90, 0x48, 0x83, 0xC4, 0x28, 0xE9, 0x71, 0x9C, 0xD1,
        0xFD,
    ],
};

/// Prologue and empty-queue fast path of `+0x67_1F60` (`DrainPendingAsyncScriptCallbacks`).
const DRAIN_ASYNC_QUEUE_FN: Site = Site {
    at: DRAIN_ASYNC_QUEUE_RVA,
    what: "pending async script-callback queue drainer",
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC,
        0x38, 0x8B, 0x05, 0xCE, 0x25, 0x46, 0x0A, 0x8B, 0x0D, 0xCC, 0x25, 0x46, 0x0A, 0x39, 0xC8,
        0x75, 0x11,
    ],
};

/// Full body of `+0x3E0_8E30` (tears down the five custom pools before unregistering `[+0x98C_1838]`).
const TEARDOWN_POOLS_FN: Site = Site {
    at: 0x3E0_8E30,
    what: "script custom-pool teardown helper",
    bytes: &[
        0x48, 0x83, 0xEC, 0x28, 0xE8, 0xD7, 0x76, 0xFD, 0xFF, 0xE8, 0x22, 0x00, 0x00, 0x00, 0x48,
        0x8B, 0x0D, 0xF3, 0x89, 0xAB, 0x05, 0xE8, 0x36, 0xD7, 0x81, 0xFD, 0x90, 0x48, 0x83, 0xC4,
        0x28, 0xE9, 0x1C, 0x00, 0x00, 0x00,
    ],
};

const CHECK_POOLS_FN: Site = Site {
    at: 0x3DE_0510,
    what: "script custom-pool walk",
    bytes: &[
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x8B, 0x05, 0xD0, 0x11, 0xAE, 0x05, 0x48, 0x85, 0xC0,
        0x74, 0x21, 0x48, 0xC1, 0xE0, 0x04, 0x48, 0x8D, 0x35, 0xC4, 0x11, 0xAE, 0x05, 0x48, 0x8D,
        0x3C, 0x40, 0x48, 0x89, 0xF1, 0xE8, 0x38, 0xE3, 0xFF, 0xFF, 0x48, 0x83, 0xC6, 0x30,
    ],
};

const POOL_PLACE: Site = Site {
    at: 0xEC_299C,
    what: "address of a place in a script custom pool",
    bytes: &[
        0x0F, 0xAF, 0x47, 0x08, 0x8B, 0x77, 0x0C, 0x48, 0x03, 0x47, 0x18, 0x48, 0x8B, 0x09,
    ],
};

const HOLD_TASK_SLOT: Site = Site {
    at: 0x381_A207,
    what: "script task hold's slot",
    bytes: &[
        0x4C, 0x8B, 0x80, 0x70, 0x14, 0x00, 0x00, 0x49, 0x8B, 0x88, 0x10, 0x16, 0x00, 0x00, 0x45,
        0x8B, 0x90, 0x1C, 0x16, 0x00, 0x00, 0x49, 0x8B, 0x80, 0x08, 0x16, 0x00, 0x00,
    ],
};

const HOLD_TASK_USED: Site = Site {
    at: 0x381_A2F3,
    what: "script task hold's list of used slots",
    bytes: &[
        0xB9, 0x01, 0x00, 0x00, 0x00, 0x4D, 0x8B, 0x88, 0x20, 0x16, 0x00, 0x00, 0x0F, 0xB7, 0xD0,
        0xC4, 0xE2, 0x79, 0xF7, 0xC9, 0x41, 0x89, 0xD2, 0x41, 0xC1, 0xEA, 0x05, 0x41, 0xC1, 0xE2,
        0x02, 0xF0, 0x43, 0x09, 0x0C, 0x11, 0x89, 0xC1, 0x41, 0xB9, 0xFE, 0xFF, 0xFF, 0xFF, 0x49,
        0x8B, 0x80, 0x30, 0x16, 0x00, 0x00, 0x41, 0xD3, 0xC1, 0xF0, 0x46, 0x21, 0x0C, 0x10, 0x44,
        0x8D, 0x4A, 0x01, 0x41, 0x8B, 0x88, 0x40, 0x16, 0x00, 0x00,
    ],
};

const RENEW_HOLDS_CALL: Site = Site {
    at: 0x3E1_ABD4,
    what: "script holds in the clean-up of a session's handles",
    bytes: &[
        0x48, 0x8D, 0x8E, 0x88, 0x15, 0x00, 0x00, 0xE8, 0x80, 0x00, 0x00, 0x00,
    ],
};

const RENEW_HOLDS_FREE: Site = Site {
    at: 0x3E1_ADE1,
    what: "script holds' list of free slots",
    bytes: &[
        0x8B, 0x86, 0x90, 0x00, 0x00, 0x00, 0x85, 0xC0, 0x0F, 0x84, 0xDF, 0x00, 0x00, 0x00, 0xC7,
        0x86, 0x94, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0xC7, 0x86, 0x80, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x66, 0xC7, 0x86, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x89,
        0x86, 0x86, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x8E, 0x88, 0x00, 0x00, 0x00, 0x83, 0xF8, 0x01,
        0x75, 0x05, 0x49, 0x89, 0xC9, 0xEB, 0x27, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x66, 0xBA,
        0x02, 0x00, 0x49, 0x89, 0xC9, 0x44, 0x8D, 0x52, 0xFF, 0x45, 0x89, 0xC0, 0x66, 0x45, 0x89,
        0x11, 0x4E, 0x8D, 0x0C, 0xC1, 0x44, 0x0F, 0xB7, 0xC2, 0xFF, 0xC2, 0x44, 0x39, 0xC0, 0x77,
        0xE6, 0x66, 0x41, 0xC7, 0x01, 0xFF, 0xFF,
    ],
};

const ALL_SITES: [&Site; 10] = [
    &SHUTDOWN_CONTEXT,
    &SHUTDOWN_GC_FN,
    &DRAIN_ASYNC_QUEUE_FN,
    &TEARDOWN_POOLS_FN,
    &CHECK_POOLS_FN,
    &POOL_PLACE,
    &HOLD_TASK_SLOT,
    &HOLD_TASK_USED,
    &RENEW_HOLDS_CALL,
    &RENEW_HOLDS_FREE,
];

const POOLS_RVA: usize = 0x98C_16F0;
const POOL_COUNT_RVA: usize = 0x98C_16EC;
const TLS_HEAP: usize = 0x1470;
const HEAP_HOLDS: usize = 0x1608;
const HELD_OBJECT: u64 = (1 << 56) - 1;

#[repr(C)]
struct TaskPool {
    region: u32,
    places: u32,
    place_size: u32,
    align: u32,
    layout: u64,
    memory: u64,
    used: u64,
    used_words: u32,
    used_bits: u32,
}

impl TaskPool {
    fn contains(&self, object: u64) -> bool {
        let size = u64::from(self.places) * u64::from(self.place_size);
        self.memory != 0 && object.checked_sub(self.memory).is_some_and(|at| at < size)
    }
}

#[repr(C)]
struct Holds {
    free: u64,
    slots: usize,
    capacity: u32,
    stride: u32,
    used: usize,
    used_size: [u32; 2],
    locks: usize,
    locks_size: [u32; 2],
    end: u32,
}

const _: () = assert!(size_of::<TaskPool>() == 0x30);
const _: () = assert!(std::mem::offset_of!(Holds, end) == 0x38);

const NO_SLOT: u16 = u16::MAX;

impl Holds {
    fn slot(&self, index: u16) -> *mut u64 {
        (self.slots + usize::from(index) * self.stride as usize) as *mut u64
    }

    fn is_used(&self, index: u16) -> bool {
        let used = unsafe { &*(self.used as *const AtomicU32).add(usize::from(index) / 32) };
        used.load(Ordering::Acquire) >> (index % 32) & 1 == 1
    }
}

struct Left {
    index: u16,
    empty: u64,
}

static LEFT: Mutex<Vec<Left>> = Mutex::new(Vec::new());

unsafe fn empty_task_holds(pools: &[TaskPool], holds: &Holds, left: &mut Vec<Left>) -> usize {
    left.retain_mut(|left| {
        let held =
            unsafe { (*(holds.slot(left.index) as *const AtomicU64)).load(Ordering::Acquire) };
        left.empty = held;
        holds.is_used(left.index) && held & HELD_OBJECT == 0
    });
    let mut emptied = 0;
    for index in 0..holds.end as u16 {
        if !holds.is_used(index) {
            continue;
        }
        let slot = unsafe { &*(holds.slot(index) as *const AtomicU64) };
        let held = slot.load(Ordering::Acquire);
        if !pools.iter().any(|pool| pool.contains(held & HELD_OBJECT)) {
            continue;
        }
        let empty = held & !HELD_OBJECT;
        if slot
            .compare_exchange(held, empty, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            left.push(Left { index, empty });
            emptied += 1;
        }
    }
    emptied
}

unsafe fn keep_left_slots(holds: &mut Holds, left: &[Left]) -> usize {
    let mut first = (holds.free >> 32) as u16;
    let mut before = None;
    let mut index = first;
    let mut kept = 0;
    while index != NO_SLOT && kept < left.len() {
        let slot = holds.slot(index);
        let next = unsafe { slot.cast::<u16>().read() };
        if let Some(left) = left.iter().find(|left| left.index == index) {
            match before {
                Some(before) => unsafe { holds.slot(before).cast::<u16>().write(next) },
                None => first = next,
            }
            let (word, bit) = (usize::from(index) / 32, 1 << (index % 32));
            unsafe {
                slot.write(left.empty);
                *(holds.used as *mut u32).add(word) |= bit;
                *(holds.locks as *mut u32).add(word) &= !bit;
            }
            holds.end = holds.end.max(u32::from(index) + 1);
            kept += 1;
        } else {
            before = Some(index);
        }
        index = next;
    }
    let free = (holds.free >> 48) - kept as u64;
    holds.free = holds.free & 0xFFFF_FFFF | u64::from(first) << 32 | free << 48;
    kept
}

fn session_holds() -> Option<*mut Holds> {
    let block = pengvin_loader::title_tls_block()?;
    let heap = unsafe { *((block + TLS_HEAP) as *const usize) };
    (heap != 0).then_some((heap + HEAP_HOLDS) as *mut Holds)
}

fn empty_left_task_holds() -> usize {
    let base = TITLE.load(Ordering::Acquire);
    let Some(holds) = session_holds().filter(|_| base != 0) else {
        return 0;
    };
    let pools = unsafe {
        let count = *((base + POOL_COUNT_RVA) as *const u32) as usize;
        std::slice::from_raw_parts((base + POOLS_RVA) as *const TaskPool, count)
    };
    let mut left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    let emptied = unsafe { empty_task_holds(pools, &*holds, &mut left) };
    if emptied != 0 {
        tracing::info!(
            tasks = emptied,
            "script session shutdown: let go of tasks that were still held"
        );
    }
    emptied
}

extern "win64" fn renew_handles() {
    let renew = RENEW_HANDLES.load(Ordering::Acquire);
    if renew == 0 {
        return;
    }
    let renew: unsafe extern "win64" fn() = unsafe { std::mem::transmute(renew) };
    unsafe { renew() };
    let left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    if left.is_empty() {
        return;
    }
    if let Some(holds) = session_holds() {
        let kept = unsafe { keep_left_slots(&mut *holds, &left) };
        tracing::info!(
            kept,
            left = left.len(),
            "script session shutdown: kept the places of tasks that may be given back late"
        );
    }
}

/// Upper bound on `ShutdownGC` finalizer-drain iterations so a pathological resurrecting finalizer
/// cannot hang session shutdown indefinitely.
const MAX_GC_PASSES: u32 = 64;

type DrainAsyncQueue = unsafe extern "win64" fn();
type ShutdownGc = unsafe extern "win64" fn() -> u8;

static DRAIN_ASYNC_QUEUE: AtomicUsize = AtomicUsize::new(0);
static SHUTDOWN_GC: AtomicUsize = AtomicUsize::new(0);
static RENEW_HANDLES: AtomicUsize = AtomicUsize::new(0);
static TITLE: AtomicUsize = AtomicUsize::new(0);

extern "win64" fn drain_session_gc() -> u8 {
    let drain_addr = DRAIN_ASYNC_QUEUE.load(Ordering::Acquire);
    if drain_addr != 0 {
        // SAFETY: verified retail `+0x67_1F60`, called on the session-shutdown thread in GC context
        // 2 immediately after `+0x29D_5DE0` destroyed all script threads.
        let drain: DrainAsyncQueue = unsafe { std::mem::transmute(drain_addr) };
        unsafe { drain() };
    }
    let least = if empty_left_task_holds() == 0 { 1 } else { 2 };

    let gc_addr = SHUTDOWN_GC.load(Ordering::Acquire);
    if gc_addr == 0 {
        return 0;
    }
    // SAFETY: verified retail `+0x404_6C20`, called at the exact site `+0x29D_FB69` where the title
    // invokes it with GC context 2 active.
    let shutdown_gc: ShutdownGc = unsafe { std::mem::transmute(gc_addr) };

    let mut passes = 0u32;
    let mut last = 0u8;
    while passes < MAX_GC_PASSES {
        passes += 1;
        // SAFETY: as above.
        last = unsafe { shutdown_gc() };
        if last == 0 && passes >= least {
            break;
        }
    }

    if last != 0 {
        tracing::warn!(
            passes,
            "script session shutdown: GC finalizers remained active after pass limit"
        );
    } else if passes > least {
        tracing::info!(
            passes,
            "script session shutdown: drained finalizer-rescued GC objects before pool teardown"
        );
    }
    last
}

/// Verifies all retail anchor sites and hooks `+0x29D_FB69` so session shutdown drains pending
/// async script callbacks and loops `ShutdownGC()` until all finalizers finish before `+0x3E0_8E30`
/// tears down the custom script-object pools. Returns `true` when installed.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped for the process and no title thread executes
/// these bytes yet.
pub unsafe fn install(base: usize, size: usize) -> bool {
    for site in ALL_SITES {
        // SAFETY: forwarded from caller.
        if unsafe { matches(base, size, site) } != Patched::Done {
            tracing::warn!(
                what = site.what,
                at = %format_args!("+{:#x}", site.at),
                "script shutdown GC drain: title bytes were not recognized (another build?)"
            );
            return false;
        }
    }

    DRAIN_ASYNC_QUEUE.store(base + DRAIN_ASYNC_QUEUE_RVA, Ordering::Release);
    SHUTDOWN_GC.store(base + SHUTDOWN_GC_RVA, Ordering::Release);
    RENEW_HANDLES.store(base + RENEW_HANDLES_RVA, Ordering::Release);
    TITLE.store(base, Ordering::Release);

    let hook = drain_session_gc as *const () as usize;
    // SAFETY: `+0x29D_FB69` was verified inside `SHUTDOWN_CONTEXT`, targets are published above,
    // and no title thread runs yet.
    if let Err(error) =
        unsafe { detour::call_site(base + SHUTDOWN_GC_CALL_RVA, &SHUTDOWN_GC_CALL_BYTES, hook) }
    {
        tracing::warn!(
            ?error,
            "script shutdown GC drain: could not hook ShutdownGC call site"
        );
        return false;
    }
    let hook = renew_handles as *const () as usize;
    if let Err(error) = unsafe {
        detour::call_site(
            base + RENEW_HANDLES_CALL_RVA,
            &RENEW_HANDLES_CALL_BYTES,
            hook,
        )
    } {
        tracing::warn!(
            ?error,
            "script shutdown GC drain: could not hook the clean-up of the handles"
        );
        return false;
    }

    tracing::info!(
        "script shutdown GC drain: draining pending async callbacks and GC finalizers before custom-pool teardown"
    );
    true
}
