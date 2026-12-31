//! Live per-part RGB material overrides (`data.rpf` map 19, `PARAM_PART_COLOUR` / `PARAM_PART_SHADE`) for the 8-part
//! ID-map fur masks (`c69879c5` Fox `060`, `f253ef95` Cat `059`) plus O(1) Swiss-table neutralization for add-on
//! map-19 targets.
//!
//! Keeps sub-material 7 (`0x12776349`, painted eyes) untouched while building a private per-ped `PresetCopy` for
//! sub-materials `0..6` and submitting it directly to the engine's `0xf00`-byte GPU material block builder
//! (`RVA_REQUEST = 0x004d_36f0`, matching `garment_rgb.rs` and Modmee 0.41.1 `garment_rgb.hpp`).
//!
//! Benefits over the legacy 64 GiB VMA RAM scan:
//! - O(1) direct walk (`ped -> +0x28 -> +0x150 -> +0x20[slot * 0x110] -> +0x08 -> +0x08`), zero background scan.
//! - Instant GPU material rebuild on colour-wheel drag without re-equipping or flashing the mask.
//! - Full NPC isolation and CoW-clone safety (`0x141211eb0` decal/wetness clones share the same `preset + 0x08` chain).
//! - External add-on `NEUTRALIZE_TARGETS` resolve directly in the global Map-19 Swiss table (`RVA 0x08D4_7538`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cac_body_pure::garment_rgb::{Parameter, PresetCopy, MAX_PARAMS, PRESET_SIZE, TABLE_SIZE};
use cac_core::mat_override::{
    shade_for, MatOverrideBook, MatSpec, PARAM_PART_COLOUR, PARAM_PART_SHADE, SPECS,
};

use crate::guard::guarded;
use crate::mem;
use crate::probe_logic::plausible;

const PARAM_ZONE_COLOUR: u32 = 0x1c85_bdf6;
/// Fox (`c69879c5`) sub-material 2 (Muzzle & Ruff, shader `0xe61acf75`) diffuse (`b=4`) and shade (`b=5`) param.
const PARAM_FOX_MUZZLE: u32 = 0xec27_67ca;

// ----------------------------------------------------------------------------------------------- 1.0.2.1 RVAs

const RVA_REQUEST: usize = 0x004d_36f0;
const RVA_PLAYER_PED: usize = 0x0ab5_6e38;
/// Global `MatRegistry*` populated by `0x1435551e0` (Map 19 Swiss table at `+0x30/+0x34/+0x38`).
const RVA_MAT_REGISTRY: usize = 0x08d4_7538;
const SWISS_GROUP_BYTES: usize = 0xb10;
const SLOT_BYTES: usize = 0xb0;
const ENTRY_BYTES: usize = 12;

/// Lock-free restore table for `DllMain DETACH` (only used by `NEUTRALIZE_TARGETS` global writes; per-ped masks never
/// mutate shared stock map-19 tables).
const MAX_RESTORE: usize = 192;
static R_LEN: AtomicUsize = AtomicUsize::new(0);
static R_ADDR: [AtomicUsize; MAX_RESTORE] = [const { AtomicUsize::new(0) }; MAX_RESTORE];
static R_ORIG: [AtomicU32; MAX_RESTORE] = [const { AtomicU32::new(0) }; MAX_RESTORE];

static FAULT: AtomicBool = AtomicBool::new(false);
static BOOK_REV: AtomicU64 = AtomicU64::new(1);
/// Bit `i` set: `SPECS[i]`'s mask (or a child/copy of it) is currently worn on the player or preview copy.
static WORN_MASK_BITS: AtomicU32 = AtomicU32::new(0);
/// Timestamp (`now_ms`) when `set_worn_items` last populated `WORN_MASK_BITS` (`0` if never / `frame_hook` off).
static WORN_MASK_AT_MS: AtomicU64 = AtomicU64::new(0);
/// Persistent copy of the active book for `tick()` and `mask_fur_rgb` / `mask_part_rgb`.
static LIVE_BOOK: Mutex<Option<MatOverrideBook>> = Mutex::new(None);
/// Optional external map-19 material neutralization targets (`(mat_key, shaders)`), empty by default.
static NEUTRALIZE_TARGETS: Mutex<Vec<(u32, [u32; 8])>> = Mutex::new(Vec::new());
static NEUTRALIZE_PENDING: AtomicBool = AtomicBool::new(false);
/// Packed `0x01RRGGBB` (0 = default) for zone-tinted Wolf/Animal head mask (`5e569f2f`) Zone 0 fur dye.
static WOLF_FUR_RGB: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
struct AppliedKey {
    ped: usize,
    slot: u32,
    item: u32,
    render: usize,
    offset: u32,
    raw_preset: usize,
    book_rev: u64,
    custom: bool,
}

#[derive(Default)]
struct State {
    applied: Vec<AppliedKey>,
    /// Private preset copies kept alive while the render slot references them (`(render, slot)`).
    presets: Vec<(usize, u32, Box<PresetCopy>)>,
    neutralized: Vec<u32>,
    last_neutralize: Option<Instant>,
    last_tick: Option<Instant>,
    last_rev: u64,
    last_wrote: String,
    abi_warned: bool,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

#[inline]
fn valid_ptr(a: usize) -> bool {
    (0x1_0000..0x7fff_ffff_f000).contains(&a) && (a & 7) == 0
}

#[inline]
fn ptr_at(a: usize) -> Option<usize> {
    let p = mem::u64(a)? as usize;
    valid_ptr(p).then_some(p)
}

#[inline]
fn offset_ok(v: u32) -> bool {
    v > 0 && (v % 0xf00) == 0 && v < 320 * 0xf00
}

fn record_restore(addr: usize, orig: [u8; 4]) {
    let n = R_LEN.load(Acquire);
    for i in 0..n.min(MAX_RESTORE) {
        if R_ADDR[i].load(Relaxed) == addr {
            return;
        }
    }
    for i in 0..n.min(MAX_RESTORE) {
        if R_ADDR[i].load(Relaxed) == 0 {
            R_ORIG[i].store(u32::from_le_bytes(orig), Relaxed);
            R_ADDR[i].store(addr, Release);
            return;
        }
    }
    let idx = R_LEN.fetch_add(1, AcqRel);
    if idx < MAX_RESTORE {
        R_ORIG[idx].store(u32::from_le_bytes(orig), Relaxed);
        R_ADDR[idx].store(addr, Release);
    }
}

fn write4(addr: usize, val: [u8; 4]) -> bool {
    mem::write_bytes(addr, &val)
}

// ----------------------------------------------------------------------------------------------- public API

/// Registers a map-19 material (`mat_key`, 8 sub-material shader IDs) whose 3 `PARAM_ZONE_COLOUR`
/// tint entries will be neutralized to `#ffffff` in live memory via the global Map-19 Swiss table.
pub fn register_neutralize_material(mat_key: u32, shaders: [u32; 8]) {
    if let Ok(mut g) = NEUTRALIZE_TARGETS.lock() {
        if !g.iter().any(|&(k, s)| k == mat_key && s == shaders) {
            g.push((mat_key, shaders));
        }
    }
    NEUTRALIZE_PENDING.store(true, Release);
    if let Ok(mut st) = STATE.lock() {
        st.last_neutralize = None;
    }
}

/// An add-on asked for materials to be hidden: what a ped's worn list says is no longer all that shows.
pub fn has_neutralize_targets() -> bool {
    NEUTRALIZE_TARGETS.lock().map_or(true, |g| !g.is_empty())
}

fn neutralize_targets_snapshot() -> Vec<(u32, [u32; 8])> {
    NEUTRALIZE_TARGETS.lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn set_wolf_fur_rgb(rgb: Option<[u8; 3]>) {
    let v = match rgb {
        Some([r, g, b]) => 0x0100_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
        None => 0,
    };
    WOLF_FUR_RGB.store(v, Relaxed);
}

/// A mask's mesh was (re)loaded: bumps revision so the next script tick re-checks worn masks.
pub fn item_reloaded(item: u32) {
    if SPECS.iter().any(|s| s.item == item) {
        BOOK_REV.fetch_add(1, AcqRel);
    }
}

/// A fur model copy was loaded: bumps revision so the next script tick re-checks worn masks.
pub fn copies_loaded() {
    BOOK_REV.fetch_add(1, AcqRel);
}

/// Reports the currently worn items (player + preview copy) so `tick()` skips ped walks when no map-19 mask is worn.
pub fn set_worn_items(items: impl IntoIterator<Item = u32>) {
    let mut bits = 0u32;
    for raw in items {
        let card = crate::add_items_logic::fur_card_of(raw);
        let parent = crate::add_items_logic::parent_of_added_child(raw);
        for (si, spec) in SPECS.iter().enumerate() {
            if si < 31 && (raw == spec.item || card == spec.item || parent == Some(spec.item)) {
                bits |= 1u32 << si;
            }
        }
    }
    WORN_MASK_AT_MS.store(crate::preview_copy::now_ms(), Release);
    let prev = WORN_MASK_BITS.swap(bits, AcqRel);
    if (bits & !prev) != 0 {
        BOOK_REV.fetch_add(1, AcqRel);
    }
}

/// Current custom Part 0 ("Main Fur") RGB override for a mask item (`c69879c5` Fox, `f253ef95` Cat, `5e569f2f` Wolf),
/// used by `hair_colour` to dye the mask's fur strands alongside the map-19 / zone-tinted shell.
pub fn mask_fur_rgb(item: u32) -> Option<[u8; 3]> {
    if item == 0x5e56_9f2f {
        let v = WOLF_FUR_RGB.load(Relaxed);
        return ((v >> 24) != 0).then(|| [(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    LIVE_BOOK.lock().ok()?.as_ref()?.get(item, 0)
}

/// A mask part's custom RGB (`None`: the part keeps its default) and its RGB with the default filled in, for the fur
/// strand zones (`strand_zones_logic::zone_rgbs`).
pub fn mask_part_rgb(item: u32, part: u8) -> Option<[u8; 3]> {
    LIVE_BOOK.lock().ok()?.as_ref()?.get(item, part)
}

pub fn mask_part_default(item: u32, part: u8) -> Option<[u8; 3]> {
    cac_core::mat_override::spec_of(item)?.parts.iter().find(|p| p.part == part).map(|p| p.default_rgb)
}

/// Re-applies the active book to `mask_texture` (e.g. when M9 worn state changes).
pub fn refresh_mask_textures() {
    let book = LIVE_BOOK.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
    crate::mask_texture::apply(|item, part| book.get(item, part));
}

/// Called from `overlay.rs` when the mat-override book loads or changes.
pub fn set_book(book: MatOverrideBook) {
    // texture zones and eye colours (parts 16..=18, 22, 23, 20): PengVIn's texture override, not map 19
    crate::mask_texture::apply(|item, part| book.get(item, part));
    if let Ok(mut lb) = LIVE_BOOK.lock() {
        *lb = Some(book);
    }
    BOOK_REV.fetch_add(1, AcqRel);
}

/// Serialises `commit` so two writers (overlay, saved looks) cannot interleave live-state updates and the file write.
static COMMIT_LOCK: Mutex<()> = Mutex::new(());

/// Single entry for a changed material-override book: updates the saved-looks live copy and live book, then
/// persists `MAT_FILE` atomically, all under one lock. Returns `false` if the file write failed (live state still updated).
pub fn commit(book: &MatOverrideBook) -> bool {
    let _g = COMMIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::saved_looks::set_live_mat_overrides(book);
    set_book(book.clone());
    let ok = crate::write_beside_atomic(cac_core::mat_override::MAT_FILE, &book.to_file_text());
    if !ok {
        crate::log(&format!("mat_override: {} not written", cac_core::mat_override::MAT_FILE));
    }
    ok
}

/// Save-load teardown: clears cached per-ped applications and neutralization state so new peds/tables re-apply cleanly.
pub fn on_save_load() {
    if let Ok(mut st) = STATE.lock() {
        st.applied.clear();
        st.presets.clear();
        st.neutralized.clear();
        st.last_neutralize = None;
        st.last_wrote.clear();
    }
    R_LEN.store(0, Release);
    if has_neutralize_targets() {
        NEUTRALIZE_PENDING.store(true, Release);
    }
    BOOK_REV.fetch_add(1, AcqRel);
    crate::log("mat_override: save_load cleared cached per-ped map-19 presets");
}

/// Mod shutdown: restores any global neutralized 4-byte colour slots.
pub fn shutdown() {
    unload();
}

/// DllMain DETACH (loader lock: no locks, no logging). Restores every written global 4-byte colour slot.
pub fn unload() {
    FAULT.store(true, Release);
    let n = R_LEN.load(Acquire).min(MAX_RESTORE);
    for i in 0..n {
        let addr = R_ADDR[i].load(Acquire);
        if addr != 0 {
            let orig = R_ORIG[i].load(Relaxed).to_le_bytes();
            let _ = write4(addr, orig);
        }
    }
}

// ----------------------------------------------------------------------------------------------- pure parameter rewrite

/// Rewrites `params` in place for `spec` according to `book`.
/// Returns how many parameter entries were modified; `None` if an expected alpha byte was not `0xff`.
fn apply_spec_to_params(spec: &MatSpec, book: &MatOverrideBook, params: &mut [Parameter]) -> Option<usize> {
    let mut changed = 0usize;
    for p in params.iter_mut() {
        let orig = p.value.to_le_bytes();
        // Fox (`c69879c5`) sub-material 2 (Muzzle & Ruff, shader 0xe61acf75): param 0xec2767ca, layer=255, part=4/5.
        if spec.item == 0xc698_79c5 && p.key == PARAM_FOX_MUZZLE && p.layer == 255 && (p.part == 4 || p.part == 5) {
            if orig[3] != 0xff {
                return None;
            }
            if let Some(rgb) = book.get(spec.item, 2) {
                let rgb = if p.part == 5 { shade_for(rgb) } else { rgb };
                let want = u32::from_le_bytes([rgb[0], rgb[1], rgb[2], orig[3]]);
                if p.value != want {
                    p.value = want;
                    changed += 1;
                }
            }
            continue;
        }
        // Cat (`f253ef95`) under-fur base tint (`PARAM_ZONE_COLOUR` 0x1c85bdf6, part=255, layer=0..=2):
        // when Main Fur (part 0) has a custom override, tint the backing with shaded Main Fur so custom-dyed Cat suits
        // never leak stock tan (#aa9d81/#796c54/#5d5d5d) or bright pale spots through the fur strands.
        if spec.item == 0xf253_ef95 && p.key == PARAM_ZONE_COLOUR && p.part == 255 && p.layer <= 2 {
            if orig[3] != 0xff {
                return None;
            }
            if let Some(rgb) = book.get(spec.item, 0) {
                let scale = match p.layer {
                    0 => 0.72f32,
                    1 => 0.52f32,
                    _ => 0.38f32,
                };
                let rgb = [
                    ((rgb[0] as f32) * scale).round().clamp(0.0, 255.0) as u8,
                    ((rgb[1] as f32) * scale).round().clamp(0.0, 255.0) as u8,
                    ((rgb[2] as f32) * scale).round().clamp(0.0, 255.0) as u8,
                ];
                let want = u32::from_le_bytes([rgb[0], rgb[1], rgb[2], orig[3]]);
                if p.value != want {
                    p.value = want;
                    changed += 1;
                }
            }
            continue;
        }
        // Fox (`c69879c5`, b=0..=1) and Cat (`f253ef95`, b=0..=6) split colour/shade across a=0..=3 layers
        // (e.g. Cat a=1 #e3a355/#e3aa55/#e39055). Overwrite all layers so no stock orange/gold layer leaks through.
        let multi_layer = (spec.item == 0xc698_79c5 && (p.part == 0 || p.part == 1) && p.layer <= 3)
            || (spec.item == 0xf253_ef95 && p.layer <= 3);
        if p.layer != 0 && !multi_layer {
            continue;
        }
        let is_shade = match p.key {
            PARAM_PART_COLOUR => false,
            PARAM_PART_SHADE => true,
            _ => continue,
        };
        if !spec.parts.iter().any(|sp| sp.part == p.part) {
            continue;
        }
        if orig[3] != 0xff {
            return None;
        }
        if let Some(rgb) = book.get(spec.item, p.part) {
            let rgb = if is_shade { shade_for(rgb) } else { rgb };
            let want = u32::from_le_bytes([rgb[0], rgb[1], rgb[2], orig[3]]);
            if p.value != want {
                p.value = want;
                changed += 1;
            }
        }
    }
    Some(changed)
}

// ----------------------------------------------------------------------------------------------- per-ped PresetCopy engine path

fn read_params(addr: usize, count: usize) -> Option<Vec<Parameter>> {
    if count == 0 || count > MAX_PARAMS {
        return None;
    }
    let mut raw = vec![0u8; count * ENTRY_BYTES];
    if !mem::bytes(addr, &mut raw) {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for chunk in raw.chunks_exact(ENTRY_BYTES) {
        out.push(Parameter {
            key: u32::from_le_bytes(chunk[0..4].try_into().unwrap()),
            value: u32::from_le_bytes(chunk[4..8].try_into().unwrap()),
            layer: chunk[8],
            part: chunk[9],
            reserved: u16::from_le_bytes([chunk[10], chunk[11]]),
        });
    }
    Some(out)
}

fn call_request(base: usize, handler: usize, slot: u32, preset_arg: usize, wear: u8, blend: u8) -> bool {
    let f: extern "win64" fn(usize, u32, usize, u32, u32) = unsafe { std::mem::transmute(base + RVA_REQUEST) };
    match guarded(|| f(handler, slot, preset_arg, wear as u32, blend as u32)) {
        Ok(()) => true,
        Err(_) => {
            FAULT.store(true, Release);
            crate::log("mat_override: FAULT inside +0x4d36f0; disabling map-19 per-ped overrides for session");
            false
        }
    }
}

fn upsert_applied(st: &mut State, key: AppliedKey) {
    st.applied.retain(|a| !(a.ped == key.ped && a.slot == key.slot && a.item == key.item));
    if st.applied.len() >= 32 {
        st.applied.remove(0);
    }
    st.applied.push(key);
}

fn apply_ped_masks(base: usize, st: &mut State, ped: usize, book: &MatOverrideBook, book_rev: u64) -> bool {
    if !valid_ptr(ped) || FAULT.load(Acquire) {
        return false;
    }
    let Some(handler) = ptr_at(ped + 0x28) else { return false };
    let Some(appearance) = ptr_at(handler + 0x150) else { return false };
    let Some(count) = mem::u32(appearance + 0x1c).filter(|&n| n <= 64) else { return false };
    if count == 0 {
        st.applied.retain(|a| a.ped != ped);
        return true;
    }
    let Some(list) = ptr_at(appearance + 0x20) else { return false };
    let Some(render) = ptr_at(handler + 0x300) else { return false };

    let mut seen: Vec<(u32, u32, usize, u32)> = Vec::new();
    for slot in 0..count {
        let rec = list + (slot as usize) * 0x110;
        let Some(item) = mem::u32(rec + 0x10) else { continue };
        if item == 0 || item == u32::MAX {
            continue;
        }
        let card = crate::add_items_logic::fur_card_of(item);
        let parent = crate::add_items_logic::parent_of_added_child(item);
        let Some(spec) = SPECS.iter().find(|s| item == s.item || card == s.item || parent == Some(s.item)) else {
            continue;
        };
        if mem::u32(handler + 0x318 + (slot as usize) * 4).unwrap_or(0) == 0 {
            continue;
        }
        let Some(offset) = mem::u32(render + (slot as usize) * 128 + 0x74).filter(|&o| offset_ok(o)) else {
            continue;
        };
        if mem::u8(rec + 0x26) != Some(1) {
            continue;
        }
        let Some(raw_preset) = ptr_at(rec + 0x08) else { continue };
        let Some(table) = ptr_at(raw_preset + 0x08) else { continue };
        let (Some(wear), Some(blend)) = (mem::u8(rec + 0x24), mem::u8(rec + 0x25)) else { continue };

        seen.push((slot, spec.item, render, offset));
        let has_custom = spec.parts.iter().any(|p| book.get(spec.item, p.part).is_some());
        let prev = st.applied.iter().find(|a| a.ped == ped && a.slot == slot && a.item == spec.item).copied();
        if let Some(a) = prev {
            if a.render == render && a.offset == offset && a.raw_preset == raw_preset && a.book_rev == book_rev {
                continue;
            }
            if !has_custom && !a.custom && a.render == render && a.offset == offset && a.raw_preset == raw_preset {
                if let Some(e) = st.applied.iter_mut().find(|e| e.ped == ped && e.slot == slot && e.item == spec.item) {
                    e.book_rev = book_rev;
                }
                continue;
            }
        } else if !has_custom {
            continue;
        }

        if !has_custom {
            // Reset: hand the title's own unmodified raw_preset back to +0x4d36f0 to restore stock colours immediately.
            if !call_request(base, handler, slot, raw_preset, wear, blend) {
                return false;
            }
            st.presets.retain(|(r, sl, _)| !(*r == render && *sl == slot));
            upsert_applied(
                st,
                AppliedKey {
                    ped,
                    slot,
                    item: spec.item,
                    render,
                    offset,
                    raw_preset,
                    book_rev,
                    custom: false,
                },
            );
            let line = format!("mat_override: restored {:08x} (slot={slot}, ped=0x{ped:x})", spec.item);
            if line != st.last_wrote {
                crate::log(&line);
                st.last_wrote = line;
            }
            continue;
        }

        let mut pbuf = [0u8; PRESET_SIZE];
        let mut tbuf = [0u8; TABLE_SIZE];
        if !mem::bytes(raw_preset, &mut pbuf) || !mem::bytes(table, &mut tbuf) {
            continue;
        }
        // Verify all 8 sub-material shader IDs at table + 0x08..0x28 (slot + 0x10..0x30).
        let shaders_ok = spec.shaders.iter().enumerate().all(|(i, &want_sh)| {
            u32::from_le_bytes(tbuf[0x08 + i * 4..0x0c + i * 4].try_into().unwrap()) == want_sh
        });
        if !shaders_ok {
            continue;
        }
        let len = u32::from_le_bytes(tbuf[0x7c..0x80].try_into().unwrap()) as usize;
        if len != spec.colour_count as usize || len > MAX_PARAMS {
            continue;
        }
        let colours_ptr = u64::from_le_bytes(tbuf[0x80..0x88].try_into().unwrap()) as usize;
        if !valid_ptr(colours_ptr) {
            continue;
        }
        let Some(mut params) = read_params(colours_ptr, len) else { continue };
        let Some(changed) = apply_spec_to_params(spec, book, &mut params) else { continue };
        if changed == 0 {
            if prev.is_some_and(|a| a.custom) {
                if !call_request(base, handler, slot, raw_preset, wear, blend) {
                    return false;
                }
                st.presets.retain(|(r, sl, _)| !(*r == render && *sl == slot));
            }
            upsert_applied(
                st,
                AppliedKey {
                    ped,
                    slot,
                    item: spec.item,
                    render,
                    offset,
                    raw_preset,
                    book_rev,
                    custom: false,
                },
            );
            continue;
        }
        let mut copy = Box::new(PresetCopy { preset: pbuf, table: tbuf, params });
        copy.rebind_pointers();
        let preset_ptr = copy.preset_ptr();
        if !call_request(base, handler, slot, preset_ptr, wear, blend) {
            return false;
        }
        upsert_applied(
            st,
            AppliedKey {
                ped,
                slot,
                item: spec.item,
                render,
                offset,
                raw_preset,
                book_rev,
                custom: true,
            },
        );
        st.presets.retain(|(r, sl, _)| !(*r == render && *sl == slot));
        if st.presets.len() >= 32 {
            st.presets.retain(|(r, _, _)| st.applied.iter().any(|a| a.render == *r));
        }
        if st.presets.len() >= 32 {
            st.presets.remove(0);
        }
        st.presets.push((render, slot, copy));
        let line = format!(
            "mat_override: applied {:08x} ({changed} params, slot={slot}, ped=0x{ped:x})",
            spec.item
        );
        if line != st.last_wrote {
            crate::log(&line);
            st.last_wrote = line;
        }
    }
    st.applied.retain(|a| {
        a.ped != ped
            || seen.iter().any(|&(slot, item, render, offset)| {
                a.slot == slot && a.item == item && a.render == render && a.offset == offset
            })
    });
    true
}

// ----------------------------------------------------------------------------------------------- O(1) Global Map-19 Swiss Table

/// Probes the global Map-19 Swiss table at `*(u64*)(base + 0x08D4_7538)` (`+0x30` groups, `+0x38` buf, stride `0xB10`)
/// for `mat_key`, returning the address of the live `0xB0`-byte slot in O(1) without scanning process memory.
fn probe_map19_swiss(base: usize, mat_key: u32) -> Option<usize> {
    let mgr = ptr_at(base + RVA_MAT_REGISTRY)?;
    let groups = mem::u32(mgr + 0x30)?;
    if groups == 0 || !groups.is_power_of_two() || groups > (1 << 20) {
        return None;
    }
    let buf = ptr_at(mgr + 0x38)?;
    let tag = (mat_key & 0x7f) as u8;
    let mask = (groups - 1) as usize;
    let mut g = ((mat_key >> 7) as usize) & mask;
    let mut ctrl = [0u8; 16];
    for _ in 0..groups.min(4096) {
        let grp_addr = buf.checked_add(g.checked_mul(SWISS_GROUP_BYTES)?)?;
        if !mem::bytes(grp_addr, &mut ctrl) {
            return None;
        }
        let mut saw_empty = false;
        for (s, &c) in ctrl.iter().enumerate() {
            if c == tag {
                let slot_addr = grp_addr + 0x10 + s * SLOT_BYTES;
                if mem::u32(slot_addr) == Some(mat_key) {
                    return Some(slot_addr);
                }
            } else if c == 0x80 {
                saw_empty = true;
            }
        }
        if saw_empty {
            return None;
        }
        g = (g + 1) & mask;
    }
    None
}

fn verify_neutralize(shaders: &[u32; 8], slot: &[u8]) -> Option<Vec<(usize, [u8; 4])>> {
    for (i, &want_sh) in shaders.iter().enumerate() {
        let got_sh = u32::from_le_bytes(slot[0x10 + i * 4..0x14 + i * 4].try_into().ok()?);
        if got_sh != want_sh {
            return None;
        }
    }
    let cnt = u32::from_le_bytes(slot[0x84..0x88].try_into().ok()?);
    if cnt != 3 {
        return None;
    }
    let ptr = plausible(u64::from_le_bytes(slot[0x88..0x90].try_into().ok()?))?;
    let mut arr = [0u8; 3 * ENTRY_BYTES];
    if !mem::bytes(ptr, &mut arr) {
        return None;
    }
    let mut out = Vec::with_capacity(3);
    for j in 0..3usize {
        let e = &arr[j * ENTRY_BYTES..(j + 1) * ENTRY_BYTES];
        let param = u32::from_le_bytes(e[0..4].try_into().ok()?);
        let rgba: [u8; 4] = e[4..8].try_into().ok()?;
        if param != PARAM_ZONE_COLOUR || rgba[3] != 0xff {
            return None;
        }
        out.push((ptr + j * ENTRY_BYTES + 4, rgba));
    }
    Some(out)
}

fn tick_neutralize(base: usize, st: &mut State) {
    if !NEUTRALIZE_PENDING.load(Acquire) {
        return;
    }
    let targets = neutralize_targets_snapshot();
    if targets.is_empty() || targets.iter().all(|(k, _)| st.neutralized.contains(k)) {
        NEUTRALIZE_PENDING.store(false, Release);
        return;
    }
    if st.last_neutralize.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
        return;
    }
    st.last_neutralize = Some(Instant::now());
    let mut slot_buf = [0u8; SLOT_BYTES];
    for (mat_key, shaders) in &targets {
        if st.neutralized.contains(mat_key) {
            continue;
        }
        let Some(slot_addr) = probe_map19_swiss(base, *mat_key) else { continue };
        if !mem::bytes(slot_addr, &mut slot_buf) {
            continue;
        }
        let Some(entries) = verify_neutralize(shaders, &slot_buf) else { continue };
        let mut ok_n = 0usize;
        for (addr, orig) in entries {
            record_restore(addr, orig);
            if write4(addr, [0xff, 0xff, 0xff, orig[3]]) {
                ok_n += 1;
            }
        }
        if ok_n > 0 {
            st.neutralized.push(*mat_key);
            crate::log(&format!(
                "mat_override: neutralized map-19 mat {:08x} at 0x{slot_addr:x} ({ok_n} zone entries -> #ffffff)",
                mat_key
            ));
        }
    }
    if targets.iter().all(|(k, _)| st.neutralized.contains(k)) {
        NEUTRALIZE_PENDING.store(false, Release);
    }
}

// ----------------------------------------------------------------------------------------------- script-thread tick

/// Script-thread tick: applies per-ped Fox/Cat map-19 overrides via `+0x4d36f0` and probes global Map-19 Swiss table
/// for any pending `NEUTRALIZE_TARGETS`. Runs in O(1) (<10 us) with zero background scanning.
pub fn tick() {
    if FAULT.load(Acquire) {
        return;
    }
    let base = crate::preview_copy::base();
    if base == 0 || crate::vise_link::save_loading(base) {
        return;
    }
    let Ok(mut st) = STATE.try_lock() else { return };
    tick_neutralize(base, &mut st);

    let rev = BOOK_REV.load(Acquire);
    let rev_changed = rev != st.last_rev;
    let worn_bits = WORN_MASK_BITS.load(Acquire);
    let poll = if worn_bits != 0 { Duration::from_millis(33) } else { Duration::from_millis(100) };
    if !rev_changed && st.last_tick.is_some_and(|t| t.elapsed() < poll) {
        return;
    }

    let copy_ped = crate::preview_copy::COPY_PED.load(Acquire);
    let player_ped = ptr_at(base + RVA_PLAYER_PED).unwrap_or(0);
    st.applied.retain(|a| (copy_ped != 0 && a.ped == copy_ped) || (player_ped != 0 && a.ped == player_ped));

    let worn_fresh = {
        let t = WORN_MASK_AT_MS.load(Acquire);
        t != 0 && crate::preview_copy::now_ms().saturating_sub(t) < 2000
    };
    if !rev_changed && worn_fresh && worn_bits == 0 && st.applied.is_empty() {
        st.last_tick = Some(Instant::now());
        return;
    }

    if !crate::garment_rgb::available() {
        if !st.abi_warned {
            st.abi_warned = true;
            crate::log("mat_override: +0x4d36f0 ABI unavailable; skipping per-ped map-19 mask overrides");
        }
        return;
    }

    if copy_ped == 0 && player_ped == 0 {
        return;
    }

    st.last_tick = Some(Instant::now());
    let book = LIVE_BOOK.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
    let mut ran = false;
    if copy_ped != 0 {
        ran |= apply_ped_masks(base, &mut st, copy_ped, &book, rev);
    }
    if player_ped != 0 && player_ped != copy_ped {
        ran |= apply_ped_masks(base, &mut st, player_ped, &book, rev);
    }
    if ran {
        st.last_rev = rev;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOX: u32 = 0xc698_79c5;
    const CAT: u32 = 0xf253_ef95;

    fn param(key: u32, rgba: [u8; 4], layer: u8, part: u8) -> Parameter {
        Parameter { key, value: u32::from_le_bytes(rgba), layer, part, reserved: 0 }
    }

    #[test]
    fn cat_multi_layer_and_part_selection_recolour_all_layers_and_keep_untouched_parts() {
        let spec = SPECS.iter().find(|s| s.item == CAT).unwrap();
        let mut params = vec![
            param(PARAM_PART_COLOUR, [0x5b, 0x43, 0x26, 0xff], 0, 0),
            param(PARAM_PART_COLOUR, [0xe3, 0xa3, 0x55, 0xff], 1, 0),
            param(PARAM_PART_SHADE, [0x40, 0x30, 0x20, 0xff], 2, 0),
            param(PARAM_PART_COLOUR, [0x28, 0x28, 0x28, 0xff], 0, 5), // untouched part 5
        ];
        let mut b = MatOverrideBook::default();
        b.set(CAT, 0, Some([10, 20, 30]));
        let n = apply_spec_to_params(spec, &b, &mut params).unwrap();
        assert_eq!(n, 3);
        assert_eq!(params[0].value.to_le_bytes(), [10, 20, 30, 0xff]);
        assert_eq!(params[1].value.to_le_bytes(), [10, 20, 30, 0xff]);
        let sh = shade_for([10, 20, 30]);
        assert_eq!(params[2].value.to_le_bytes(), [sh[0], sh[1], sh[2], 0xff]);
        assert_eq!(params[3].value.to_le_bytes(), [0x28, 0x28, 0x28, 0xff]);
    }

    #[test]
    fn fox_muzzle_param_writes_diffuse_and_shade_entries() {
        let spec = SPECS.iter().find(|s| s.item == FOX).unwrap();
        let mut params = vec![
            param(PARAM_FOX_MUZZLE, [0xdc, 0xdc, 0xdc, 0xff], 255, 4),
            param(PARAM_FOX_MUZZLE, [0xa8, 0xa7, 0xa7, 0xff], 255, 5),
        ];
        let mut b = MatOverrideBook::default();
        b.set(FOX, 2, Some([100, 120, 140]));
        let n = apply_spec_to_params(spec, &b, &mut params).unwrap();
        assert_eq!(n, 2);
        assert_eq!(params[0].value.to_le_bytes(), [100, 120, 140, 0xff]);
        let sh = shade_for([100, 120, 140]);
        assert_eq!(params[1].value.to_le_bytes(), [sh[0], sh[1], sh[2], 0xff]);
    }

    #[test]
    fn cat_zone_colour_uses_shaded_main_fur_when_overridden() {
        let spec = SPECS.iter().find(|s| s.item == CAT).unwrap();
        let mut params = vec![
            param(PARAM_ZONE_COLOUR, [0xaa, 0x9d, 0x81, 0xff], 0, 255),
            param(PARAM_ZONE_COLOUR, [0x79, 0x6c, 0x54, 0xff], 1, 255),
            param(PARAM_ZONE_COLOUR, [0x5d, 0x5d, 0x5d, 0xff], 2, 255),
        ];
        // Stock (no part 0 override): untouched
        let empty = MatOverrideBook::default();
        assert_eq!(apply_spec_to_params(spec, &empty, &mut params), Some(0));
        assert_eq!(params[0].value.to_le_bytes(), [0xaa, 0x9d, 0x81, 0xff]);
        // Custom Main Fur: shaded backing (darker than strands so no pale spots leak)
        let mut b = MatOverrideBook::default();
        b.set(CAT, 0, Some([100, 150, 200]));
        assert_eq!(apply_spec_to_params(spec, &b, &mut params), Some(3));
        assert_eq!(params[0].value.to_le_bytes(), [72, 108, 144, 0xff]);
        assert_eq!(params[1].value.to_le_bytes(), [52, 78, 104, 0xff]);
        assert_eq!(params[2].value.to_le_bytes(), [38, 57, 76, 0xff]);
    }

    #[test]
    fn preset_copy_rebinds_table_and_params_pointers() {
        let mut copy = Box::new(PresetCopy {
            preset: [0u8; PRESET_SIZE],
            table: [0u8; TABLE_SIZE],
            params: vec![param(PARAM_PART_COLOUR, [1, 2, 3, 0xff], 0, 0)],
        });
        copy.rebind_pointers();
        let tbl = u64::from_le_bytes(copy.preset[8..16].try_into().unwrap()) as usize;
        let par = u64::from_le_bytes(copy.table[0x80..0x88].try_into().unwrap()) as usize;
        assert_eq!(tbl, copy.table.as_ptr() as usize);
        assert_eq!(par, copy.params.as_ptr() as usize);
    }
}
