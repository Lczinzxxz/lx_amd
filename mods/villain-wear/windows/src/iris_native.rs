//! Native Windows/VODKA BC7 iris recolouring via DirectStorage `.ttpf` pool mounting and
//! per-ped 3-LOD material descriptor swapping (NPC-safe, no PengVIn required).
//!
//! Adapted from Modmee Character Editor v0.37.1 (`iris_live.inc`, `iris_surface.inc`,
//! GPL-3.0-or-later, <https://github.com/Modmee/modmee-character-editor>).
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cac_body_pure::iris_bc7::{self, STOCK_MAPS};

use crate::mem;
use crate::native_engine::*;
pub use crate::native_engine::available;

#[derive(Clone, Copy, Debug, Default)]
struct Eye {
    ap: Appearance,
    item: u32,
    slot: u32,
    m: [Material; 3],
}

impl Eye {
    fn same_owner(&self, other: &Self) -> bool {
        self.item == other.item
            && self.ap.ped == other.ap.ped
            && self.ap.tag == other.ap.tag
            && self.ap.dh == other.ap.dh
            && self.ap.pool.storage == other.ap.pool.storage
            && self.ap.pool.slots == other.ap.pool.slots
            && self.ap.pool.stride == other.ap.pool.stride
            && self.ap.pool.mask == other.ap.pool.mask
    }

    fn same_mats(&self, other: &Self) -> bool {
        self.same_owner(other) && (0..3).all(|i| self.m[i].sh == other.m[i].sh && self.m[i].par == other.m[i].par)
    }

    fn all_entry(&self, entry: usize) -> bool {
        entry != 0 && self.m[0].entry == entry && self.m[1].entry == entry && self.m[2].entry == entry
    }
}

#[derive(Clone, Debug, Default)]
struct Lease {
    model: u64,
    eye: Eye,
    key: u64,
    entry: usize,
    binding: usize,
    stock_entry: usize,
    rgb: Option<[u8; 3]>,
    set: bool,
    started: Option<Instant>,
    next_check: Option<Instant>,
}

/// Wait before a new unmounted eye colour builds and mounts a `.ttpf` pool, matching `tex_native::DEBOUNCE` so
/// dragging the eye colour wheel does not exhaust the shared 16-slot `native_engine::MAX_MOUNTS` pool.
const DEBOUNCE: Duration = Duration::from_millis(350);
const RETRY_BACKOFF: Duration = Duration::from_secs(2);
const TICK_EVERY: u64 = 200;

static NEXT_TICK_MS: AtomicU64 = AtomicU64::new(0);
static UNLOADED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct NativeState {
    pools_scanned: bool,
    pools: Vec<PathBuf>,
    pool_of: HashMap<u64, PathBuf>,
    built_pools: HashMap<u64, PathBuf>,
    failed_keys: HashSet<u64>,
    want_copy: Option<(u64, Option<[u8; 3]>)>,
    want_copy_since: Option<Instant>,
    want_player: Option<(u64, Option<[u8; 3]>)>,
    want_player_since: Option<Instant>,
    copy_lease: Lease,
    player_lease: Lease,
    /// Per-actor backoff `(ped, model, rgb, retry_after)` after scan/isolation/build failure so unsupported
    /// NPCs or missing pools never rescan all materials and the ped pool every 200 ms.
    backoff: [Option<(usize, u64, [u8; 3], Instant)>; 2],
}

static STATE: std::sync::LazyLock<Mutex<NativeState>> = std::sync::LazyLock::new(|| Mutex::new(NativeState::default()));


/// Scans `ped` for an eye draw slot whose 3 LODs all resolve to one of the 10 validated stock eye
/// maps (or an already-active `active_entry`).
fn scan_ped_eye(base: usize, ped: usize, active_entry: usize, active_stock: usize) -> Result<(Eye, u64, usize), String> {
    let ap = ped_appearance(base, ped)?;
    // Pre-resolve stock eye map entries once
    let mut stock_entries = [(0u64, 0usize); 10];
    let mut stock_len = 0usize;
    for &k in &STOCK_MAPS {
        let t = read_tex_state(base, k);
        if t.ready() {
            stock_entries[stock_len] = (k, t.entry);
            stock_len += 1;
        }
    }
    let mut uniform = Vec::new();
    for i in 0..ap.n {
        let item = mem::u32(ap.list + 272 * i + 16).unwrap_or(0);
        if item == 0 {
            continue;
        }
        let slot = mem::u32(ap.list + 272 * i + 28).unwrap_or(0);
        let mut mats = [Material::default(); 3];
        let mut ok = true;
        for k in 0..3 {
            match inspect_material(ap.rows + i * 80 + k * 24) {
                Some(m) => {
                    if (0..k).any(|j| m.aliases(&mats[j])) {
                        ok = false;
                        break;
                    }
                    mats[k] = m;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        let entry0 = mats[0].entry;
        if entry0 == 0 || mats[1].entry != entry0 || mats[2].entry != entry0 {
            continue;
        }
        uniform.push(entry0);
        let lookup_entry = if active_entry != 0 && entry0 == active_entry { active_stock } else { entry0 };
        if let Some(&(stock_key, stock_e)) = stock_entries[..stock_len].iter().find(|&&(_, e)| e == lookup_entry) {
            let eye = Eye { ap, item, slot, m: mats };
            return Ok((eye, stock_key, stock_e));
        }
    }
    Err(format!(
        "no eye item on a stock eye map: {} items, {} with one entry {uniform:x?}, {stock_len} of {} stock maps ready",
        ap.n,
        uniform.len(),
        STOCK_MAPS.len()
    ))
}

/// NPC-safe isolation check: ensures no other ped in the ped pool aliases any of `eye.m[0..3]`.
/// The face slot (Modmee story_body.inc `face`): eye rows sit in it.
const FACE_SLOT: u32 = 0xea24_b45e;

fn independence(base: usize, eye: &Eye) -> Result<(), String> {
    let mut slots = [FACE_SLOT, 0];
    let n = if eye.slot != 0 && eye.slot != FACE_SLOT {
        slots[1] = eye.slot;
        2
    } else {
        1
    };
    independence_of(base, &eye.ap, &eye.m, &slots[..n])
}

fn is_independent(base: usize, eye: &Eye) -> bool {
    independence(base, eye).is_ok()
}

/// Logs why a requested eye colour was not applied, once per actor until the reason changes (12-19: Windows eye
/// colour did nothing and the log said nothing).
fn refuse(is_copy: bool, model: u64, rgb: [u8; 3], why: &str) {
    static LAST: Mutex<[String; 2]> = Mutex::new([String::new(), String::new()]);
    let who = if is_copy { "copy" } else { "player" };
    let line = format!("iris_native: {who} model {model:#x} #{:02x}{:02x}{:02x} not applied: {why}", rgb[0], rgb[1], rgb[2]);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last[is_copy as usize] != line {
        crate::log(&line);
        last[is_copy as usize] = line;
    }
}

// ----------------------------------------------------------------------------------------------- stock pool discovery & cache


fn scan_pools(st: &mut NativeState) {
    if st.pools_scanned {
        return;
    }
    st.pools_scanned = true;
    let roots = game_roots();
    for root in &roots {
        let mut dirs = vec![root.join("data").join("ttdb").join("peds")];
        if let Ok(rd) = fs::read_dir(root.join("pack")) {
            for ent in rd.flatten().take(512) {
                dirs.push(ent.path().join("data").join("ttdb").join("peds"));
            }
        }
        let mut other = Vec::new();
        for dir in dirs {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for ent in rd.flatten() {
                let path = ent.path();
                if !path.is_file() {
                    continue;
                }
                let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if name.ends_with(".ttpf") {
                    if name.starts_with("ttdb_peds") {
                        st.pools.push(path);
                    } else {
                        other.push(path);
                    }
                }
            }
        }
        st.pools.extend(other);
        if !st.pools.is_empty() {
            break;
        }
    }
    crate::log(&format!("iris_native: found {} ped texture pool files", st.pools.len()));
    if st.pools.is_empty() {
        crate::log(&format!("iris_native: eye colours stay off, looked in {roots:?}"));
    }
}


fn load_stock_eye(st: &mut NativeState, stock_key: u64) -> Result<Vec<u8>, String> {
    scan_pools(st);
    let path = if let Some(p) = st.pool_of.get(&stock_key) {
        p.clone()
    } else {
        let mut found = None;
        for p in &st.pools {
            let Ok(mut f) = File::open(p) else { continue };
            if iris_bc7::pool_has(|off, dst| read_file_at(&mut f, off, dst), stock_key) {
                found = Some(p.clone());
                break;
            }
        }
        let Some(p) = found else {
            return Err(format!("stock eye map {stock_key:016x} not found in {} pools", st.pools.len()));
        };
        st.pool_of.insert(stock_key, p.clone());
        p
    };
    let mut f = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    iris_bc7::load_eye(|off, dst| read_file_at(&mut f, off, dst), stock_key)
}

fn ensure_pool_file(st: &mut NativeState, stock_key: u64, rgb: [u8; 3], key: u64, mounted: bool) -> Result<PathBuf, String> {
    if st.failed_keys.contains(&key) {
        return Err("previous pool build/mount failed".into());
    }
    if let Some(cached) = st.built_pools.get(&key) {
        if cached.is_file() {
            return Ok(cached.clone());
        }
    }
    let dir = crate::beside("villain_wear_iris").ok_or_else(|| "no DLL dir".to_string())?;
    let _ = fs::create_dir_all(&dir);
    let out = dir.join(format!("{key:016x}.ttpf"));
    let mut data = load_stock_eye(st, stock_key)?;
    let rgb24 = ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[2] as u32);
    let stats = iris_bc7::recolour(&mut data, rgb24).ok_or_else(|| "recolour failed".to_string())?;
    if stats.bad != 0 || stats.changed < 200 {
        return Err(format!("recolour blocks invalid (changed={} bad={})", stats.changed, stats.bad));
    }
    let pool = iris_bc7::build_pool(&data, key).ok_or_else(|| "build_pool failed".to_string())?;
    if out.is_file() {
        if let Ok(existing) = fs::read(&out) {
            if existing == pool {
                st.built_pools.insert(key, out.clone());
                return Ok(out);
            }
        }
        if mounted {
            return Err("mounted pool file stale".into());
        }
    }
    let tmp = dir.join(format!("{key:016x}.ttpf.tmp"));
    fs::write(&tmp, &pool).map_err(|e| format!("write tmp: {e}"))?;
    fs::rename(&tmp, &out).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename pool: {e}")
    })?;
    st.built_pools.insert(key, out.clone());
    Ok(out)
}

// ----------------------------------------------------------------------------------------------- lease lifecycle

fn release_lease(base: usize, l: &mut Lease) {
    if l.binding != 0 {
        tex_unbind(base, l.binding);
    }
    if l.entry != 0 {
        tex_unwarm(base, l.entry);
    }
    *l = Lease::default();
}

fn reset_lease(base: usize, l: &mut Lease) {
    if l.entry == 0 {
        return;
    }
    if l.set && !FAULT.load(Acquire) {
        if let Ok((now, _, stock_e)) = scan_ped_eye(base, l.eye.ap.ped, l.entry, l.stock_entry) {
            if l.eye.same_mats(&now) && stock_e == l.stock_entry && is_independent(base, &now) {
                for m in &now.m {
                    if m.entry == l.entry {
                        let _ = assign_material(base, m, l.entry, l.stock_entry);
                    }
                }
            }
        }
    }
    release_lease(base, l);
}

fn step_actor(st: &mut NativeState, base: usize, ped: usize, want: Option<(u64, Option<[u8; 3]>)>, is_copy: bool) {
    let lease = if is_copy { &mut st.copy_lease } else { &mut st.player_lease };
    if ped == 0 || FAULT.load(Acquire) {
        if let Some((model, Some(rgb))) = want {
            refuse(is_copy, model, rgb, if ped == 0 { "no ped" } else { "disabled after a fault" });
        }
        if lease.entry != 0 {
            reset_lease(base, lease);
        }
        return;
    }
    let Some((model, rgb_opt)) = want else { return };
    let Some(rgb) = rgb_opt else {
        if lease.entry != 0 {
            reset_lease(base, lease);
        }
        return;
    };

    // Already matching active lease: monitor / finish binding once resident
    if lease.entry != 0 && lease.model == model && lease.rgb == Some(rgb) && lease.eye.ap.ped == ped {
        if let Some(next) = lease.next_check {
            if Instant::now() < next {
                return;
            }
        }
        lease.next_check = Some(Instant::now() + Duration::from_millis(if lease.set { 500 } else { 100 }));
        let Ok((live, _, stock_e)) = scan_ped_eye(base, ped, lease.entry, lease.stock_entry) else {
            reset_lease(base, lease);
            return;
        };
        if !lease.eye.same_mats(&live) {
            if lease.set && lease.eye.same_owner(&live) && is_independent(base, &live) && stock_e == lease.stock_entry {
                lease.eye = live;
                if live.all_entry(lease.entry) {
                    return;
                }
                lease.set = false;
                lease.started = Some(Instant::now());
            } else {
                reset_lease(base, lease);
                return;
            }
        }
        if lease.set {
            if !live.all_entry(lease.entry) {
                reset_lease(base, lease);
            }
            return;
        }
        let ts = read_tex_state(base, lease.key);
        let mut applied_now = false;
        if ts.entry == lease.entry && ts.full_resident() && live.all_entry(lease.stock_entry) && is_independent(base, &live) {
            let mut ok = true;
            for m in &live.m {
                if !assign_material(base, m, lease.stock_entry, lease.entry) {
                    ok = false;
                    break;
                }
            }
            if ok {
                lease.set = true;
                applied_now = true;
                crate::log(&format!(
                    "iris_native: {} applied #{:02x}{:02x}{:02x} key={:016x}",
                    if is_copy { "copy" } else { "player" },
                    rgb[0],
                    rgb[1],
                    rgb[2],
                    lease.key
                ));
            } else {
                reset_lease(base, lease);
                return;
            }
        }
        if !applied_now && lease.started.is_some_and(|t| t.elapsed() > Duration::from_secs(5)) {
            crate::log("iris_native: texture residency/independence timeout; keeping original eyes");
            let failed_key = lease.key;
            reset_lease(base, lease);
            st.failed_keys.insert(failed_key);
        }
        return;
    }

    // New colour / actor requested
    let actor_idx = usize::from(is_copy);
    if let Some((bp, bm, br, until)) = st.backoff[actor_idx] {
        if bp == ped && bm == model && br == rgb && Instant::now() < until {
            return;
        }
    }
    let since = if is_copy { st.want_copy_since } else { st.want_player_since };
    let (_, probe_stock_map, _) = match scan_ped_eye(base, ped, lease.entry, lease.stock_entry) {
        Ok(v) => v,
        Err(why) => {
            st.backoff[actor_idx] = Some((ped, model, rgb, Instant::now() + RETRY_BACKOFF));
            return refuse(is_copy, model, rgb, &why);
        }
    };
    let key = iris_bc7::key_for_model(model, probe_stock_map, rgb);
    if st.failed_keys.contains(&key) {
        st.backoff[actor_idx] = Some((ped, model, rgb, Instant::now() + RETRY_BACKOFF));
        return;
    }
    let mounted = engine_find(base, key).unwrap_or(0) != 0;
    if FAULT.load(Acquire) {
        return;
    }
    // Debounce brand-new unmounted pool builds so wheel drags only mount the settled colour.
    if !mounted && since.is_some_and(|t| t.elapsed() < DEBOUNCE) {
        return;
    }
    static PREVIEW_CAP_LOGGED: AtomicBool = AtomicBool::new(false);
    if is_copy && !mounted && !crate::native_engine::can_mount_preview(false) {
        if !PREVIEW_CAP_LOGGED.swap(true, Relaxed) {
            crate::log("iris_native: preview mount cap reached; confirm to apply on player");
        }
        return;
    }
    if is_copy && !mounted {
        PREVIEW_CAP_LOGGED.store(false, Relaxed);
    }
    let lease = if is_copy { &mut st.copy_lease } else { &mut st.player_lease };
    reset_lease(base, lease);
    let (eye, stock_map, stock_entry) = match scan_ped_eye(base, ped, 0, 0) {
        Ok(v) => v,
        Err(why) => {
            st.backoff[actor_idx] = Some((ped, model, rgb, Instant::now() + RETRY_BACKOFF));
            return refuse(is_copy, model, rgb, &why);
        }
    };
    if let Err(why) = independence(base, &eye) {
        st.backoff[actor_idx] = Some((ped, model, rgb, Instant::now() + RETRY_BACKOFF));
        return refuse(is_copy, model, rgb, &why);
    }
    st.backoff[actor_idx] = None;
    let file = match ensure_pool_file(st, stock_map, rgb, key, mounted) {
        Ok(p) => p,
        Err(why) => {
            crate::log(&format!("iris_native: pool build failed: {why}"));
            st.failed_keys.insert(key);
            return;
        }
    };
    if !mounted {
        if let Err(why) = engine_load_pool(base, &file, key) {
            crate::log(&format!("iris_native: pool mount failed: {why}"));
            st.failed_keys.insert(key);
            return;
        }
        if is_copy {
            crate::native_engine::note_preview_mount();
        } else {
            crate::native_engine::reset_preview_mounts();
        }
    }
    let Some(entry) = tex_warm(base, key) else {
        return refuse(is_copy, model, rgb, "the recoloured eye map did not stream in");
    };
    let Some(binding) = tex_bind(base, key) else {
        tex_unwarm(base, entry);
        return refuse(is_copy, model, rgb, "the recoloured eye map could not be bound");
    };
    let lease = if is_copy { &mut st.copy_lease } else { &mut st.player_lease };
    *lease = Lease {
        model,
        eye,
        key,
        entry,
        binding,
        stock_entry,
        rgb: Some(rgb),
        set: false,
        started: Some(Instant::now()),
        next_check: Some(Instant::now() + Duration::from_millis(80)),
    };
}

// ----------------------------------------------------------------------------------------------- public API

/// Sets the desired eye colour for the preview copy (`is_preview = true`) or live player.
pub fn set_want(model: u64, rgb: Option<[u8; 3]>, is_preview: bool) {
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let next = Some((model, rgb));
    if is_preview {
        if st.want_copy != next {
            st.want_copy = next;
            st.want_copy_since = Some(Instant::now());
        }
    } else if st.want_player != next {
        st.want_player = next;
        st.want_player_since = Some(Instant::now());
    }
}

/// Script-thread tick: advances preview copy and live player BC7 iris leases.
pub fn tick() {
    if UNLOADED.load(Acquire) || !available() || FAULT.load(Acquire) {
        return;
    }
    let base = crate::preview_copy::base();
    if base == 0 {
        return;
    }
    let now = crate::preview_copy::now_ms();
    if now < NEXT_TICK_MS.load(Relaxed) {
        return;
    }
    NEXT_TICK_MS.store(now + TICK_EVERY, Relaxed);
    let menu_open = crate::preview_copy::WANT.load(Relaxed);
    crate::native_engine::poll_preview_menu(menu_open);

    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let copy_ped = crate::preview_copy::COPY_PED.load(Acquire);
    let want_copy = st.want_copy;
    step_actor(&mut st, base, copy_ped, want_copy, true);

    if !menu_open {
        let player_ped = ptr(base + RVA_PLAYER_PED);
        let want_player = st.want_player;
        step_actor(&mut st, base, player_ped, want_player, false);
    }
}

pub fn unload() {
    UNLOADED.store(true, Release);
    let base = crate::preview_copy::base();
    if base == 0 || FAULT.load(Acquire) {
        return;
    }
    if let Ok(mut st) = STATE.try_lock() {
        let mut c = std::mem::take(&mut st.copy_lease);
        let mut p = std::mem::take(&mut st.player_lease);
        drop(st);
        reset_lease(base, &mut c);
        reset_lease(base, &mut p);
    }
}
