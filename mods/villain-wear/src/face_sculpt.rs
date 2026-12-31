//! Face sculpt, the game side (Face tab). Config `face_sculpt = on|off` (default off). Pure logic and tests:
//! `cac_body_pure::face`. Findings: findings/CZ-modmee-port.md.
//!
//! Ported from Modmee sculpt.inc and posehook.inc (KLVS, Z-ROX), GPL-3.0-or-later: the skeleton layout, the five game
//! routines and their bytes, the post-call pose hook, the bind maths (in `cac_body_pure::face`) and the per-pose write
//! on top of the game's own values. Credit "KLVS and Z-ROX".
//!
//! How: the game poses a skeleton in one routine (S_SKEL_POSE). A link in the host's detour chain (`pose_detour`), or
//! our own hook where the host has no chain (at the routine's end, `tail_hook_logic`, or a post-call stub at its entry,
//! `hook::hook_entry_after_chainable`), runs it, then `pose_cb(skeleton)`. When that skeleton is the bound one (the preview copy's), each bound bone's local move
//! and scale go on top of what the game just wrote, and the game's skeleton update (S_SKEL_UPDATE) runs again.
//! The binding (which pose slots, which offsets) is made on the game's script thread (`tick`, from `vise_link`) and
//! published as a whole through one atomic pointer; old bindings are kept until no pose thread is inside the callback.
//!
//! Safety: the preview copy while the menu has one, else the played character's own skeleton (`cac_body_pure::face::face_target`,
//! Modmee sculpt.inc fs_bind: the sliders must show in play after Wear); every routine byte-checked
//! once (a mismatch turns the feature off); the hook is put in only when a face control is first moved off zero;
//! nothing is bound while the game loads or fades (and for 2.5 s after); every game call and read is
//! `guard::guarded`, and a fault inside the pose callback unbinds everything at once (the game's values come back
//! on the next pose). Adults-only ranges are fixed in `cac_body_pure::face`.
//! Limits: the hook stays in for the game's run (the DLL is not unloaded); if Modmee itself is loaded, the routine's
//! bytes are its jump and the byte check turns this off (the two would collide).

use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::Mutex;

use cac_body_pure as bp;
use cac_body_pure::face as fp;
use cac_body_pure::fit as cf;
use cac_body_pure::jiggle as jg;

use crate::tail_hook_logic::{self as tl, Tail};

/// Config `face_sculpt = on` (default off); set from `probe_live::configure`.
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// Config `jiggle = on|off` (default on): breast and butt bounce on the same pose hook (Modmee jiggle.inc, KLVS and
/// Z-ROX, GPL-3.0-or-later); pure part `cac_body_pure::jiggle`.
pub static JIGGLE_ON: AtomicBool = AtomicBool::new(false);

struct Site {
    rva: usize,
    bytes: &'static [u8],
}
const S_SKEL_POSE: Site = Site { rva: 0x04DA_5740, bytes: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x28, 0x01, 0x00, 0x00] };
/// The end of `S_SKEL_POSE`'s routine (sub rsp 0x128 after eight pushes, rbx the skeleton).
const T_SKEL_POSE: Tail = Tail {
    keep_rva: 0x04DA_57B6,
    rva: 0x04DA_5A37,
    bytes: &[0x48, 0x81, 0xc4, 0x28, 0x01, 0x00, 0x00, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0xc5, 0xf8, 0x77, 0xc3],
    // UWOP_ALLOC_LARGE 0x128 / 8, then UWOP_PUSH_NONVOL rbx, rbp, rdi, rsi, r12, r13, r14, r15
    unwind: &[0x0100, 0x0025, 0x3000, 0x5000, 0x7000, 0x6000, 0xC000, 0xD000, 0xE000, 0xF000],
};
const S_SKEL_UPDATE: Site = Site { rva: 0x04DA_4DB0, bytes: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x81, 0xd4, 0x01, 0x00, 0x00, 0x85, 0xc0, 0x7e, 0x4a] };
const S_SKEL_WORLD_POS: Site = Site { rva: 0x04FB_4F10, bytes: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x68, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x50, 0x41, 0x83, 0xf8, 0xff] };
const S_SKEL_WORLD_ROT: Site = Site { rva: 0x0512_9280, bytes: &[0x56, 0x57, 0x48, 0x81, 0xec, 0x98, 0x00, 0x00, 0x00, 0xc5, 0x78, 0x29, 0x8c, 0x24, 0x80, 0x00] };
const S_BONE_ID_TO_IDX: Site = Site { rva: 0x0007_46E0, bytes: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38] };
/// Standing hip-lift 1.0.2.1 job sites (Kerosene v0.13.0 MIT / Modmee v0.37.1 GPL-3.0).
const S_COPY_JOB: Site = Site { rva: 0x048A_DB00, bytes: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38] };
const S_POSE_JOB: Site = Site { rva: 0x048A_B3F0, bytes: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0x8b, 0x41, 0x40] };
/// The game image's size (1.0.2.1); a vtable or getter outside it is not believed.
const IMAGE_SIZE: usize = 184_995_840;
const RVA_PLAYER_PED: usize = 0x0AB5_6E38;
const PED_RECORD: usize = 0x20;
const REC_MODEL_KEY: usize = 0x60;
const REBIND_CHECK_MS: u64 = 1_000;
/// Multi-ped extra live bindings (cutscene/mirror clones, Modmee 0.41.1 `sculpt.inc` `FS_XN = 6`).
const EXTRA_MAX: usize = 6;
/// Script-thread discovery cadence for extra live peds (ms).
const EXTRA_SCAN_MS: u64 = 250;
/// Minimum delay before freeing a retired `Set` once `BUSY == 0` (ms, Modmee `free_at = g_now + 0.5`).
const RETIRE_DELAY_MS: u64 = 500;
/// Script-thread native probe throttle for standing hip-lift (`seated` + `feet_over_ground`), in ms.
const HIP_PROBE_MS: u64 = 150;
/// Standing hip-lift frame-copy lift bounds in metres (Modmee 0.41.1 `jiggle.inc`).
/// Upper bound 2.50 m covers negative lifts at experimental small sizes (`size = 0.5` converges near -0.96 m and
/// `size = 0.3` reaches -2.3 m in skeleton space via `FeetTrim`).
const HL_LIFT_MIN: f32 = 0.002;
const HL_LIFT_MAX: f32 = 2.50;

#[inline]
fn hl_lift_in_range(lift: f32) -> bool {
    let a = lift.abs();
    lift.is_finite() && (HL_LIFT_MIN..=HL_LIFT_MAX).contains(&a)
}
const HL_WORK_CAP: usize = 32;
const HL_FR_CAP: usize = 16;

// ------------------------------------------------------------------------------------------ what the pose hook reads

struct Ent {
    /// The bone this slot was bound for: the pose callback steers the slot only while the skeleton's slot table still
    /// maps this bone to it (Modmee 0.31.15 fs_mapping: a face streamed into the same skeleton can move joints).
    bone: i32,
    slot: usize,
    off: fp::Offset,
    st: fp::SlotState,
}

#[derive(Clone, Copy)]
struct JigEnt {
    bone: u32,
    parent: u32,
    ent: jg::JEnt,
}

struct SetBody {
    slots: i32,
    /// The skeleton's bone count at bind (obj + 0x1D4); a different count means another layout: nothing is steered.
    count: u32,
    update: usize,
    ents: Vec<Ent>,
    /// Spring bones (jiggle), their constants and the time of the last pass.
    jig: Vec<JigEnt>,
    k: f32,
    c: f32,
    amt: [f32; 2],
    last: Option<std::time::Instant>,
    /// Clothes fit (`gm_*` garment rings + axial build) and garment-coupled jiggle followers (Modmee v0.37.1).
    fit: Vec<cf::FitEnt>,
    fit_off: [f32; cf::N],
    /// Standing hip-lift root bone `(bone_idx, slot)` for tall/small body scales (Modmee v0.37.1 / Kerosene v0.13.0).
    hip_root: Option<(i32, usize)>,
    hip_base: [f32; 3],
    hip_last: [f32; 3],
    hip_seen: bool,
    /// Each leg's thigh, calf and foot `(bone_idx, slot)`: a taller body's feet stay where the title put them.
    legs: Option<[[(i32, usize); 3]; 2]>,
    raise: Raise,
}

/// What the last pass gave a taller body: the raise, the legs' own rotations it wrote, and when.
#[derive(Clone, Copy, Default)]
struct Raise {
    lift: Option<f32>,
    legs: [[fp::Q; 3]; 2],
    at: Option<std::time::Instant>,
}

struct Set {
    skel: usize,
    hl_active: bool,
    /// `None` for the primary `LIVE` set, `Some(slot)` for an `EXTRA[slot]` clone.
    extra_slot: Option<usize>,
    /// Worker-mutated pose state guarded by a non-blocking spinlock so script-thread rebinds never race `pose_cb`.
    body: SpinLock<SetBody>,
}

/// Owned snapshot of worker-mutated `SetBody` state taken under `Set::body` spinlock so `bind()` on the script
/// thread never reads a live `Set` concurrently with `pose_cb`.
struct KeepState {
    skel: usize,
    had_ents: bool,
    ents: Vec<(usize, fp::SlotState)>,
    jig: Vec<jg::JEnt>,
    fit: Vec<cf::FitEnt>,
    hip_base: [f32; 3],
    hip_last: [f32; 3],
    hip_seen: bool,
    raise: Raise,
}

fn snapshot_keep(set: &Set) -> Option<KeepState> {
    let b = set.body.try_lock_spins(4096)?;
    Some(KeepState {
        skel: set.skel,
        had_ents: !b.ents.is_empty(),
        ents: b.ents.iter().map(|e| (e.slot, e.st)).collect(),
        jig: b.jig.iter().map(|e| e.ent).collect(),
        fit: b.fit.clone(),
        hip_base: b.hip_base,
        hip_last: b.hip_last,
        hip_seen: b.hip_seen,
        raise: b.raise,
    })
}

static LIVE: AtomicPtr<Set> = AtomicPtr::new(std::ptr::null_mut());
static EXTRA: [AtomicPtr<Set>; EXTRA_MAX] = [const { AtomicPtr::new(std::ptr::null_mut()) }; EXTRA_MAX];
static EXTRA_STALE: [AtomicBool; EXTRA_MAX] = [const { AtomicBool::new(false) }; EXTRA_MAX];
/// Threads inside pose or hip-lift job callbacks (counted before `LIVE`, `EXTRA`, or job state is read).
static BUSY: AtomicU32 = AtomicU32::new(0);
static UNLOADING: AtomicBool = AtomicBool::new(false);
static HITS: AtomicU64 = AtomicU64::new(0);
/// The share the character is taller by than their own size (f32 bits, 0: not taller), and the raise the last pose pass
/// gave for it, which the animation frames get too.
static HIP_RAISE: AtomicU32 = AtomicU32::new(0);
static HL_NOW: AtomicU32 = AtomicU32::new(0);
/// The hips' lift the pose hook writes now (f32 bits, metres in the skeleton's space): the model lift for the size shown
/// (`cf::standing_hip_lift_m`), a small body's measured trim on top (`cf::FeetTrim`), 0 on a seat. Script thread.
static HIP_LIFT: AtomicU32 = AtomicU32::new(0);
/// True while the primary target is seated in or on a vehicle (script thread).
static HL_SEATED: AtomicBool = AtomicBool::new(false);
static FAULTS: AtomicU32 = AtomicU32::new(0);
static FAULT_CODE: AtomicU32 = AtomicU32::new(0);
static FAULT_ADDR: AtomicUsize = AtomicUsize::new(0);
static FAULT_DATA: AtomicUsize = AtomicUsize::new(0);
/// Bindings no longer live: `(raw_ptr, retired_at_ms)`, freed once `BUSY == 0` and at least `RETIRE_DELAY_MS` elapsed.
static OLD: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static HOOKED: AtomicBool = AtomicBool::new(false);
static POSE_HOOK: Mutex<Option<EntryHook>> = Mutex::new(None);
/// What [`pose_detour`] calls: the next detour of the chain, or the title's routine.
static POSE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// How a routine other mods hook too is hooked.
enum EntryHook {
    /// A link of the host's detour chain, beside other mods' links.
    Link(u64),
    /// Our own jump at the entry.
    Patch(crate::hook::Patch),
}

impl EntryHook {
    /// Has `detour` run in the routine's place, as a link of the host's detour chain; without a chain, `after` runs behind
    /// the routine through our own jump. Also says which. With `tail`, that jump goes to the routine's end wherever the
    /// title's routine is known to run: other mods then find its first bytes as they expect them.
    fn place(entry: usize, site: &Site, tail: Option<&Tail>, detour: Routine, original: &AtomicUsize, after: crate::hook::After, what: &'static str) -> Result<(Self, String), String> {
        let alone = match crate::hook::join_chain(entry, site.bytes, detour as *const () as usize, original) {
            Ok(link) => return Ok((Self::Link(link), " (in the host's detour chain)".to_owned())),
            Err(why) => why,
        };
        if let Some(tail) = tail.filter(|_| ends_in_the_title(entry, site)) {
            match crate::hook::hook_tail(entry - site.rva, tail, after, what).and_then(|p| write_one(&p).map(|()| p)) {
                Ok(patch) => return Ok((Self::Patch(patch), format!(" (at the routine's end; {alone})"))),
                Err(why) => crate::log(&format!("{what}: not at the routine's end: {why}")),
            }
        }
        let (patch, chained) = crate::hook::hook_entry_after_chainable(entry, site.bytes, after, what)?;
        write_one(&patch)?;
        let onto = if chained { "chained onto existing detour; " } else { "" };
        Ok((Self::Patch(patch), format!(" ({onto}{alone})")))
    }

    fn remove(&self) -> bool {
        match self {
            Self::Link(handle) => crate::hook::leave_chain(*handle),
            Self::Patch(patch) => crate::hook::write_live(&[crate::hook::undo(patch)]).is_ok(),
        }
    }
}

fn write_one(patch: &crate::hook::Patch) -> Result<(), String> {
    crate::hook::write_live(std::slice::from_ref(patch)).map(|_| ()).map_err(|f| format!("{} (modified={})", f.reason, f.modified))
}

/// Whether calls of `entry` surely reach the end of the title's own routine: on Windows its first bytes are the
/// title's, or they are a jump to a stub of Modmee's kind (Kerosene). A host may run a routine of its own in place of
/// an untouched one on Linux, and another jump may replace the routine: both keep the hook at the entry.
fn ends_in_the_title(entry: usize, site: &Site) -> bool {
    let mut live = vec![0u8; site.bytes.len()];
    if !crate::mem::bytes(entry, &mut live) {
        return false;
    }
    if live == site.bytes {
        return cfg!(windows);
    }
    let mut stub = [0u8; 11];
    tl::jump_target_with(entry, &live, crate::mem::u64).is_some_and(|to| crate::mem::bytes(to, &mut stub) && tl::runs_the_routine(&stub))
}

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, AcqRel);
    }
}

fn retire_ptr(old: *mut Set, now_ms: u64) {
    if old.is_null() {
        return;
    }
    if let Ok(mut g) = OLD.lock() {
        g.push((old as usize, now_ms));
    }
}

fn drain_retired(now_ms: u64, force: bool) {
    if BUSY.load(Acquire) != 0 {
        return;
    }
    let Ok(mut g) = OLD.try_lock() else { return };
    if BUSY.load(Acquire) != 0 {
        return;
    }
    let mut keep = Vec::new();
    for (p, at) in g.drain(..) {
        if force || now_ms.saturating_sub(at) >= RETIRE_DELAY_MS {
            // SAFETY: made by `Box::into_raw`, no longer live in `LIVE` or `EXTRA`, and `BUSY == 0` (any thread
            // entering `pose_cb` counts itself in `BUSY` before reading `LIVE` or `EXTRA`).
            drop(unsafe { Box::from_raw(p as *mut Set) });
        } else {
            keep.push((p, at));
        }
    }
    *g = keep;
}

fn publish(set: Option<Box<Set>>) {
    let now = crate::preview_copy::now_ms();
    let new_hl_skel = set
        .as_ref()
        .filter(|s| s.hl_active)
        .map_or(0, |s| s.skel);
    let prev_hl_skel = HL_SKEL.swap(new_hl_skel, AcqRel);
    if new_hl_skel != prev_hl_skel {
        HL_NOW.store(0, Relaxed);
        HL_OWNER.store(0, Release);
        if let Some(mut hl) = HL.try_lock_spins(4096) {
            hl.clear_all();
        }
    }
    let new = set.map_or(std::ptr::null_mut(), Box::into_raw);
    let old = LIVE.swap(new, AcqRel);
    retire_ptr(old, now);
    drain_retired(now, false);
}

fn publish_extra(slot: usize, set: Option<Box<Set>>, now: u64) {
    if slot >= EXTRA_MAX {
        return;
    }
    let new = set.map_or(std::ptr::null_mut(), Box::into_raw);
    let old = EXTRA[slot].swap(new, AcqRel);
    EXTRA_STALE[slot].store(false, Relaxed);
    retire_ptr(old, now);
    drain_retired(now, false);
}

fn unpublish_all_extra(now: u64) {
    for i in 0..EXTRA_MAX {
        let old = EXTRA[i].swap(std::ptr::null_mut(), AcqRel);
        EXTRA_STALE[i].store(false, Relaxed);
        retire_ptr(old, now);
    }
    drain_retired(now, false);
}

// ------------------------------------------------------------------------------------------ standing hip-lift job hooks

/// Non-blocking spinlock for animation worker threads (never blocks on an OS `Mutex`, never held across title reads/writes).
struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: `SpinLock` provides exclusive mutable access to `T` via atomic compare-exchange.
unsafe impl<T: Send> Sync for SpinLock<T> {}

struct SpinGuard<'a, T>(&'a SpinLock<T>);

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: lock is exclusively held by this guard.
        unsafe { &*self.0.data.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: lock is exclusively held by this guard.
        unsafe { &mut *self.0.data.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.0.locked.store(false, Release);
    }
}

impl<T> SpinLock<T> {
    const fn new(v: T) -> Self {
        Self { locked: AtomicBool::new(false), data: UnsafeCell::new(v) }
    }

    fn try_lock(&self) -> Option<SpinGuard<'_, T>> {
        self.try_lock_spins(64)
    }

    fn try_lock_spins(&self, max_spins: u32) -> Option<SpinGuard<'_, T>> {
        for _ in 0..max_spins {
            if self.locked.compare_exchange_weak(false, true, Acquire, Relaxed).is_ok() {
                return Some(SpinGuard(self));
            }
            std::hint::spin_loop();
        }
        None
    }

    fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }
}

#[derive(Clone, Copy)]
struct HlFr {
    f: usize,
    z: f32,
    lift: f32,
}

impl HlFr {
    const EMPTY: Self = Self { f: 0, z: 0.0, lift: 0.0 };
}

/// Frame-copy hip-lift tracking state (Modmee 0.41.1 `jiggle.inc` `HlBody`, GPL-3.0-or-later).
struct HlState {
    map: usize,
    owner: usize,
    work: [usize; HL_WORK_CAP],
    work_n: usize,
    state: usize,
    input: usize,
    state_bytes: usize,
    fr: [HlFr; HL_FR_CAP],
    fr_next: usize,
}

impl HlState {
    const fn new() -> Self {
        Self {
            map: 0,
            owner: 0,
            work: [0; HL_WORK_CAP],
            work_n: 0,
            state: 0,
            input: 0,
            state_bytes: 0,
            fr: [HlFr::EMPTY; HL_FR_CAP],
            fr_next: 0,
        }
    }

    fn reset_buffers(&mut self) {
        self.state = 0;
        self.input = 0;
        self.state_bytes = 0;
        self.work_n = 0;
        self.fr = [HlFr::EMPTY; HL_FR_CAP];
        self.fr_next = 0;
    }

    fn clear_all(&mut self) {
        self.map = 0;
        self.owner = 0;
        self.reset_buffers();
    }

    fn is_work(&self, f: usize) -> bool {
        if f < 0x10000 {
            return false;
        }
        let n = self.work_n.min(HL_WORK_CAP);
        for &w in &self.work[..n] {
            if w == f {
                return true;
            }
        }
        false
    }

    fn note_work(&mut self, f: usize) {
        if f < 0x10000 || self.is_work(f) {
            return;
        }
        self.work[self.work_n % HL_WORK_CAP] = f;
        self.work_n = if self.work_n == HL_WORK_CAP * 2 - 1 {
            HL_WORK_CAP
        } else {
            self.work_n + 1
        };
    }

    /// Recorded lift held by frame `f` when its Z still matches the lifted value written; 0 otherwise.
    fn fr_get(&self, f: usize, z: f32) -> f32 {
        let zb = z.to_bits();
        for e in &self.fr {
            if e.f == f {
                return if e.z.to_bits() == zb { e.lift } else { 0.0 };
            }
        }
        0.0
    }

    /// Returns the lift already applied to any tracked frame whose lifted Z matches `z` (within 1e-4 m), or `0.0`.
    fn pre_lifted(&self, z: f32) -> f32 {
        if !z.is_finite() {
            return 0.0;
        }
        let zb = z.to_bits();
        for e in &self.fr {
            if e.f != 0 && e.lift != 0.0 && e.z.to_bits() == zb {
                return e.lift;
            }
        }
        for e in &self.fr {
            if e.f != 0 && e.lift != 0.0 && (e.z - z).abs() < 1e-4 {
                return e.lift;
            }
        }
        0.0
    }

    /// Records frame `f`'s lifted Z and lift amount in the 16-slot ring without evicting `self.state`.
    fn fr_set(&mut self, f: usize, z: f32, lift: f32) {
        for e in &mut self.fr {
            if e.f == f {
                e.z = z;
                e.lift = lift;
                return;
            }
        }
        if self.fr[self.fr_next].f != 0 && self.fr[self.fr_next].f == self.state {
            self.fr_next = (self.fr_next + 1) % HL_FR_CAP;
        }
        self.fr[self.fr_next] = HlFr { f, z, lift };
        self.fr_next = (self.fr_next + 1) % HL_FR_CAP;
    }

    /// Updates tracking on `S_POSE_JOB` completion and returns `Some((new_z, rec_lift))` when `frame`'s Z must change.
    fn on_pose_job(&mut self, frame: usize, map: usize, owner: usize, cur_z: Option<f32>, lift: f32) -> Option<(f32, f32)> {
        if self.owner != 0 && (self.owner != owner || self.map != map) {
            self.reset_buffers();
        }
        self.map = map;
        self.owner = owner;
        self.note_work(frame);
        let cur = cur_z.filter(|z| z.is_finite())?;
        let had = self.fr_get(frame, cur);
        let want_lift = hl_lift_in_range(lift);
        if had != 0.0 {
            if !want_lift {
                let base = cur - had;
                return base.is_finite().then_some((base, 0.0));
            }
            if (lift - had).abs() > 1e-5 {
                let next = (cur - had) + lift;
                return next.is_finite().then_some((next, lift));
            }
            return None;
        }
        if want_lift {
            let next = cur + lift;
            return next.is_finite().then_some((next, lift));
        }
        self.fr_set(frame, cur, 0.0);
        None
    }

    /// Classifies `S_COPY_JOB` (role 1 output, role 2 stored state, role 3 input) and returns `Some((new_z, rec_lift))`
    /// when destination Z must be rewritten.
    fn on_copy_job(&mut self, to: usize, from: usize, lim: usize, vt: f32, vf: f32, lift: f32) -> Option<(f32, f32)> {
        let same_z = vt.to_bits() == vf.to_bits();
        let state = self.state;
        let known = self.is_work(to);
        let full = state != 0 && lim == self.state_bytes;
        let rotating = full && from == state && !known && same_z;

        // Role 3: movement input (`state -> work`) — update `state`, strip any prior recorded lift.
        if to != state && (known || rotating) {
            self.state_bytes = lim;
            self.input = to;
            self.state = from;
            let had = if same_z { self.fr_get(from, vf) } else { 0.0 };
            if had != 0.0 && vt.is_finite() {
                let unlifted = vt - had;
                if unlifted.is_finite() {
                    return Some((unlifted, 0.0));
                }
            }
            self.fr_set(to, vt, 0.0);
            return None;
        }
        // Role 1 (output: `work -> hair/cloth/lashes copy`) & Role 2 (stored state: `work -> state`, Modmee `g_hl_copy = 2`):
        // inherit prior lift or apply current lift so strand/cloth readers of either output or state stay aligned.
        if !self.is_work(from) && !(full && from == self.input) {
            if to == state {
                let had = if same_z { self.fr_get(from, vf) } else { 0.0 };
                self.fr_set(to, vt, had);
            }
            return None;
        }
        let had = if same_z { self.fr_get(from, vf) } else { 0.0 };
        if had != 0.0 {
            self.fr_set(to, vt, had);
            return None;
        }
        if hl_lift_in_range(lift) && vt.is_finite() {
            let lifted = vt + lift;
            if lifted.is_finite() {
                return Some((lifted, lift));
            }
        }
        self.fr_set(to, vt, 0.0);
        None
    }
}

/// 0 = untried, 1 = hooks installed & active, 2 = unavailable/failed/faulted/unloaded, 3 = installing.
static HL_STATE: AtomicU8 = AtomicU8::new(0);
static HL_SKEL: AtomicUsize = AtomicUsize::new(0);
static HL_OWNER: AtomicUsize = AtomicUsize::new(0);
static HL_FAULTS: AtomicU32 = AtomicU32::new(0);
static HL: SpinLock<HlState> = SpinLock::new(HlState::new());
static HL_HOOKS: Mutex<Vec<EntryHook>> = Mutex::new(Vec::new());
/// What [`pose_job_detour`] and [`copy_job_detour`] call, as `POSE_ORIGINAL`.
static POSE_JOB_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static COPY_JOB_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Root bone translation Z address inside a title animation frame (Modmee 0.41.1 `jiggle.inc:388-395` `hl_frame_z`).
#[inline]
fn hl_frame_z_addr(frame: usize, ix: u16, lim: usize) -> Option<usize> {
    if frame < 0x10000 || (frame & 3) != 0 || ix == 0xFFFF {
        return None;
    }
    let off = usize::from(ix & 0x7FFF) * 4;
    if lim != 0 && off + 12 > lim {
        return None;
    }
    frame.checked_add(off + 8)
}

/// Resolves the root translation Z pointer in `frame` via bone-0 index at `map`. Caller must run inside `guard::guarded`.
#[inline]
unsafe fn hl_frame_z(frame: usize, map: usize, lim: usize) -> Option<*mut f32> {
    if frame < 0x10000 || map < 0x10000 || (frame & 3) != 0 {
        return None;
    }
    let ix = std::ptr::read_unaligned(map as *const u16);
    hl_frame_z_addr(frame, ix, lim).map(|a| a as *mut f32)
}

#[inline]
fn active_hl_lift() -> f32 {
    if HIP_RAISE.load(Relaxed) != 0 {
        let v = f32::from_bits(HL_NOW.load(Relaxed));
        return if hl_lift_in_range(v) { v } else { 0.0 };
    }
    if HL_SEATED.load(Relaxed) {
        return 0.0;
    }
    let v = f32::from_bits(HIP_LIFT.load(Relaxed));
    if hl_lift_in_range(v) { v } else { 0.0 }
}

fn hl_fault() {
    HL_STATE.store(2, Release);
    HL_SKEL.store(0, Release);
    HL_OWNER.store(0, Release);
    HL_FAULTS.fetch_add(1, Relaxed);
}

/// Returns the lift already baked into a tracked animation frame matching `z` on `skel`, or `0.0` if none.
fn hl_frame_already_lifted(skel: usize, z: f32) -> f32 {
    if HL_STATE.load(Acquire) != 1 || HL_SKEL.load(Acquire) != skel {
        return 0.0;
    }
    HL.try_lock().map_or(0.0, |hl| hl.pre_lifted(z))
}

/// Post-hook callback for `S_POSE_JOB` (`0x048A_B3F0`, Modmee 0.41.1 `jiggle.inc:680-725` `hl_posejob`).
/// Runs without relying on stack unwinding across `alloc_near_stub`: tracks `owner`/`map`/`work[]` and applies
/// standing lift directly to the working frame when active, using the 16-slot `fr` ring to prevent double-lifting.
unsafe extern "win64" fn pose_job_after(job: usize) {
    if UNLOADING.load(Acquire) || HL_STATE.load(Acquire) != 1 || job < 0x10000 {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) || HL_STATE.load(Acquire) != 1 {
        return;
    }
    let want_skel = HL_SKEL.load(Acquire);
    if want_skel == 0 {
        return;
    }
    // Guarded reads only while no spinlock is held (a hardware fault must never leak the spinlock).
    let read = crate::guard::guarded(|| unsafe {
        let skel = std::ptr::read_unaligned((job + 0x30) as *const usize);
        if skel != want_skel {
            return None;
        }
        let frame = std::ptr::read_unaligned((job + 0x28) as *const usize);
        let map = std::ptr::read_unaligned((job + 0x38) as *const usize);
        let owner = std::ptr::read_unaligned((job + 0x40) as *const usize);
        let zf = hl_frame_z(frame, map, 0);
        let cur_z = zf.map(|p| std::ptr::read_unaligned(p));
        Some((frame, map, owner, zf, cur_z))
    });
    let (frame, map, owner, zf, cur_z) = match read {
        Ok(Some(v)) => v,
        Ok(None) => return,
        Err(_) => {
            hl_fault();
            return;
        }
    };
    let lift = active_hl_lift();
    let action = {
        let Some(mut hl) = HL.try_lock() else { return };
        let act = hl.on_pose_job(frame, map, owner, cur_z, lift);
        HL_OWNER.store(owner, Release);
        act
    };
    if let (Some(zf), Some((new_z, rec_lift))) = (zf, action) {
        if crate::guard::guarded(|| unsafe { std::ptr::write_unaligned(zf, new_z) }).is_err() {
            hl_fault();
            return;
        }
        if let Some(mut hl) = HL.try_lock() {
            if hl.owner == owner && hl.map == map {
                hl.fr_set(frame, new_z, rec_lift);
            }
        }
    }
}

/// Post-hook callback for `S_COPY_JOB` (`0x048A_DB00`, Modmee 0.41.1 `jiggle.inc:735-810` `hl_copyjob`).
/// Strips prior lift on movement input copies (role 3), skips lift on stored state (role 2), and applies or inherits
/// standing lift on output copies for hair, lashes, and cloth (role 1).
unsafe extern "win64" fn copy_job_after(job: usize) {
    if UNLOADING.load(Acquire) || HL_STATE.load(Acquire) != 1 || job < 0x10000 {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) || HL_STATE.load(Acquire) != 1 {
        return;
    }
    let want_owner = HL_OWNER.load(Acquire);
    if want_owner < 0x10000 || HL_SKEL.load(Acquire) == 0 {
        return;
    }
    // Guarded header read (no spinlock held): fast-reject other characters' copy jobs.
    let hdr = match crate::guard::guarded(|| unsafe {
        let owner = std::ptr::read_unaligned((job + 0x58) as *const usize);
        if owner != want_owner {
            return None;
        }
        let flag = std::ptr::read_unaligned((job + 0x40) as *const u8);
        let lim = std::ptr::read_unaligned((job + 0x50) as *const u32) as usize;
        let to = std::ptr::read_unaligned((job + 0x28) as *const usize);
        let from = std::ptr::read_unaligned((job + 0x30) as *const usize);
        Some((owner, flag, lim, to, from))
    }) {
        Ok(Some(v)) => v,
        Ok(None) => return,
        Err(_) => {
            hl_fault();
            return;
        }
    };
    let (owner, flag, lim, to, from) = hdr;
    if owner < 0x10000 || flag == 0 || lim < 16 || to == from {
        return;
    }
    let map = {
        let Some(hl) = HL.try_lock() else { return };
        if hl.owner != owner || hl.map < 0x10000 {
            return;
        }
        hl.map
    };
    // Guarded frame Z reads (proven readable before taking the spinlock).
    let zs = match crate::guard::guarded(|| unsafe {
        let zt = hl_frame_z(to, map, lim)?;
        let zf = hl_frame_z(from, map, lim)?;
        let vt = std::ptr::read_unaligned(zt);
        let vf = std::ptr::read_unaligned(zf);
        Some((zt, vt, vf))
    }) {
        Ok(Some(v)) => v,
        Ok(None) => return,
        Err(_) => {
            hl_fault();
            return;
        }
    };
    let (zt, vt, vf) = zs;
    let lift = active_hl_lift();
    let action = {
        let Some(mut hl) = HL.try_lock() else { return };
        if hl.owner != owner || hl.map != map {
            return;
        }
        hl.on_copy_job(to, from, lim, vt, vf, lift)
    };
    if let Some((new_z, rec_lift)) = action {
        if crate::guard::guarded(|| unsafe { std::ptr::write_unaligned(zt, new_z) }).is_err() {
            hl_fault();
            return;
        }
        if let Some(mut hl) = HL.try_lock() {
            if hl.owner == owner && hl.map == map {
                hl.fr_set(to, new_z, rec_lift);
            }
        }
    }
}

/// At early startup, joins PengVIn's shared detour chain for `S_POSE_JOB` and `S_COPY_JOB` if available.
/// When no detour chain exists (Windows or older hosts), leaves `HL_STATE = 0` untouched so Kerosene/VISF see
/// original entry bytes; `install_hl_hooks` then runs lazily only if Villain Wear's own height slider moves off 1.0.
fn install_hl_hooks_chain_only(base: usize) {
    if UNLOADING.load(Acquire) {
        return;
    }
    if HL_STATE.compare_exchange(0, 3, AcqRel, Acquire).is_err() {
        return;
    }
    let (pose_at, copy_at) = (base + S_POSE_JOB.rva, base + S_COPY_JOB.rva);
    let pose = match crate::hook::join_chain(pose_at, S_POSE_JOB.bytes, pose_job_detour as *const () as usize, &POSE_JOB_ORIGINAL) {
        Ok(link) => EntryHook::Link(link),
        Err(_) => {
            HL_STATE.store(0, Release);
            return;
        }
    };
    let copy = match crate::hook::join_chain(copy_at, S_COPY_JOB.bytes, copy_job_detour as *const () as usize, &COPY_JOB_ORIGINAL) {
        Ok(link) => EntryHook::Link(link),
        Err(_) => {
            pose.remove();
            HL_STATE.store(0, Release);
            return;
        }
    };
    if UNLOADING.load(Acquire) {
        pose.remove();
        copy.remove();
        HL_STATE.store(2, Release);
        return;
    }
    if let Ok(mut g) = HL_HOOKS.lock() {
        *g = vec![pose, copy];
    }
    HL_STATE.store(1, Release);
    note_with("hl_hook", || format!("in place at pose={pose_at:#x} copy={copy_at:#x} (in the host's detour chain)"));
}

/// Installs the standing hip-lift `S_POSE_JOB` and `S_COPY_JOB` post-hooks independently of `S_SKEL_POSE`.
/// Missing or mismatched bytes only disable frame-copy hip lift without affecting face sculpt.
fn install_hl_hooks(base: usize) {
    if UNLOADING.load(Acquire) {
        return;
    }
    if HL_STATE.compare_exchange(0, 3, AcqRel, Acquire).is_err() {
        return;
    }
    let (pose_at, copy_at) = (base + S_POSE_JOB.rva, base + S_COPY_JOB.rva);
    let placed = EntryHook::place(pose_at, &S_POSE_JOB, None, pose_job_detour, &POSE_JOB_ORIGINAL, pose_job_after, "face_hl_pose_job")
        .map_err(|why| format!("pose_job: {why}"))
        .and_then(|(pose, pose_how)| match EntryHook::place(copy_at, &S_COPY_JOB, None, copy_job_detour, &COPY_JOB_ORIGINAL, copy_job_after, "face_hl_copy_job") {
            Ok((copy, copy_how)) => Ok((vec![pose, copy], format!("in place at pose={pose_at:#x}{pose_how} copy={copy_at:#x}{copy_how}"))),
            Err(why) => {
                pose.remove();
                Err(format!("copy_job: {why}"))
            }
        });
    match placed {
        Ok((hooks, how)) => {
            if UNLOADING.load(Acquire) {
                hooks.iter().for_each(|h| {
                    h.remove();
                });
                HL_STATE.store(2, Release);
                return;
            }
            if let Ok(mut g) = HL_HOOKS.lock() {
                *g = hooks;
            }
            HL_STATE.store(1, Release);
            note_with("hl_hook", || how);
        }
        Err(why) => {
            HL_STATE.store(2, Release);
            note_with("hl_hook_off", || why);
        }
    }
}

/// The routines hooked here take register arguments only: the pose routine the skeleton, the animation frame and its
/// tracks, the two jobs their record.
type Routine = unsafe extern "win64" fn(usize, usize, usize, usize) -> usize;

/// A link in the host's detour chain: the routine first (through any other mod's link), then `after`.
unsafe fn run_chain(original: &AtomicUsize, args: [usize; 4], after: crate::hook::After) -> usize {
    // SAFETY: the host sets the original before a link goes live, and it stays callable after the link is removed.
    let original = unsafe { std::mem::transmute::<usize, Routine>(original.load(Acquire)) };
    // SAFETY: the title's own arguments, passed on unchanged.
    let answer = unsafe { original(args[0], args[1], args[2], args[3]) };
    unsafe { after(args[0]) };
    answer
}

unsafe extern "win64" fn pose_detour(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { run_chain(&POSE_ORIGINAL, [a, b, c, d], pose_cb) }
}

unsafe extern "win64" fn pose_job_detour(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { run_chain(&POSE_JOB_ORIGINAL, [a, b, c, d], pose_job_after) }
}

unsafe extern "win64" fn copy_job_detour(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { run_chain(&COPY_JOB_ORIGINAL, [a, b, c, d], copy_job_after) }
}

/// The pose hook's callback: after the title posed `skel`, on whatever thread posed it.
unsafe extern "win64" fn pose_cb(skel: usize) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    let p = LIVE.load(Acquire);
    if !p.is_null() && unsafe { (*p).skel } == skel {
        // SAFETY: a live binding is only freed when no thread is counted in BUSY; `body` is synchronized via `SpinLock`.
        let set = unsafe { &*p };
        let Some(mut body) = set.body.try_lock_spins(256) else { return };
        let res = crate::guard::guarded(|| apply(set.skel, set.extra_slot, &mut body));
        drop(body);
        if let Err(f) = res {
            let _ = LIVE.compare_exchange(p, std::ptr::null_mut(), AcqRel, Relaxed);
            if FAULTS.fetch_add(1, Relaxed) == 0 {
                FAULT_CODE.store(f.code, Relaxed);
                FAULT_ADDR.store(f.address, Relaxed);
                FAULT_DATA.store(f.data, Relaxed);
            }
        }
    } else {
        for slot in &EXTRA {
            let ep = slot.load(Acquire);
            if !ep.is_null() && unsafe { (*ep).skel } == skel {
                // SAFETY: same lifetime invariant as `LIVE`; `body` is synchronized via `SpinLock`.
                let set = unsafe { &*ep };
                let Some(mut body) = set.body.try_lock_spins(256) else { break };
                let res = crate::guard::guarded(|| apply(set.skel, set.extra_slot, &mut body));
                drop(body);
                if let Err(f) = res {
                    let _ = slot.compare_exchange(ep, std::ptr::null_mut(), AcqRel, Relaxed);
                    if FAULTS.fetch_add(1, Relaxed) == 0 {
                        FAULT_CODE.store(f.code, Relaxed);
                        FAULT_ADDR.store(f.address, Relaxed);
                        FAULT_DATA.store(f.data, Relaxed);
                    }
                }
                break;
            }
        }
    }
}

/// Set by `apply` when the bound skeleton no longer matches (Modmee 0.31.15 d3358af: a body or LOD switch can keep the
/// skeleton object and change its slot map); the next tick binds again.
static STALE: AtomicBool = AtomicBool::new(false);

fn mark_stale(extra_slot: Option<usize>) {
    match extra_slot {
        Some(i) if i < EXTRA_MAX => EXTRA_STALE[i].store(true, Relaxed),
        _ => {
            HL_NOW.store(0, Relaxed);
            STALE.store(true, Relaxed);
        }
    }
}

fn apply(skel: usize, extra_slot: Option<usize>, body: &mut SetBody) {
    // SAFETY (whole function): reads and writes inside the skeleton's pose buffer, whose size was checked at bind
    // (2n+1 slots of 48 bytes) and whose slot count is checked again here; a fault comes back through the guard.
    unsafe {
        let buf = std::ptr::read_unaligned(skel as *const usize);
        let n = std::ptr::read_unaligned((skel + 0x1D8) as *const i32);
        if buf < 0x10000 || n != body.slots {
            mark_stale(extra_slot);
            return;
        }
        // Modmee 0.31.15 fs_mapping: never steer a slot after it has become another joint
        let count = std::ptr::read_unaligned((skel + 0x1D4) as *const u32);
        if count != body.count || count == 0 || count > 4096 {
            mark_stale(extra_slot);
            return;
        }
        let map = fp::slot_table(buf, n as usize);
        let still = |bone: i32, slot: usize| bone >= 0 && (bone as u32) < count && i32::from(std::ptr::read_unaligned((map + bone as usize * 2) as *const i16)) == slot as i32;
        if !body.ents.iter().all(|e| still(e.bone, e.slot)) {
            mark_stale(extra_slot);
            return;
        }
        let mut wrote = false;
        for e in &mut body.ents {
            if e.slot >= n as usize {
                continue;
            }
            let at = fp::local_slot(buf, e.slot) as *mut [f32; 12];
            let mut d = std::ptr::read_unaligned(at);
            if fp::pose_apply(&mut e.st, &e.off, &mut d) {
                std::ptr::write_unaligned(at, d);
                wrote = true;
            }
        }
        let f: extern "win64" fn(usize) = std::mem::transmute(body.update);
        if wrote {
            f(skel);
        }
        // the springs (Modmee jg_pose): the parents' object-space places come from the pose/update just made
        let mut jg_out = [[0.0f32; 3]; 4];
        let mut post_wrote = false;
        if !body.jig.is_empty() {
            if !body.jig.iter().all(|e| still(e.bone as i32, e.ent.slot) && still(e.parent as i32, e.ent.pslot)) {
                mark_stale(extra_slot);
            } else {
                let now = std::time::Instant::now();
                let dt = body.last.map_or(0.0, |l| now.duration_since(l).as_secs_f64());
                if !(dt > 0.0 && dt < jg::SAME_FRAME_S) {
                    body.last = Some(now);
                }
                for e in &mut body.jig {
                    if e.ent.slot >= n as usize || e.ent.pslot >= n as usize {
                        continue;
                    }
                    let at = fp::local_slot(buf, e.ent.slot) as *mut [f32; 12];
                    let p = std::ptr::read_unaligned((buf + (n as usize + 1 + e.ent.pslot) * 48) as *const [f32; 12]);
                    let mut d = std::ptr::read_unaligned(at);
                    let amt = body.amt[e.ent.grp.min(1)];
                    if let Some(off) = jg::pose_bone_out(&mut e.ent, &mut d, &p, dt, body.k, body.c, amt) {
                        std::ptr::write_unaligned(at, d);
                        jg_out[(e.ent.grp * 2 + e.ent.side) & 3] = off;
                        post_wrote = true;
                    }
                }
            }
        }
        // Clothes fit (cm) + coupled breast/butt jiggle on overlying gm_* garment bones (Modmee v0.37.1 fit.inc)
        if !body.fit.is_empty() {
            if !body.fit.iter().all(|e| still(e.bone, e.slot) && (e.fol.is_none() || still(e.parent, e.pslot))) {
                mark_stale(extra_slot);
            } else {
                for e in &mut body.fit {
                    if e.slot >= n as usize {
                        continue;
                    }
                    let at = fp::local_slot(buf, e.slot) as *mut [f32; 12];
                    let mut d = std::ptr::read_unaligned(at);
                    let parent_obj = (e.fol.is_some() && e.pslot < n as usize).then(|| {
                        std::ptr::read_unaligned((buf + (n as usize + 1 + e.pslot) * 48) as *const [f32; 12])
                    });
                    let off_m = body.fit_off[e.grp.min(cf::N - 1)];
                    if cf::pose_fit_bone(e, &mut d, parent_obj.as_ref(), off_m, &jg_out) {
                        std::ptr::write_unaligned(at, d);
                        post_wrote = true;
                    }
                }
            }
        }
        let taller = f32::from_bits(HIP_RAISE.load(Relaxed));
        if taller != 0.0 {
            if let (Some((rbone, rslot)), Some(legs)) = (body.hip_root, body.legs) {
                let all = std::iter::once((rbone, rslot)).chain(legs.into_iter().flatten());
                if !all.into_iter().all(|(b, s)| s < n as usize && still(b, s)) {
                    mark_stale(extra_slot);
                } else if HL_STATE.load(Acquire) == 1 {
                    if post_wrote {
                        f(skel);
                        post_wrote = false;
                    }
                    raise_taller(skel, buf, n as usize, rslot, &legs, taller, body, f);
                }
            }
        }
        // A small body's hips are lowered, to where
        // their feet were measured on the ground (`HIP_LIFT`); 0 on a seat puts the hips back where the pose has them.
        // Subtract any lift already baked into the animation frame by `pose_job_after`/`copy_job_after` so Z never double-lifts.
        let lift = f32::from_bits(HIP_LIFT.load(Relaxed));
        if taller == 0.0 && lift.is_finite() && (lift != 0.0 || body.hip_seen) {
            if let Some((rbone, rslot)) = body.hip_root {
                if rslot < n as usize && still(rbone, rslot) {
                    let at = fp::local_slot(buf, rslot) as *mut [f32; 12];
                    let mut d = std::ptr::read_unaligned(at);
                    if d[4].is_finite() && d[5].is_finite() && d[6].is_finite() {
                        if !body.hip_seen || d[4] != body.hip_last[0] {
                            body.hip_base[0] = d[4];
                        }
                        if !body.hip_seen || d[5] != body.hip_last[1] {
                            body.hip_base[1] = d[5];
                        }
                        if !body.hip_seen || d[6] != body.hip_last[2] {
                            let pre = hl_frame_already_lifted(skel, d[6]);
                            body.hip_base[2] = d[6] - pre;
                        }
                        let nt = [body.hip_base[0], body.hip_base[1], body.hip_base[2] + lift];
                        if (nt[0] + nt[1] + nt[2]).is_finite() {
                            let changed = nt[0] != d[4] || nt[1] != d[5] || (nt[2] - d[6]).abs() > 1e-6;
                            if changed {
                                d[4..7].copy_from_slice(&nt);
                                std::ptr::write_unaligned(at, d);
                                post_wrote = true;
                            }
                            body.hip_last = nt;
                            body.hip_seen = true;
                        }
                    }
                }
            }
        }
        if post_wrote {
            f(skel);
        }
    }
    if extra_slot.is_none() {
        HITS.fetch_add(1, Relaxed);
    }
}

/// Raises a body taller than the character's own and puts its feet back where the title had them (Modmee 0.41.1
/// jiggle.inc `hl_pose_frame`).
///
/// # Safety
/// `buf` is `skel`'s pose buffer of `2n + 1` slots, `root` and `legs` are slots below `n`, `update` is the title's
/// routine; the caller holds the fault guard.
#[allow(clippy::too_many_arguments)]
unsafe fn raise_taller(skel: usize, buf: usize, n: usize, root: usize, legs: &[[(i32, usize); 3]; 2], off: f32, body: &mut SetBody, update: extern "win64" fn(usize)) {
    unsafe {
        let own = |slot: usize| fp::local_slot(buf, slot) as *mut [f32; 12];
        let whole = || {
            legs.map(|leg| {
                leg.map(|(_, slot)| {
                    let m = std::ptr::read_unaligned((buf + (n + 1 + slot) * 48) as *const [f32; 12]);
                    ([m[0], m[1], m[2], m[3]], [m[4], m[5], m[6]])
                })
            })
        };
        let turns = || legs.map(|leg| leg.map(|(_, slot)| std::ptr::read_unaligned(own(slot) as *const fp::Q)));
        let mut d = std::ptr::read_unaligned(own(root));
        let mine = body.hip_seen && d[4..7] == body.hip_last;
        if mine && turns() == body.raise.legs {
            return; // the title has not posed since the last pass
        }
        // posed from a frame that carries the raise already: it comes out first
        let pre = match hl_frame_already_lifted(skel, d[6]) {
            0.0 if mine => body.raise.lift.unwrap_or(0.0),
            p => p,
        };
        if pre != 0.0 {
            d[6] -= pre;
            std::ptr::write_unaligned(own(root), d);
            update(skel);
        }
        let was = whole();
        let now = std::time::Instant::now();
        let dt = body.raise.at.map_or(0.5, |t| now.duration_since(t).as_secs_f32());
        body.raise.at = Some(now);
        body.hip_seen = false;
        HL_NOW.store(0, Relaxed);
        let Some((target, up)) = cf::raise_target_m(off, &was, HL_SEATED.load(Relaxed)) else { return };
        let lift = cf::raise_step_m(target, body.raise.lift, up, dt);
        body.raise.lift = Some(lift);
        if !hl_lift_in_range(lift) || !d[6].is_finite() {
            return;
        }
        body.hip_base = [d[4], d[5], d[6]];
        d[6] += lift;
        std::ptr::write_unaligned(own(root), d);
        update(skel);
        let raised = whole();
        for (k, leg) in legs.iter().enumerate() {
            let thigh = std::ptr::read_unaligned(own(leg[0].1) as *const fp::Q);
            if let Some(q) = cf::plant_leg(&raised[k], thigh, &was[k][2]) {
                for (j, &(_, slot)) in leg.iter().enumerate() {
                    std::ptr::write_unaligned(own(slot) as *mut fp::Q, q[j]);
                }
            }
        }
        update(skel);
        body.raise.legs = turns();
        body.hip_last = [d[4], d[5], d[6]];
        body.hip_seen = true;
        HL_NOW.store(lift.to_bits(), Relaxed);
    }
}

// ------------------------------------------------------------------------------------------ the skeleton

fn rd(a: usize) -> Option<usize> {
    if a < 0x10000 {
        return None;
    }
    crate::mem::u64(a).map(|v| v as usize).filter(|v| *v >= 0x10000)
}


fn call_site_ok(base: usize, s: &Site) -> bool {
    let mut b = vec![0u8; s.bytes.len()];
    crate::mem::bytes(base + s.rva, &mut b) && crate::hook::call_site_ok(&b, s.bytes)
}

fn site_head_hex(base: usize, rva: usize) -> String {
    let mut b = [0u8; 8];
    if crate::mem::bytes(base + rva, &mut b) {
        format!("{:02x?}", b)
    } else {
        "unreadable".to_string()
    }
}

struct Skel {
    obj: usize,
    buf: usize,
    n: i32,
    count: u32,
    n0: u32,
}

/// The skeleton of a ped (Modmee st_open): the entity's vtable+0xA8 getter, then the header.
fn open_skel(base: usize, ped: usize) -> Option<Skel> {
    let in_image = |a: usize| a >= base && a < base + IMAGE_SIZE;
    let vt = rd(ped).filter(|v| in_image(*v))?;
    let getter = rd(vt + 0xA8).filter(|v| in_image(*v))?;
    // SAFETY: a getter of the entity's own vtable (inside the game image), one pointer argument; guarded.
    let f: extern "win64" fn(usize) -> usize = unsafe { std::mem::transmute(getter) };
    let obj = crate::guard::guarded(|| f(ped)).ok().filter(|o| *o >= 0x10000)?;
    let buf = rd(obj)?;
    let parts = crate::mem::u32(obj + 0x14)?;
    let n0 = crate::mem::u32(obj + 0x1D0)?;
    let count = crate::mem::u32(obj + 0x1D4)?;
    let n = crate::mem::u32(obj + 0x1D8)? as i32;
    if !fp::skeleton_ok(n, count, parts, n0) {
        return None;
    }
    // the whole buffer must be readable: 2n+1 slots and the slot table
    let mut probe = [0u8; 8];
    let end = fp::slot_table(buf, n as usize) + count as usize * 2 - 8;
    if !crate::mem::bytes(end, &mut probe) {
        return None;
    }
    Some(Skel { obj, buf, n, count, n0 })
}

fn bone_index(base: usize, obj: usize, name: &str) -> Option<i32> {
    let f: extern "win64" fn(usize, u32, *mut i32) -> bool = unsafe { std::mem::transmute(base + S_BONE_ID_TO_IDX.rva) };
    let mut ix: i32 = -1;
    let id = fp::joaat(name);
    // SAFETY: the game's bone look-up (bytes checked); `ix` outlives the call; guarded.
    let ok = crate::guard::guarded(|| f(obj, id, &mut ix)).unwrap_or(false);
    (ok && ix >= 0).then_some(ix)
}

#[repr(C, align(16))]
#[derive(Default)]
struct V4([f32; 4]);

/// The game's world position / rotation of a bone: all four lanes as it wrote them; `lanes` of them must be finite.
fn world(base: usize, rva: usize, obj: usize, bone: i32, lanes: usize) -> Option<[f32; 4]> {
    let f: extern "win64" fn(usize, *mut V4, i32) = unsafe { std::mem::transmute(base + rva) };
    let mut v = V4::default();
    // SAFETY: the game's world position / rotation of a bone (bytes checked), into our aligned vector; guarded.
    crate::guard::guarded(|| f(obj, &mut v, bone)).ok()?;
    v.0[..lanes].iter().all(|x| x.is_finite()).then_some(v.0)
}

/// A position's fourth lane is whatever the game left there (owner 12-19: NaN on every bone, so every bone slider
/// was refused with "no head, neck or arm bones"): only x, y, z count.
fn pos(base: usize, obj: usize, bone: i32) -> Option<fp::V3> {
    world(base, S_SKEL_WORLD_POS.rva, obj, bone, 3).map(|v| [v[0], v[1], v[2]])
}

fn rot(base: usize, obj: usize, bone: i32) -> Option<fp::Q> {
    world(base, S_SKEL_WORLD_ROT.rva, obj, bone, 4)
}

/// A bone's parent (Modmee fs_parent): the skeleton data's table for the first n0 bones, the object's own after.
fn parent(s: &Skel, i: i32) -> Option<i32> {
    let p = if (i as u32) < s.n0 {
        let par0 = rd(rd(s.obj + 0x18)? + 0x40)?;
        crate::mem::u16(par0 + i as usize * 2)? as i16
    } else {
        let par1 = rd(s.obj + 0x198)?;
        crate::mem::u16(par1 + (i as u32 - s.n0) as usize * 2)? as i16
    };
    (p >= 0).then_some(i32::from(p))
}

fn slot_of(s: &Skel, bone: i32) -> Option<usize> {
    if bone < 0 || bone as u32 >= s.count {
        return None;
    }
    let slot = crate::mem::u16(fp::slot_table(s.buf, s.n as usize) + bone as usize * 2)? as i16;
    (slot >= 0 && i32::from(slot) < s.n).then_some(slot as usize)
}

/// The script handle of the preview copy or the played character.
fn handle_of(target: usize, copy: usize, player: usize) -> Option<(u64, u64)> {
    if target == copy {
        crate::preview_copy::active_copy(target)
    } else if target == player {
        crate::vise_link::invoke(crate::fur_hostility::PLAYER_PED_ID, &[]).map(|r| (r[0], r[1])).filter(|h| (h.0 | h.1) != 0)
    } else {
        None
    }
}

/// A character's planted ankle over the ground, by body and shoes, measured once a second while they stand at their own
/// size or taller, where the title plants the feet itself: a small body's feet go down to that height and no further.
fn measure_ankle(st: &mut St, target: usize, copy: usize, player: usize, size: f32, now: u64) {
    if now < st.ankle_next {
        return;
    }
    st.ankle_next = now + 1_000;
    let Some(h) = handle_of(target, copy, player) else { return };
    if crate::cam_frame::seated(h) != Some(false) || !crate::cam_frame::stands_still(h) {
        return;
    }
    if let Some(over) = crate::cam_frame::feet_over_ground(h).map(|o| o / size).filter(|o| (0.05..=0.22).contains(o)) {
        st.ankles.insert(st.model, over);
    }
}

/// The hips' lift for `target` this pass (`HIP_LIFT`). Script thread: reads the seat, the feet and the ground,
/// throttling the native probes to `HIP_PROBE_MS` per target so 7 natives do not run every script tick.
fn hip_lift_now(st: &mut St, target: usize, copy: usize, player: usize, size: f32, shown: f32, on: bool, now: u64) -> f32 {
    if size > 0.999 {
        measure_ankle(st, target, copy, player, shown, now);
    }
    if !on || !size.is_finite() || (size - 1.0).abs() <= 0.001 {
        HL_SEATED.store(false, Relaxed);
        st.trim = cf::FeetTrim::default();
        st.hip_probe_ped = 0;
        st.hip_probe_next = 0;
        st.hip_probe_seated = false;
        return 0.0;
    }
    let model = cf::standing_hip_lift_m(size, 0.96, false);
    if st.hip_probe_ped == target && now < st.hip_probe_next {
        HL_SEATED.store(st.hip_probe_seated, Relaxed);
        return if st.hip_probe_seated { 0.0 } else { model + st.trim.trim_m };
    }
    let same_ped = st.hip_probe_ped == target;
    st.hip_probe_ped = target;
    st.hip_probe_next = now + HIP_PROBE_MS;
    let handle = handle_of(target, copy, player);
    // no handle: the model lift, the trim held (no seat or foot to read)
    let Some(h) = handle else {
        st.hip_probe_seated = false;
        HL_SEATED.store(false, Relaxed);
        return model + st.trim.trim_m;
    };
    match crate::cam_frame::seated(h) {
        Some(true) => {
            st.hip_probe_seated = true;
            HL_SEATED.store(true, Relaxed);
            return 0.0; // the seat carries the body (Modmee: a lift that is on goes down)
        }
        Some(false) => {
            st.hip_probe_seated = false;
            HL_SEATED.store(false, Relaxed);
        }
        None => {
            if !same_ped {
                st.hip_probe_seated = false;
                HL_SEATED.store(false, Relaxed);
            }
            return if st.hip_probe_seated { 0.0 } else { model + st.trim.trim_m };
        }
    }
    if st.trim_ped != target {
        st.trim = cf::FeetTrim::default();
        st.trim_ped = target;
    }
    // a stride or a run lifts both feet: only a body standing still is measured, otherwise the trim holds
    let ankle = st.ankles.get(&st.model).copied().unwrap_or(cf::HIP_ANKLE_M);
    let over = (size < 0.999 && crate::cam_frame::stands_still(h))
        .then(|| crate::cam_frame::feet_over_ground(h))
        .flatten()
        .map(|o| o - ankle * shown + cf::HIP_ANKLE_M * size);
    model + st.trim.step(size, model, 0.96, over)
}

/// Builds a binding of `values` onto the skeleton (Modmee fs_bind). Returns the set and how many listed bones this
/// body lacks; None when the head's directions cannot be read.
fn bind(base: usize, s: &Skel, values: &fp::Values, jv: &jg::Values, fv: &cf::Values, body_size: f32, hip_lift_on: bool, keep: Option<&KeepState>) -> Option<(Set, usize)> {
    let idx = |n: &str| bone_index(base, s.obj, n);
    let (k, c) = jg::spring(jv.0[2], jv.0[3]);
    let mut fit_off = [0.0f32; cf::N];
    for i in 0..cf::N {
        fit_off[i] = fv.metres(i);
    }
    let sized = hip_lift_on && (body_size - 1.0).abs() > 0.001;
    let hip_root = if sized {
        idx("skel_root").or_else(|| idx("skel_pelvis")).and_then(|b| slot_of(s, b).map(|sl| (b, sl)))
    } else {
        None
    };
    let hl_active = hip_root.is_some();
    let joint = |n: &str| idx(n).and_then(|b| slot_of(s, b).map(|sl| (b, sl)));
    let leg = |side: &str| Some([joint(&format!("skel_{side}_thigh"))?, joint(&format!("skel_{side}_calf"))?, joint(&format!("skel_{side}_foot"))?]);
    let legs = if body_size > 1.0 && hl_active { leg("l").and_then(|l| Some([l, leg("r")?])) } else { None };
    let mut body = SetBody {
        slots: s.n,
        count: s.count,
        update: base + S_SKEL_UPDATE.rva,
        ents: Vec::new(),
        jig: Vec::new(),
        k,
        c,
        amt: [jv.0[0], jv.0[1]],
        last: None,
        fit: Vec::new(),
        fit_off,
        hip_root,
        hip_base: keep.filter(|k| k.skel == s.obj).map_or([0.0; 3], |k| k.hip_base),
        hip_last: keep.filter(|k| k.skel == s.obj).map_or([0.0; 3], |k| k.hip_last),
        hip_seen: keep.filter(|k| k.skel == s.obj).is_some_and(|k| k.hip_seen),
        legs,
        raise: keep.filter(|k| k.skel == s.obj).map_or_else(Raise::default, |k| k.raise),
    };
    let mut missing = 0;
    if JIGGLE_ON.load(Relaxed) {
        for (g, pair) in jg::BONES.iter().enumerate() {
            if body.amt[g] <= 0.0 {
                continue;
            }
            for (side, bone) in pair.iter().enumerate() {
                let found = idx(bone).and_then(|b| {
                    let pb = parent(s, b)?;
                    Some((b, pb, slot_of(s, b)?, slot_of(s, pb)?))
                });
                let Some((b, pb, slot, pslot)) = found else {
                    missing += 1;
                    continue;
                };
                // keep what is known of the title's own value and the swing
                let old = keep.filter(|k| k.skel == s.obj).and_then(|k| k.jig.iter().find(|e| e.slot == slot)).copied();
                body.jig.push(JigEnt {
                    bone: b as u32,
                    parent: pb as u32,
                    ent: jg::JEnt { slot, pslot, grp: g, side, ..old.unwrap_or_default() },
                });
            }
        }
    }
    // Bind garment ring bones (cm clothes fit) and overlying garment jiggle followers
    for &(bname, grp) in cf::FIT_BONES {
        let fol = cf::follow_spring(bname).filter(|&(sp, _)| JIGGLE_ON.load(Relaxed) && body.amt[(sp / 2).min(1)] > 0.0);
        if body.fit_off[grp] == 0.0 && fol.is_none() {
            continue;
        }
        let Some(b) = idx(bname) else { continue };
        let Some(slot) = slot_of(s, b) else { continue };
        let (pb, pslot) = if fol.is_some() {
            match parent(s, b).and_then(|p| slot_of(s, p).map(|ps| (p, ps))) {
                Some(v) => v,
                None => continue,
            }
        } else {
            (-1, 0)
        };
        let old = keep.filter(|k| k.skel == s.obj).and_then(|k| k.fit.iter().find(|e| e.slot == slot)).copied();
        body.fit.push(cf::FitEnt {
            bone: b,
            parent: pb,
            slot,
            pslot,
            grp,
            fol,
            ..old.unwrap_or_default()
        });
    }
    if !values.any() && !keep.is_some_and(|k| k.skel == s.obj && k.had_ents) {
        return Some((Set { skel: s.obj, hl_active, extra_slot: None, body: SpinLock::new(body) }, missing)); // no face work (and none to put back): springs/fit/hip-lift only
    }
    let at = |b: &str| idx(b).and_then(|i| pos(base, s.obj, i));
    let frame = fp::FRAME_BONES.map(at);
    let [el, er, hd, nk] = frame;
    let by_eyes = match (el, er, hd, nk) {
        (Some(el), Some(er), Some(hd), Some(nk)) => fp::head_frame(el, er, hd, nk),
        _ => None,
    };
    // no eyeballs on the skeleton, or none apart (owner 12-19: every slider refused on Jason, Lucia as Andy and street
    // peds): the upper arms give the side instead
    let dirs = match by_eyes {
        Some(d) => d,
        None => {
            let gone: Vec<&str> = fp::FRAME_BONES.iter().zip(frame.iter()).filter(|(_, p)| p.is_none()).map(|(b, _)| *b).collect();
            let arms = match (at("skel_l_upperarm"), at("skel_r_upperarm"), hd.or_else(|| at("skel_neck1")), nk.or_else(|| at("skel_spine3"))) {
                (Some(l), Some(r), Some(h), Some(n)) => fp::head_frame_from_arms(l, r, h, n),
                _ => None,
            };
            note_with("frame_from_arms", || {
                // look-up vs position: which half fails (bone index from the title's id table, then its world position)
                let probe = ["skel_head", "skel_root", "skel_pelvis", "skel_l_upperarm"]
                    .map(|b| match idx(b) {
                        None => format!("{b}:no_index"),
                        Some(i) => format!("{b}:{i}:{}", pos(base, s.obj, i).map_or("no_pos".into(), |p| format!("{:.2},{:.2},{:.2}", p[0], p[1], p[2]))),
                    })
                    .join(" ");
                format!("skel={:#x} missing={} arms={} [{probe}]", s.obj, if gone.is_empty() { "-".into() } else { gone.join(",") }, arms.is_some())
            });
            arms?
        }
    };
    for (ci, c) in fp::FACE_CTLS.iter().enumerate() {
        for (k, bone) in c.bones.iter().enumerate() {
            let Some(bone) = bone else { continue };
            let Some((b, slot)) = idx(bone).and_then(|b| slot_of(s, b).map(|sl| (b, sl))) else {
                missing += 1;
                continue;
            };
            let e = match body.ents.iter().position(|e| e.slot == slot) {
                Some(i) => i,
                None => {
                    // keep what is known of the title's own values for this slot (no jump on a rebind)
                    let st = keep.filter(|k| k.skel == s.obj).and_then(|k| k.ents.iter().find(|&&(sl, _)| sl == slot)).map_or(fp::SlotState::default(), |&(_, st)| st);
                    body.ents.push(Ent { bone: b, slot, off: fp::Offset::default(), st });
                    body.ents.len() - 1
                }
            };
            let v = fp::clamp(ci, values.0[ci]).unwrap_or(0.0);
            if v == 0.0 {
                continue;
            }
            let br = rot(base, s.obj, b);
            let pr = parent(s, b).and_then(|p| rot(base, s.obj, p));
            let _ = fp::add_control(&mut body.ents[e].off, c.kind, v, k == 1, br, pr, &dirs);
        }
    }
    Some((Set { skel: s.obj, hl_active, extra_slot: None, body: SpinLock::new(body) }, missing))
}

// ------------------------------------------------------------------------------------------ tick

/// Script-thread tracking for one extra live ped clone (cutscene / mirror, Modmee 0.41.1 `sculpt.inc` `FsXtra`).
#[derive(Default)]
struct ExtraSlot {
    ped: usize,
    model: u64,
    skel: usize,
    bound_rev: u64,
    next_bind: u64,
    partial: Option<(usize, u64, u64)>,
    free_at: u64,
}

struct St {
    checked: bool,
    gate: bp::Gate,
    ped: usize,
    model: u64,
    skel: usize,
    last_rev: u64,
    bound_rev: u64,
    next_check: u64,
    dirty_at: Option<u64>,
    proof_at: Option<(u64, u64)>,
    refused_logged: bool,
    /// The last target was the menu's preview copy (when it goes, unsaved choices are read back from the files).
    had_copy: bool,
    /// A bind that found only part of the list (a body half made): (bones missing, tried again from, until).
    /// Modmee 0.31.15 fs_bind: tried again each second for up to 60 s; a try that finds fewer is not taken.
    partial: Option<(usize, u64, u64)>,
    /// A small body's measured feet trim, and the ped it was measured on.
    trim: cf::FeetTrim,
    trim_ped: usize,
    /// Planted ankle heights by model (`measure_ankle`) and when to measure again.
    ankles: HashMap<u64, f32>,
    ankle_next: u64,
    /// Throttled native probe cache for `hip_lift_now` (`seated` + `feet_over_ground`).
    hip_probe_ped: usize,
    hip_probe_next: u64,
    hip_probe_seated: bool,
    /// Extra live peds (cutscene/mirror clones) bound into `EXTRA`.
    extras: [ExtraSlot; EXTRA_MAX],
    next_extra_scan: u64,
    /// Cached saved face/jiggle choices for non-active sculpted models (e.g. the other lead in a cutscene).
    model_cache: HashMap<u64, Option<(fp::Values, jg::Values)>>,
    extra_cache_rev: u64,
    hl_fault_logged: bool,
}

static ST: Mutex<Option<St>> = Mutex::new(None);

pub fn note(what: &str, detail: &str) {
    crate::probe_live::emit_ext(&format!("face_{what}"), &[("detail", detail.to_string())]);
}

pub fn note_with(what: &str, detail: impl FnOnce() -> String) {
    crate::probe_live::emit_lazy("face_", what, detail);
}

fn disable(why: &str) {
    ENABLED.store(false, Relaxed);
    JIGGLE_ON.store(false, Relaxed);
    {
        let mut j = jg::lock();
        j.enabled = false;
        j.ready = false;
    }
    publish(None);
    unpublish_all_extra(crate::preview_copy::now_ms());
    let mut g = fp::lock();
    g.enabled = false;
    g.ready = false;
    g.reason = why.to_string();
    drop(g);
    crate::log(&format!("face_sculpt: disabled: {why}"));
    note("disabled", why);
}

fn not_ready(why: &str) {
    let mut g = fp::lock();
    g.ready = false;
    if g.reason != why {
        g.reason = why.to_string();
    }
}

pub(crate) fn model_of(ped: usize) -> Option<u64> {
    crate::mem::u64(rd(ped + PED_RECORD)? + REC_MODEL_KEY).filter(|k| *k != 0)
}

fn load(model: u64) {
    let (v, bad) = crate::beside(&fp::file_name(model)).and_then(|p| std::fs::read_to_string(p).ok()).filter(|t| t.len() < 64 * 1024).map_or((fp::Values::default(), 0), |t| fp::from_text(&t));
    let mut g = fp::lock();
    g.model = model;
    g.values = v;
    g.rev += 1;
    g.loaded_rev = g.rev;
    drop(g);
    note_with("character", || format!("model={model:#x} refused_lines={bad}"));
}

fn save(model: u64, v: &fp::Values) {
    let Some(p) = crate::beside(&fp::file_name(model)) else { return };
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, fp::to_text(v)).is_ok() && std::fs::rename(&tmp, &p).is_ok() {
        note_with("saved", || format!("model={model:#x}"));
    }
}

fn load_jiggle(model: u64) {
    let (v, bad) = crate::beside(&jg::file_name(model)).and_then(|p| std::fs::read_to_string(p).ok()).filter(|t| t.len() < 64 * 1024).map_or((jg::Values::default(), 0), |t| jg::from_text(&t));
    let mut g = jg::lock();
    g.values = v;
    g.rev += 1;
    g.loaded_rev = g.rev;
    drop(g);
    note_with("jiggle_character", || format!("model={model:#x} refused_lines={bad}"));
}

/// Wear confirmed: the face and bounce choices of the character in the menu are saved (owner 12-12: face changes
/// go on only through Wear).
pub fn wear_save() {
    crate::skin_tone::wear_save();
    let model = {
        let mut guard = ST.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else { return };
        st.dirty_at = None;
        st.model_cache.clear();
        st.extra_cache_rev = st.extra_cache_rev.wrapping_add(1);
        st.model
    };
    if model == 0 {
        return;
    }
    let dirty = {
        let f = fp::lock();
        let fd = f.rev != f.loaded_rev;
        drop(f);
        let j = jg::lock();
        fd || j.rev != j.loaded_rev
    };
    if !dirty {
        return;
    }
    save_all(model);
    let mut f = fp::lock();
    f.loaded_rev = f.rev;
    drop(f);
    let mut j = jg::lock();
    j.loaded_rev = j.rev;
}

static RELOAD_PENDING: AtomicBool = AtomicBool::new(false);

/// Menu opened: the choices are read again from the files, so a Just exit leaves nothing behind.
/// Uses an atomic flag so the UI thread never blocks on `ST.lock()`.
pub fn reload_on_open() {
    RELOAD_PENDING.store(true, Relaxed);
    crate::skin_tone::reload_on_open();
}

/// Saves the face and bounce choices of `model` (each only when its feature is on).
fn save_all(model: u64) {
    if model == 0 {
        return;
    }
    if ENABLED.load(Relaxed) {
        let v = fp::lock().values;
        save(model, &v);
    }
    if JIGGLE_ON.load(Relaxed) {
        let v = jg::lock().values;
        if let Some(p) = crate::beside(&jg::file_name(model)) {
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, jg::to_text(&v)).is_ok() && std::fs::rename(&tmp, &p).is_ok() {
                note_with("jiggle_saved", || format!("model={model:#x}"));
            }
        }
    }
}

/// At start (configure): places the pose hook and hip-lift job hooks when the Face tab or jiggle is on; the hooks do
/// nothing until a binding is live, so no menu opening pays for placing them.
pub fn place_early(game: usize) {
    if ENABLED.load(Relaxed) || JIGGLE_ON.load(Relaxed) {
        if let Err(why) = install_hook(game) {
            crate::log(&format!("face_sculpt: early pose hook deferred: {why}"));
            note_with("hook_early", || why.clone());
        }
        // Join PengVIn's detour chain early when available; on Windows / non-chain hosts, defer S_POSE_JOB & S_COPY_JOB
        // until height actually differs from 1.0 so Kerosene's own height hooks always see original prologues.
        install_hl_hooks_chain_only(game);
    }
}

/// Unload / shutdown: sets `UNLOADING`, clears `LIVE` and all `EXTRA` bindings, restores `S_SKEL_POSE`, `S_POSE_JOB`,
/// and `S_COPY_JOB` entry bytes, waits briefly for in-flight callbacks to exit, then drains retired sets.
pub fn unload() {
    UNLOADING.store(true, Release);
    HL_STATE.store(2, Release);
    HL_SKEL.store(0, Release);
    HL_OWNER.store(0, Release);
    HL_SEATED.store(false, Relaxed);
    HIP_LIFT.store(0, Release);
    HIP_RAISE.store(0, Release);
    HL_NOW.store(0, Release);
    if let Some(mut hl) = HL.try_lock_spins(256) {
        hl.clear_all();
    }
    let mut retired = [std::ptr::null_mut::<Set>(); EXTRA_MAX + 1];
    let mut n = 0usize;
    let old_live = LIVE.swap(std::ptr::null_mut(), AcqRel);
    if !old_live.is_null() {
        retired[n] = old_live;
        n += 1;
    }
    for i in 0..EXTRA_MAX {
        let p = EXTRA[i].swap(std::ptr::null_mut(), AcqRel);
        EXTRA_STALE[i].store(false, Relaxed);
        if !p.is_null() {
            retired[n] = p;
            n += 1;
        }
    }
    if let Ok(mut g) = POSE_HOOK.try_lock() {
        if g.as_ref().is_some_and(EntryHook::remove) {
            *g = None;
            HOOKED.store(false, Release);
        }
    }
    if let Ok(mut hooks) = HL_HOOKS.try_lock() {
        hooks.retain(|h| !h.remove());
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
    while BUSY.load(Acquire) != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if let Ok(mut g) = OLD.try_lock() {
        for &p in &retired[..n] {
            g.push((p as usize, 0));
        }
        if BUSY.load(Acquire) == 0 {
            for (p, _) in g.drain(..) {
                // SAFETY: made by `Box::into_raw`, no longer live in `LIVE` or `EXTRA`, and `BUSY == 0`.
                drop(unsafe { Box::from_raw(p as *mut Set) });
            }
        }
    }
    if let Ok(mut guard) = ST.try_lock() {
        if let Some(st) = guard.as_mut() {
            st.skel = 0;
            st.ped = 0;
            st.hip_probe_ped = 0;
            st.hip_probe_next = 0;
            st.hip_probe_seated = false;
            for x in &mut st.extras {
                *x = ExtraSlot::default();
            }
            st.model_cache.clear();
        }
    }
}

fn read_saved_model(model: u64, face_on: bool, jig_on: bool) -> Option<(fp::Values, jg::Values)> {
    let fv = if face_on {
        crate::beside(&fp::file_name(model))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|t| t.len() < 64 * 1024)
            .map_or(fp::Values::default(), |t| fp::from_text(&t).0)
    } else {
        fp::Values::default()
    };
    let jv = if jig_on {
        crate::beside(&jg::file_name(model))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|t| t.len() < 64 * 1024)
            .map_or(jg::Values([0.0, 0.0, 0.5, 0.5]), |t| jg::from_text(&t).0)
    } else {
        jg::Values([0.0, 0.0, 0.5, 0.5])
    };
    (fv.any() || jv.any()).then_some((fv, jv))
}

fn extra_values_for(
    st: &mut St,
    model: u64,
    face_on: bool,
    jig_on: bool,
    active_fv: &fp::Values,
    active_jv: &jg::Values,
    active_cf: &cf::Values,
    active_rev: u64,
) -> Option<(fp::Values, jg::Values, cf::Values, u64)> {
    if model == st.model {
        return (active_fv.any() || active_jv.any() || active_cf.any())
            .then_some((*active_fv, *active_jv, *active_cf, active_rev));
    }
    if !st.model_cache.contains_key(&model) {
        if st.model_cache.len() >= 64 {
            st.model_cache.clear();
        }
        let saved = read_saved_model(model, face_on, jig_on);
        st.model_cache.insert(model, saved);
    }
    let (fv, jv) = (*st.model_cache.get(&model)?)?;
    Some((fv, jv, cf::Values::default(), st.extra_cache_rev))
}

fn clear_extras(st: &mut St, now: u64) {
    let mut any = false;
    for i in 0..EXTRA_MAX {
        if st.extras[i].ped != 0 || !EXTRA[i].load(Acquire).is_null() {
            any = true;
            st.extras[i].ped = 0;
            st.extras[i].model = 0;
            st.extras[i].skel = 0;
            st.extras[i].partial = None;
            st.extras[i].free_at = now + RETIRE_DELAY_MS;
        }
    }
    if any {
        unpublish_all_extra(now);
    }
}

/// Discovers extra live peds matching active sculpted model(s) (cutscene/mirror clones, Modmee 0.41.1 `sculpt.inc`
/// `fs_x_want`/`fs_x_tick`), binds their `Set` into `EXTRA`, and retires gone peds with delayed free.
#[allow(clippy::too_many_arguments)]
fn extra_tick(
    st: &mut St,
    base: usize,
    now: u64,
    player: usize,
    copy: usize,
    target: usize,
    face_on: bool,
    jig_on: bool,
    active_fv: &fp::Values,
    active_jv: &jg::Values,
    active_cf: &cf::Values,
    active_rev: u64,
) {
    if now < st.next_extra_scan {
        return;
    }
    st.next_extra_scan = now + EXTRA_SCAN_MS;
    let live_peds = crate::preview_copy::live_peds_with_models(base);
    let parlor = crate::preview_copy::PARLOR_PED.load(Acquire);
    let excluded = |ped: usize| {
        ped == 0
            || ped == player
            || ped == copy
            || ped == target
            || ped == parlor
            || crate::preview_copy::is_our_ped(ped)
    };

    // 1. Retire gone, excluded, or changed-model peds.
    for i in 0..EXTRA_MAX {
        let ped = st.extras[i].ped;
        if ped == 0 {
            continue;
        }
        let still_live = !excluded(ped)
            && live_peds.iter().any(|&(p, m)| p == ped && m == st.extras[i].model);
        let still_wanted = still_live
            && extra_values_for(st, st.extras[i].model, face_on, jig_on, active_fv, active_jv, active_cf, active_rev).is_some();
        if !still_wanted {
            publish_extra(i, None, now);
            st.extras[i].ped = 0;
            st.extras[i].model = 0;
            st.extras[i].skel = 0;
            st.extras[i].partial = None;
            st.extras[i].free_at = now + RETIRE_DELAY_MS;
            note_with("extra_gone", || format!("slot={i} ped={ped:#x}"));
        }
    }

    // 2. Discover new extra peds matching any active sculpted model.
    for &(ped, m) in &live_peds {
        if m == 0 || excluded(ped) {
            continue;
        }
        if st.extras.iter().any(|x| x.ped == ped) {
            continue;
        }
        if extra_values_for(st, m, face_on, jig_on, active_fv, active_jv, active_cf, active_rev).is_none() {
            continue;
        }
        let Some(slot) = (0..EXTRA_MAX).find(|&i| {
            st.extras[i].ped == 0
                && now >= st.extras[i].free_at
                && EXTRA[i].load(Acquire).is_null()
        }) else {
            break;
        };
        st.extras[slot] = ExtraSlot {
            ped,
            model: m,
            skel: 0,
            bound_rev: u64::MAX,
            next_bind: 0,
            partial: None,
            free_at: 0,
        };
    }

    // 3. Bind / rebind active extra slots.
    for i in 0..EXTRA_MAX {
        let ped = st.extras[i].ped;
        if ped == 0 {
            continue;
        }
        let model = st.extras[i].model;
        let Some((efv, ejv, ecf, erev)) =
            extra_values_for(st, model, face_on, jig_on, active_fv, active_jv, active_cf, active_rev)
        else {
            continue;
        };
        let cur = EXTRA[i].load(Acquire);
        let rev_changed = erev != st.extras[i].bound_rev;
        let mut again = rev_changed || cur.is_null() || EXTRA_STALE[i].swap(false, Relaxed);
        let mut retry = false;
        if let Some((_, next, until)) = st.extras[i].partial {
            if again || now > until {
                st.extras[i].partial = None;
            } else if now >= next {
                again = true;
                retry = true;
            }
        }
        let Some(s) = open_skel(base, ped) else {
            if !cur.is_null() {
                publish_extra(i, None, now);
                st.extras[i].skel = 0;
            }
            continue;
        };
        // Never bind two sets to the exact same skeleton pointer (prevents aliasing `&mut Set` in `pose_cb`).
        let dup_skel = s.obj == st.skel
            || (0..EXTRA_MAX).any(|j| j != i && st.extras[j].skel == s.obj);
        if dup_skel {
            if !cur.is_null() {
                publish_extra(i, None, now);
                st.extras[i].skel = 0;
            }
            continue;
        }
        if s.obj != st.extras[i].skel {
            again = true;
        }
        if !again || (!rev_changed && now < st.extras[i].next_bind) {
            continue;
        }
        st.extras[i].next_bind = now + 1_000;
        // SAFETY: `cur` is only retired/freed by this script thread; `skel` is immutable and `body` is spinlocked.
        let cur_skel = (!cur.is_null()).then(|| unsafe { (*cur).skel });
        let keep = (!cur.is_null()).then(|| snapshot_keep(unsafe { &*cur })).flatten();
        let Some((mut set, missing)) = bind(base, &s, &efv, &ejv, &ecf, 1.0, false, keep.as_ref()) else {
            if cur_skel.is_some_and(|sk| sk != s.obj) {
                publish_extra(i, None, now);
                st.extras[i].skel = 0;
            }
            continue;
        };
        if retry {
            let (had, _, until) = st.extras[i].partial.unwrap_or((0, 0, 0));
            st.extras[i].partial = (missing > 0).then_some((had.min(missing), now + 1_000, until));
            if missing >= had {
                continue;
            }
        } else {
            st.extras[i].partial = (missing > 0).then_some((missing, now + 1_000, now + 60_000));
        }
        if let Err(why) = install_hook(base) {
            disable(&format!("pose hook not placed: {why}"));
            return;
        }
        set.extra_slot = Some(i);
        let skel = set.skel;
        let bones = set.body.get_mut().ents.iter().filter(|e| !e.off.is_identity()).count();
        publish_extra(i, Some(Box::new(set)), now);
        st.extras[i].skel = skel;
        st.extras[i].bound_rev = erev;
        note_with("extra_bound", || format!("slot={i} ped={ped:#x} model={model:#x} skeleton={skel:#x} bones_moved={bones} missing={missing}"));
    }
}

fn install_hook(base: usize) -> Result<(), String> {
    if UNLOADING.load(Acquire) {
        return Err("unloading".to_string());
    }
    if HOOKED.load(Acquire) {
        return Ok(());
    }
    let entry = base + S_SKEL_POSE.rva;
    let (hook, how) = EntryHook::place(entry, &S_SKEL_POSE, Some(&T_SKEL_POSE), pose_detour, &POSE_ORIGINAL, pose_cb, "face_pose_hook")?;
    if UNLOADING.load(Acquire) {
        hook.remove();
        return Err("unloading".to_string());
    }
    if let Ok(mut g) = POSE_HOOK.lock() {
        *g = Some(hook);
    }
    HOOKED.store(true, Release);
    crate::log(&format!("face_sculpt: pose hook in place at {entry:#x}{how}"));
    note_with("hook", || format!("in place at {entry:#x}{how}"));
    Ok(())
}

/// On the game's script thread, through VISE, every script tick.
pub fn tick() {
    if UNLOADING.load(Acquire) {
        return;
    }
    let (face_on, jig_on) = (ENABLED.load(Relaxed), JIGGLE_ON.load(Relaxed));
    let hip_on = crate::body_shape::ENABLED.load(Relaxed) && cf::lock().hip_lift_enabled;
    if !face_on && !jig_on && !hip_on {
        return;
    }
    let Ok(mut guard) = ST.try_lock() else { return };
    let st = guard.get_or_insert_with(|| St {
        checked: false,
        gate: bp::Gate::new(),
        ped: 0,
        model: 0,
        skel: 0,
        last_rev: 0,
        bound_rev: u64::MAX,
        next_check: 0,
        dirty_at: None,
        proof_at: None,
        refused_logged: false,
        had_copy: false,
        partial: None,
        trim: cf::FeetTrim::default(),
        trim_ped: 0,
        ankles: HashMap::new(),
        ankle_next: 0,
        hip_probe_ped: 0,
        hip_probe_next: 0,
        hip_probe_seated: false,
        extras: Default::default(),
        next_extra_scan: 0,
        model_cache: HashMap::new(),
        extra_cache_rev: 0,
        hl_fault_logged: false,
    });
    if RELOAD_PENDING.swap(false, Relaxed) {
        st.dirty_at = None;
        st.model = 0;
        st.model_cache.clear();
        st.extra_cache_rev = st.extra_cache_rev.wrapping_add(1);
    }
    let base = crate::preview_copy::base();
    if base == 0 {
        return;
    }
    if !st.checked {
        st.checked = true;
        // the pose routine carries our hook once placed at start, or another mod's jmp detour we can chain onto
        let pose_ok = HOOKED.load(Acquire) || call_site_ok(base, &S_SKEL_POSE);
        let rest: [(&str, &Site); 4] = [
            ("S_SKEL_UPDATE", &S_SKEL_UPDATE),
            ("S_SKEL_WORLD_POS", &S_SKEL_WORLD_POS),
            ("S_SKEL_WORLD_ROT", &S_SKEL_WORLD_ROT),
            ("S_BONE_ID_TO_IDX", &S_BONE_ID_TO_IDX),
        ];
        let bad_call = rest.iter().find(|(_, s)| !call_site_ok(base, s));
        if !pose_ok || bad_call.is_some() {
            let detail = if !pose_ok {
                format!("S_SKEL_POSE (+{:#x}) bytes {}", S_SKEL_POSE.rva, site_head_hex(base, S_SKEL_POSE.rva))
            } else {
                let (name, s) = bad_call.unwrap();
                format!("{name} (+{:#x}) bytes {}", s.rva, site_head_hex(base, s.rva))
            };
            disable(&format!("title routine check failed at {detail}"));
            return;
        }
        let mut g = fp::lock();
        g.enabled = face_on;
        g.reason.clear();
        drop(g);
        jg::lock().enabled = jig_on;
        crate::log(&format!("face_sculpt: enabled (face={face_on} jiggle={jig_on})"));
        note_with("enabled", || format!("sites checked face={face_on} jiggle={jig_on}"));
    }
    if FAULTS.load(Relaxed) > 0 {
        let code = FAULT_CODE.load(Relaxed);
        let addr = FAULT_ADDR.load(Relaxed);
        let data = FAULT_DATA.load(Relaxed);
        let rva = addr.wrapping_sub(base);
        disable(&format!("fault inside pose callback (code={code:#x} addr={addr:#x} rva={rva:#x} data={data:#x})"));
        return;
    }
    if HL_FAULTS.load(Relaxed) > 0 && !st.hl_fault_logged {
        st.hl_fault_logged = true;
        note("hl_fault", "frame-copy hip-lift disabled after callback fault");
    }
    let now = crate::preview_copy::now_ms();
    drain_retired(now, false);
    let open = st.gate.update(crate::body_shape::blocked(base), now);
    let copy = crate::preview_copy::COPY_PED.load(Acquire);
    let player = rd(base + RVA_PLAYER_PED).unwrap_or(0);
    // Modmee binds the played skeleton (sculpt.inc fs_bind(player_ptr())); VW binds the preview copy while one exists
    // and the played character when none does. The saved per-model file is what the played character wears.
    let target = match fp::face_target(copy, player) {
        Ok(t) => t,
        Err(why) => {
            if st.ped != 0 {
                publish(None);
                st.ped = 0;
                st.skel = 0;
            }
            clear_extras(st, now);
            if !st.refused_logged {
                st.refused_logged = true;
                note_with("refused", || format!("why={why}"));
            }
            not_ready("Waiting for the character.");
            return;
        }
    };
    st.refused_logged = false;
    let has_copy = copy != 0 && copy != player;
    let unsaved = {
        let (f, j) = (fp::lock(), jg::lock());
        f.rev != f.loaded_rev || j.rev != j.loaded_rev
    };
    if fp::reload_after_copy(st.had_copy, has_copy, unsaved) {
        // Just exit: what was never worn is dropped before it can show on the played character
        st.dirty_at = None;
        st.model = 0;
    }
    st.had_copy = has_copy;
    if !open {
        // a load or fade: let go of the skeleton, bind again afterwards (Modmee: the heads move during a switch)
        if st.skel != 0 {
            publish(None);
            st.skel = 0;
        }
        clear_extras(st, now);
        not_ready("Waiting for the game to finish loading.");
        return;
    }
    let Some(model) = model_of(target) else { return not_ready("Waiting for the character.") };
    if model != st.model {
        st.dirty_at = None; // another character: choices not worn are dropped
        st.model = model;
        load(model);
        load_jiggle(model);
    }
    let (frev, floaded, fvalues) = {
        let g = fp::lock();
        (g.rev, g.loaded_rev, g.values)
    };
    let (jrev, jloaded, jvalues) = {
        let g = jg::lock();
        (g.rev, g.loaded_rev, g.values)
    };
    let (cf_rev, cf_values, hip_lift_on) = {
        let g = cf::lock();
        (g.rev, g.values, g.hip_lift_enabled)
    };
    // the size the character shows, read back (a small size the size guard holds at 0.80 shows 0.80);
    // read the played character's applied size directly from `body_shape::player_applied_size()`, falling back to
    // the preview UI's `bp::shared` only when targeting the preview copy.
    let chosen = if target == player {
        crate::body_shape::player_applied_size()
    } else {
        bp::shared::lock().ov.size
    };
    let own = if target == player { crate::body_shape::player_own_size() } else { bp::shared::lock().own_size };
    let shown = chosen.map(|v| crate::body_shape::shown_size(target).unwrap_or(v)).or(own).unwrap_or(1.0);
    // against the character's own size: the title poses for that one (Jason's is 1.027)
    let body_size = chosen.map_or(1.0, |_| cf::share_of_own(shown, own));
    let lift_now = hip_lift_now(st, target, copy, player, body_size, shown, hip_lift_on, now);
    HIP_LIFT.store(lift_now.to_bits(), Relaxed);
    let taller = if hip_lift_on && body_size > 1.001 { body_size - 1.0 } else { 0.0 };
    HIP_RAISE.store(taller.to_bits(), Relaxed);
    if hip_lift_on && (body_size - 1.0).abs() > 0.001 && HL_STATE.load(Acquire) == 0 {
        install_hl_hooks(base);
    }
    let values = if face_on { fvalues } else { fp::Values::default() };
    let jv = if jig_on { jvalues } else { jg::Values([0.0, 0.0, 0.5, 0.5]) };
    let rev = frev ^ (jrev << 21) ^ (cf_rev << 42) ^ (body_size.to_bits() as u64);
    if rev != st.last_rev {
        st.last_rev = rev;
        if frev != floaded || jrev != jloaded {
            st.dirty_at = Some(now);
        }
    }
    extra_tick(st, base, now, player, copy, target, face_on, jig_on, &values, &jv, &cf_values, rev);
    // saved only by Wear (`wear_save`, owner 12-12); Just exit leaves the files and the next open loads them again
    // another skeleton (a respawned copy, a look change): bind again
    let mut again = rev != st.bound_rev || target != st.ped;
    let mut retry = false;
    if let Some((_, next, until)) = st.partial {
        if again || now > until {
            st.partial = None;
        } else if now >= next {
            again = true;
            retry = true;
        }
    }
    if STALE.swap(false, Relaxed) {
        again = true;
    }
    if now >= st.next_check {
        st.next_check = now + REBIND_CHECK_MS;
        match open_skel(base, target) {
            Some(s) if s.obj != st.skel => again = true,
            Some(_) => {}
            None => {
                publish(None);
                st.skel = 0;
                return not_ready("The character's skeleton cannot be read yet.");
            }
        }
    }
    if !again {
        if let Some((at, hits)) = st.proof_at {
            if now >= at {
                st.proof_at = None;
                note_with("proof", || format!("pose passes in the last second: {}", HITS.load(Relaxed) - hits));
            }
        }
        return;
    }
    st.ped = target;
    // Nothing moved off the character's own: keep LIVE null so pose_cb does zero writes and never competes with
    // Kerosene or VISF on the skeleton when Villain Wear's own face/bounce/fit/height sliders are at 0.
    if !values.any() && !jv.any() && !cf_values.any() && !(hip_lift_on && (body_size - 1.0).abs() > 0.001) {
        if !LIVE.load(Acquire).is_null() {
            publish(None);
        }
        st.skel = 0;
        st.bound_rev = rev;
        let mut g = fp::lock();
        g.ready = true;
        g.reason.clear();
        drop(g);
        jg::lock().ready = true;
        return;
    }
    let Some(s) = open_skel(base, target) else { return not_ready("The character's skeleton cannot be read yet.") };
    let live = LIVE.load(Acquire);
    // SAFETY: `live` is only retired/freed by this script thread; `snapshot_keep` synchronizes via `Set::body` spinlock.
    let keep = (!live.is_null()).then(|| snapshot_keep(unsafe { &*live })).flatten();
    let Some((mut set, missing)) = bind(base, &s, &values, &jv, &cf_values, body_size, hip_lift_on, keep.as_ref()) else {
        return not_ready("This body has no head, neck or arm bones to steer by.");
    };
    if retry {
        let (had, _, until) = st.partial.unwrap_or((0, 0, 0));
        st.partial = (missing > 0).then_some((had.min(missing), now + 1_000, until));
        if missing >= had {
            return; // found no more of the list than the live bind: keep it
        }
    } else {
        st.partial = (missing > 0).then_some((missing, now + 1_000, now + 60_000));
    }
    if let Err(why) = install_hook(base) {
        disable(&format!("pose hook not placed: {why}"));
        return;
    }
    let bones = set.body.get_mut().ents.iter().filter(|e| !e.off.is_identity()).count();
    let springs = set.body.get_mut().jig.len();
    let skel = set.skel;
    publish(Some(Box::new(set)));
    st.skel = skel;
    st.bound_rev = rev;
    st.proof_at = Some((now + 1_000, HITS.load(Relaxed)));
    let mut g = fp::lock();
    g.ready = true;
    g.reason.clear();
    drop(g);
    jg::lock().ready = true;
    note_with("bound", || format!("ped={target:#x} skeleton={skel:#x} bones_moved={bones} springs={springs} missing={missing}"));
    if bones > 0 && fp::lock().values.any() {
        // the face sliders took hold (the in-mod test suite waits for this)
        note_with("sliders_bound", || format!("bones_moved={bones}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hl_frame_z_addr_validates_bounds_and_mask() {
        assert_eq!(hl_frame_z_addr(0x1000, 0, 0), None);
        assert_eq!(hl_frame_z_addr(0x20002, 0, 0), None);
        assert_eq!(hl_frame_z_addr(0x20000, 0xFFFF, 0), None);
        // ix = 4 -> offset 16, Z at +24 (16 + 8); lim must be >= 28 (16 + 12)
        assert_eq!(hl_frame_z_addr(0x20000, 4, 0), Some(0x20018));
        assert_eq!(hl_frame_z_addr(0x20000, 4 | 0x8000, 28), Some(0x20018));
        assert_eq!(hl_frame_z_addr(0x20000, 4, 27), None);
    }

    #[test]
    fn hl_state_no_double_lift_and_copy_roles() {
        let mut hl = HlState::new();
        let owner = 0x1000_0000;
        let map = 0x2000_0000;
        let work0 = 0x3000_0000;
        let work1 = 0x3000_1000;
        let state = 0x4000_0000;
        let out_hair = 0x5000_0000;
        let out_cloth = 0x5000_1000;
        let lift = 0.08_f32;

        // First pose job learns owner/map/work0 and lifts work0 once.
        let (z1, r1) = hl.on_pose_job(work0, map, owner, Some(1.0), lift).unwrap();
        assert!((z1 - 1.08).abs() < 1e-6 && (r1 - lift).abs() < 1e-6);
        hl.fr_set(work0, z1, r1);

        // Re-running pose job on the same already-lifted Z does NOT double-lift.
        assert_eq!(hl.on_pose_job(work0, map, owner, Some(z1), lift), None);

        // Copy job Role 3 (input: state -> work0) records state and does not lift.
        assert_eq!(hl.on_copy_job(work0, state, 256, 1.01, 1.01, lift), None);
        assert_eq!(hl.state, state);
        assert_eq!(hl.state_bytes, 256);

        // Copy job Role 2 (stored state: work0 -> state, Modmee g_hl_copy = 2) applies lift once, then Role 3 strips it.
        let (zs, rs) = hl.on_copy_job(state, work0, 256, 1.02, 1.02, lift).unwrap();
        assert!((zs - 1.10).abs() < 1e-6 && (rs - lift).abs() < 1e-6);
        hl.fr_set(state, zs, rs);

        // Copy job Role 1 (output: work0 -> out_hair) applies lift once.
        let (zh, rh) = hl.on_copy_job(out_hair, work0, 256, 1.02, 1.02, lift).unwrap();
        assert!((zh - 1.10).abs() < 1e-6 && (rh - lift).abs() < 1e-6);
        hl.fr_set(out_hair, zh, rh);

        // If work0 is already lifted (e.g. copied after pose_job), Role 1 inherits `had` without double-lifting.
        hl.fr_set(work0, 1.10, lift);
        assert_eq!(hl.on_copy_job(out_cloth, work0, 256, 1.10, 1.10, lift), None);
        assert!((hl.fr_get(out_cloth, 1.10) - lift).abs() < 1e-6);

        // If state somehow held a prior lift, Role 3 (rotating state -> work1) strips it cleanly.
        hl.fr_set(state, 1.10, lift);
        let (zw1, rw1) = hl.on_copy_job(work1, state, 256, 1.10, 1.10, lift).unwrap();
        assert!((zw1 - 1.02).abs() < 1e-6 && rw1 == 0.0);
        hl.fr_set(work1, zw1, rw1);

        // Rotating work1 -> out_hair classifies as Role 1 via `full && from == input`.
        let (zh2, rh2) = hl.on_copy_job(out_hair, work1, 256, 1.02, 1.02, lift).unwrap();
        assert!((zh2 - 1.10).abs() < 1e-6 && (rh2 - lift).abs() < 1e-6);

        // Sitting down (lift = 0.0) strips prior lift on pose_job and does not lift Role 1.
        hl.fr_set(work0, 1.08, lift);
        let (z_seat, r_seat) = hl.on_pose_job(work0, map, owner, Some(1.08), 0.0).unwrap();
        assert!((z_seat - 1.0).abs() < 1e-6 && r_seat == 0.0);
        assert_eq!(hl.on_copy_job(out_hair, work0, 256, 1.0, 1.0, 0.0), None);

        // Owner change resets buffers.
        assert_eq!(hl.on_pose_job(work0, map, owner + 0x100, Some(1.0), 0.0), None);
        assert_eq!(hl.state, 0);
        assert_eq!(hl.state_bytes, 0);
    }

    #[test]
    fn hl_fr_ring_preserves_state_entry() {
        let mut hl = HlState::new();
        let state = 0x4000_0000;
        hl.state = state;
        hl.fr_set(state, 1.25, 0.05);
        for i in 1..=20 {
            hl.fr_set(0x5000_0000 + i * 0x100, 1.0 + i as f32 * 0.01, 0.05);
        }
        assert!((hl.fr_get(state, 1.25) - 0.05).abs() < 1e-6);
    }

    #[test]
    fn hl_pre_lifted_prevents_double_lift() {
        let mut hl = HlState::new();
        let work0 = 0x3000_0000;
        let base_z = 1.00_f32;
        let lift = 0.08_f32;
        hl.fr_set(work0, base_z + lift, lift);

        // Pose Z already lifted by pose_job/copy_job: subtracting pre_lifted recovers base_z instead of base_z + 2*lift.
        let pre = hl.pre_lifted(base_z + lift);
        assert!((pre - lift).abs() < 1e-6);
        let recovered_base = (base_z + lift) - pre;
        assert!((recovered_base + lift - (base_z + lift)).abs() < 1e-6);

        // Unlifted Z returns 0.0 so apply() lifts it once.
        assert_eq!(hl.pre_lifted(base_z), 0.0);
        assert_eq!(hl.pre_lifted(f32::NAN), 0.0);
    }

    #[test]
    fn hl_state_handles_negative_lift_for_small_sizes() {
        let mut hl = HlState::new();
        let owner = 0x1000_0000;
        let map = 0x2000_0000;
        let work0 = 0x3000_0000;
        let work1 = 0x3000_1000;
        let state = 0x4000_0000;
        let out_hair = 0x5000_0000;
        let out_cloth = 0x5000_1000;
        let lift = -0.25_f32;

        assert!(hl_lift_in_range(lift));
        assert!(hl_lift_in_range(-1.05), "experimental small sizes (0.5/0.3) + FeetTrim stay within HL_LIFT_MAX");
        assert!(!hl_lift_in_range(-0.0005));
        assert!(!hl_lift_in_range(-2.60));

        // Pose job applies negative lift once and does not double-lower.
        let (z1, r1) = hl.on_pose_job(work0, map, owner, Some(1.0), lift).unwrap();
        assert!((z1 - 0.75).abs() < 1e-6 && (r1 - lift).abs() < 1e-6);
        hl.fr_set(work0, z1, r1);
        assert_eq!(hl.on_pose_job(work0, map, owner, Some(z1), lift), None);
        assert!((hl.pre_lifted(z1) - lift).abs() < 1e-6, "pre_lifted returns negative lift so apply() never double-lowers");

        // Copy job Role 3 (input) records state; Role 2 (stored state) & Role 1 (hair/fur output) both lower Z.
        assert_eq!(hl.on_copy_job(work0, state, 256, 1.0, 1.0, lift), None);
        let (zs, rs) = hl.on_copy_job(state, work0, 256, 1.0, 1.0, lift).unwrap();
        assert!((zs - 0.75).abs() < 1e-6 && (rs - lift).abs() < 1e-6);
        hl.fr_set(state, zs, rs);
        let (zh, rh) = hl.on_copy_job(out_hair, work0, 256, 1.0, 1.0, lift).unwrap();
        assert!((zh - 0.75).abs() < 1e-6 && (rh - lift).abs() < 1e-6);
        hl.fr_set(out_hair, zh, rh);

        // Already-lowered source inherits negative lift without double-lowering.
        hl.fr_set(work0, 0.75, lift);
        assert_eq!(hl.on_copy_job(out_cloth, work0, 256, 0.75, 0.75, lift), None);
        assert!((hl.fr_get(out_cloth, 0.75) - lift).abs() < 1e-6);

        // Prior negative lift on state is stripped cleanly on Role 3 rotation.
        hl.fr_set(state, 0.75, lift);
        let (zw1, rw1) = hl.on_copy_job(work1, state, 256, 0.75, 0.75, lift).unwrap();
        assert!((zw1 - 1.0).abs() < 1e-6 && rw1 == 0.0);
        hl.fr_set(work1, zw1, rw1);

        // Updating to a deeper experimental negative lift (-0.68 m) adjusts cleanly from base.
        let deep = -0.68_f32;
        hl.fr_set(work0, 0.75, lift);
        let (zd, rd) = hl.on_pose_job(work0, map, owner, Some(0.75), deep).unwrap();
        assert!((zd - 0.32).abs() < 1e-6 && (rd - deep).abs() < 1e-6);
        hl.fr_set(work0, zd, rd);

        // Sitting down (lift = 0.0) restores base Z from negative lift.
        let (z_seat, r_seat) = hl.on_pose_job(work0, map, owner, Some(zd), 0.0).unwrap();
        assert!((z_seat - 1.0).abs() < 1e-6 && r_seat == 0.0);
    }
}
