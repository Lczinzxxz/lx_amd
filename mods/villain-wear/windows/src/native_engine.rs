//! Engine access shared by the native Windows texture paths (`iris_native` eye colours, `tex_native` fur masks and
//! add-on BC7 patches): the 1.0.2.1 RVAs, ABI probe, `.ttpf` pool mounting, texture residency / binding and the
//! material entry setter. Every call into the game goes through `crate::guard::guarded`; a fault sets `FAULT` and
//! disables every native texture path until restart.
//!
//! Adapted from Modmee Character Editor v0.37.1 (`iris_live.inc`, `iris_surface.inc`,
//! GPL-3.0-or-later, <https://github.com/Modmee/modmee-character-editor>).
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.

#![allow(dead_code)]

use std::ffi::CString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::{Acquire, Relaxed, Release}};

use crate::guard::guarded;
use crate::mem;
use crate::probe_logic::PED_POOL_PTR;

// ----------------------------------------------------------------------------------------------- 1.0.2.1 RVAs

pub(crate) const RVA_LOAD: usize = 0x03bd_d340;
pub(crate) const RVA_FIND: usize = 0x04f6_6ac0;
pub(crate) const RVA_CHANGE_LOCK: usize = 0x098c_c238;
pub(crate) const RVA_DEVICE: usize = 0x09c3_e068;
pub(crate) const RVA_DSTORAGE: usize = 0x078f_5e80;
pub(crate) const RVA_COUNT: usize = 0x0929_cf18;
pub(crate) const RVA_RECORDS: usize = 0x0929_cf20;

pub(crate) const RVA_LOCK_FN: usize = 0x0000_4b40;
pub(crate) const RVA_UNLOCK_FN: usize = 0x04d9_dab0;

pub(crate) const RVA_SLOTS: usize = 0x09c3_e108;
pub(crate) const RVA_FIND_LOCKED: usize = 0x04f6_6960;
pub(crate) const RVA_ADDREF: usize = 0x000e_9be0;
pub(crate) const RVA_RELEASE: usize = 0x0010_8700;
pub(crate) const RVA_CHECK: usize = 0x04da_b9b0;

pub(crate) const RVA_BIND: usize = 0x0000_7b30;
pub(crate) const RVA_MOVE: usize = 0x04da_c460;
pub(crate) const RVA_BINDINGS: usize = 0x098c_c2d0;

pub(crate) const RVA_SETTER: usize = 0x04f6_6840;
pub(crate) const RVA_RENDERER_ENTRY: usize = 0x04f6_69b0;
pub(crate) const RVA_PLAYER_PED: usize = 0x0ab5_6e38;

pub(crate) const EYE_FULL_LEVEL: u32 = 3;
pub(crate) const NO_LEVEL: u32 = 4;
pub(crate) const TAG: usize = 1usize << 63;
pub(crate) const MAX_MOUNTS: u32 = 16;
pub(crate) const DRAG_MAX: u32 = 6;
pub(crate) const PREVIEW_MOUNT_LIMIT: u32 = 12;

// ----------------------------------------------------------------------------------------------- state

pub(crate) static FAULT: AtomicBool = AtomicBool::new(false);
pub(crate) static MOUNTS: AtomicU32 = AtomicU32::new(0);
pub(crate) static PREVIEW_MOUNTS: AtomicU32 = AtomicU32::new(0);
pub(crate) static ABI_CACHED: AtomicU32 = AtomicU32::new(0); // 0=unchecked, 1=ok, 2=bad
static MENU_WAS_OPEN: AtomicBool = AtomicBool::new(false);

pub(crate) fn can_mount_preview(already_mounted: bool) -> bool {
    already_mounted
        || (PREVIEW_MOUNTS.load(Relaxed) < DRAG_MAX && MOUNTS.load(Relaxed) < PREVIEW_MOUNT_LIMIT)
}

pub(crate) fn note_preview_mount() {
    PREVIEW_MOUNTS.fetch_add(1, Relaxed);
}

pub(crate) fn reset_preview_mounts() {
    PREVIEW_MOUNTS.store(0, Relaxed);
}

/// Resets the per-menu-open preview mount budget once when the studio menu closes.
pub(crate) fn poll_preview_menu(open: bool) {
    if open {
        MENU_WAS_OPEN.store(true, Relaxed);
    } else if MENU_WAS_OPEN.swap(false, Relaxed) {
        reset_preview_mounts();
    }
}


#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Material {
    pub(crate) sh: usize,
    pub(crate) par: usize,
    pub(crate) desc: usize,
    pub(crate) words: usize,
    pub(crate) entry: usize,
    pub(crate) id: u32,
}

impl Material {
    pub(crate) fn aliases(&self, other: &Self) -> bool {
        self.sh == other.sh || self.par == other.par || self.desc == other.desc || self.words == other.words
    }
}


#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TexState {
    pub(crate) entry: usize,
    pub(crate) obj: usize,
    pub(crate) slot: u16,
    pub(crate) refs: u16,
    pub(crate) moves_a: u8,
    pub(crate) moves_b: u8,
    pub(crate) mip_c: u8,
    pub(crate) mip_e: u8,
}

impl TexState {
    pub(crate) fn ready(&self) -> bool {
        self.entry != 0 && self.slot != 0 && self.obj != 0 && self.mip_c != 0 && self.mip_e != 0
    }

    pub(crate) fn full_resident(&self) -> bool {
        self.ready() && self.mip_c == 4 && self.mip_e == 4 && self.moves_a == 0 && self.moves_b == 0
    }
}



// ----------------------------------------------------------------------------------------------- ABI probes

/// Whether the routine at `rva`, which we only call and never patch, starts with `want` or with another loader's jump
/// (`hook::call_site_ok`): a host that puts its own lock there still takes the title's lock.
pub(crate) fn sig(base: usize, rva: usize, want: &[u8]) -> bool {
    let mut buf = [0u8; 32];
    if want.len() > buf.len() {
        return false;
    }
    mem::bytes(base + rva, &mut buf[..want.len()]) && crate::hook::call_site_ok(&buf[..want.len()], want)
}

pub(crate) fn find_locked_ok(base: usize) -> bool {
    let mut b = [0u8; 17];
    if !mem::bytes(base + RVA_FIND_LOCKED, &mut b) {
        return false;
    }
    const HEAD: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x20];
    const TAIL: [u8; 3] = [0x48, 0x89, 0xce];
    const GS: [u8; 9] = [0x65, 0x48, 0x8b, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00];
    const NOP4: [u8; 4] = [0x0f, 0x1f, 0x40, 0x00];
    if b[..5] != HEAD || b[14..17] != TAIL {
        return false;
    }
    b[5..14] == GS || (b[5] == 0xe8 && b[10..14] == NOP4)
}

pub(crate) fn check_abi(base: usize) -> bool {
    if base == 0 || FAULT.load(Acquire) {
        return false;
    }
    let pool_ok = sig(base, RVA_LOAD, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x88])
        && sig(base, RVA_FIND, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x80, 0x3d, 0x45, 0x74])
        && sig(base, RVA_LOCK_FN, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c, 0x48])
        && sig(base, RVA_UNLOCK_FN, &[0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff]);
    let tex_ok = sig(base, RVA_ADDREF, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xcb])
        && sig(base, RVA_RELEASE, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xcf, 0x48, 0x8d, 0x0d])
        && find_locked_ok(base)
        && sig(base, RVA_CHECK, &[0x31, 0xc0, 0x81, 0xf9, 0x00, 0x00, 0x00, 0x20, 0x72, 0x57]);
    let bind_ok = sig(base, RVA_BIND, &[0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce, 0x48, 0x89, 0xd1, 0x44, 0x89, 0xca, 0x44, 0x89, 0xc3])
        && sig(base, RVA_MOVE, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x44, 0x38, 0xc2, 0x74, 0x2e]);
    let setter_ok = sig(base, RVA_SETTER, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x45, 0x84, 0xc0, 0x0f, 0x85, 0x86, 0x00, 0x00, 0x00, 0x48, 0x89, 0xce]);
    let mut entry = [0u8; 13];
    let renderer_ok = mem::bytes(base + RVA_RENDERER_ENTRY, &mut entry) && renderer_entry_ok(&entry);
    if !(pool_ok && tex_ok && bind_ok && setter_ok && renderer_ok) {
        crate::log(&format!(
            "native_engine: ABI parts pool={pool_ok} tex={tex_ok} bind={bind_ok} setter={setter_ok} renderer={renderer_ok} (renderer entry {})",
            entry.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        // enough to tell from a player's log which routine the host changed
        for (name, rva) in [
            ("load", RVA_LOAD),
            ("find", RVA_FIND),
            ("lock", RVA_LOCK_FN),
            ("unlock", RVA_UNLOCK_FN),
            ("addref", RVA_ADDREF),
            ("release", RVA_RELEASE),
            ("find_locked", RVA_FIND_LOCKED),
            ("check", RVA_CHECK),
            ("bind", RVA_BIND),
            ("move", RVA_MOVE),
            ("setter", RVA_SETTER),
        ] {
            let mut b = [0u8; 24];
            let hex = if mem::bytes(base + rva, &mut b) { b.iter().map(|b| format!("{b:02x}")).collect() } else { "unreadable".to_string() };
            crate::log(&format!("native_engine: code {name} +{rva:#x} {hex}"));
        }
    }
    pool_ok && tex_ok && bind_ok && setter_ok && renderer_ok
}

pub(crate) use crate::native_abi_logic::renderer_entry_ok;

/// True when the native Windows/VODKA BC7 iris pipeline is supported on this game build.
pub fn available() -> bool {
    if FAULT.load(Acquire) {
        return false;
    }
    match ABI_CACHED.load(Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let base = crate::preview_copy::base();
            if base == 0 {
                return false;
            }
            let ok = check_abi(base);
            ABI_CACHED.store(if ok { 1 } else { 2 }, Release);
            crate::log(&format!("iris_native: ABI check {}", if ok { "OK (1.0.2.1)" } else { "incompatible" }));
            ok
        }
    }
}

// ----------------------------------------------------------------------------------------------- guarded engine calls

pub(crate) fn engine_lock(base: usize, lock_addr: usize, acquire: bool) -> bool {
    let f: extern "win64" fn(usize) = unsafe { std::mem::transmute(base + if acquire { RVA_LOCK_FN } else { RVA_UNLOCK_FN }) };
    guarded(|| f(lock_addr)).is_ok()
}

pub(crate) fn engine_find(base: usize, key: u64) -> Option<usize> {
    let f: extern "win64" fn(u64) -> usize = unsafe { std::mem::transmute(base + RVA_FIND) };
    match guarded(|| f(key)) {
        Ok(r) => Some(r),
        Err(_) => {
            FAULT.store(true, Release);
            None
        }
    }
}

pub(crate) fn engine_find_locked(base: usize, key: u64) -> Option<usize> {
    let f: extern "win64" fn(u64) -> usize = unsafe { std::mem::transmute(base + RVA_FIND_LOCKED) };
    match guarded(|| f(key)) {
        Ok(r) => Some(r),
        Err(_) => {
            FAULT.store(true, Release);
            None
        }
    }
}

pub(crate) fn engine_load_pool(base: usize, path: &Path, key: u64) -> Result<(), String> {
    engine_load_pool_multi(base, path, &[key])
}

/// Mounts a single- or multi-key `.ttpf` pool file (sorted strictly ascending `keys`) via the title's pool loader.
pub(crate) fn engine_load_pool_multi(base: usize, path: &Path, keys: &[u64]) -> Result<(), String> {
    if keys.is_empty() || !keys.windows(2).all(|w| w[0] < w[1]) {
        return Err("invalid pool key list".into());
    }
    if !check_abi(base) {
        return Err("ABI mismatch".into());
    }
    let dev = mem::u64(base + RVA_DEVICE).unwrap_or(0) as usize;
    if dev != base + RVA_DSTORAGE {
        return Err("pool device is not DirectStorage".into());
    }
    let n0 = mem::u32(base + RVA_COUNT).unwrap_or(0);
    if n0 == 0 || n0 >= 0xe8 {
        return Err(format!("pool count out of range ({n0})"));
    }
    if MOUNTS.load(Relaxed) >= MAX_MOUNTS {
        return Err("max session pool mounts reached (16)".into());
    }
    let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| "invalid pool path".to_string())?;
    if !engine_lock(base, base + RVA_CHANGE_LOCK, true) {
        return Err("failed to acquire pool-change lock".into());
    }
    let resolved_before = keys.iter().filter(|&&k| engine_find(base, k).unwrap_or(0) != 0).count();
    let all_already = resolved_before == keys.len();
    let partial_before = resolved_before > 0 && !all_already;
    let load_res = if !all_already && !partial_before && !FAULT.load(Acquire) {
        let f: extern "win64" fn(*const i8) -> u8 = unsafe { std::mem::transmute(base + RVA_LOAD) };
        match guarded(|| f(cpath.as_ptr())) {
            Ok(v) => Some(v != 0),
            Err(_) => {
                FAULT.store(true, Release);
                None
            }
        }
    } else {
        Some(false)
    };
    let n1 = mem::u32(base + RVA_COUNT).unwrap_or(0);
    let after_all = if load_res == Some(true) && !FAULT.load(Acquire) {
        keys.iter().all(|&k| engine_find(base, k).unwrap_or(0) != 0)
    } else {
        false
    };
    let _ = engine_lock(base, base + RVA_CHANGE_LOCK, false);

    if FAULT.load(Acquire) || load_res.is_none() {
        crate::log("native_engine: FAULT inside pool loader; disabling native textures for this session");
        return Err("engine fault".into());
    }
    if all_already {
        return Ok(());
    }
    if partial_before {
        return Err("partial key collision".into());
    }
    // Always count the mount when the loader added a record, since the title keeps the pool for the session.
    if load_res == Some(true) && n1 >= n0 + 1 {
        MOUNTS.fetch_add(1, Relaxed);
    }
    let rec = mem::u64(base + RVA_RECORDS + (n0 as usize) * 8).unwrap_or(0) as usize;
    let rn = if rec != 0 { mem::u32(rec + 0x20).unwrap_or(0) } else { 0 };
    let live = if rec != 0 { mem::u8(rec + 0x30).unwrap_or(0) } else { 0 };
    let mask = if rec != 0 { mem::u8(rec + 0x31).unwrap_or(1) } else { 1 };
    let kp = if rec != 0 { mem::u64(rec + 0x10).unwrap_or(0) as usize } else { 0 };
    let k0 = if kp != 0 { mem::u64(kp).unwrap_or(0) } else { 0 };
    if load_res == Some(true)
        && n1 == n0 + 1
        && rn == keys.len() as u32
        && live == 1
        && mask == 0
        && k0 == keys[0]
        && after_all
    {
        crate::log(&format!("native_engine: mounted pool {:016x} (keys={}, {n0}->{n1})", keys[0], keys.len()));
        Ok(())
    } else {
        Err(format!(
            "pool mount rejected (load={load_res:?} count={n0}->{n1} rn={rn} want={} live={live} mask={mask} after={after_all})",
            keys.len()
        ))
    }
}

pub(crate) fn read_tex_state(base: usize, key: u64) -> TexState {
    let mut s = TexState::default();
    if key == 0 || FAULT.load(Acquire) {
        return s;
    }
    let Some(entry) = engine_find(base, key) else { return s };
    if entry == 0 {
        return s;
    }
    s.entry = entry;
    let Some(e) = mem::u64(entry) else { return s };
    s.slot = (e >> 48) as u16;
    if s.slot == 0 {
        return s;
    }
    let Some(slots_base) = mem::u64(base + RVA_SLOTS).map(|v| v as usize) else { return s };
    if slots_base == 0 {
        return s;
    }
    let mut b = [0u8; 16];
    if !mem::bytes(slots_base + (s.slot as usize) * 16, &mut b) {
        return s;
    }
    s.obj = usize::from_le_bytes(b[0..8].try_into().unwrap());
    s.refs = u16::from_le_bytes([b[8], b[9]]);
    s.moves_a = b[10];
    s.moves_b = b[11];
    s.mip_c = b[12];
    s.mip_e = b[14];
    s
}

pub(crate) fn tex_warm(base: usize, key: u64) -> Option<usize> {
    let entry = engine_find_locked(base, key)?;
    if entry == 0 {
        return None;
    }
    let f: extern "win64" fn(usize, u32) = unsafe { std::mem::transmute(base + RVA_ADDREF) };
    if guarded(|| f(entry, 1)).is_err() {
        FAULT.store(true, Release);
        return None;
    }
    Some(entry)
}

pub(crate) fn tex_unwarm(base: usize, entry: usize) {
    if entry == 0 || FAULT.load(Acquire) {
        return;
    }
    let f: extern "win64" fn(usize, u32) = unsafe { std::mem::transmute(base + RVA_RELEASE) };
    if guarded(|| f(entry, 1)).is_err() {
        FAULT.store(true, Release);
    }
}

pub(crate) fn tex_bind(base: usize, key: u64) -> Option<usize> {
    let mut idx = 0u16;
    let f: extern "win64" fn(*mut u16, u64, u32, u32) = unsafe { std::mem::transmute(base + RVA_BIND) };
    if guarded(|| f(&mut idx, key, EYE_FULL_LEVEL, 0)).is_err() {
        FAULT.store(true, Release);
        return None;
    }
    if idx == 0 {
        return None;
    }
    let bbase = mem::u64(base + RVA_BINDINGS).unwrap_or(0) as usize;
    if bbase == 0 { None } else { Some(bbase + ((idx as usize) - 1) * 16) }
}

pub(crate) fn tex_unbind(base: usize, binding: usize) {
    if binding == 0 || FAULT.load(Acquire) {
        return;
    }
    let f: extern "win64" fn(usize, u32, u32) = unsafe { std::mem::transmute(base + RVA_MOVE) };
    if guarded(|| f(binding, EYE_FULL_LEVEL, NO_LEVEL)).is_err() {
        FAULT.store(true, Release);
    }
}

pub(crate) fn assign_material(base: usize, m: &Material, from: usize, to: usize) -> bool {
    if from == 0 || to == 0 || from == to || FAULT.load(Acquire) {
        return false;
    }
    if ptr(m.sh + 16) != m.par || ptr(m.par + 32) != (TAG | from) {
        return false;
    }
    let f: extern "win64" fn(usize, u32, u32, usize, usize) = unsafe { std::mem::transmute(base + RVA_SETTER) };
    if guarded(|| f(m.sh, 4, 0, TAG | to, to)).is_err() {
        FAULT.store(true, Release);
        if !crate::stopping() {
            crate::log("iris_native: material setter fault; stopping");
        }
        return false;
    }
    ptr(m.par + 32) == (TAG | to)
}

// ----------------------------------------------------------------------------------------------- ped / material inspection

#[inline]
pub(crate) fn ptr(addr: usize) -> usize {
    if !(0x1_0000..0x7fff_ffff_f000).contains(&addr) {
        return 0;
    }
    mem::u64(addr).unwrap_or(0) as usize
}

pub(crate) fn inspect_material(row: usize) -> Option<Material> {
    let mesh = ptr(row);
    let sg = ptr(row + 8);
    if mesh == 0 || sg == 0 || ptr(mesh + 16) == 0 || sg == ptr(mesh + 16) || mem::u16(sg + 24)? != 1 {
        return None;
    }
    let sh = ptr(ptr(sg + 16));
    let par = ptr(sh + 16);
    let desc = ptr(sh + 48);
    let eff = ptr(ptr(sh));
    let defs = ptr(eff + 80);
    let vars = mem::u8(eff + 4)? as usize;
    let group = mem::u8(eff)? as usize;
    if sh == 0 || par == 0 || desc == 0 || eff == 0 || defs == 0 || vars > 128 || group > 16 || mem::u8(eff + 1)? != 7 {
        return None;
    }
    let mut matches = 0usize;
    for v in 0..vars {
        let d = defs + 16 * v;
        if mem::u32(d) == Some(0xc8e8_c282) && mem::u16(d + 8) == Some(4) && mem::u8(d + 12) == Some(0) {
            matches += 1;
        }
    }
    let words = ptr(desc + 16 * group);
    let map = ptr(eff + 8);
    let tagged = ptr(par + 32);
    let index = mem::u8(map + 4)?;
    if matches != 1 || words == 0 || map == 0 || (tagged & TAG) == 0 || index == 0xff {
        return None;
    }
    let id = mem::u32(words + 4 * (index as usize))?;
    Some(Material { sh, par, desc, words, entry: tagged & !TAG, id })
}

pub(crate) struct RawPool {
    pub(crate) storage: usize,
    pub(crate) slots: usize,
    pub(crate) capacity: u32,
    pub(crate) stride: u32,
    pub(crate) mask: u32,
}

/// Parses the verified 1.0.2.1 `PoolHeader` bytes (`+0x00 storage, +0x08 stride, +0x0c capacity, +0x28 slots, +0x30 mask`),
/// matching `probe_logic::ped_pool::pool_header` and `preview_copy::scan_pool_at`.
pub(crate) fn parse_ped_pool(raw: &[u8; 0x38]) -> Option<RawPool> {
    let q = |o: usize| u64::from_le_bytes(raw[o..o + 8].try_into().unwrap()) as usize;
    let d = |o: usize| u32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
    let storage = q(0x00);
    let stride = d(0x08);
    let capacity = d(0x0c);
    let slots = q(0x28);
    let mask = d(0x30);
    if !(0x1_0000..0x7fff_ffff_f000).contains(&storage)
        || !(0x1_0000..0x7fff_ffff_f000).contains(&slots)
        || !(0x40..=0x4000).contains(&stride)
        || capacity == 0
        || capacity > 16384
        || mask == 0
    {
        return None;
    }
    Some(RawPool { storage, slots, capacity, stride, mask })
}

pub(crate) fn read_ped_pool(base: usize) -> Option<RawPool> {
    let p = ptr(base + PED_POOL_PTR);
    if p == 0 {
        return None;
    }
    let mut raw = [0u8; 0x38];
    if !mem::bytes(p, &mut raw) {
        return None;
    }
    parse_ped_pool(&raw)
}

/// The title's own folder, from the path its imported GetModuleFileNameW gives it. The launcher answers with the
/// original file, not its cache copy, so this holds however the launcher was started.
fn title_folder() -> Option<PathBuf> {
    let base = crate::GAME_BASE.load(Acquire);
    if base == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let len = guarded(|| {
        let slot = crate::iat::import_slot(base, "api-ms-win-core-libraryloader-l1-2-0.dll", "GetModuleFileNameW")?;
        // SAFETY: `slot` is the title's own import entry of this function, filled when the title was loaded.
        let f = unsafe { *(slot as *const Option<unsafe extern "system" fn(*mut std::ffi::c_void, *mut u16, u32) -> u32>) }?;
        // SAFETY: a null module asks for the title's own path; the buffer holds 1024 units.
        Some(unsafe { f(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize)
    })
    .ok()
    .flatten()?;
    if len == 0 || len >= buf.len() {
        return None;
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..len])).parent().map(Path::to_path_buf)
}

/// The folders the title's files may be in, the surest first (order and files of Modmee `iris_live.inc` `game_roots`;
/// ours are the command line and the title's own answer).
pub(crate) fn game_roots() -> Vec<PathBuf> {
    use crate::game_roots_logic::{folder_of_arg, json_string, text_path};
    let mut roots = Vec::new();
    let mut add = |p: PathBuf| {
        if p.is_absolute() && !roots.contains(&p) {
            roots.push(p);
        }
    };
    let small = |p: PathBuf| fs::metadata(&p).ok().filter(|m| m.is_file() && m.len() <= 65536).and_then(|_| fs::read(&p).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
    if let Some(g) = std::env::var_os("LARP_GAME_DIR") {
        add(PathBuf::from(g));
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    for arg in std::env::args_os().skip(1) {
        if let Some(dir) = folder_of_arg(&arg.to_string_lossy()) {
            add(cwd.join(dir));
        }
    }
    if let Some(p) = title_folder() {
        add(p);
    }
    let mut saved = |dir: &Path| {
        if let Some(p) = small(dir.join("launcher-config.json")).and_then(|t| json_string(&t, "gameDir")) {
            add(PathBuf::from(p));
        }
        if let Some(t) = small(dir.join("game-dir.txt")) {
            add(PathBuf::from(text_path(&t)));
        }
    };
    let exe = std::env::current_exe().ok();
    let beside: Vec<&Path> = exe.iter().flat_map(|e| e.ancestors().skip(1).take(2)).collect();
    beside.iter().for_each(|d| saved(d));
    if let Some(own) = crate::beside("") {
        saved(&own);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        saved(&PathBuf::from(local).join("CNF-Larp"));
    }
    beside.iter().for_each(|d| add(d.to_path_buf()));
    roots
}

pub(crate) fn read_file_at(file: &mut File, off: u64, dst: &mut [u8]) -> bool {
    file.seek(SeekFrom::Start(off)).is_ok() && file.read_exact(dst).is_ok()
}


// ----------------------------------------------------------------------------------------------- ped appearance

/// A ped's drawable appearance list as `iris_native::scan_ped_eye` reads it: `n` items at `list + 272 * i`, their
/// material rows (3 LODs of 24 bytes each, 80 bytes per item) at `rows`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Appearance {
    pub(crate) pool: RawPoolCopy,
    pub(crate) ped: usize,
    pub(crate) tag: u32,
    pub(crate) dh: usize,
    pub(crate) list: usize,
    pub(crate) rows: usize,
    pub(crate) n: usize,
}

/// `RawPool` by value (it is not `Copy` upstream).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RawPoolCopy {
    pub(crate) storage: usize,
    pub(crate) slots: usize,
    pub(crate) capacity: u32,
    pub(crate) stride: u32,
    pub(crate) mask: u32,
}

pub(crate) fn ped_appearance(base: usize, ped: usize) -> Result<Appearance, String> {
    let p = read_ped_pool(base).ok_or("no ped pool")?;
    let pool = RawPoolCopy { storage: p.storage, slots: p.slots, capacity: p.capacity, stride: p.stride, mask: p.mask };
    if ped < pool.storage || (ped - pool.storage) % (pool.stride as usize) != 0 {
        return Err("ped is not in the ped pool".into());
    }
    let slot_idx = (ped - pool.storage) / (pool.stride as usize);
    if slot_idx >= pool.capacity as usize {
        return Err("ped slot past the pool capacity".into());
    }
    let tag = mem::u32(pool.slots + 4 * slot_idx).ok_or("appearance unreadable")?;
    if (tag & pool.mask) != pool.mask {
        return Err("ped slot is free".into());
    }
    let dh = ptr(ped + 40);
    let data = ptr(dh + 0x150);
    let list = ptr(data + 32);
    let rows = ptr(data + 48);
    let n = mem::u32(data + 28).ok_or("appearance unreadable")? as usize;
    let nr = mem::u32(data + 44).ok_or("appearance unreadable")? as usize;
    let cap_n = mem::u32(data + 24).ok_or("appearance unreadable")? as usize;
    let cap_r = mem::u32(data + 40).ok_or("appearance unreadable")? as usize;
    if dh == 0 || data == 0 || list == 0 || rows == 0 || n > 128 || nr != n || n > cap_n || nr > cap_r {
        return Err(format!("appearance layout: dh={dh:#x} data={data:#x} n={n} nr={nr} cap={cap_n}/{cap_r}"));
    }
    Ok(Appearance { pool, ped, tag, dh, list, rows, n })
}

/// Every material of `ped`'s items whose diffuse entry is one of `entries`, as `(index into entries, slot hash, material)`.
pub(crate) fn materials_on(base: usize, ped: usize, entries: &[usize]) -> Result<(Appearance, Vec<(usize, u32, Material)>), String> {
    let ap = ped_appearance(base, ped)?;
    let mut found = Vec::new();
    for i in 0..ap.n {
        if mem::u32(ap.list + 272 * i + 16).unwrap_or(0) == 0 {
            continue;
        }
        let slot = mem::u32(ap.list + 272 * i + 28).unwrap_or(0);
        for k in 0..3 {
            if let Some(m) = inspect_material(ap.rows + i * 80 + k * 24) {
                if let Some(at) = entries.iter().position(|&e| e != 0 && e == m.entry) {
                    found.push((at, slot, m));
                }
            }
        }
    }
    Ok((ap, found))
}

/// NPC-safe isolation check: no other ped in the ped pool aliases the shader, parameter block, descriptor or words of
/// any of `mats`, and `ap.ped` is still in the pool under its tag.
/// When `slots_filter` is non-empty, only inspects NPC items matching those MetaPed slot hashes (e.g. mask/hat slot),
/// cutting per-NPC reads ~20x and eliminating false-positive refusals on unrelated clothing.
pub(crate) fn independence_of(base: usize, ap: &Appearance, mats: &[Material], slots_filter: &[u32]) -> Result<(), String> {
    let Some(pool) = read_ped_pool(base) else { return Err("no ped pool".into()) };
    let mut seen = false;
    const BLOCK: usize = 256;
    let cap = pool.capacity as usize;
    let mut tag_buf = [0u8; BLOCK * 4];
    let mut i0 = 0usize;
    while i0 < cap {
        let n = BLOCK.min(cap - i0);
        let bulk = mem::bytes(pool.slots + i0 * 4, &mut tag_buf[..n * 4]);
        for j0 in 0..n {
            let i = i0 + j0;
            let tag = if bulk {
                u32::from_le_bytes(tag_buf[j0 * 4..j0 * 4 + 4].try_into().unwrap())
            } else {
                let Some(t) = mem::u32(pool.slots + 4 * i) else { continue };
                t
            };
            if (tag & pool.mask) != pool.mask {
                continue;
            }
            let p = pool.storage + i * (pool.stride as usize);
            if p == ap.ped {
                seen = tag == ap.tag;
                continue;
            }
            let dh = ptr(p + 40);
            if dh == 0 {
                continue;
            }
            if dh == ap.dh {
                return Err(format!("ped {p:#x} shares its drawable"));
            }
            for side in [0x150usize, 0x158usize] {
                let data = ptr(dh + side);
                let list = ptr(data + 32);
                let count = mem::u32(data + 28).unwrap_or(0) as usize;
                let cap_n = mem::u32(data + 24).unwrap_or(0) as usize;
                if data == 0 || list == 0 || count == 0 || count > 128 || count > cap_n {
                    continue;
                }
                for j in 0..count {
                    if !slots_filter.is_empty() {
                        let slot = mem::u32(list + 272 * j + 28).unwrap_or(0);
                        if slot != 0 && !slots_filter.contains(&slot) {
                            continue;
                        }
                    }
                    for off in [48usize, 72usize] {
                        let rows = ptr(data + off);
                        let rcnt = mem::u32(data + off - 4).unwrap_or(0) as usize;
                        let rcap = mem::u32(data + off - 8).unwrap_or(0) as usize;
                        if rows == 0 || rcnt <= j || rcap <= j {
                            continue;
                        }
                        let stride = if off == 48 { 80 } else { 96 };
                        for k in 0..3 {
                            if let Some(m) = inspect_material(rows + j * stride + k * 24) {
                                if mats.iter().any(|a| a.aliases(&m)) {
                                    return Err(format!("ped {p:#x} shares a material"));
                                }
                            }
                        }
                    }
                }
            }
        }
        i0 += n;
    }
    if seen { Ok(()) } else { Err("ped not found in the ped pool under its tag".into()) }
}

/// The ttdb pool files holding the game's textures (`data/ttdb/peds` of the game root and of each `pack/*`), the
/// `ttdb_peds*` ones first. Read-only.
pub(crate) fn find_texture_pools() -> Vec<PathBuf> {
    for root in game_roots() {
        let mut dirs = vec![root.join("data").join("ttdb").join("peds")];
        if let Ok(rd) = fs::read_dir(root.join("pack")) {
            for ent in rd.flatten().take(512) {
                dirs.push(ent.path().join("data").join("ttdb").join("peds"));
            }
        }
        let (mut first, mut other) = (Vec::new(), Vec::new());
        for dir in dirs {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for ent in rd.flatten() {
                let path = ent.path();
                let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if path.is_file() && name.ends_with(".ttpf") {
                    if name.starts_with("ttdb_peds") { first.push(path) } else { other.push(path) }
                }
            }
        }
        first.extend(other);
        if !first.is_empty() {
            return first;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ped_pool_reads_1021_pool_header_offsets() {
        let mut raw = [0u8; 0x38];
        raw[0x00..0x08].copy_from_slice(&0x0000_000e_6240_0000u64.to_le_bytes());
        raw[0x08..0x0c].copy_from_slice(&0x1800u32.to_le_bytes());
        raw[0x0c..0x10].copy_from_slice(&256u32.to_le_bytes());
        raw[0x28..0x30].copy_from_slice(&0x0000_000e_6200_0000u64.to_le_bytes());
        raw[0x30..0x34].copy_from_slice(&0x80u32.to_le_bytes());
        let p = parse_ped_pool(&raw).expect("valid 1.0.2.1 PoolHeader");
        assert_eq!(p.storage, 0x0000_000e_6240_0000);
        assert_eq!(p.stride, 0x1800);
        assert_eq!(p.capacity, 256);
        assert_eq!(p.slots, 0x0000_000e_6200_0000);
        assert_eq!(p.mask, 0x80);
    }
}
