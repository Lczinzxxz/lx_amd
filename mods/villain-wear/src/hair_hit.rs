//! Hair collision that follows the played character's body size (and the editor copy's). Port of Modmee 0.41.1
//! `hairhit.inc` (GPL-3.0-or-later). Logic and tests: `hair_hit_logic.rs`.
//!
//! Two game routines test every strand against one shared body bound per model: the capsule test (title RVA 0x4EE4640,
//! called from the hair loop at 0x4EE3A00) and the round-piece test (0x4EE49C0, called at 0x4EE3A91). Both receive the
//! bound as `rdx` (the loop's `rsi`). Entry hooks (`hook_entry_rbx`, the same for the Windows proxy and the Linux
//! plug-in) swap `rdx` for a private scaled copy when `rbx` (the per-person object of the loop, person at +0x48)
//! belongs to a ped whose size we wrote. Nothing is written to the title's own bounds. Sizes are published by
//! `body_shape` (absolute size, `size_to_w`), 0/stock = no substitution.
//!
//! Checked against the title exe offline: both prologues, both call sites (`mov rdx, rsi; call` at 0x4EE3A00 and
//! 0x4EE3A91) and both return addresses. Runtime-only: that `rbx` is the per-person object with the ped at +0x48 (a
//! wrong `rbx` simply never matches the published ped, so the stock bound is used), and the headwear walk offsets.

use crate::hair_hit_logic as hl;
use std::cell::UnsafeCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::*};

/// `hair_hit = on|off` (default on).
pub static ENABLED: AtomicBool = AtomicBool::new(true);

/// Published ped target plus its headwear slot cached on the script thread so hair worker threads never walk appearance memory.
struct TargetSlot {
    target: hl::Target,
    headwear: AtomicU32,
}

impl TargetSlot {
    const fn new() -> Self {
        Self { target: hl::Target::new(), headwear: AtomicU32::new(0) }
    }

    fn set(&self, ped: usize, draw: usize, size: f32, headwear: u32) {
        self.headwear.store(headwear, Release);
        self.target.set(ped, draw, size);
    }

    fn clear(&self) {
        self.headwear.store(0, Release);
        self.target.set(0, 0, 0.0);
    }

    fn ped(&self) -> usize {
        self.target.ped()
    }

    fn get(&self, ped: usize, draw: usize) -> Option<(f32, u32)> {
        let size = self.target.get(ped, draw);
        (size > 0.0).then(|| (size, self.headwear.load(Acquire)))
    }
}

static PLAYER: TargetSlot = TargetSlot::new();
static COPY: TargetSlot = TargetSlot::new();
/// 0 = not tried, 1 = hooks in place, 2 = refused or unloaded (logged once).
static STATE: AtomicU8 = AtomicU8::new(0);
static UNLOADING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicU32 = AtomicU32::new(0);
static PATCHES: Mutex<Vec<crate::hook::Patch>> = Mutex::new(Vec::new());

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, AcqRel);
    }
}

pub fn configure(cfg_text: &str) {
    ENABLED.store(hl::parse_config(cfg_text), Relaxed);
}

fn note(what: &str) {
    crate::log(&format!("hair hit: {what}"));
}

/// The played character's written size, `None` for stock. `ped` is the ped pointer.
pub fn set_player(ped: usize, size: Option<f32>) {
    publish(&PLAYER, ped, size);
}

/// The editor copy's written size, `None` for stock.
pub fn set_copy(ped: usize, size: Option<f32>) {
    publish(&COPY, ped, size);
}

fn publish(t: &TargetSlot, ped: usize, size: Option<f32>) {
    if UNLOADING.load(Acquire) {
        t.clear();
        return;
    }
    let size = size.filter(|s| ENABLED.load(Relaxed) && hl::usable_size(*s));
    let draw = if size.is_some() && ped >= 0x10000 {
        crate::mem::u64(ped + 0x28).map_or(0, |h| h as usize)
    } else {
        0
    };
    let headwear = if size.is_some() && draw >= 0x10000 {
        let read = |a: usize, out: &mut [u8]| crate::mem::bytes(a, out);
        hl::headwear(&read, draw)
    } else {
        0
    };
    t.set(ped, draw, size.unwrap_or(0.0), headwear);
    if size.is_some() && STATE.load(Acquire) == 0 {
        install();
    }
}

#[repr(C, align(32))]
struct Scratch(UnsafeCell<[u8; hl::BYTES]>);

thread_local! {
    /// One private bound per title thread. The title reads it synchronously right after the hook returns and neither
    /// routine keeps it or re-enters the hook, so one slot per thread is enough.
    static SCRATCH: Scratch = const { Scratch(UnsafeCell::new([0; hl::BYTES])) };
}

unsafe extern "win64" fn entered(regs: *mut crate::hook::Regs, rbx: u64) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) || (PLAYER.ped() == 0 && COPY.ped() == 0) {
        return;
    }
    let regs = unsafe { &mut *regs };
    let base = crate::preview_copy::base();
    let Some(kind) = hl::kind_of_return(regs.ret as usize, base) else { return };
    let rbx = rbx as usize;
    let Some(ped) = crate::mem::u64(rbx + 0x48).map(|v| v as usize) else { return };
    let Some(draw) = crate::mem::u64(ped + 0x28).map(|v| v as usize) else { return };
    let Some((size, headwear)) = PLAYER.get(ped, draw).or_else(|| COPY.get(ped, draw)) else {
        return;
    };
    let src = regs.rdx as usize;
    SCRATCH.with(|s| {
        let buf = unsafe { &mut *s.0.get() };
        if !crate::mem::bytes(src, buf) {
            return;
        }
        if hl::make(buf, kind, size, || headwear).is_some() {
            regs.rdx = buf.as_ptr() as u64;
        }
    });
}

/// Places both hooks once, on the first non-stock size. Every byte is checked first; a mismatch leaves the title as it was.
fn install() {
    if UNLOADING.load(Acquire) {
        return;
    }
    if STATE.compare_exchange(0, 1, AcqRel, Acquire).is_err() {
        return;
    }
    let base = crate::preview_copy::base();
    if base == 0 {
        STATE.store(0, Release);
        return;
    }
    let mut patches = Vec::new();
    let sites: [(usize, &[u8], &'static str); 2] = [
        (hl::RVA_CAPSULE, &hl::PROLOGUE_CAPSULE, "hair capsule hook"),
        (hl::RVA_SPHERE, &hl::PROLOGUE_SPHERE, "hair sphere hook"),
    ];
    for (rva, prologue, what) in sites {
        match crate::hook::hook_entry_rbx_chainable(base + rva, prologue, entered, what) {
            Ok((p, _)) => patches.push(p),
            Err(e) => {
                note(&format!("off, {e} (not the title build this knows)"));
                STATE.store(2, Release);
                return;
            }
        }
    }
    match crate::hook::write_live(&patches) {
        Ok(_) => {
            if UNLOADING.load(Acquire) {
                let undo: Vec<_> = patches.iter().map(crate::hook::undo).collect();
                let _ = crate::hook::write_live(&undo);
                STATE.store(2, Release);
                return;
            }
            if let Ok(mut g) = PATCHES.lock() {
                *g = patches;
            }
            note("hooks in place (capsules and round pieces)");
        }
        Err(f) => {
            note(&format!("off, write failed: {} (modified={})", f.reason, f.modified));
            STATE.store(2, Release);
        }
    }
}

/// Restores both hair collision entry hooks and waits briefly for any in-flight worker callback to exit before unload.
pub fn unload() {
    UNLOADING.store(true, Release);
    STATE.store(2, Release);
    PLAYER.clear();
    COPY.clear();
    let undo: Vec<crate::hook::Patch> = PATCHES
        .try_lock()
        .map(|p| p.iter().map(crate::hook::undo).collect())
        .unwrap_or_default();
    if !undo.is_empty() && crate::hook::write_live(&undo).is_ok() {
        if let Ok(mut p) = PATCHES.try_lock() {
            p.clear();
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
    while BUSY.load(Acquire) != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
