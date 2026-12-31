//! Body shape sliders (owner decisions 2026-12-10: body sliders now, face sculpt later). Config `body_shape = on|off`
//! (default off). Spec: findings/CC-bone-scales-spec.md sections 1, 4, 5; pure logic and tests: `body-pure/`.
//!
//! Method (credit "KLVS and Z-ROX" for the method and the game routines, SixNG for the control names; see
//! findings/CJ-body-shape.NOTICE-additions.md): the game's own body-control DOFs are written with the game routine
//! SET_FLOAT_PARAM onto the ped's shape store, whole-body size is two spare float slots in the ped's entity matrices.
//! No bone is touched.
//!
//! Where the menu's writes go: the preview copy (`preview_copy::COPY_PED`) and never the played character (a worn body
//! goes on both leads from the file: `apply_saved_to_player`, `hold_other_leads`); with no copy
//! nothing is written (`body_refused why=not_copy`) and the per-ped state is dropped. The choices are per character (model key), kept
//! in `cac_body_pure::shared` (the UI edits them there) and saved beside the DLL, one file per model.
//!
//! Safety: every game routine is byte-checked once (a mismatch turns the feature off with a log line); nothing is
//! written while the game loads, a screen fades, or for 2.5 s after; every game call and write is `guard::guarded`;
//! fixed limits are code constants in `cac_body_pure`: age control and head-scale controls never offered, dropped on
//! load and on write, in every mode; size 0.80..1.25 and DOF clamp -0.5..1.5, wider with Experimental sliders
//! (`bp::EXP_*`), where a size below 0.80 shows only on a lead's copy in the menu read back dressed (`size_guard`,
//! `bp::SmallGate`); the played character keeps 0.80.
//! Runs on the game's script thread, from `vise_link::tick`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{LazyLock, Mutex};

use cac_body_pure as bp;
use cac_body_pure::shared;

use crate::vise_link::invoke;

/// Config `body_shape = on` (default off); set from `probe_live::configure`.
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// True once `body_shape::tick` (script thread) sees the world past loading screens/fades and settled.
static WORLD_OPEN: AtomicBool = AtomicBool::new(false);

#[cfg(any(test, feature = "testkit"))]
pub(crate) fn world_open() -> bool {
    WORLD_OPEN.load(Relaxed)
}
/// The ped the last tick wrote to (0 = none), for logs and tests.
pub static TARGET: AtomicUsize = AtomicUsize::new(0);

struct Site {
    rva: usize,
    bytes: [u8; 16],
}
/// uintptr_t(u32 entity_id), spec 7.
const S_ENTITY_FROM_ID: Site = Site { rva: 0x04D9_FA40, bytes: [0x48, 0x83, 0xec, 0x28, 0xe8, 0x17, 0x00, 0x00, 0x00, 0x48, 0x85, 0xc0, 0x74, 0x09, 0x48, 0x8b] };
/// void(store*, u32 dof_id, f32 value), spec 7.
const S_SET_FLOAT_PARAM: Site = Site { rva: 0x04F9_5310, bytes: [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58] };
/// CPed* of the played character (data).
const RVA_PLAYER_PED: usize = 0x0AB5_6E38;
/// The three type indices (u8 each) of the store chain (data).
const RVA_TYPE3: usize = 0x0ABC_3B18;
const RVA_TYPE1: usize = 0x099A_9FE8;
const RVA_TYPE2: usize = 0x0A95_DF30;
/// Pause byte (2 = load or menu transition), probe_logic::GAME_PAUSED_BYTE.
const RVA_PAUSE_BYTE: usize = 0x0744_6278;

const PED_RECORD: usize = 0x20;
const REC_MODEL_KEY: usize = 0x60;
const PED_ENT: usize = 0x9C;

mod nat {
    pub const GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7;
    pub const IS_SCREEN_FADED_OUT: u64 = 0x20D0_07B8_0AB8_D37F;
    pub const IS_SCREEN_FADING_OUT: u64 = 0x1847_72FF_FD0C_6410;
}

/// Save this long after the last change.
/// Longest DOF list believed.
const MAX_DOFS: u32 = 50_000;

#[derive(Default)]
struct Written {
    owner: (crate::preview_copy::H, u64),
    /// DOF ids written on this ped by us (to be put back to the base when the choice is erased).
    ids: Vec<u32>,
    size: bool,
}

struct St {
    checked: bool,
    sites_ok: bool,
    gate: bp::Gate,
    /// Shorter post-fade settle (250 ms) for `apply_saved_to_player` so body shape restores immediately after cutscene fades.
    player_gate: bp::Gate,
    hold: bp::Hold,
    /// The ped the state below belongs to.
    ped: usize,
    model: u64,
    store: usize,
    slots: Vec<(u32, u16)>,
    written: Written,
    /// The character's own DOF values, per model, read from a ped we had not written.
    bases: HashMap<u64, Vec<(u32, f32)>>,
    own: HashMap<u64, f32>,
    /// Which model the shared choices were loaded for.
    last_rev: u64,
    cached_ov_rev: u64,
    cached_ov: bp::Overrides,
    ids_buf: Vec<u32>,
    last_let_go: Vec<u32>,
    last_size_held: Option<&'static str>,
    dirty_at: Option<u64>,
    let_go_logged: Vec<u32>,
    /// The controls the user moved on this character: held whatever the title writes (Modmee `F5ModelControls::manual`).
    manual: Vec<u32>,
    diff_logged: bool,
    ready_logged: bool,
    refused_logged: bool,
    /// When a size below the floor may show on the preview copy (`size_guard`).
    small: bp::SmallGate,
}

static ST: Mutex<Option<St>> = Mutex::new(None);

pub fn note(what: &str, detail: &str) {
    crate::probe_live::emit_ext(&format!("body_{what}"), &[("detail", detail.to_string())]);
}

pub fn note_with(what: &str, detail: impl FnOnce() -> String) {
    crate::probe_live::emit_lazy("body_", what, detail);
}

fn site_ok(base: usize, s: &Site) -> bool {
    let mut b = [0u8; 16];
    crate::mem::bytes(base + s.rva, &mut b) && b == s.bytes
}

fn rd(a: usize) -> Option<usize> {
    if a < 0x10000 {
        return None;
    }
    crate::mem::u64(a).map(|v| v as usize).filter(|v| *v >= 0x10000)
}

fn rd_f32(a: usize) -> Option<f32> {
    crate::mem::u32(a).map(f32::from_bits)
}

// ------------------------------------------------------------------------------------------ the store chain (spec 1.3)

fn slot_of(o: usize, t: usize) -> Option<usize> {
    for k in 0..6 {
        let s = crate::mem::u8(o + 0x18 + t * 6 + k)? as usize;
        if s != 0x1E {
            return rd(o + 0xA0 + s * 8);
        }
    }
    None
}

/// The shape store of a ped (CPed*), `None` when any link is missing.
fn store_of(base: usize, ped: usize) -> Option<usize> {
    let eid = crate::mem::u32(ped + PED_ENT)?;
    let f: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(base + S_ENTITY_FROM_ID.rva) };
    // SAFETY: the game's entity lookup (bytes checked), one u32 argument; guarded.
    let ent = crate::guard::guarded(|| f(eid)).ok().filter(|e| *e >= 0x10000)?;
    let t3 = crate::mem::u8(base + RVA_TYPE3)? as usize;
    let t1 = crate::mem::u8(base + RVA_TYPE1)? as usize;
    let t2 = crate::mem::u8(base + RVA_TYPE2)? as usize;
    let x = slot_of(ent, t3)?;
    let obj = rd(x + 8)?;
    let a = slot_of(obj, t1)?;
    let c = rd(a + 0x18)?;
    let i = crate::mem::u8(c + 0xC0 + t2)? as usize;
    if i >= 22 {
        return None; // 0xFF = none
    }
    rd(c + 0x10 + i * 8)
}

/// Adds the controls `base` does not have yet: a piece can bring its controls long after the body stood (Kerosene
/// `readBase`). The ones we wrote are never read as the character's own.
fn add_own(base: &mut Vec<(u32, f32)>, seen: impl Iterator<Item = (u32, f32)>, wrote: &[u32]) {
    for (id, v) in seen {
        if !wrote.contains(&id) && !base.iter().any(|(i, _)| *i == id) {
            base.push((id, v));
        }
    }
}

/// The offered body DOFs of a store: `(id, slot)`, written into `out` (reusing its allocation) with a stack chunk buffer.
/// Read on every pass (Modmee `dofs_of`): the title moves the slots when other pieces are worn.
fn scan_slots_into(store: usize, out: &mut Vec<(u32, u16)>) -> bool {
    let Some(list) = rd(store + 0x20) else { return false };
    let Some(n) = crate::mem::u32(store + 0x50).filter(|n| (1..=MAX_DOFS).contains(n)) else { return false };
    let n = n as usize;
    out.clear();
    let mut buf = [0u8; 12 * 256];
    let mut k = 0;
    while k < n {
        let c = (n - k).min(256);
        if !crate::mem::bytes(list + k * 12, &mut buf[..c * 12]) {
            return false;
        }
        for e in buf[..c * 12].chunks_exact(12) {
            let id = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
            let ty = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
            let slot = u16::from_le_bytes([e[10], e[11]]);
            if ty == bp::DOF_BODY && bp::offered(id) {
                out.push((id, slot));
            }
        }
        k += c;
    }
    !out.is_empty()
}

fn scan_slots(store: usize) -> Option<Vec<(u32, u16)>> {
    let mut out = Vec::new();
    scan_slots_into(store, &mut out).then_some(out)
}

fn read_dof(store: usize, slot: u16) -> Option<f32> {
    let frame = rd(store + 0x68)?;
    rd_f32(frame + slot as usize * 4).filter(|v| v.is_finite())
}

fn set_param(base: usize, store: usize, id: u32, v: f32) -> bool {
    // the write side of the fixed rules: never a forbidden id, never outside the clamp
    if !bp::offered(id) {
        return false;
    }
    let Some(v) = bp::clamp_ctl(v) else { return false };
    let f: extern "win64" fn(usize, u32, f32) = unsafe { std::mem::transmute(base + S_SET_FLOAT_PARAM.rva) };
    // SAFETY: the game's SetFloatParam (bytes checked) on the store the chain gave, an offered id and a clamped value; guarded.
    crate::guard::guarded(|| f(store, id, v)).is_ok()
}

// ------------------------------------------------------------------------------------------ size (spec 4)

/// The four matrices that hold a ped's size: the ped's own, two behind +0x28, one behind +0x38 (stack-allocated).
fn size_matrices(ped: usize) -> [Option<usize>; 4] {
    let mut out = [Some(ped + 0x40), None, None, None];
    if let Some(o) = rd(ped + 0x28) {
        out[1] = Some(o + 0x160);
        out[2] = Some(o + 0x1E0);
    }
    if let Some(o) = rd(ped + 0x38) {
        out[3] = Some(o + 0x50);
    }
    out
}

fn read_matrix(a: usize) -> Option<[f32; 16]> {
    let mut b = [0u8; 64];
    crate::mem::bytes(a, &mut b).then(|| std::array::from_fn(|i| f32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])))
}

/// The character's own size from the ped's own matrix.
fn read_own_size(ped: usize) -> Option<f32> {
    let m = read_matrix(ped + 0x40)?;
    if (m[7] - m[11]).abs() > 1e-5 {
        return None;
    }
    bp::own_size_from_w(m[7])
}

#[derive(Default)]
struct SizeUpdate {
    changed: bool,
    complete: bool,
}

fn write_size(ped: usize, size: f32) -> SizeUpdate {
    let want = bp::size_to_w(size);
    let Some(me) = read_matrix(ped + 0x40) else { return SizeUpdate::default() };
    let mut update = SizeUpdate { changed: false, complete: true };
    for a in size_matrices(ped).into_iter().flatten() {
        let Some(m) = read_matrix(a) else {
            update.complete = false;
            continue;
        };
        match bp::matrix_verdict(&m, &me, want) {
            bp::MatrixVerdict::Equal => continue,
            bp::MatrixVerdict::NotHers => {
                update.complete &= a != ped + 0x40;
                continue;
            }
            bp::MatrixVerdict::Write => {}
        }
        // SAFETY: two floats inside a 64-byte matrix just read from this address; guarded.
        let ok = crate::guard::guarded(|| unsafe {
            std::ptr::write_unaligned((a + 0x1C) as *mut f32, want);
            std::ptr::write_unaligned((a + 0x2C) as *mut f32, want);
        })
        .is_ok();
        update.changed |= ok;
        update.complete &= ok;
    }
    update
}

/// Whether any size matrix of `ped` that can be read shows a size below `CC_MIN_SIZE`; `None`: its own matrix cannot
/// be read. Memory only, guarded.
pub(crate) fn below_floor(ped: usize) -> Option<bool> {
    let floor_w = bp::size_to_w(bp::CC_MIN_SIZE);
    let me = read_matrix(ped + 0x40)?;
    Some(size_matrices(ped).into_iter().flatten().filter_map(read_matrix).any(|m| {
        bp::matrix_verdict(&m, &me, floor_w) == bp::MatrixVerdict::Write && m[7].min(m[11]) < floor_w - bp::EPS
    }))
}

/// The smallest size `ped`'s size matrices show now, read back (`None`: not readable). Memory only, guarded.
pub(crate) fn shown_size(ped: usize) -> Option<f32> {
    if ped < 0x10000 {
        return None;
    }
    let me = read_matrix(ped + 0x40)?;
    size_matrices(ped)
        .into_iter()
        .flatten()
        .filter_map(read_matrix)
        .filter(|m| bp::matrix_verdict(m, &me, me[7]) != bp::MatrixVerdict::NotHers)
        .map(|m| m[7].min(m[11]) + 1.0)
        .reduce(f32::min)
}

/// Test suite: the size the preview copy and the played character show now (`shown_size`).
#[cfg(feature = "testkit")]
pub(crate) fn shown_sizes() -> (Option<f32>, Option<f32>) {
    let copy = crate::preview_copy::COPY_PED.load(Acquire);
    let player = rd(crate::preview_copy::base() + RVA_PLAYER_PED).unwrap_or(0);
    (shown_size(copy), shown_size(player))
}

/// A ped showing a size below `CC_MIN_SIZE` in any of its size matrices goes back to it now, read back after.
/// Ok(true): put back; Ok(false): nothing was below; Err: its own matrix could not be read, or the read-back still
/// shows a size below the floor. Any thread (`size_guard::before_dress`, the dress hook included): memory only, guarded.
pub(crate) fn floor_now(ped: usize) -> Result<bool, ()> {
    match below_floor(ped) {
        None => return Err(()),
        Some(false) => return Ok(false),
        Some(true) => {}
    }
    // the write's own result is not trusted: only the read-back decides
    let _ = write_size(ped, bp::CC_MIN_SIZE);
    match below_floor(ped) {
        Some(false) => {
            note_with("size_floored", || format!("ped={ped:#x}"));
            Ok(true)
        }
        _ => Err(()),
    }
}

// ------------------------------------------------------------------------------------------ gate

pub(crate) fn blocked(base: usize) -> bool {
    // Memoize across `body_shape`, `face_sculpt` and `hair_colour` within the same script tick (3x fewer native invokes).
    static CACHED_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static CACHED_VAL: AtomicBool = AtomicBool::new(false);
    let seq = crate::script_host::tick_seq();
    if seq != 0 && CACHED_SEQ.load(Relaxed) == seq {
        return CACHED_VAL.load(Relaxed);
    }
    let res = blocked_uncached(base);
    if seq != 0 {
        CACHED_VAL.store(res, Relaxed);
        CACHED_SEQ.store(seq, Relaxed);
    }
    res
}

fn blocked_uncached(base: usize) -> bool {
    if crate::mem::u8(base + RVA_PAUSE_BYTE) != Some(0) && crate::mem::u8(base + RVA_PAUSE_BYTE) != Some(1) {
        return true; // 2 = loading / transition, or unreadable
    }
    for h in [nat::GET_IS_LOADING_SCREEN_ACTIVE, nat::IS_SCREEN_FADED_OUT, nat::IS_SCREEN_FADING_OUT] {
        match invoke(h, &[]) {
            Some(r) if r[0] & 1 == 0 => {}
            _ => return true, // active, or the answer could not be read
        }
    }
    false
}

// ------------------------------------------------------------------------------------------ files

fn path_for(model: u64) -> Option<std::path::PathBuf> {
    crate::beside(&bp::file_name(model))
}

fn load_file(model: u64) -> bp::Loaded {
    let Some(p) = path_for(model) else { return bp::Loaded::default() };
    match std::fs::read_to_string(&p) {
        Ok(t) if t.len() < 64 * 1024 => bp::from_text(&t),
        _ => bp::Loaded::default(),
    }
}

fn save_file(model: u64, ov: &bp::Overrides, own: Option<f32>) {
    let Some(p) = path_for(model) else { return };
    let tmp = p.with_extension("tmp");
    let text = bp::to_text(ov, own);
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &p).is_ok() {
        note_with("saved", || format!("model={model:#x} sliders={} size={}", ov.ctl.len(), ov.size.map_or("own".into(), |s| format!("{s:.3}"))));
    } else {
        note_with("save_failed", || format!("model={model:#x}"));
    }
}

// ------------------------------------------------------------------------------------------ tick

fn disable(why: &str) {
    ENABLED.store(false, Relaxed);
    let mut g = shared::lock();
    g.enabled = false;
    g.ready = false;
    g.reason = why.to_string();
    drop(g);
    note("disabled", why);
}

static SAVED_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static RELOAD_PENDING: AtomicBool = AtomicBool::new(false);

/// Per-clone DOF state for same-model cutscene clones / mirrors (with animated-DOF let-go guard).
struct CloneSt {
    ped: usize,
    store: usize,
    slots: Vec<(u32, u16)>,
    hold: bp::Hold,
}

struct PlayerSt {
    ped: usize,
    model: u64,
    saved_gen: u64,
    store: usize,
    slots: Vec<(u32, u16)>,
    base: Vec<(u32, f32)>,
    ov: bp::Overrides,
    own_size: Option<f32>,
    written_ids: Vec<u32>,
    written_size: bool,
    /// Let-go rule for the played ped's saved DOFs (a DOF the game animates is not fought every tick).
    hold: bp::Hold,
    last_check_ms: u64,
    /// `PLAYER_DRESSES` at the last tick.
    dresses: u64,
    /// When to log what the body shows (`REPORT_MS`).
    report_at: Option<u64>,
    clones: Vec<CloneSt>,
    clones_at: u64,
}
static PLAYER_ST: Mutex<Option<PlayerSt>> = Mutex::new(None);
/// Per-model inherited let-go DOF ids shared across player, clones, and preview copy (`F5ModelControls`).
static MODEL_LET_GO: LazyLock<Mutex<HashMap<u64, Vec<u32>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn model_let_go_ids(model: u64) -> Vec<u32> {
    if model == 0 {
        return Vec::new();
    }
    MODEL_LET_GO.lock().unwrap_or_else(|e| e.into_inner()).get(&model).cloned().unwrap_or_default()
}

fn model_let_go_add(model: u64, id: u32) {
    if model == 0 {
        return;
    }
    let mut map = MODEL_LET_GO.lock().unwrap_or_else(|e| e.into_inner());
    let ids = map.entry(model).or_default();
    if !ids.contains(&id) {
        ids.push(id);
    }
}

fn model_let_go_clear(model: u64, id: u32) {
    if model == 0 {
        return;
    }
    let mut map = MODEL_LET_GO.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ids) = map.get_mut(&model) {
        ids.retain(|&x| x != id);
        if ids.is_empty() {
            map.remove(&model);
        }
    }
}
/// The models whose body was worn (Wear) this session: their sliders are held on the played character whatever the game
/// writes, as Modmee's `F5ModelControls::manual` (plugin.cpp:3580). A body read from the file only can be let go.
static WORN: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn worn_now(model: u64) -> bool {
    WORN.lock().unwrap_or_else(|e| e.into_inner()).contains(&model)
}

/// The game dressed the played character: it sets the body controls again then, which is no animation, so the ones let
/// go are tried again (Modmee `F5ModelControls::observe`).
static PLAYER_DRESSES: AtomicU64 = AtomicU64::new(0);

/// Any thread: the game is about to dress the played character.
pub(crate) fn player_dressed() {
    PLAYER_DRESSES.fetch_add(1, Relaxed);
}

/// What to do with a chosen control. `worn`: the user set it this session.
fn held_decision(hold: &mut bp::Hold, worn: bool, id: u32, cur: f32, want: f32, now: u64) -> bp::Decision {
    if worn {
        hold.reset(id);
        return if (cur - want).abs() <= bp::EPS { bp::Decision::InSync } else { bp::Decision::Write };
    }
    hold.decide_mode(id, cur, want, now, true, false)
}

/// The read-back after a body was put on the played character is logged this long after.
const REPORT_MS: u64 = 1_500;
/// Faster post-fade settle for `apply_saved_to_player` (ms) so body shape restores promptly after cutscene fades.
const PLAYER_SETTLE_MS: u64 = 250;

/// Applies confirmed (saved-via-Wear) body morphs to the real played character ped and same-model cutscene clones.
fn apply_saved_to_player(base: usize, player: usize, copy: usize, open: bool, now: u64) {
    if !open || player < 0x10000 {
        crate::hair_hit::set_player(0, None);
        return;
    }
    let Ok(mut g) = PLAYER_ST.try_lock() else { return };
    let Some(model) = model_of(player) else { return };
    let saved_gen = SAVED_GEN.load(Relaxed);
    let need_check = g.as_ref().is_none_or(|p| {
        p.ped != player
            || p.model != model
            || p.saved_gen != saved_gen
            || (now.saturating_sub(p.last_check_ms) >= 1000
                || p.slots.first().is_none_or(|&(_, sl)| read_dof(p.store, sl).is_none()))
    });
    if need_check {
        let Some(store) = store_of(base, player) else { return };
        let reload = g.as_ref().is_none_or(|p| p.ped != player || p.model != model || p.saved_gen != saved_gen || p.store != store);
        if reload {
            let Some(slots) = scan_slots(store) else { return };
            // The story characters share one ped (Modmee plugin.cpp:3675-3697): on a model change on the same ped, what we
            // wrote for the old character and the game left as we wrote it goes back to that character's base first, so
            // it is not read as the new character's own value below.
            if let Some(old) = g.as_mut().filter(|p| p.ped == player && p.model != model && !(p.written_ids.is_empty() && !p.written_size)) {
                let mut back = 0;
                for &id in &old.written_ids {
                    let (Some(&(_, bv)), Some(wrote), Some(slot)) = (
                        old.base.iter().find(|&&(i, _)| i == id),
                        old.ov.get(id),
                        slots.iter().find(|(i, _)| *i == id).map(|(_, s)| *s),
                    ) else {
                        continue;
                    };
                    let Some(cur) = read_dof(store, slot) else { continue };
                    if left_as_written(cur, wrote) && set_param(base, store, id, bv) {
                        back += 1;
                    }
                }
                if old.written_size {
                    if let Some(own) = old.own_size {
                        if !crate::vise_link::cutscene_playing() {
                            let _ = write_size(player, own);
                        }
                    }
                }
                note_with("model_changed_on_ped", || format!("ped={player:#x} old={:#x} new={model:#x} put_back={back}", old.model));
                old.written_ids.clear();
                old.written_size = false;
            }
            let loaded = load_file(model);
            let same_ped = g.as_ref().is_some_and(|p| p.ped == player && p.model == model && p.store == store);
            let prev_base = if same_ped { g.as_ref().map(|p| p.base.clone()) } else { None };
            let prev_written = if same_ped { g.as_ref().map(|p| p.written_ids.clone()).unwrap_or_default() } else { Vec::new() };
            let prev_wsize = if same_ped { g.as_ref().is_some_and(|p| p.written_size) } else { false };
            let own_size = loaded.own.or_else(|| g.as_ref().filter(|_| same_ped).and_then(|p| p.own_size)).or_else(|| read_own_size(player));
            let base_dofs = prev_base.unwrap_or_else(|| {
                slots.iter().filter_map(|&(id, s)| read_dof(store, s).map(|v| (id, v))).collect()
            });
            let mut hold = bp::Hold::new();
            hold.seed_let_go(&model_let_go_ids(model));
            let new_choice = g.as_ref().is_none_or(|p| p.model != model || p.saved_gen != saved_gen);
            // control went to another ped: what we changed on each stays known with its own value
            let (mut base_dofs, mut prev_written) = (base_dofs, prev_written);
            if let Some(old) = g.as_ref().filter(|p| p.ped != player) {
                let own = old.base.iter().filter(|(id, _)| old.written_ids.contains(id)).copied().collect();
                other_left(old.ped, old.model, own);
            }
            adopt_own(&mut base_dofs, &mut prev_written, &other_taken(player, model));
            *g = Some(PlayerSt {
                ped: player,
                model,
                saved_gen,
                store,
                slots,
                base: base_dofs,
                ov: loaded.ov,
                own_size,
                written_ids: prev_written,
                written_size: prev_wsize,
                hold,
                last_check_ms: now,
                dresses: PLAYER_DRESSES.load(Relaxed),
                report_at: new_choice.then_some(now + REPORT_MS),
                clones: Vec::new(),
                clones_at: 0,
            });
        } else if let Some(p) = g.as_mut() {
            p.last_check_ms = now;
        }
    }
    let Some(p) = g.as_mut() else {
        crate::hair_hit::set_player(0, None);
        return;
    };
    let in_cutscene = crate::vise_link::cutscene_playing();
    // Restore any previously written DOFs/size that were cleared by Reset all + Wear.
    if p.ov.size.is_none() && p.written_size && !in_cutscene {
        if let Some(own) = p.own_size {
            p.written_size = !write_size(player, own).complete;
        }
    }
    // never below the floor on the played ped: its outfit also changes where no guard runs first (size_guard)
    let want_size = p.ov.size.and_then(|v| bp::clamp_size(v, p.own_size)).map(|v| bp::safe_size(v, false));
    // hair collision follows the size we wrote whenever it differs from the character's own size (port of Modmee 0.41.1 hairhit.inc)
    crate::hair_hit::set_player(player, want_size.filter(|s| p.written_size && p.own_size.is_none_or(|o| (*s - o).abs() > 0.002)));
    if !p.written_ids.is_empty() {
        let mut restored = Vec::new();
        for &id in &p.written_ids {
            if p.ov.get(id).is_none() {
                if let Some(&(_, bv)) = p.base.iter().find(|&&(i, _)| i == id) {
                    if set_param(base, p.store, id, bv) {
                        restored.push(id);
                    }
                }
            }
        }
        if !restored.is_empty() {
            p.written_ids.retain(|id| !restored.contains(id));
        }
    }
    if p.ov.ctl.is_empty() && p.ov.size.is_none() {
        p.clones.clear();
        return;
    }
    if !in_cutscene {
        if let Some(sz) = want_size {
            p.written_size |= write_size(player, sz).changed;
        }
    }
    let dresses = PLAYER_DRESSES.load(Relaxed);
    if p.dresses != dresses {
        p.dresses = dresses;
        for &(id, _) in &p.ov.ctl {
            p.hold.reset(id);
            model_let_go_clear(p.model, id);
        }
    }
    if !scan_slots_into(p.store, &mut p.slots) {
        return;
    }
    add_own(&mut p.base, p.slots.iter().filter_map(|&(id, s)| read_dof(p.store, s).map(|v| (id, v))), &p.written_ids);
    let worn = worn_now(p.model);
    if p.report_at.is_some_and(|t| now >= t) {
        p.report_at = None;
        let shown = p.ov.ctl.iter().filter(|(id, want)| {
            let slot = p.slots.iter().find(|(i, _)| i == id).map(|(_, s)| *s);
            slot.and_then(|s| read_dof(p.store, s)).is_some_and(|cur| (cur - want).abs() <= bp::EPS)
        });
        let size = want_size.map_or("own".to_string(), |s| format!("{s:.3}"));
        crate::log(&format!("body: model {:#x}: {} of {} sliders show on the played character, size {size}, worn now {worn}", p.model, shown.count(), p.ov.ctl.len()));
    }
    for &(id, want) in &p.ov.ctl {
        let Some(slot) = p.slots.iter().find(|(i, _)| *i == id).map(|(_, s)| *s) else { continue };
        let Some(cur) = read_dof(p.store, slot) else { continue };
        // Modmee plugin.cpp:3763-3816 method: let go of a control the game keeps rewriting, do not fight it every tick.
        match held_decision(&mut p.hold, worn, id, cur, want, now) {
            bp::Decision::Write => {
                if set_param(base, p.store, id, want) && !p.written_ids.contains(&id) {
                    p.written_ids.push(id);
                }
            }
            bp::Decision::LetGo => {
                model_let_go_add(p.model, id);
                crate::log(&format!("body: the game keeps setting slider control {id:#010x} on the played character: left to it until the next dress"));
            }
            bp::Decision::InSync | bp::Decision::Skip => {}
        }
    }
    // Apply saved body DOFs to same-model cutscene clones / mirrors (excluding preview copy / our peds),
    // using `bp::Hold` so any cutscene-animated DOF that fights back is safely let go.
    // Never calls `write_size` on clones while a cutscene is playing.
    if !p.ov.ctl.is_empty() {
        if now >= p.clones_at {
            p.clones_at = now + if in_cutscene { 250 } else { 1000 };
            let live_twins: Vec<usize> = crate::preview_copy::peds_of_model(base, p.model)
                .into_iter()
                .filter(|&twin| twin >= 0x10000 && twin != player && twin != copy && !crate::preview_copy::is_our_ped(twin))
                .collect();
            p.clones.retain(|c| live_twins.contains(&c.ped));
            for twin in live_twins {
                if !p.clones.iter().any(|c| c.ped == twin) {
                    if let Some(cstore) = store_of(base, twin) {
                        if let Some(cslots) = scan_slots(cstore) {
                            let mut chold = bp::Hold::new();
                            chold.seed_let_go(&model_let_go_ids(p.model));
                            p.clones.push(CloneSt { ped: twin, store: cstore, slots: cslots, hold: chold });
                        }
                    }
                }
            }
        }
        for c in &mut p.clones {
            if model_of(c.ped) != Some(p.model) {
                continue;
            }
            // Reuse cached `c.store` while its first slot remains readable instead of calling `store_of` every tick.
            let need_store = c.store == 0 || c.slots.first().is_none_or(|&(_, sl)| read_dof(c.store, sl).is_none());
            if need_store {
                let Some(cstore) = store_of(base, c.ped) else { continue };
                if cstore != c.store {
                    let Some(cslots) = scan_slots(cstore) else { continue };
                    c.store = cstore;
                    c.slots = cslots;
                    c.hold.reset_all();
                    c.hold.seed_let_go(&model_let_go_ids(p.model));
                }
            }
            if !scan_slots_into(c.store, &mut c.slots) {
                continue;
            }
            for &(id, want) in &p.ov.ctl {
                let Some(slot) = c.slots.iter().find(|(i, _)| *i == id).map(|(_, s)| *s) else { continue };
                let Some(cur) = read_dof(c.store, slot) else { continue };
                match c.hold.decide_mode(id, cur, want, now, false, true) {
                    bp::Decision::Write => {
                        let _ = set_param(base, c.store, id, want);
                    }
                    // for this double only: a scene that animates it says nothing about the player's own body
                    bp::Decision::LetGo => {
                        note_with("clone_let_go", || format!("ped={:#x} id={id:#010x}", c.ped));
                    }
                    bp::Decision::InSync | bp::Decision::Skip => {}
                }
            }
        }
    }
}

/// A lead who is not played now. A dress by the title or another mod sets their body controls back, so their saved
/// body is held on them too.
struct OtherLead {
    ped: usize,
    model: u64,
    /// The controls we changed, with the value each had before.
    own: Vec<(u32, f32)>,
    hold: bp::Hold,
    dresses: u64,
    report_at: Option<u64>,
}

#[derive(Default)]
struct Others {
    peds: Vec<OtherLead>,
    /// The saved bodies, read again when `saved_gen` moves.
    files: Vec<(u64, bp::Overrides)>,
    saved_gen: u64,
    scan_at: u64,
    in_cutscene: bool,
}
static OTHERS: LazyLock<Mutex<Others>> = LazyLock::new(Mutex::default);
static OTHER_DRESSES: AtomicU64 = AtomicU64::new(0);

/// Any thread: the title is about to dress a lead who is not played.
pub(crate) fn other_lead_dressed() {
    OTHER_DRESSES.fetch_add(1, Relaxed);
}

fn other_left(ped: usize, model: u64, own: Vec<(u32, f32)>) {
    if model != cac_core::LUCIA_KEY && model != cac_core::JASON_KEY {
        return;
    }
    let mut o = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    o.peds.retain(|p| p.ped != ped);
    o.peds.push(OtherLead { ped, model, own, hold: bp::Hold::new(), dresses: OTHER_DRESSES.load(Relaxed), report_at: None });
}

fn other_taken(ped: usize, model: u64) -> Vec<(u32, f32)> {
    let mut o = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    let at = o.peds.iter().position(|p| p.ped == ped);
    at.map(|i| o.peds.swap_remove(i)).filter(|p| p.model == model).map(|p| p.own).unwrap_or_default()
}

/// `own`: values from before our first write; a value read from the ped since then may be ours.
fn adopt_own(base: &mut Vec<(u32, f32)>, written: &mut Vec<u32>, own: &[(u32, f32)]) {
    for &(id, v) in own {
        base.retain(|(i, _)| *i != id);
        base.push((id, v));
        if !written.contains(&id) {
            written.push(id);
        }
    }
}

/// Script thread: the saved body controls of the leads who are not played. The whole-body size is left alone, a dress
/// does not touch it.
fn hold_other_leads(base: usize, player: usize, open: bool, now: u64) {
    if !open || player < 0x10000 {
        return;
    }
    let Some(played) = model_of(player) else { return };
    let mut guard = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    let o = &mut *guard;
    let saved_gen = SAVED_GEN.load(Relaxed);
    if o.saved_gen != saved_gen {
        o.saved_gen = saved_gen;
        o.files = [cac_core::LUCIA_KEY, cac_core::JASON_KEY].map(|m| (m, load_file(m).ov)).into();
        for p in &mut o.peds {
            p.hold.reset_all();
        }
    }
    let in_cutscene = crate::vise_link::cutscene_playing();
    if o.in_cutscene != in_cutscene {
        o.in_cutscene = in_cutscene;
        for p in &mut o.peds {
            p.hold.reset_all();
        }
    }
    let dresses = OTHER_DRESSES.load(Relaxed);
    if now >= o.scan_at {
        o.scan_at = now + if in_cutscene { 250 } else { 1000 };
        let live: Vec<(usize, u64)> = o
            .files
            .iter()
            .filter(|(m, _)| *m != played)
            .flat_map(|(m, _)| crate::preview_copy::peds_of_model(base, *m).into_iter().map(|p| (p, *m)))
            .filter(|&(p, _)| p >= 0x10000 && p != player && !crate::preview_copy::is_our_ped(p))
            .collect();
        o.peds.retain(|p| p.ped == player || live.contains(&(p.ped, p.model)));
        for (ped, model) in live {
            if !o.peds.iter().any(|p| p.ped == ped) {
                o.peds.push(OtherLead { ped, model, own: Vec::new(), hold: bp::Hold::new(), dresses, report_at: None });
            }
        }
    }
    for p in &mut o.peds {
        if p.ped == player || p.model == played || model_of(p.ped) != Some(p.model) {
            continue;
        }
        let Some((_, ov)) = o.files.iter().find(|(m, _)| *m == p.model) else { continue };
        if ov.ctl.is_empty() && p.own.is_empty() {
            continue;
        }
        if p.dresses != dresses {
            p.dresses = dresses;
            p.hold.reset_all();
            p.report_at = Some(now + REPORT_MS);
        }
        // read on every pass: a dress can give the ped another store
        let Some(store) = store_of(base, p.ped) else { continue };
        let Some(slots) = scan_slots(store) else { continue };
        let value = |id: u32| slots.iter().find(|(i, _)| *i == id).and_then(|&(_, s)| read_dof(store, s));
        if p.report_at.is_some_and(|t| now >= t) {
            p.report_at = None;
            let shown = ov.ctl.iter().filter(|&&(id, want)| value(id).is_some_and(|cur| (cur - want).abs() <= bp::EPS)).count();
            crate::log(&format!("body: model {:#x}: {shown} of {} sliders show on the other lead after a dress", p.model, ov.ctl.len()));
        }
        // sliders taken back by a Wear since
        p.own.retain(|&(id, v)| ov.get(id).is_some() || value(id).is_none() || !set_param(base, store, id, v));
        let worn = worn_now(p.model);
        for &(id, want) in &ov.ctl {
            let Some(cur) = value(id) else { continue };
            let decision = if in_cutscene {
                p.hold.decide_mode(id, cur, want, now, false, true)
            } else {
                held_decision(&mut p.hold, worn, id, cur, want, now)
            };
            match decision {
                bp::Decision::Write => {
                    if set_param(base, store, id, want) && !p.own.iter().any(|(i, _)| *i == id) {
                        p.own.push((id, cur));
                    }
                }
                bp::Decision::LetGo => note_with("other_let_go", || format!("ped={:#x} id={id:#010x}", p.ped)),
                bp::Decision::InSync | bp::Decision::Skip => {}
            }
        }
    }
}

/// The own values of the controls we changed on the played character, when they are `model`.
fn player_own_of_written(model: u64) -> Vec<(u32, f32)> {
    let Ok(g) = PLAYER_ST.try_lock() else { return Vec::new() };
    let Some(p) = g.as_ref().filter(|p| p.model == model) else { return Vec::new() };
    p.base.iter().filter(|(id, _)| p.written_ids.contains(id)).copied().collect()
}

/// The played character's own size, as the title made them.
pub(crate) fn player_own_size() -> Option<f32> {
    PLAYER_ST.try_lock().ok()?.as_ref()?.own_size
}

/// Effective whole-body size currently applied to the played character, or `None` when none is written.
pub(crate) fn player_applied_size() -> Option<f32> {
    let g = PLAYER_ST.try_lock().ok()?;
    let p = g.as_ref()?;
    if !p.written_size {
        return None;
    }
    p.ov.size
        .and_then(|v| bp::clamp_size(v, p.own_size))
        .map(|v| bp::safe_size(v, false))
}

/// Live chest/breast morph sliders from the current character's body-shape overrides (for fursuit chest morphing).
/// Effective body morph (native game DOFs + Villain Wear slider overrides) for female fursuit mesh/strand refit.
/// Reads live studio state (`shared::lock()`) when available, falling back to the real player's loaded body file.
pub fn chest_morph() -> crate::mesh_patch_logic::ChestMorph {
    fn build(get: impl Fn(u32) -> f32) -> crate::mesh_patch_logic::ChestMorph {
        crate::mesh_patch_logic::ChestMorph {
            size: get(0x377b_0101) - get(0x48f9_0678),
            fat: get(0xfbc1_8785) - get(0x4716_4eb7),
            muscle: get(0xf8ca_1901),
            height: (get(0xf9bc_636e) - get(0x12b6_dd5f)) + (get(0xa064_c82b) - get(0x9b89_a2b0)) * 0.5,
            spacing: get(0xb3e7_142f) - get(0x36c8_00c8),
            round: get(0x8a7d_0c78) - get(0xb2ef_cb7f),
            cleavage: get(0xf9dc_7b4c) - get(0xc771_7edf),
            belly: (get(0xefc8_58c0) - get(0x74a5_940e)) + get(0xa1ae_de2a) * 0.6,
            butt: get(0x5a50_2ae2) + (get(0xb65f_7951) - get(0x1d70_bfc2)) * 0.7 + get(0x2267_feeb) * 0.4,
            hips: get(0x6c83_d62b) + (get(0x0978_bf99) - get(0x596b_89f1)) * 0.7,
        }
    }
    if crate::preview_copy::WANT.load(Relaxed) {
        let g = shared::lock();
        if !g.ov.ctl.is_empty() || !g.base.is_empty() {
            return build(|id| {
                g.ov.get(id)
                    .or_else(|| g.base.iter().find(|&&(k, _)| k == id).map(|&(_, v)| v))
                    .unwrap_or(0.0)
            });
        }
    }
    if let Ok(pg) = PLAYER_ST.try_lock() {
        if let Some(p) = pg.as_ref() {
            return build(|id| p.ov.get(id).unwrap_or(0.0));
        }
    }
    crate::mesh_patch_logic::ChestMorph::default()
}

/// The game left a DOF as we wrote it (so putting the old value back cannot undo something the game set itself).
fn left_as_written(cur: f32, wrote: f32) -> bool {
    (cur - wrote).abs() <= 1e-4
}

/// True for a woman's model, `None` when its body is not known.
pub(crate) fn sex_of(model: u64) -> Option<bool> {
    match crate::overlay::body_of_key(model) {
        Some(cac_core::Gender::Female) => Some(true),
        Some(cac_core::Gender::Male) => Some(false),
        _ => None,
    }
}

/// The ped's model key, `None` for a ped that does not look like one.
fn model_of(ped: usize) -> Option<u64> {
    let rec = rd(ped + PED_RECORD)?;
    crate::mem::u64(rec + REC_MODEL_KEY).filter(|k| *k != 0)
}

/// On the game's script thread, through VISE, every script tick.
pub fn tick() {
    if !ENABLED.load(Relaxed) {
        return;
    }
    let Ok(mut guard) = ST.try_lock() else { return };
    let st = guard.get_or_insert_with(|| St {
        checked: false,
        sites_ok: false,
        gate: bp::Gate::new(),
        player_gate: bp::Gate::with_settle(PLAYER_SETTLE_MS),
        hold: bp::Hold::new(),
        ped: 0,
        model: 0,
        store: 0,
        slots: Vec::new(),
        written: Written::default(),
        bases: HashMap::new(),
        own: HashMap::new(),
        last_rev: 0,
        cached_ov_rev: u64::MAX,
        cached_ov: bp::Overrides::default(),
        ids_buf: Vec::new(),
        last_let_go: Vec::new(),
        last_size_held: None,
        dirty_at: None,
        let_go_logged: Vec::new(),
        manual: Vec::new(),
        diff_logged: false,
        ready_logged: false,
        refused_logged: false,
        small: bp::SmallGate::default(),
    });
    // Experimental sliders switched: the played character's file is read again under the new limits
    if crate::size_guard::sync_setting() {
        SAVED_GEN.fetch_add(1, Relaxed);
    }
    if RELOAD_PENDING.swap(false, Relaxed) {
        st.dirty_at = None;
        st.model = 0;
        st.ped = 0;
    }
    let base = crate::preview_copy::base();
    if base == 0 {
        return;
    }
    if !st.checked {
        st.checked = true;
        st.sites_ok = site_ok(base, &S_ENTITY_FROM_ID) && site_ok(base, &S_SET_FLOAT_PARAM);
        let types_ok = [RVA_TYPE3, RVA_TYPE1, RVA_TYPE2].iter().all(|r| crate::mem::u8(base + r).is_some());
        if !st.sites_ok || !types_ok {
            disable(if st.sites_ok { "type index data not readable" } else { "game routines are not what this build expects (byte check failed)" });
            return;
        }
        let mut g = shared::lock();
        g.enabled = true;
        g.reason.clear();
        drop(g);
        note("enabled", "sites checked");
    }
    let now = crate::preview_copy::now_ms();
    // nothing is written (and nothing is readable as "ours") while the game loads or fades
    let is_blocked = blocked(base);
    let open = st.gate.update(is_blocked, now);
    WORLD_OPEN.store(open, Relaxed);
    let player_open = st.player_gate.update(is_blocked, now);
    let copy = crate::preview_copy::COPY_PED.load(Acquire);
    let player = rd(base + RVA_PLAYER_PED).unwrap_or(0);
    apply_saved_to_player(base, player, copy, player_open, now);
    hold_other_leads(base, player, player_open, now);
    let target = match bp::target(copy, player) {
        Ok(t) => t,
        Err(why) => {
            // no preview copy: drop everything tied to the old ped, write nothing, say so once (a copy still showing
            // a small size stays watched until it reads back at the floor)
            crate::size_guard::unwatch_when_floored();
            if st.ped != 0 {
                flush(st);
                st.ped = 0;
                st.store = 0;
                st.slots.clear();
                st.hold.reset_all();
                st.let_go_logged.clear();
                TARGET.store(0, Relaxed);
            }
            if !st.refused_logged {
                st.refused_logged = true;
                note_with("refused", || format!("why={why}"));
                shared::lock().reason = "Waiting for the preview character. Body sliders only change the preview.".to_string();
            }
            publish_not_ready(st);
            return;
        }
    };
    st.refused_logged = false;
    if !open {
        publish_not_ready(st);
        return;
    }
    let Some(model) = model_of(target) else {
        publish_not_ready(st);
        return;
    };
    // a different ped or model: forget the per-ped state; the choices follow the model, not the ped
    let Some(handle) = crate::preview_copy::active_copy(target) else {
        publish_not_ready(st);
        return;
    };
    let owner = (handle, model);
    if target != st.ped || model != st.model || st.written.owner != owner {
        if st.model != 0 && model != st.model {
            flush(st);
        }
        st.ped = target;
        st.store = 0;
        st.slots.clear();
        if st.written.owner != owner {
            st.written = Written { owner, ..Written::default() };
        }
        st.hold.reset_all();
        st.hold.seed_let_go(&model_let_go_ids(model));
        st.let_go_logged.clear();
        st.small.reset();
        TARGET.store(target, Relaxed);
        if model != st.model {
            st.model = model;
            st.manual.clear();
            let l = load_file(model);
            if let Some(o) = l.own {
                st.own.entry(model).or_insert(o);
            }
            let mut g = shared::lock();
            g.ov = l.ov;
            g.moved.clear();
            g.rev += 1;
            g.loaded_rev = g.rev;
            st.last_rev = g.rev;
            drop(g);
            note_with("character", || format!("model={model:#x} refused_lines={}", l.refused));
        }
        note_with("target", || format!("ped={target:#x} copy=true"));
    }
    // the shape store and its body DOF slots
    let Some(store) = store_of(base, target) else {
        publish_not_ready(st);
        return;
    };
    let prev_slots_len = st.slots.len();
    if !scan_slots_into(store, &mut st.slots) {
        publish_not_ready(st);
        return;
    }
    if store != st.store || st.slots.len() != prev_slots_len {
        note_with("store", || format!("ped={target:#x} store={store:#x} body_dofs={}", st.slots.len()));
    }
    st.store = store;
    // the character's own values, read on the copy; a control we changed on the played character may have come over with
    // the copy, so its own value is the one read there before our first write
    let slot_vals = |slots: &[(u32, u16)], ped_store: usize| -> Vec<(u32, f32)> { slots.iter().filter_map(|(id, s)| read_dof(ped_store, *s).map(|v| (*id, v))).collect() };
    let known = st.bases.get(&model).map_or(0, Vec::len);
    if known == 0 || st.slots.iter().any(|(id, _)| !st.bases[&model].iter().any(|(i, _)| i == id)) {
        let seen = slot_vals(&st.slots, store);
        let base_now = st.bases.entry(model).or_default();
        add_own(base_now, player_own_of_written(model).into_iter(), &st.written.ids);
        add_own(base_now, seen.into_iter(), &st.written.ids);
        // a new person's controls can arrive a moment after their pieces (Modmee other_look.inc): read again next tick
        if base_now.is_empty() {
            publish_not_ready(st);
            return;
        }
        if base_now.len() != known {
            note_with("base", || format!("model={model:#x} dofs={} from_copy={}", base_now.len(), target == copy));
        }
    }
    if !st.diff_logged && target == copy && player != 0 {
        // does the copy carry the played character's shape? (verify live)
        if let Some(ps) = store_of(base, player) {
            let pv = scan_slots(ps).map(|s| slot_vals(&s, ps)).unwrap_or_default();
            let cv = &st.bases[&model];
            let diff = pv.iter().filter(|(i, v)| cv.iter().any(|(j, w)| j == i && (w - v).abs() > 1e-4)).count();
            st.diff_logged = true;
            note_with("copy_vs_player", || format!("dofs={} differ={diff}", pv.len()));
        }
    }
    if !st.own.contains_key(&model) && !st.written.size {
        if let Some(o) = read_own_size(target) {
            st.own.insert(model, o);
            note_with("own_size", || format!("model={model:#x} size={o:.4}"));
        }
    }
    let own = st.own.get(&model).copied();
    let base_len = st.bases.get(&model).map_or(0, Vec::len);

    // the choices (UI side) and what moved since the last tick
    let (moved, rev) = {
        let mut g = shared::lock();
        g.enabled = true;
        let model_changed = g.model != model;
        if model_changed {
            g.female = sex_of(model);
            g.model = model;
        }
        if model_changed || g.base.len() != base_len {
            if let Some(bv) = st.bases.get(&model) {
                g.base = bv.clone();
            } else {
                g.base.clear();
            }
        }
        g.own_size = own;
        // for the body presets: whoever stands here can be taken from the Character tab from now on
        match g.bodies.iter_mut().find(|b| b.model == model) {
            Some(b) => {
                b.size = b.size.or(own);
                if b.base.len() != base_len {
                    if let Some(bv) = st.bases.get(&model) {
                        b.base = bv.clone();
                    }
                }
            }
            None => {
                let female = g.female;
                let bv = st.bases.get(&model).cloned().unwrap_or_default();
                g.bodies.push(shared::Body { model, female, base: bv, size: own });
            }
        }
        g.ready = true;
        if !g.reason.is_empty() {
            g.reason.clear();
        }
        if model_changed {
            g.let_go.clear();
            st.last_let_go.clear();
        }
        let moved = std::mem::take(&mut g.moved);
        if g.rev != st.cached_ov_rev || model_changed {
            st.cached_ov = g.ov.clone();
            st.cached_ov_rev = g.rev;
        }
        (moved, g.rev)
    };
    if !st.ready_logged {
        st.ready_logged = true;
        note_with("ready", || format!("ped={target:#x} model={model:#x}"));
    }
    for id in &moved {
        st.hold.reset(*id);
        model_let_go_clear(model, *id);
        st.let_go_logged.retain(|i| i != id);
        if !st.manual.contains(id) {
            st.manual.push(*id);
        }
    }
    let worn = worn_now(model);
    if rev != st.last_rev {
        st.last_rev = rev;
        st.dirty_at = Some(now);
    }
    // saved only by Wear (`wear_save`, owner 12-12); Just exit leaves the file and the next open loads it again

    // DOFs: wanted = our choice; any DOF we wrote to this ped whose choice is gone (including on a
    // reused parked preview copy after Reset or Just exit) is restored once to basev and released.
    st.ids_buf.clear();
    for &(i, _) in &st.cached_ov.ctl {
        st.ids_buf.push(i);
    }
    for &i in &st.written.ids {
        if !st.ids_buf.contains(&i) {
            st.ids_buf.push(i);
        }
    }
    for idx in 0..st.ids_buf.len() {
        let id = st.ids_buf[idx];
        let Some(slot) = st.slots.iter().find(|(i, _)| *i == id).map(|(_, s)| *s) else { continue };
        let chosen = st.cached_ov.get(id);
        let Some(&(_, original)) = st.bases.get(&model).and_then(|bv| bv.iter().find(|(i, _)| *i == id)) else { continue };
        let want = chosen.unwrap_or(original);
        let Some(cur) = read_dof(store, slot) else { continue };
        let changed = (cur - want).abs() > bp::EPS;
        if chosen.is_some() {
            // Modmee plugin.cpp:3763-3816 method: a control the game animates is let go after too many rewrites
            // instead of being fought every tick (the same `bp::Hold` the clone loop uses), unless the user set it.
            match held_decision(&mut st.hold, worn || st.manual.contains(&id), id, cur, want, now) {
                bp::Decision::Write => {}
                bp::Decision::LetGo => {
                    model_let_go_add(model, id);
                    if !st.let_go_logged.contains(&id) {
                        st.let_go_logged.push(id);
                        note_with("let_go", || format!("ped={target:#x} id={id:#010x}"));
                    }
                    continue;
                }
                bp::Decision::InSync | bp::Decision::Skip => continue,
            }
        }
        if changed && !set_param(base, store, id, want) {
            continue;
        }
        if chosen.is_none() {
            st.written.ids.retain(|i| *i != id);
            st.hold.reset(id);
        } else if changed && !st.written.ids.contains(&id) {
            st.written.ids.push(id);
        }
    }
    // below the floor only on a lead's copy, while it reads back dressed (`copy_size`, size_guard)
    let clamped = st.cached_ov.size.and_then(|v| bp::clamp_size(v, own));
    let (want_size, held, put) = copy_size(&mut st.small, target, clamped, own.is_some(), || crate::size_guard::state(base, target), now);
    let let_go = st.hold.let_go_ids();
    if let_go != st.last_let_go || held != st.last_size_held {
        st.last_let_go = let_go.clone();
        st.last_size_held = held;
        let mut g = shared::lock();
        g.let_go = let_go;
        g.size_held = held;
    }
    if let Some(original) = own {
        if want_size.is_some() {
            st.written.size |= put;
        } else if st.written.size {
            st.written.size = !write_size(target, original).complete;
        }
    }
    if !clamped.is_some_and(|v| v < bp::CC_MIN_SIZE) {
        crate::size_guard::unwatch_when_floored();
    }
    #[cfg(feature = "testkit")]
    if crate::test_suite::on() {
        crate::test_suite::observe_feet(crate::cam_frame::feet_z(handle));
    }
    if target != player {
        let eff = want_size.filter(|_| st.written.size);
        // follow both scaled-up and scaled-down sizes when they differ from the character's own size
        crate::hair_hit::set_copy(target, eff.filter(|s| own.is_none_or(|o| (*s - o).abs() > 0.002)));
    }
}

/// The copy's chosen whole-body size this tick (`chosen`, clamped), written when `write`: below the floor only on a
/// lead's copy while it reads back dressed (size_guard). The copy is watched from the moment a small size is wanted,
/// before the gate decides: every dress of it from then on moves `floor_gen`, so the gate settles again, and a dress
/// after `dresses` was read gets the floor instead of the small size. `state`: the copy's live worn state
/// (`size_guard::state`), read only for a small size. Returns the size wanted, the size row's line, and whether a write
/// changed the copy.
fn copy_size(
    small: &mut bp::SmallGate,
    target: usize,
    chosen: Option<f32>,
    write: bool,
    state: impl FnOnce() -> Option<(u64, bool)>,
    now: u64,
) -> (Option<f32>, Option<&'static str>, bool) {
    let Some(v) = chosen else { return (None, None, false) };
    if v >= bp::CC_MIN_SIZE {
        small.reset();
        return (Some(v), None, write && write_size(target, v).changed);
    }
    crate::size_guard::watch(target);
    let dresses = crate::size_guard::floor_gen();
    let ok = small.update(state(), dresses, now);
    let held = if ok { crate::size_guard::PREVIEW_ONLY_TEXT } else { crate::size_guard::held_text(target) };
    let sz = bp::safe_size(v, ok);
    let changed = write
        && if sz < bp::CC_MIN_SIZE {
            crate::size_guard::write_small(dresses, |ok| write_size(target, if ok { sz } else { bp::CC_MIN_SIZE })).changed
        } else {
            write_size(target, sz).changed
        };
    (Some(sz), Some(held), changed)
}

fn publish_not_ready(st: &mut St) {
    crate::hair_hit::set_copy(0, None);
    st.ready_logged = false;
    let mut g = shared::lock();
    g.ready = false;
    g.size_held = None;
}

/// Saves the pending choice of the model in `st` (before switching to another, or on close).
/// Another character: choices not worn are dropped (owner 12-12: body changes go on only through Wear).
fn flush(st: &mut St) {
    st.dirty_at = None;
}

/// Wear confirmed: the body choices of the character in the menu are saved; the played character takes them from
/// the file. Owner 12-12: "Body/face modifications should also require a wear confirm before applying".
pub fn wear_save() {
    save_worn(None);
}

/// Wear of a person tried on goes on the lead, who keeps their own model: the body goes to the lead with it.
pub fn wear_save_on(lead: u64) {
    save_worn(Some(lead));
}

fn save_worn(on: Option<u64>) {
    let (model, own) = {
        let mut guard = ST.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else { return };
        st.dirty_at = None;
        // no character read since the menu opened: nothing chosen
        let model = if st.model == 0 { 0 } else { on.unwrap_or(st.model) };
        (model, st.own.get(&model).copied())
    };
    if model == 0 {
        return;
    }
    let ov = {
        let mut g = shared::lock();
        if g.rev == g.loaded_rev {
            return;
        }
        let ov = g.ov.clone();
        g.loaded_rev = g.rev;
        ov
    };
    // Kerosene bodyshape.cpp:312 (failsafe::beforeChange): the restore point is taken before the change goes onto the
    // played character (a point is only added when it differs from the newest).
    crate::restore_points::snapshot(crate::controls::active_lead_gender());
    save_file(model, &ov, own);
    {
        let mut worn = WORN.lock().unwrap_or_else(|e| e.into_inner());
        if !worn.contains(&model) {
            worn.push(model);
        }
    }
    MODEL_LET_GO.lock().unwrap_or_else(|e| e.into_inner()).remove(&model);
    SAVED_GEN.fetch_add(1, Relaxed);
}

/// Menu opened: the choices are read again from the file, so a Just exit leaves nothing behind.
/// Uses an atomic flag so the UI thread never blocks on `ST.lock()`.
pub fn reload_on_open() {
    RELOAD_PENDING.store(true, Relaxed);
}

/// A ped laid out in plain memory for offline tests: its own matrix at +0x40, two size matrices behind +0x28 (+0x160,
/// +0x1E0) and one behind +0x38 (+0x50), all at one size.
/// The buffers come from a static arena: mapped at start, so `crate::mem`'s snapshot always holds them (a heap buffer
/// can sit in a thread arena mapped after the snapshot), and written by the code under test through raw addresses.
#[cfg(test)]
pub(crate) struct FakePed {
    ped: usize,
}

#[cfg(test)]
impl FakePed {
    pub(crate) fn new(size: f32) -> FakePed {
        struct Arena(std::cell::UnsafeCell<[u8; 0x10000]>);
        unsafe impl Sync for Arena {}
        static ARENA: Arena = Arena(std::cell::UnsafeCell::new([0; 0x10000]));
        static USED: AtomicUsize = AtomicUsize::new(0);
        let buf = |n: usize| -> &'static mut [u8] {
            let at = USED.fetch_add(n, Relaxed);
            assert!(at + n <= 0x10000, "test arena full");
            // SAFETY: each range of the arena is handed out once
            unsafe { std::slice::from_raw_parts_mut((ARENA.0.get() as *mut u8).add(at), n) }
        };
        let (ped, a, b) = (buf(0x100), buf(0x240), buf(0x100));
        ped[0x28..0x30].copy_from_slice(&(a.as_mut_ptr() as u64).to_le_bytes());
        ped[0x38..0x40].copy_from_slice(&(b.as_mut_ptr() as u64).to_le_bytes());
        let w = bp::size_to_w(size);
        let mut m = [0f32; 16];
        for i in [0, 5, 10, 15] {
            m[i] = 1.0;
        }
        m[7] = w;
        m[11] = w;
        let bytes: Vec<u8> = m.iter().flat_map(|v| v.to_le_bytes()).collect();
        ped[0x40..0x80].copy_from_slice(&bytes);
        a[0x160..0x1A0].copy_from_slice(&bytes);
        a[0x1E0..0x220].copy_from_slice(&bytes);
        b[0x50..0x90].copy_from_slice(&bytes);
        FakePed { ped: ped.as_mut_ptr() as usize }
    }

    pub(crate) fn ptr(&self) -> usize {
        self.ped
    }

    /// The size in each of the four matrices.
    pub(crate) fn sizes(&self) -> Vec<f32> {
        size_matrices(self.ptr()).into_iter().flatten().filter_map(read_matrix).map(|m| m[7] + 1.0).collect()
    }

    /// The tick's size write.
    pub(crate) fn write(&self, size: f32) {
        let _ = write_size(self.ptr(), size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_now_puts_every_matrix_back_and_reads_it_back() {
        let small = FakePed::new(bp::EXP_MIN_SIZE);
        assert_eq!(small.sizes().len(), 4);
        assert_eq!(floor_now(small.ptr()), Ok(true));
        assert!(small.sizes().iter().all(|s| (s - bp::CC_MIN_SIZE).abs() < 1e-5), "{:?}", small.sizes());
        assert_eq!(floor_now(small.ptr()), Ok(false), "already at the floor");
        // at or above the floor nothing is touched, bigger sizes included
        for size in [0.9, bp::EXP_MAX_SIZE] {
            let p = FakePed::new(size);
            assert_eq!(floor_now(p.ptr()), Ok(false));
            assert!(p.sizes().iter().all(|s| (s - size).abs() < 1e-5));
        }
        // a ped whose matrix cannot be read cannot be put back
        assert_eq!(floor_now(0x2_0000), Err(()));
    }

    /// The copy's size over its watch's whole life: a small size shows only once the copy read back dressed and settled
    /// under the current watch with no dress since; no decision made before (another target, a dress, a close and reopen
    /// of a parked copy) carries over, and the watch ends only once the copy reads back at the floor or is deleted.
    #[test]
    fn a_small_size_never_comes_back_from_an_earlier_decision() {
        use crate::size_guard::{before_title_dress, forget, unwatch_when_floored, watch, watched};
        let _one = crate::size_guard::test_turn();
        let (floor, settle) = (bp::CC_MIN_SIZE, bp::SMALL_SETTLE_MS);
        let at = |p: &FakePed, v: f32| p.sizes().iter().all(|x| (x - v).abs() < 1e-5);
        let tick = |gate: &mut bp::SmallGate, p: &FakePed, v: f32, dressed: bool, t: u64| {
            copy_size(gate, p.ptr(), Some(v), true, || Some((7, dressed)), t).0
        };
        let mut gate = bp::SmallGate::default();
        let a = FakePed::new(1.0);
        // settling: watched from the first tick, the floor until the dressed state held for SMALL_SETTLE_MS
        let t = 1_000_000;
        assert_eq!(tick(&mut gate, &a, 0.5, true, t), Some(floor));
        assert!(watched(a.ptr()) && at(&a, floor));
        // a dress while settling: the settle starts again from it
        assert!(!before_title_dress(a.ptr()));
        assert_eq!(tick(&mut gate, &a, 0.5, true, t + settle), Some(floor));
        assert_eq!(tick(&mut gate, &a, 0.5, true, t + 2 * settle), Some(0.5));
        assert!(at(&a, 0.5));
        // a dress after the gate decided: the floor goes back first, and the next tick settles again
        assert!(!before_title_dress(a.ptr()));
        assert!(at(&a, floor));
        let t = t + 2 * settle + 1;
        assert_eq!(tick(&mut gate, &a, 0.5, true, t), Some(floor));
        assert_eq!(tick(&mut gate, &a, 0.5, true, t + settle), Some(0.5));
        // not dressed: the floor at once, small again once dressed and settled
        assert_eq!(tick(&mut gate, &a, 0.5, false, t + settle + 1), Some(floor));
        assert!(at(&a, floor));
        assert_eq!(tick(&mut gate, &a, 0.5, true, t + 2 * settle + 1), Some(0.5));
        // another target with the same gate and the same worn list: the watch moved, it settles again
        let b = FakePed::new(1.0);
        let t = t + 2 * settle + 2;
        assert_eq!(tick(&mut gate, &b, 0.5, true, t), Some(floor));
        assert!(watched(b.ptr()) && !watched(a.ptr()));
        assert_eq!(tick(&mut gate, &b, 0.5, true, t + settle), Some(0.5));
        // menu close while it shows small: still watched (its dresses still put the floor back first)
        unwatch_when_floored();
        assert!(watched(b.ptr()));
        // parked: at the floor, read back, and only then unwatched
        assert_eq!(floor_now(b.ptr()), Ok(true));
        unwatch_when_floored();
        assert!(!watched(b.ptr()));
        // the parked copy opened again (same ped, same gate, same worn list): settles again
        let t = t + 2 * settle;
        assert_eq!(tick(&mut gate, &b, 0.5, true, t), Some(floor));
        assert_eq!(tick(&mut gate, &b, 0.5, true, t + settle - 1), Some(floor));
        assert_eq!(tick(&mut gate, &b, 0.5, true, t + settle), Some(0.5));
        // a size at or above the floor: written as chosen, the watch ends once it reads back there; below again settles
        assert_eq!(copy_size(&mut gate, b.ptr(), Some(0.9), true, || Some((7, true)), t + settle + 1).0, Some(0.9));
        assert!(at(&b, 0.9));
        unwatch_when_floored();
        assert!(!watched(b.ptr()));
        assert_eq!(tick(&mut gate, &b, 0.5, true, t + settle + 2), Some(floor));
        // teardown: a deleted copy is forgotten
        forget(b.ptr());
        assert!(!watched(b.ptr()));
        // a copy that cannot be read stays watched, its dresses refused
        watch(0x2_0000);
        unwatch_when_floored();
        assert!(watched(0x2_0000) && before_title_dress(0x2_0000));
        forget(0x2_0000);
    }

    /// The game sets a slider again with moving values while it dresses the played character: a body just worn stays
    /// held, one from the file is only let go after 45 rewrites.
    #[test]
    fn a_worn_body_is_never_let_go_on_the_played_character() {
        let run = |worn: bool, n: u64| {
            let mut hold = bp::Hold::new();
            (0..n).map(|i| held_decision(&mut hold, worn, 7, 0.01 * (i % 5) as f32, 0.8, i * 40)).collect::<Vec<_>>()
        };
        assert!(run(true, 200).iter().all(|d| *d == bp::Decision::Write));
        assert!(run(false, 20).iter().all(|d| *d == bp::Decision::Write));
        assert!(run(false, 200).contains(&bp::Decision::LetGo));
    }

    #[test]
    fn late_controls_join_the_own_body_and_ours_never_do() {
        let mut own = vec![(1, 0.2)];
        add_own(&mut own, [(1, 0.9), (2, 0.4), (3, 1.5)].into_iter(), &[3]);
        assert_eq!(own, vec![(1, 0.2), (2, 0.4)]);
    }

    /// Control goes from a lead to the other and back: their own values come back with them, not the sliders' values.
    #[test]
    fn a_leads_own_body_is_kept_while_the_other_is_played() {
        other_left(0x5_0000, cac_core::LUCIA_KEY, vec![(1, 0.2)]);
        assert!(other_taken(0x6_0000, cac_core::LUCIA_KEY).is_empty());
        let (mut base, mut written) = (vec![(1, 0.8), (2, 0.4)], Vec::new());
        adopt_own(&mut base, &mut written, &other_taken(0x5_0000, cac_core::LUCIA_KEY));
        assert_eq!((base, written), (vec![(2, 0.4), (1, 0.2)], vec![1]));
        // the address now holds someone else
        other_left(0x5_0000, cac_core::LUCIA_KEY, vec![(1, 0.2)]);
        assert!(other_taken(0x5_0000, cac_core::JASON_KEY).is_empty());
    }

    #[test]
    fn left_as_written_only_when_game_kept_our_value() {
        assert!(left_as_written(0.5, 0.5));
        assert!(left_as_written(0.5, 0.50005));
        assert!(!left_as_written(0.3, 0.5));
    }
}
