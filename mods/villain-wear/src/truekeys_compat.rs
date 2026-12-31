//! Runtime coexistence layer for FiveNine/truekeys (Linux PengVIn + Windows).
//!
//! When TrueKeys is not loaded, ZERO hooks are installed and overhead is negligible (a cheap 4-site
//! probe every 30 script ticks). Once TrueKeys's call-site redirects are detected, Villain Wear
//! installs clean, unload-safe wrappers that mute TrueKeys while the Studio menu or standalone
//! Animation Wheel owns focus without leaving stuck keys or camera jumps when the menu closes:
//!
//! - `INPUT_UPDATE` (`0x041C_B8E0`) post-hook: zeroes the 512-byte keyboard state buffer right
//!   before TrueKeys's per-frame `run_step()` reads it, letting TrueKeys release all held actions
//!   cleanly with zero stuck keys and zero `fallback_frame()` stalls.
//! - `PUSH_KEY` (`0x041C_94D0`) refusing entry hook: blocks key presses (`flags == 7`) while muted;
//!   releases (`flags == 11`) always pass through.
//! - `EQUIP` (`0x0053_32F0`), `HEADING_SET` (`0x0422_CE20`), `PITCH_SET` (`0x0422_CFC0`) refusing
//!   entry hooks: refuse external callers (DLL / `.so` / `.tkeys` section) while muted while leaving
//!   all title/NPC calls inside the stock image untouched.
//! - `LOOK_PULL` (`0x0322_0CD3`, `0x0420_A142`) wrappers: let TrueKeys drain its raw mouse delta
//!   accumulator every frame (no snap on close), then zero `block[0..8]` and restore `block[0x8C..0x95]`.
//! - `ROW_CUR` (`0x04DB_8656`) & `ROW_PREV` (`0x0501_BD26`) call redirects: bypass TrueKeys's action
//!   row overrides while muted using an O(1) atomic flag (`MUTED_FAST`, ~1 ns when closed).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::Mutex;

use crate::truekeys_compat_logic as logic;

/// Title image base (`0` until `configure`).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// `truekeys_compat = on|off` (default `on`).
static ENABLED: AtomicBool = AtomicBool::new(true);
/// True once TrueKeys's call-site redirects have been observed (and compat is enabled).
static DETECTED: AtomicBool = AtomicBool::new(false);
/// Hook install state: `0` = not installed, `1` = installing, `2` = installed, `3` = disabled / gave up.
static STATE: AtomicU8 = AtomicU8::new(0);
/// Transient `write_live` retry count (max 3).
static RETRIES: AtomicU32 = AtomicU32::new(0);
/// Script-tick probe throttle (probes every 30 ticks, or immediately when `PROBE_NOW` is raised).
static TICKS: AtomicU32 = AtomicU32::new(0);
static PROBE_NOW: AtomicBool = AtomicBool::new(false);
/// O(1) mute flag read by hot hooks (`ROW_CUR`, `ROW_PREV`, `LOOK_PULL`, `PUSH_KEY`, `EQUIP`/`CAM`).
/// Flipped immediately by `on_open` / `on_close` and refreshed once per frame in `after_input_update` / `tick`.
static MUTED_FAST: AtomicBool = AtomicBool::new(false);
/// TrueKeys's original `look_pull` redirect targets for slots 0 and 1.
static ORIG_LOOK: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

static UNLOADING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicU32 = AtomicU32::new(0);
static PATCHES: Mutex<Vec<crate::hook::Patch>> = Mutex::new(Vec::new());

const PROBE_INTERVAL_TICKS: u32 = 30;
const MAX_RETRIES: u32 = 3;

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, AcqRel);
    }
}

/// Configures TrueKeys coexistence from `villain-wear-render.txt` at startup.
pub fn configure(game: usize, cfg: &str) {
    BASE.store(game, Release);
    let (on, warn) = logic::parse_config(cfg);
    if let Some(w) = warn {
        crate::log(&w);
    }
    ENABLED.store(on, Release);
    if !on {
        STATE.store(3, Release);
        DETECTED.store(false, Release);
        crate::log("truekeys_compat: off (truekeys_compat = off in villain-wear-render.txt)");
    }
}

/// Whether TrueKeys has been detected (and `truekeys_compat` is enabled).
pub fn detected() -> bool {
    DETECTED.load(Acquire)
}

/// Called immediately when the Studio menu or standalone Animation Wheel takes focus.
pub fn on_open() {
    if !ENABLED.load(Relaxed) || UNLOADING.load(Acquire) {
        return;
    }
    MUTED_FAST.store(true, Release);
    if STATE.load(Acquire) == 0 {
        PROBE_NOW.store(true, Release);
    }
}

/// Called immediately when the Studio menu or standalone Animation Wheel releases focus.
pub fn on_close() {
    MUTED_FAST.store(false, Release);
}

#[inline]
fn live_muted() -> bool {
    crate::input::hooks::studio_open() || crate::input::hooks::wheel_open()
}

/// Script-thread tick: refreshes `MUTED_FAST` and probes for TrueKeys (every 30 ticks, or on the
/// first tick after `on_open()`). Runs on the script thread so `hook::write_live` never stalls Present.
pub fn tick() {
    if UNLOADING.load(Acquire) || !ENABLED.load(Relaxed) {
        return;
    }
    let muted = live_muted();
    MUTED_FAST.store(muted, Release);
    if STATE.load(Acquire) != 0 {
        return;
    }
    let urgent = PROBE_NOW.swap(false, AcqRel);
    let n = TICKS.fetch_add(1, Relaxed);
    if !urgent && n % PROBE_INTERVAL_TICKS != 0 {
        return;
    }
    let base = BASE.load(Acquire);
    if base == 0 {
        return;
    }
    let Some(sites) = probe_truekeys(base) else {
        return;
    };
    DETECTED.store(true, Release);
    if STATE.compare_exchange(0, 1, AcqRel, Acquire).is_err() {
        return;
    }
    install(base, sites);
}

#[derive(Clone, Copy)]
struct DetectedSites {
    row_cur: Option<usize>,
    row_prev: Option<usize>,
    look: [Option<usize>; 2],
}

fn read_redirect(base: usize, site_rva: usize, stock_rva: usize) -> Option<usize> {
    let site = base + site_rva;
    let mut buf = [0u8; 5];
    if !crate::mem::bytes(site, &mut buf) {
        return None;
    }
    let raw_target = logic::call_rel32_target(&buf, site)?;
    let ours = crate::hook::is_our_code(raw_target);
    logic::redirected_call_target(&buf, site, base + stock_rva, ours)
}

fn probe_truekeys(base: usize) -> Option<DetectedSites> {
    let row_cur = read_redirect(base, logic::RVA_ROW_CUR, logic::RVA_ACTION_ROW_READ);
    let row_prev = read_redirect(base, logic::RVA_ROW_PREV, logic::RVA_ACTION_ROW_READ);
    let look0 = read_redirect(base, logic::RVA_LOOK_PULL_CALLS[0], logic::RVA_LOOK_PULL);
    let look1 = read_redirect(base, logic::RVA_LOOK_PULL_CALLS[1], logic::RVA_LOOK_PULL);
    logic::is_truekeys_detected(row_cur, row_prev, look0, look1).then_some(DetectedSites {
        row_cur,
        row_prev,
        look: [look0, look1],
    })
}

fn wrap_look_pull(site: usize, tk_target: usize, wrapper: usize, what: &'static str) -> Result<crate::hook::Patch, String> {
    let mut found = [0u8; 5];
    if !crate::mem::bytes(site, &mut found) {
        return Err(format!("{what}: unreadable at {site:#x}"));
    }
    if !crate::hook::is_call_to(&found, site, tk_target) {
        return Err(format!("{what}: bytes at {site:#x} changed before patch"));
    }
    let mut stub = Vec::with_capacity(14);
    stub.extend_from_slice(&[0xFF, 0x25, 0x00, 0x00, 0x00, 0x00]);
    stub.extend_from_slice(&(wrapper as u64).to_le_bytes());
    let stub_addr = crate::hook::place(site, &stub)?;
    let rel = i32::try_from(stub_addr as i64 - (site as i64 + 5))
        .map_err(|_| format!("{what}: stub out of rel32 reach"))?;
    let mut new = Vec::with_capacity(5);
    new.push(0xE8);
    new.extend_from_slice(&rel.to_le_bytes());
    Ok(crate::hook::Patch { at: site, expected: found.to_vec(), new, what })
}

fn install(base: usize, sites: DetectedSites) {
    if UNLOADING.load(Acquire) {
        STATE.store(3, Release);
        return;
    }
    let mut patches: Vec<crate::hook::Patch> = Vec::with_capacity(9);
    let mut skipped: Vec<String> = Vec::new();

    match crate::hook::hook_entry_after_chainable(
        base + logic::RVA_INPUT_UPDATE,
        &logic::PROLOGUE_INPUT_UPDATE,
        after_input_update,
        "truekeys input_update",
    ) {
        Ok((p, _)) => patches.push(p),
        Err(e) => skipped.push(e),
    }

    match crate::hook::hook_entry_chainable_refusing(
        base + logic::RVA_PUSH_KEY,
        &logic::PROLOGUE_PUSH_KEY,
        before_push_key,
        "truekeys push_key",
    ) {
        Ok((p, _)) => patches.push(p),
        Err(e) => skipped.push(e),
    }

    for (rva, prologue, what) in [
        (logic::RVA_EQUIP, &logic::PROLOGUE_EQUIP[..], "truekeys equip"),
        (logic::RVA_HEADING_SET, &logic::PROLOGUE_CAM_SET[..], "truekeys cam_heading"),
        (logic::RVA_PITCH_SET, &logic::PROLOGUE_CAM_SET[..], "truekeys cam_pitch"),
    ] {
        match crate::hook::hook_entry_chainable_refusing(base + rva, prologue, before_external_only, what) {
            Ok((p, _)) => patches.push(p),
            Err(e) => skipped.push(e),
        }
    }

    let look_wrappers: [usize; 2] = [
        vw_look_pull_0 as unsafe extern "win64" fn(usize, usize) -> u64 as usize,
        vw_look_pull_1 as unsafe extern "win64" fn(usize, usize) -> u64 as usize,
    ];
    let look_names = ["truekeys look_pull_0", "truekeys look_pull_1"];
    for i in 0..2 {
        if let Some(tk) = sites.look[i] {
            ORIG_LOOK[i].store(tk, Release);
            match wrap_look_pull(base + logic::RVA_LOOK_PULL_CALLS[i], tk, look_wrappers[i], look_names[i]) {
                Ok(p) => patches.push(p),
                Err(e) => skipped.push(e),
            }
        }
    }

    for (site_opt, site_rva, what) in [
        (sites.row_cur, logic::RVA_ROW_CUR, "truekeys row_cur"),
        (sites.row_prev, logic::RVA_ROW_PREV, "truekeys row_prev"),
    ] {
        if let Some(tk) = site_opt {
            match crate::hook::redirect_call(base + site_rva, tk, before_row_read, true, what) {
                Ok(p) => patches.push(p),
                Err(e) => skipped.push(e),
            }
        }
    }

    if patches.is_empty() {
        STATE.store(3, Release);
        crate::log(&format!(
            "truekeys_compat: TrueKeys detected, but no code hooks could be built ({})",
            skipped.join("; ")
        ));
        return;
    }

    match crate::hook::write_live(&patches) {
        Ok(_) => {
            if UNLOADING.load(Acquire) {
                let undo: Vec<crate::hook::Patch> = patches.iter().map(crate::hook::undo).collect();
                let _ = crate::hook::write_live(&undo);
                STATE.store(3, Release);
                return;
            }
            if let Ok(mut g) = PATCHES.lock() {
                *g = patches;
            }
            let count = PATCHES.lock().map(|g| g.len()).unwrap_or(0);
            STATE.store(2, Release);
            if skipped.is_empty() {
                crate::log(&format!(
                    "truekeys_compat: TrueKeys detected; {count} coexistence hooks active"
                ));
            } else {
                crate::log(&format!(
                    "truekeys_compat: TrueKeys detected; {count} coexistence hooks active (skipped: {})",
                    skipped.join("; ")
                ));
            }
        }
        Err(e) => {
            let tries = RETRIES.fetch_add(1, AcqRel) + 1;
            if e.modified || tries >= MAX_RETRIES {
                STATE.store(3, Release);
                crate::log(&format!(
                    "truekeys_compat: hook install failed permanently after {tries} attempt(s): {e}"
                ));
            } else {
                STATE.store(0, Release);
                crate::log(&format!(
                    "truekeys_compat: hook install retry {tries}/{MAX_RETRIES}: {e}"
                ));
            }
        }
    }
}

/// Restores all coexistence hooks and waits briefly for any in-flight callback to exit before unload.
pub fn unload() {
    UNLOADING.store(true, Release);
    MUTED_FAST.store(false, Release);
    DETECTED.store(false, Release);
    STATE.store(3, Release);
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

// ------------------------------------------------------------------ hook callbacks

/// Runs right after the title's `input_update()` writes `0x09AB_17E8`, and immediately before
/// TrueKeys's `input_update` wrapper calls `run_step()`. Refreshes `MUTED_FAST` once per frame and
/// zeroes the keyboard buffer while muted so TrueKeys releases all held actions cleanly.
unsafe extern "win64" fn after_input_update(_rcx: usize) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    let muted = std::panic::catch_unwind(live_muted).unwrap_or(false);
    MUTED_FAST.store(muted, Release);
    if !muted {
        return;
    }
    let base = BASE.load(Relaxed);
    if base != 0 {
        let zeros = [0u8; logic::KEYBOARD_STATE_LEN];
        let _ = crate::mem::write_bytes(base + logic::RVA_KEYBOARD_STATE, &zeros);
    }
}

/// Refuses key presses (`flags == 7`) pushed into the title's input queue while muted; always
/// lets releases (`flags == 11`) through.
unsafe extern "win64" fn before_push_key(regs: *mut crate::hook::Regs) {
    (*regs).rax = 0;
    if UNLOADING.load(Relaxed) || !MUTED_FAST.load(Relaxed) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) || !MUTED_FAST.load(Relaxed) {
        return;
    }
    let ev_ptr = (*regs).rdx as usize;
    if let Some(flags) = crate::mem::u32(ev_ptr.wrapping_add(logic::PUSH_KEY_FLAGS_OFF)) {
        if logic::should_block_push_key(true, flags) {
            (*regs).rax = 1;
        }
    }
}

/// Refuses calls to `EQUIP`, `HEADING_SET`, and `PITCH_SET` originating outside the stock title
/// image while muted.
unsafe extern "win64" fn before_external_only(regs: *mut crate::hook::Regs) {
    (*regs).rax = 0;
    if UNLOADING.load(Relaxed) || !MUTED_FAST.load(Relaxed) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) || !MUTED_FAST.load(Relaxed) {
        return;
    }
    let base = BASE.load(Relaxed);
    if logic::should_block_external_call(true, (*regs).ret as usize, base) {
        (*regs).rax = 1;
    }
}

/// Hot-path action-row read wrapper (`ROW_CUR` / `ROW_PREV`). When closed, exits after two relaxed
/// atomic loads (~1 ns). When muted, invokes the stock `ACTION_ROW_READ` directly and returns its
/// pointer so TrueKeys's action overrides are skipped.
unsafe extern "win64" fn before_row_read(regs: *mut crate::hook::Regs) {
    (*regs).rax = 0;
    if UNLOADING.load(Relaxed) || !MUTED_FAST.load(Relaxed) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) || !MUTED_FAST.load(Relaxed) {
        return;
    }
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    type RowReadFn = unsafe extern "win64" fn(u32, usize, u32) -> usize;
    let stock: RowReadFn = std::mem::transmute(base + logic::RVA_ACTION_ROW_READ);
    let row = stock((*regs).rcx as u32, (*regs).rdx as usize, (*regs).r8 as u32);
    (*regs).rax = row as u64;
}

unsafe extern "win64" fn vw_look_pull_0(block: usize, flag: usize) -> u64 {
    vw_look_pull(0, block, flag)
}

unsafe extern "win64" fn vw_look_pull_1(block: usize, flag: usize) -> u64 {
    vw_look_pull(1, block, flag)
}

unsafe fn vw_look_pull(slot: usize, block: usize, flag: usize) -> u64 {
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    let tk = ORIG_LOOK[slot].load(Acquire);
    let target = if tk != 0 {
        tk
    } else {
        let base = BASE.load(Acquire);
        if base == 0 {
            return 0;
        }
        base + logic::RVA_LOOK_PULL
    };
    type LookPullFn = unsafe extern "win64" fn(usize, usize) -> u64;
    let tk_fn: LookPullFn = std::mem::transmute(target);

    if UNLOADING.load(Acquire) || !MUTED_FAST.load(Relaxed) || block < 0x1_0000 || (block & 3) != 0 {
        return tk_fn(block, flag);
    }

    // Preserve only the `+0x8C..+0x95` activity flags (NOT `block[0..8]`, which would restore stale
    // prior-frame deltas). Calling `tk_fn` lets TrueKeys drain its raw delta accumulator every frame
    // so closing the menu never snaps the camera; then zero `block[0..8]` and restore the flags.
    let mut saved_flags = [0u8; logic::LOOK_FLAGS_LEN];
    let had_flags = crate::mem::bytes(block + logic::LOOK_FLAGS_OFF, &mut saved_flags);
    let r = tk_fn(block, flag);
    let _ = crate::mem::write_bytes(block, &[0u8; 8]);
    if had_flags {
        let _ = crate::mem::write_bytes(block + logic::LOOK_FLAGS_OFF, &saved_flags);
    }
    r
}
