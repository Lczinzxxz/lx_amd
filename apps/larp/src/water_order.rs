//! `LARP_WATER_DISTURBER_ORDER=1` (off by default; read once at start):
//! keeps the title's render-side water disturbers in the generation they
//! were made for, so foam and ripples on small water bodies stop dropping out
//! and doubling from frame to frame. Build 1.0.2.1 only; any other image, or
//! any byte below that differs, installs nothing. Ported from
//! PixelFoundry2932/larp 0ad7c2b3 (larpcity/larp #6799). LX: every byte,
//! the replaced sites included, is compared before the first write, and
//! the install logs whether it is active.
//!
//! **What goes wrong.** The title keeps its water disturbers in two
//! managers (A at `MANAGERS[0]`, B `0x220760` above it), each with two banks
//! and a selector at `+0x9D310`. Writers append to the bank the selector
//! names (`0xED0890`, reached only through the router's tail branch at
//! `0xED06AA`); a job worker rotates both managers once a frame (`0x395990`,
//! through the thunk at `0x395980`, about 4 ms after the engine's frame swap
//! `0x8DE430`), holding both managers' locks from there until `0x560420`
//! releases them. The render-side water pass (`A8DE37` -> `0x2623BD0` -> ...
//! -> `0xAA4300` per manager, submitting through `0x8E0B50` at `0xAA453B`,
//! `0xAA49ED` and `0xAA4B0A`) runs on a recording thread either before or
//! after that rotation, with nothing ordering the two: a frame's records then
//! land in the bank that was already published (that generation holds two
//! frames, the next none). The guest's lock makes each append and each
//! rotation atomic; nothing else orders them.
//!
//! **What this does.** Records the water pass submits are copied (the
//! `0xB0` bytes `0xED0890` reads) into a per-thread set instead of being
//! appended. When the pass returns, the set is committed under both
//! managers' locks, taken with the title's own lock routine in the order the
//! rotation takes them (A, then B): appended now if its swap interval's
//! rotation has already run and the current generation holds no other pass's
//! set; else kept (one set) and appended at the next rotation's exit, while
//! that rotation still holds both locks, so no newer set can overtake it.
//! Every pass's set thus lands in the generation its interval's rotation
//! opens, whichever side of that rotation the pass ran on. Every record still
//! goes through the title's own `0xED0890`, which accepts or rejects it as it
//! always does. Records from any other path, and everything when a check
//! fails, take the title's own path unchanged.
//!
//! **Fallbacks, each counted in the `water order:` line (every ~5 s when a
//! count changed):** a set over [`SET_CAP`] records, a second waiting set,
//! a set while rotations have stopped (two swaps without one: loads,
//! pauses), and the period before the first rotation are appended at once,
//! as the title would. A waiting set whose rotation came more than one swap
//! late is dropped (`stale`). A selector that did not alternate between two
//! rotations (something else rotated) clears the waiting set. Lock ownership
//! or reentry that does not match the title's protocol latches the switch
//! off for the run (`disabled`), after which everything takes the title's path.

use std::cell::{Cell, UnsafeCell};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

const HASH: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "LARP_WATER_DISTURBER_ORDER";

/// The two disturber managers (A, B = A + 0x220760), and offsets in each.
const MANAGERS: [usize; 2] = [0xa4dc080, 0xa6fc7e0];
const LOCK: usize = 0x40;
const SELECTOR: usize = 0x9d310;
/// Bank headers: capacity (u32) then count (u32), bank 0 and bank 1.
const BANKS: [usize; 2] = [0x2d2f0, 0x65300];
/// Bytes of a submitted record that `0xED0890` reads (highest read: a qword at 0xA0).
const RECORD: usize = 0xb0;
/// Records one water pass may hold back; more go to the title's path at once.
pub(crate) const SET_CAP: usize = 128;

const PASS_FN: usize = 0x2623bd0;
const SUBMIT_FN: usize = 0x8e0b50;
const APPEND_FN: usize = 0xed0890;
const ROTATE_FN: usize = 0x395990;
const SWAP_FN: usize = 0x8de430;
const LOCK_FN: usize = 0x4b40;
const UNLOCK_FN: usize = 0x4d9dab0;

/// Direct calls redirected to this module (site, the five bytes there).
const PASS_SITE: (usize, [u8; 5]) = (0xa8de37, [0xe8, 0x94, 0x5d, 0xb9, 0x01]);
const SUBMIT_SITES: [(usize, [u8; 5]); 3] = [
    (0xaa453b, [0xe8, 0x10, 0xc6, 0xe3, 0xff]),
    (0xaa49ed, [0xe8, 0x5e, 0xc1, 0xe3, 0xff]),
    (0xaa4b0a, [0xe8, 0x41, 0xc0, 0xe3, 0xff]),
];
const SWAP_SITE: (usize, [u8; 5]) = (0x8de424, [0xe8, 0x07, 0x00, 0x00, 0x00]);
/// Tail branches replaced: the router's into the append, the thunk's into the rotation.
const ROUTE_TAIL: (usize, [u8; 5]) = (0xed06aa, [0xe9, 0xe1, 0x01, 0x00, 0x00]);
const ROTATE_TAIL: (usize, [u8; 5]) = (0x395984, [0xe9, 0x07, 0x00, 0x00, 0x00]);

/// The title's code that the offsets above describe, compared before anything is written.
const VERIFY: &[(usize, &[u8])] = &[
    (0x395980, &[0x48, 0x8b, 0x49, 0x38]), // rcx = manager A
    (
        0x395990,
        &[
            0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce, 0x48, 0x83, 0xc1, 0x40,
        ],
    ), // lock A
    (0x3959b2, &[0x48, 0x8d, 0xbe, 0x60, 0x07, 0x22, 0x00]), // B = A + 0x220760
    (0x3959e0, &[0x8b, 0x81, 0x10, 0xd3, 0x09, 0x00]), // selector flip
    (0x395a15, &[0x48, 0x69, 0xc0, 0x10, 0x80, 0x03, 0x00]), // bank stride
    (
        0x395a1c,
        &[
            0x48, 0xc7, 0x84, 0x06, 0xf0, 0xd2, 0x02, 0x00, 0x00, 0x04, 0x00, 0x00,
        ],
    ), // new write bank
    (
        0x395a30,
        &[
            0x89, 0xc8, 0xc1, 0xe9, 0x1f, 0x01, 0xc1, 0x83, 0xe1, 0xfe, 0x29, 0xc8, 0xc3,
        ],
    ), // bank = selector & 1
    (0xed08fb, &[0x48, 0x8d, 0x71, 0x40]), // append locks +0x40
    (0xed0921, &[0x42, 0x8b, 0x84, 0x37, 0xf4, 0xd2, 0x02, 0x00]), // count at +4
    (
        0xed0a40,
        &[
            0x8b, 0x48, 0x04, 0x8d, 0x51, 0x01, 0x48, 0x69, 0xc9, 0xe0, 0x00, 0x00, 0x00, 0x89,
            0x50, 0x04,
        ],
    ),
    (LOCK_FN, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53]),
    (UNLOCK_FN, &[0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a]),
];

// ---------------------------------------------------------------------------
// The ordering rule, free of guest memory (unit-tested below).

/// What a pass's set does at the pass's end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// Append now; the current generation is this pass's.
    Now,
    /// Keep it; append at the next rotation's exit.
    Defer,
    /// Append now as the title would: before the first rotation (`Unsynced`),
    /// rotations stopped (`Stalled`), over the set cap (`Overflow`), or a set is
    /// already waiting (`Extra`).
    Native(Why),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    Unsynced,
    Stalled,
    Overflow,
    Extra,
}
/// What a rotation's exit does with the waiting set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rotated {
    Idle,
    /// Append the waiting set now (it owns the new generation).
    Replay,
    /// The waiting set's rotation came more than one swap late: dropped.
    Stale,
    /// The selectors did not alternate: something else rotated; waiting set dropped.
    Foreign,
}

/// One generation per rotation; at most one pass's set in each; at most one set waiting.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    rotations: u64,
    /// Swap count at the last rotation.
    rotated_at: u64,
    /// Pass that owns the current generation (0: none).
    owner: u64,
    /// Waiting set: (pass, swap count when the pass began).
    waiting: Option<(u64, u64)>,
    selectors: [u32; 2],
}
impl Ledger {
    pub(crate) fn pass_end(&mut self, pass: u64, began: u64, swaps: u64, overflow: bool) -> End {
        if self.rotations == 0 {
            return End::Native(Why::Unsynced);
        }
        if swaps >= self.rotated_at.saturating_add(2) {
            self.waiting = None;
            self.owner = 0;
            return End::Native(Why::Stalled);
        }
        if overflow {
            if self.owner == 0 {
                self.owner = pass;
            }
            return End::Native(Why::Overflow);
        }
        // A pass that began before its swap interval's rotation belongs to the
        // generation that rotation opens, never to the one still current, even
        // when that one is empty (else an early pass followed by a late one
        // leaves a generation empty).
        let early = self.rotated_at < began;
        if !early && (self.owner == 0 || self.owner == pass) {
            self.owner = pass;
            return End::Now;
        }
        if self.waiting.is_none() {
            self.waiting = Some((pass, began));
            return End::Defer;
        }
        End::Native(Why::Extra)
    }
    pub(crate) fn rotated(&mut self, swaps: u64, selectors: [u32; 2]) -> Rotated {
        let first = self.rotations == 0;
        let alternated =
            selectors[0] == self.selectors[0] ^ 1 && selectors[1] == self.selectors[1] ^ 1;
        self.rotations += 1;
        self.rotated_at = swaps;
        self.selectors = selectors;
        self.owner = 0;
        let waiting = self.waiting.take();
        if !first && !alternated {
            return if waiting.is_some() {
                Rotated::Foreign
            } else {
                Rotated::Idle
            };
        }
        match waiting {
            None => Rotated::Idle,
            Some((_, began)) if swaps > began.saturating_add(1) => Rotated::Stale,
            Some((pass, _)) => {
                self.owner = pass;
                Rotated::Replay
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Counters (written under the managers' locks, read by the log line).

#[derive(Clone, Copy)]
#[repr(usize)]
enum Count {
    Sets,
    Records,
    Now,
    Deferred,
    Replayed,
    Unsynced,
    Stalled,
    Overflow,
    Extra,
    Stale,
    Foreign,
    Rejected,
    Len,
}
const NAMES: [&str; Count::Len as usize] = [
    "sets",
    "records",
    "now",
    "deferred",
    "replayed",
    "unsynced",
    "stalled",
    "overflow",
    "extra",
    "stale",
    "foreign",
    "title_rejected",
];
static COUNTS: [AtomicU64; Count::Len as usize] =
    [const { AtomicU64::new(0) }; Count::Len as usize];
fn bump(c: Count, n: u64) {
    COUNTS[c as usize].fetch_add(n, Relaxed);
}

// ---------------------------------------------------------------------------
// Guest side.

static BASE: AtomicU64 = AtomicU64::new(0);
/// Set once at install; cleared for the run when the title's protocol is not as verified.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static PASSES: AtomicU64 = AtomicU64::new(0);
static SWAPS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct Record([u8; RECORD]);

struct Set {
    pass: u64,
    began: u64,
    n: usize,
    overflow: bool,
    manager: [u8; SET_CAP],
    records: [Record; SET_CAP],
}
impl Set {
    fn new() -> Box<Self> {
        Box::new(Self {
            pass: 0,
            began: 0,
            n: 0,
            overflow: false,
            manager: [0; SET_CAP],
            records: [Record([0; RECORD]); SET_CAP],
        })
    }
}

thread_local! {
    /// The open pass's set on this thread (allocated on the thread's first pass).
    static STAGE: UnsafeCell<Option<Box<Set>>> = const { UnsafeCell::new(None) };
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// The record the water pass is submitting right now on this thread.
    static INPUT: Cell<usize> = const { Cell::new(0) };
}

/// The ledger and the buffer of the one waiting set: touched only by a thread that owns both
/// managers' guest locks (taken A then B, as the rotation takes them). `BUSY`
/// is a reentry check, never a wait.
struct Shared {
    ledger: UnsafeCell<Ledger>,
    /// Holds the waiting set while the ledger says one waits; otherwise a spare buffer.
    spare: UnsafeCell<Option<Box<Set>>>,
}
// SAFETY: every access happens while the accessing thread owns both guest
// manager locks, which serialises the accessors; BUSY catches a breach.
unsafe impl Sync for Shared {}
static SHARED: Shared = Shared {
    ledger: UnsafeCell::new(Ledger {
        rotations: 0,
        rotated_at: 0,
        owner: 0,
        waiting: None,
        selectors: [0; 2],
    }),
    spare: UnsafeCell::new(None),
};
static BUSY: AtomicBool = AtomicBool::new(false);

fn base() -> usize {
    BASE.load(Relaxed) as usize
}
fn manager(i: usize) -> usize {
    base() + MANAGERS[i]
}
fn read_u32(addr: usize) -> u32 {
    // SAFETY: manager fields in the mapped image (static data, aligned).
    unsafe { (addr as *const u32).read_volatile() }
}
fn read_u64(addr: usize) -> u64 {
    // SAFETY: as read_u32.
    unsafe { (addr as *const u64).read_volatile() }
}
fn selector(m: usize) -> u32 {
    read_u32(m + SELECTOR)
}
fn write_count(m: usize) -> u32 {
    read_u32(m + BANKS[(selector(m) & 1) as usize] + 4)
}
fn call1(rva: usize, a: usize) -> usize {
    // SAFETY: verified one-argument title functions, on a title thread.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(base() + rva)(a)
    }
}
fn append(m: usize, record: usize) -> usize {
    // SAFETY: the title's append with its own manager and a complete record copy.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize) -> usize>(
            base() + APPEND_FN,
        )(m, record)
    }
}
/// The guest owner id of this thread, as the title's lock writes it (TLS +0x1454).
fn guest_id() -> u32 {
    let tls = crate::hooks::title_tls_block();
    if tls == 0 { 0 } else { read_u32(tls + 0x1454) }
}
fn owns(m: usize, id: u32) -> bool {
    id != 0 && (read_u64(m + LOCK) >> 32) as u32 == id
}

/// Appends a set through the title's own append; counts what it refused.
/// The caller owns both managers' locks.
fn commit(set: &Set) {
    for i in 0..set.n {
        let m = manager(set.manager[i] as usize);
        let before = write_count(m);
        let _ = append(m, set.records[i].0.as_ptr() as usize);
        if write_count(m) == before {
            bump(Count::Rejected, 1);
        }
    }
    bump(Count::Records, set.n as u64);
}

/// Runs `f` on the shared state if this thread owns both locks and nothing
/// else is inside; otherwise latches the switch off for the run.
fn with_shared<R>(id: u32, f: impl FnOnce(&mut Ledger, &mut Option<Box<Set>>) -> R) -> Option<R> {
    if !owns(manager(0), id) || !owns(manager(1), id) || BUSY.swap(true, Acquire) {
        if ACTIVE.swap(false, AcqRel) {
            tracing::warn!(
                "water order: the title's lock protocol is not as verified; off for this run"
            );
        }
        return None;
    }
    // SAFETY: both guest locks owned by this thread and BUSY taken (see Shared).
    let r = unsafe { f(&mut *SHARED.ledger.get(), &mut *SHARED.spare.get()) };
    BUSY.store(false, Release);
    Some(r)
}

/// The water pass (replaces the call at A8DE37).
extern "system" fn pass(arg: usize) -> usize {
    if !ACTIVE.load(Relaxed) || OPEN.get() {
        return call1(PASS_FN, arg);
    }
    let id = PASSES.fetch_add(1, Relaxed) + 1;
    let began = SWAPS.load(Acquire);
    STAGE.with(|s| {
        // SAFETY: this thread's own slot; no pass is open on it (OPEN is false).
        let s = unsafe { &mut *s.get() };
        let set = s.get_or_insert_with(Set::new);
        set.pass = id;
        set.began = began;
        set.n = 0;
        set.overflow = false;
    });
    OPEN.set(true);
    let result = call1(PASS_FN, arg);
    OPEN.set(false);
    STAGE.with(|s| {
        // SAFETY: as above; the pass has returned, nothing else holds the slot.
        let slot = unsafe { &mut *s.get() };
        if slot.as_ref().is_some_and(|set| set.n != 0) {
            end(slot);
        }
    });
    result
}

/// Commits the closed pass's set (in `slot`) under both managers' locks.
/// No allocation: a deferred set's buffer is swapped with the spare one.
fn end(slot: &mut Option<Box<Set>>) {
    let (a, b) = (manager(0), manager(1));
    call1(LOCK_FN, a + LOCK); // lock order: A, then B, as the rotation takes them
    call1(LOCK_FN, b + LOCK);
    let swaps = SWAPS.load(Acquire);
    let done = with_shared(guest_id(), |ledger, spare| {
        let Some((pass, began, overflow)) = slot.as_ref().map(|s| (s.pass, s.began, s.overflow))
        else {
            return;
        };
        let e = if ACTIVE.load(Relaxed) {
            ledger.pass_end(pass, began, swaps, overflow)
        } else {
            End::Native(Why::Unsynced)
        };
        if e == End::Defer {
            std::mem::swap(slot, spare);
            bump(Count::Deferred, 1);
            return;
        }
        if let Some(set) = slot.as_ref() {
            commit(set);
        }
        bump(
            match e {
                End::Now => Count::Now,
                End::Native(Why::Unsynced) | End::Defer => Count::Unsynced,
                End::Native(Why::Stalled) => Count::Stalled,
                End::Native(Why::Overflow) => Count::Overflow,
                End::Native(Why::Extra) => Count::Extra,
            },
            1,
        );
    });
    if done.is_none() {
        // Protocol not as verified (now off for the run): the title's own path.
        if let Some(set) = slot.as_ref() {
            commit(set);
        }
    }
    bump(Count::Sets, 1);
    call1(UNLOCK_FN, b + LOCK);
    call1(UNLOCK_FN, a + LOCK);
}

/// A submission from the water pass (replaces the three calls in AA4300).
extern "system" fn submit(record: usize) -> usize {
    let outer = INPUT.replace(record);
    let r = call1(SUBMIT_FN, record);
    INPUT.set(outer);
    r
}

/// The router's tail branch into the append (replaces the branch at ED06AA).
extern "system" fn route(m: usize, record: usize) -> usize {
    if record != 0 && OPEN.get() && INPUT.get() == record && ACTIVE.load(Relaxed) {
        let which = if m == manager(0) {
            Some(0u8)
        } else if m == manager(1) {
            Some(1)
        } else {
            None
        };
        if let Some(which) = which {
            let staged = STAGE.with(|s| {
                // SAFETY: this thread's open pass; route runs inside it.
                let Some(set) = (unsafe { &mut *s.get() }).as_mut() else {
                    return false;
                };
                if set.n == SET_CAP {
                    set.overflow = true;
                    return false;
                }
                // SAFETY: the record the pass is submitting (the router read it);
                // RECORD covers every byte 0xED0890 reads, on the pass's stack.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        record as *const u8,
                        set.records[set.n].0.as_mut_ptr(),
                        RECORD,
                    )
                };
                set.manager[set.n] = which;
                set.n += 1;
                true
            });
            if staged {
                return 0; // the submitters ignore RAX
            }
        }
    }
    append(m, record)
}

/// The rotation (replaces the thunk's tail branch at 395984); returns holding
/// both locks, as the title's rotation does.
extern "system" fn rotate(a: usize) -> usize {
    let r = call1(ROTATE_FN, a);
    if ACTIVE.load(Relaxed) && a == manager(0) {
        let swaps = SWAPS.load(Acquire);
        let selectors = [selector(manager(0)), selector(manager(1))];
        // Both locks are still owned here (the title releases them at 0x560420).
        let _ = with_shared(guest_id(), |ledger, spare| {
            match ledger.rotated(swaps, selectors) {
                Rotated::Replay => {
                    if let Some(set) = spare.as_ref() {
                        commit(set);
                        bump(Count::Replayed, 1);
                    }
                }
                Rotated::Stale => bump(Count::Stale, 1),
                Rotated::Foreign => bump(Count::Foreign, 1),
                Rotated::Idle => {}
            }
        });
    }
    r
}

/// The engine's frame swap (replaces the call at 8DE424).
extern "system" fn swap(arg: usize) -> usize {
    let r = call1(SWAP_FN, arg);
    let n = SWAPS.fetch_add(1, Release) + 1;
    if n % 150 == 0 {
        log_counts();
    }
    r
}

static LOGGED: AtomicU64 = AtomicU64::new(u64::MAX);
fn log_counts() {
    let sets = COUNTS[Count::Sets as usize].load(Relaxed);
    if LOGGED.swap(sets, Relaxed) == sets {
        return;
    }
    let mut line = String::from("water order:");
    for (name, c) in NAMES.iter().zip(&COUNTS) {
        line.push_str(&format!(" {name} {}", c.load(Relaxed)));
    }
    line.push_str(if ACTIVE.load(Relaxed) {
        " active 1"
    } else {
        " active 0"
    });
    tracing::info!("{line}");
}

/// Whether `LARP_WATER_DISTURBER_ORDER` asks for this fix. The other
/// disturber fix (`hooks::water_disturber_sync`) then stays out.
pub(crate) fn asked() -> bool {
    larp_core::switch::on(SWITCH)
}

/// Installs the hooks when `LARP_WATER_DISTURBER_ORDER` is on and the image
/// is the verified build. Nothing is written otherwise.
///
/// # Safety
/// The title image is mapped at `image_base` and none of its code runs yet.
pub unsafe fn install(hash: &str, image_base: usize) -> anyhow::Result<()> {
    if !asked() {
        tracing::info!("water order: inactive: off (set {SWITCH}=1 to turn it on)");
        return Ok(());
    }
    if hash != HASH {
        tracing::warn!("water order: inactive: the image's hash is not game build 1.0.2.1");
        return Ok(());
    }
    // The sites to be replaced are compared here too, so that a difference at
    // any of them refuses before the first write.
    let sites = [PASS_SITE, SWAP_SITE, ROUTE_TAIL, ROTATE_TAIL];
    let sites = sites
        .iter()
        .chain(&SUBMIT_SITES)
        .map(|(rva, bytes)| (*rva, &bytes[..]));
    for (rva, expected) in VERIFY.iter().copied().chain(sites) {
        // SAFETY: mapped image code, read only.
        let got =
            unsafe { std::slice::from_raw_parts((image_base + rva) as *const u8, expected.len()) };
        if got != expected {
            tracing::warn!(
                "water order: inactive: the title's code at {rva:#x} is not as verified"
            );
            return Ok(());
        }
    }
    BASE.store(image_base as u64, Relaxed);
    let b = image_base;
    // SAFETY: verified direct calls and tail branches; each replacement has the
    // replaced callee's signature (one or two register arguments, RAX unused
    // by the submitters) and no title thread runs yet.
    // A failed placement leaves that site as it was; ACTIVE then stays false,
    // and every hook already placed passes straight through to the title.
    let placed = unsafe {
        (|| -> Result<(), larp_loader::DetourError> {
            larp_loader::call_site(b + PASS_SITE.0, &PASS_SITE.1, pass as *const () as usize)?;
            for (site, bytes) in SUBMIT_SITES {
                larp_loader::call_site(b + site, &bytes, submit as *const () as usize)?;
            }
            larp_loader::call_site(b + SWAP_SITE.0, &SWAP_SITE.1, swap as *const () as usize)?;
            larp_loader::replace(b + ROUTE_TAIL.0, &ROUTE_TAIL.1, route as *const () as usize)?;
            larp_loader::replace(
                b + ROTATE_TAIL.0,
                &ROTATE_TAIL.1,
                rotate as *const () as usize,
            )
        })()
    };
    if let Err(e) = placed {
        tracing::warn!(
            "water order: inactive: a hook could not be placed ({e}); any already placed pass through"
        );
        return Ok(());
    }
    ACTIVE.store(true, Release);
    tracing::info!(
        "water order: active ({SWITCH}=1): render-side water disturbers kept in their generation"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synced() -> Ledger {
        let mut l = Ledger::default();
        assert_eq!(l.rotated(1, [1, 1]), Rotated::Idle);
        l
    }

    #[test]
    fn before_the_first_rotation_the_title_path_is_kept() {
        let mut l = Ledger::default();
        assert_eq!(l.pass_end(1, 0, 0, false), End::Native(Why::Unsynced));
    }

    #[test]
    fn a_late_pass_appends_now_and_owns_the_generation() {
        let mut l = synced();
        assert_eq!(l.pass_end(1, 1, 1, false), End::Now);
        assert_eq!(
            l.pass_end(1, 1, 1, false),
            End::Now,
            "the same pass keeps its generation"
        );
    }

    #[test]
    fn an_early_pass_waits_for_the_rotation_and_then_owns_it() {
        let mut l = synced();
        assert_eq!(l.pass_end(1, 1, 1, false), End::Now);
        assert_eq!(
            l.pass_end(2, 2, 2, false),
            End::Defer,
            "generation already holds pass 1"
        );
        assert_eq!(l.rotated(2, [0, 0]), Rotated::Replay);
        assert_eq!(
            l.pass_end(3, 2, 2, false),
            End::Defer,
            "pass 2 owns the new generation"
        );
    }

    #[test]
    fn a_second_waiting_set_takes_the_title_path() {
        let mut l = synced();
        l.pass_end(1, 1, 1, false);
        assert_eq!(l.pass_end(2, 1, 1, false), End::Defer);
        assert_eq!(l.pass_end(3, 1, 1, false), End::Native(Why::Extra));
    }

    #[test]
    fn a_late_rotation_drops_the_waiting_set() {
        let mut l = synced();
        l.pass_end(1, 1, 1, false);
        assert_eq!(l.pass_end(2, 1, 1, false), End::Defer);
        assert_eq!(l.rotated(3, [0, 0]), Rotated::Stale);
    }

    #[test]
    fn stopped_rotations_return_to_the_title_path() {
        let mut l = synced();
        l.pass_end(1, 1, 1, false);
        l.pass_end(2, 1, 1, false);
        assert_eq!(l.pass_end(3, 3, 3, false), End::Native(Why::Stalled));
        assert_eq!(
            l.rotated(3, [0, 0]),
            Rotated::Idle,
            "the waiting set was dropped by the stall"
        );
    }

    #[test]
    fn a_rotation_by_someone_else_drops_the_waiting_set() {
        let mut l = synced();
        l.pass_end(1, 1, 1, false);
        l.pass_end(2, 1, 1, false);
        assert_eq!(
            l.rotated(2, [1, 1]),
            Rotated::Foreign,
            "selectors did not alternate"
        );
    }

    #[test]
    fn an_overflowing_set_is_appended_at_once() {
        let mut l = synced();
        assert_eq!(l.pass_end(1, 1, 1, true), End::Native(Why::Overflow));
        assert_eq!(
            l.pass_end(2, 1, 1, false),
            End::Defer,
            "the overflowed pass owns the generation"
        );
    }

    /// Every order of 12 passes that each run either just before or just after
    /// their frame's rotation (one pass per frame, one rotation per swap) yields
    /// exactly one pass's set in every generation from the second on, and keeps
    /// pass order. The control below shows the title's own order failing it.
    #[test]
    fn every_early_late_history_gives_one_set_per_generation() {
        const FRAMES: u32 = 12;
        for history in 0u32..(1 << FRAMES) {
            let mut l = Ledger::default();
            let mut sel = 0u32;
            let mut gens: Vec<Vec<u64>> = vec![Vec::new()];
            let mut waiting: Option<u64> = None;
            for f in 0..FRAMES as u64 {
                let swaps = f + 1;
                let pass = f + 1;
                let early = history & (1 << f) != 0;
                let run_pass =
                    |l: &mut Ledger, gens: &mut Vec<Vec<u64>>, waiting: &mut Option<u64>| match l
                        .pass_end(pass, swaps, swaps, false)
                    {
                        End::Defer => *waiting = Some(pass),
                        _ => gens.last_mut().unwrap().push(pass),
                    };
                if early {
                    run_pass(&mut l, &mut gens, &mut waiting);
                }
                sel ^= 1;
                gens.push(Vec::new());
                match l.rotated(swaps, [sel, sel]) {
                    Rotated::Replay => gens.last_mut().unwrap().push(waiting.take().unwrap()),
                    Rotated::Idle => {}
                    other => panic!("history {history:#b}: unexpected {other:?}"),
                }
                if !early {
                    run_pass(&mut l, &mut gens, &mut waiting);
                }
            }
            // Generation 0 is before the first rotation (the title's own path),
            // and generation 1 is empty when pass 1 went that way. From
            // generation 2 on, every closed generation holds exactly one pass,
            // in order.
            let closed = &gens[2..gens.len() - 1];
            let mut last = 0;
            for (i, g) in closed.iter().enumerate() {
                assert_eq!(
                    g.len(),
                    1,
                    "history {history:#b}: generation {} holds {g:?}",
                    i + 2
                );
                assert!(g[0] > last, "history {history:#b}: order broken at {g:?}");
                last = g[0];
            }
        }
    }

    /// The control for the test above: the title's own order (each pass appends
    /// into whatever generation is current) breaks as soon as early and late
    /// passes mix, so the property is not trivially true.
    #[test]
    fn the_titles_own_order_breaks_mixed_histories() {
        let native = |history: u32| -> Vec<usize> {
            let mut gens = vec![0usize];
            for f in 0..4 {
                let early = history & (1 << f) != 0;
                if early {
                    *gens.last_mut().unwrap() += 1;
                }
                gens.push(0);
                if !early {
                    *gens.last_mut().unwrap() += 1;
                }
            }
            gens[1..gens.len() - 1].to_vec()
        };
        assert_eq!(native(0b0000), vec![1, 1, 1], "all late: fine");
        assert_eq!(
            native(0b0010),
            vec![2, 0, 1],
            "late, early, late...: a doubled and an empty generation"
        );
    }
}
