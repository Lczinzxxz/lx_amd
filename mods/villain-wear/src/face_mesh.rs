//! LOD0 protagonist head mesh vertex sculpting runtime (jaw, chin, cheeks, nose, lips).
//!
//! Adapted from Modmee Character Editor v0.37.1 (`facemesh.inc`, `sculpt.inc`,
//! GPL-3.0-or-later, <https://github.com/Modmee/modmee-character-editor>).
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.
//!
//! Walks the active ped's appearance draw list (`ped+0x28 -> handler+0x150 -> appearance+0x30`)
//! two pointer steps into resource memory to locate the LOD0 protagonist head vertex blob
//! (`FM_SIG_L0 = 0x03d6c42600004042`), snapshots its original quantized 8-byte vertex words at
//! `+0x80`, writes deformed vertices in place, and restores the original words on reset/unload.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cac_body_pure::face as fp;
use cac_body_pure::face_mesh::{self as fm, HeadHeader, Landmarks, FM_SIG_L0};

use crate::mem;

const RVA_PLAYER_PED: usize = 0x0ab5_6e38;
const RVA_PAUSE_BYTE: usize = 0x0744_6278;

const NAT_GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7;
const NAT_IS_PLAYER_SWITCH_IN_PROGRESS: u64 = 0xAD68_86E2_12DF_34E0;
const NAT_CHARACTER_SWAP_ACTIVE: u64 = 0xDDDB_538E_4C47_4272;

const QUIET_MS: u64 = 8_000;
const TICK_GAP_MS: u64 = 1_000;
const SHARED_CHECK_MS: u64 = 1_000;

#[inline]
fn plain_ptr(v: usize) -> bool {
    (0x1_0000..0x7fff_ffff_f000).contains(&v) && (v & 7) == 0
}

fn read_node_ptrs(addr: usize, out: &mut [usize; 128]) -> usize {
    let mut raw = [0u8; 0x400];
    let len = if mem::bytes(addr, &mut raw) {
        0x400
    } else {
        let rem = (0x1000 - (addr & 0xfff)).min(0x400) & !7;
        if rem >= 8 && mem::bytes(addr, &mut raw[..rem]) { rem } else { 0 }
    };
    let n = len / 8;
    for i in 0..n {
        out[i] = usize::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
    }
    n
}

/// Lucia's or Jason's own LOD0 head.
fn is_l0_head_blob(addr: usize) -> Option<HeadHeader> {
    if (addr & 0xf) != 0 || !plain_ptr(addr) || mem::u64(addr)? != FM_SIG_L0 {
        return None;
    }
    header_at(addr)
}

/// The header of a vertex blob in the heads' format, whoever's it is.
fn header_at(addr: usize) -> Option<HeadHeader> {
    if (addr & 0xf) != 0 || !plain_ptr(addr) || mem::u32(addr)? != FM_SIG_L0 as u32 {
        return None;
    }
    let mut hdr = [0u8; 0x80];
    if !mem::bytes(addr, &mut hdr) {
        return None;
    }
    fm::parse_header(&hdr)
}

/// Pointer levels and pointers looked at below a ped's piece models when its LOD0 head blob is searched for.
const HEAD_WALK_LEVELS: usize = 3;
const HEAD_WALK_MAX_SEEN: usize = 20_000;
/// Vertices a head other than the leads' has at most.
const OTHER_HEAD_MAX: usize = 60_000;

/// MetaPed slot hash for the character head/face piece (`appearance + 0x20` list, `+0x1c`).
const FACE_SLOT: u32 = 0xea24_b45e;

/// Walks `roots` up to `HEAD_WALK_LEVELS` pointer hops until `match_ptr` returns `Some`.
fn walk_roots_until<T>(
    roots: &[usize],
    readable: &impl Fn(usize) -> bool,
    mut match_ptr: impl FnMut(usize) -> Option<T>,
) -> Option<T> {
    if roots.is_empty() {
        return None;
    }
    let mut seen: HashSet<usize> = HashSet::with_capacity(roots.len().max(64));
    let mut level: Vec<usize> = Vec::with_capacity(roots.len());
    for &m in roots {
        if readable(m) && seen.insert(m) {
            if let Some(hit) = match_ptr(m) {
                return Some(hit);
            }
            level.push(m);
        }
    }
    let mut a = [0usize; 128];
    for _ in 0..HEAD_WALK_LEVELS {
        let mut next = Vec::new();
        for &at in &level {
            let n = read_node_ptrs(at, &mut a);
            for &p in &a[..n] {
                if seen.len() >= HEAD_WALK_MAX_SEEN || !readable(p) || !seen.insert(p) {
                    continue;
                }
                if let Some(hit) = match_ptr(p) {
                    return Some(hit);
                }
                next.push(p);
            }
        }
        level = next;
    }
    None
}

fn make_readable() -> Option<impl Fn(usize) -> bool> {
    // Under PengVIn (Linux), `mem::is_readable` hits host userspace checks with zero `/proc/self/maps` parse.
    // On Windows / standalone, `vmas_snapshot()` is lazy on-demand `VirtualQuery`.
    #[cfg(target_os = "linux")]
    let vmas = if crate::host().is_some() { None } else { Some(mem::vmas_snapshot()?) };
    #[cfg(not(target_os = "linux"))]
    let vmas = Some(mem::vmas_snapshot()?);
    Some(move |v: usize| -> bool {
        if !plain_ptr(v) {
            return false;
        }
        match &vmas {
            Some(vm) => vm.of(v).is_some_and(|m| m.2),
            None => mem::is_readable(v, 8),
        }
    })
}

struct PedPieces {
    raw_el: Vec<u8>,
    cnt: usize,
    face_roots: Vec<usize>,
}

impl PedPieces {
    fn all_roots(&self) -> Vec<usize> {
        let mut all = Vec::with_capacity(self.cnt * 3);
        for e in 0..self.cnt {
            for l in 0..3usize {
                let off = e * 80 + l * 24;
                all.push(usize::from_le_bytes(self.raw_el[off..off + 8].try_into().unwrap()));
            }
        }
        all
    }
}

fn read_ped_pieces(ped: usize) -> Option<PedPieces> {
    if !plain_ptr(ped) {
        return None;
    }
    let handler = mem::u64(ped + 0x28)? as usize;
    if !plain_ptr(handler) {
        return None;
    }
    let app = mem::u64(handler + 0x150)? as usize;
    if !plain_ptr(app) {
        return None;
    }
    let cnt = mem::u32(app + 0x28)? as usize;
    let arr = mem::u64(app + 0x30)? as usize;
    if cnt == 0 || cnt > 64 || !plain_ptr(arr) {
        return None;
    }
    let mut raw_el = vec![0u8; cnt * 80];
    if !mem::bytes(arr, &mut raw_el) {
        return None;
    }
    let mut face_roots = Vec::with_capacity(4);
    let list_cnt = mem::u32(app + 0x1c).unwrap_or(0) as usize;
    let list_ptr = mem::u64(app + 0x20).unwrap_or(0) as usize;
    if list_cnt > 0 && list_cnt <= 64 && plain_ptr(list_ptr) {
        for e in 0..cnt.min(list_cnt) {
            if mem::u32(list_ptr + e * 0x110 + 0x1c) == Some(FACE_SLOT) {
                let model = usize::from_le_bytes(raw_el[e * 80..e * 80 + 8].try_into().unwrap());
                face_roots.push(model);
            }
        }
    }
    Some(PedPieces { raw_el, cnt, face_roots })
}

/// Walks `ped`'s appearance piece models (starting with the `FACE_SLOT` LOD0 piece to avoid walking all 64 garments,
/// falling back to all pieces only if needed) to find its LOD0 head vertex blob.
/// Uses `mem::is_readable` directly when running under the PengVIn host (avoiding synchronous `/proc/self/maps` stalls).
fn find_ped_head_blob(ped: usize) -> Option<(usize, HeadHeader)> {
    let pieces = read_ped_pieces(ped)?;
    let readable = make_readable()?;
    let check = |p: usize| (p & 0xf == 0).then(|| is_l0_head_blob(p).map(|hdr| (p, hdr))).flatten();
    if let Some(hit) = walk_roots_until(&pieces.face_roots, &readable, check) {
        return Some(hit);
    }
    if let Some(hit) = walk_roots_until(&pieces.all_roots(), &readable, check) {
        return Some(hit);
    }
    // another character's head has its own vertex count, so another signature: the most detailed blob of the face piece
    // that is shaped like a face
    let mut best: Option<(usize, HeadHeader)> = None;
    let _ = walk_roots_until(&pieces.face_roots, &readable, |p| {
        if let Some(hdr) = header_at(p).filter(|h| h.count <= OTHER_HEAD_MAX && best.is_none_or(|b| h.count > b.1.count)) {
            let pos: Option<Vec<[f64; 3]>> = read_words(p, hdr.count).map(|w| w.iter().map(|&q| fm::decode_pos(&hdr, q)).collect());
            if pos.is_some_and(|pos| fm::detect_landmarks(&pos).is_some()) {
                best = Some((p, hdr));
            }
        }
        None::<()>
    });
    best
}

/// Checks whether `ped` reaches `target_head` through its `FACE_SLOT` model (or all pieces when no `FACE_SLOT` entry
/// exists).
fn ped_uses_head(ped: usize, target_head: usize, readable: &impl Fn(usize) -> bool) -> bool {
    let Some(pieces) = read_ped_pieces(ped) else {
        return false;
    };
    let check = |p: usize| (p == target_head).then_some(());
    if !pieces.face_roots.is_empty() {
        walk_roots_until(&pieces.face_roots, readable, check).is_some()
    } else {
        walk_roots_until(&pieces.all_roots(), readable, check).is_some()
    }
}

/// The words into the head (memory only). The renderer is told separately (`refresh`), so a renderer that is not ready
/// yet never makes the words be worked out and written again (Modmee face_display.inc: only the present is retried).
fn put_words(blob_at: usize, words: &[u64]) -> bool {
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 8) };
    mem::write_bytes(blob_at + 0x80, bytes)
}

/// The renderer may keep its own copy (VODKA): hand it the whole blob, header included, as Modmee fm_present does.
/// False = not ready, ask again later.
fn refresh(blob_at: usize, count: usize) -> bool {
    crate::platform::mesh_written(blob_at, 0x80 + count * 8)
}

fn read_words(blob_at: usize, count: usize) -> Option<Vec<u64>> {
    let mut raw = vec![0u8; count * 8];
    if !mem::bytes(blob_at + 0x80, &mut raw) {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for ch in raw.chunks_exact(8) {
        out.push(u64::from_le_bytes(ch.try_into().unwrap()));
    }
    Some(out)
}

struct CachedHead {
    at: usize,
    hdr: HeadHeader,
    orig: Vec<u64>,
    pos: Vec<[f64; 3]>,
    lm: Landmarks,
    applied_sig: Vec<u32>,
    mine: bool,
    /// A few (vertex, word) pairs of the written shape: the game can reload the head in place (same address and header),
    /// which puts the stock words back without telling us.
    probe: Vec<(usize, u64)>,
    /// The words we last wrote (what the head must still hold before anything is written over it).
    last: Vec<u64>,
    /// The head holds the wanted words but the renderer has not taken them yet: only the refresh is asked again.
    refresh_due: bool,
}

/// Reads the head's whole word block right before a write or restore (Modmee facemesh.inc fm_head_there + fm_holds):
/// the header must still be this head's and the words must be the game's own or exactly what we left. Foreign = a freed
/// or reloaded blob: the caller drops the head and searches again. None = unreadable (treated as Foreign).
fn verdict(h: &CachedHead) -> fm::Held {
    if header_at(h.at) != Some(h.hdr) {
        return fm::Held::Foreign;
    }
    match read_words(h.at, h.hdr.count) {
        Some(now) => fm::held(&now, &h.orig, h.mine.then_some(h.last.as_slice())),
        None => fm::Held::Foreign,
    }
}

/// A head that no longer holds what it should: forget it and the search that found it.
fn drop_head(st: &mut State, at: usize, why: &str) {
    crate::log(&format!("face_mesh: head at {at:#x} {why} - nothing written, searching for it again"));
    st.heads.remove(&at);
    st.found = None;
    st.missed = None;
}

/// Up to 8 vertices the sculpt moved, spread over the head.
fn probe_of(orig: &[u64], deformed: &[u64]) -> Vec<(usize, u64)> {
    let moved: Vec<usize> = (0..deformed.len()).filter(|&i| orig.get(i) != deformed.get(i)).collect();
    let step = (moved.len() / 8).max(1);
    moved.iter().step_by(step).take(8).map(|&i| (i, deformed[i])).collect()
}

/// Whether the head still holds the written shape (a fault reads as not held, so the shape is written again).
fn probe_holds(at: usize, probe: &[(usize, u64)]) -> bool {
    probe.iter().all(|&(i, w)| mem::u64(at + 0x80 + i * 8) == Some(w))
}

#[derive(Default)]
struct State {
    heads: HashMap<usize, CachedHead>,
    /// Original and last-written vertex words per head address so re-scanning after a quiet window never treats our
    /// already-written deformation as the title's stock head.
    ours: HashMap<usize, (HeadHeader, Vec<u64>, Vec<u64>)>,
    last_write: Option<Instant>,
    /// The last head found: (ped, its appearance array, head at, header). Reused while the ped and its array stay
    /// and the head still reads as that head, so the search does not run every tick.
    found: Option<(usize, usize, usize, HeadHeader)>,
    /// The last search that found no head: (ped, its appearance array, when). The same ped and array are not searched
    /// again for `MISS_RETRY`, since a search holds the script thread 20-60 ms (scotty 12-17: a stutter every 0.5 s).
    missed: Option<(usize, usize, Instant)>,
    last_tick_ms: u64,
    quiet_until_ms: u64,
    last_player_model: u64,
    last_shared_check_ms: u64,
    shared_cache: Option<(usize, bool)>,
    /// Why the face sliders of the mesh do nothing, as last logged: (ped, why).
    said: Option<(usize, &'static str)>,
}

/// Logs once per ped why its jaw, chin, cheek, nose and lip sliders do nothing.
fn say_idle(st: &mut State, ped: usize, model: u64, why: &'static str) {
    if st.said != Some((ped, why)) {
        st.said = Some((ped, why));
        crate::log(&format!("face_mesh: jaw, chin, cheeks, nose and lips do nothing on model {model:#018x}: {why}"));
    }
}

const MISS_RETRY: Duration = Duration::from_secs(10);

/// `ped`'s appearance piece array (3 reads), the key the found head is kept under.
fn appearance_array(ped: usize) -> Option<usize> {
    if !plain_ptr(ped) {
        return None;
    }
    let handler = mem::u64(ped + 0x28)? as usize;
    if !plain_ptr(handler) {
        return None;
    }
    let app = mem::u64(handler + 0x150)? as usize;
    if !plain_ptr(app) {
        return None;
    }
    Some(mem::u64(app + 0x30)? as usize)
}

/// The head of `ped`: the one found last time while still valid, else a search.
fn head_of(st: &mut State, ped: usize) -> Option<(usize, HeadHeader)> {
    let arr = appearance_array(ped)?;
    if let Some((p, a, at, hdr)) = st.found {
        if p == ped && a == arr && header_at(at) == Some(hdr) {
            return Some((at, hdr));
        }
    }
    if st.missed.is_some_and(|(p, a, t)| p == ped && a == arr && t.elapsed() < MISS_RETRY) {
        return None;
    }
    let Some((at, hdr)) = find_ped_head_blob(ped) else {
        st.missed = Some((ped, arr, Instant::now()));
        return None;
    };
    st.missed = None;
    st.found = Some((ped, arr, at, hdr));
    Some((at, hdr))
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

fn native_active(hash: u64) -> bool {
    crate::vise_link::invoke(hash, &[]).is_some_and(|r| r[0] & 1 != 0)
}

fn loading_or_switching(base: usize) -> bool {
    if crate::vise_link::save_loading(base) || crate::model_swap::busy() {
        return true;
    }
    if !matches!(mem::u8(base + RVA_PAUSE_BYTE), Some(0 | 1)) {
        return true;
    }
    native_active(NAT_GET_IS_LOADING_SCREEN_ACTIVE)
        || native_active(NAT_IS_PLAYER_SWITCH_IN_PROGRESS)
        || native_active(NAT_CHARACTER_SWAP_ACTIVE)
}

fn quiet_trigger(
    now: u64,
    last_tick_ms: u64,
    last_player_model: u64,
    player_model: u64,
    loading_or_switching: bool,
) -> bool {
    loading_or_switching
        || (last_tick_ms != 0 && now.saturating_sub(last_tick_ms) > TICK_GAP_MS)
        || (player_model != 0 && last_player_model != 0 && player_model != last_player_model)
}

fn clear_cached_scans(st: &mut State) {
    st.heads.clear();
    st.found = None;
    st.missed = None;
    st.shared_cache = None;
    st.last_shared_check_ms = 0;
}

fn head_is_shared(
    st: &mut State,
    base: usize,
    target_ped: usize,
    player_ped: usize,
    copy_ped: usize,
    model: u64,
    head: usize,
    now: u64,
    force_check: bool,
) -> bool {
    if model == 0 {
        return true;
    }
    if !force_check {
        if let Some((cached_head, cached_shared)) = st.shared_cache {
            if cached_head == head && now.saturating_sub(st.last_shared_check_ms) < SHARED_CHECK_MS {
                return cached_shared;
            }
        }
    }
    let parlor = crate::preview_copy::PARLOR_PED.load(std::sync::atomic::Ordering::Acquire);
    let live_peds = crate::preview_copy::live_peds_with_models(base);
    let candidates: Vec<usize> = live_peds
        .into_iter()
        .filter_map(|(p, m)| {
            (p != 0
                && m == model
                && p != target_ped
                && p != player_ped
                && p != copy_ped
                && p != parlor
                && !crate::preview_copy::is_our_ped(p))
            .then_some(p)
        })
        .collect();
    let shared = if candidates.is_empty() {
        false
    } else if let Some(readable) = make_readable() {
        candidates.into_iter().any(|p| ped_uses_head(p, head, &readable))
    } else {
        true
    };
    let was_shared = st.shared_cache;
    st.last_shared_check_ms = now;
    st.shared_cache = Some((head, shared));
    if shared && was_shared != Some((head, true)) {
        crate::log(&format!(
            "face_mesh: head at {head:#x} is shared with another live NPC (model {model:#x}) - mesh edits paused"
        ));
    }
    shared
}

fn restore_shared_head(st: &mut State, blob_at: usize) {
    let Some(h) = st.heads.get_mut(&blob_at) else { return };
    if !h.mine {
        return;
    }
    match verdict(h) {
        fm::Held::Foreign => {
            st.ours.remove(&blob_at);
            drop_head(st, blob_at, "does not hold what was left in it");
        }
        fm::Held::Stock => {
            h.mine = false;
            h.applied_sig.clear();
            h.probe.clear();
            h.last.clear();
            h.refresh_due = false;
            st.ours.remove(&blob_at);
        }
        fm::Held::Ours => {
            if put_words(h.at, &h.orig) {
                let _ = refresh(h.at, h.hdr.count);
                h.mine = false;
                h.applied_sig.clear();
                h.probe.clear();
                h.last.clear();
                h.refresh_due = false;
                st.ours.remove(&blob_at);
            }
        }
    }
}

/// The LOD0 head is the model's resource, shared by every ped of that model: the sculpt is the lead's face, so the player
/// and the menu's preview copy show it together (as Keep would), and a world clone of the lead shows it too. Moving every
/// slider back to 0 writes the stock words back.
#[allow(clippy::too_many_arguments)]
fn apply_to_ped(
    st: &mut State,
    base: usize,
    target_ped: usize,
    player_ped: usize,
    copy_ped: usize,
    target_model: u64,
    vals: &fp::Values,
    now: u64,
) {
    let active = fm::any_mesh_active(vals);
    // no slider set and no head of ours to put back: nothing to do, so no search (a search costs 20-60 ms on the
    // script thread and finds nothing on some heads, so it ran every 500 ms)
    if !active && !st.heads.values().any(|h| h.mine || h.refresh_due) {
        return;
    }
    let sig = fm::mesh_signature(vals);
    let Some((blob_at, hdr)) = head_of(st, target_ped) else {
        if active {
            say_idle(st, target_ped, target_model, "no head found that can be shaped");
        }
        return;
    };

    // Ensure original vertex snapshot is cached
    if !st.heads.contains_key(&blob_at) {
        if !active {
            return;
        }
        let Some(words) = read_words(blob_at, hdr.count) else { return };
        let (orig, mine, last) = match st.ours.get(&blob_at) {
            Some((saved_hdr, saved_orig, saved_last)) if *saved_hdr == hdr && words == *saved_last => {
                (saved_orig.clone(), true, saved_last.clone())
            }
            _ => {
                st.ours.remove(&blob_at);
                (words, false, Vec::new())
            }
        };
        let pos: Vec<[f64; 3]> = orig.iter().map(|&q| fm::decode_pos(&hdr, q)).collect();
        let Some(lm) = fm::detect_landmarks(&pos) else {
            return say_idle(st, target_ped, target_model, "its head is not shaped as expected");
        };
        st.said = None;
        let whose = if is_l0_head_blob(blob_at).is_some() { "a lead's" } else { "another character's" };
        crate::log(&format!("face_mesh: bound {whose} LOD0 head at {blob_at:#x} ({} verts)", hdr.count));
        st.heads.insert(
            blob_at,
            CachedHead { at: blob_at, hdr, orig, pos, lm, applied_sig: Vec::new(), mine, probe: Vec::new(), last, refresh_due: false },
        );
    }

    let Some(h) = st.heads.get_mut(&blob_at) else { return };
    if h.hdr != hdr {
        // Blob was reallocated/reloaded by the title
        st.heads.remove(&blob_at);
        st.ours.remove(&blob_at);
        return;
    }
    if !active {
        if h.mine {
            match verdict(h) {
                fm::Held::Foreign => {
                    st.ours.remove(&blob_at);
                    return drop_head(st, blob_at, "does not hold what was left in it");
                }
                fm::Held::Stock => {}
                fm::Held::Ours => {
                    if !put_words(h.at, &h.orig) {
                        return;
                    }
                }
            }
            h.mine = false;
            h.applied_sig.clear();
            h.last.clear();
            h.refresh_due = true;
            st.ours.remove(&blob_at);
        }
        if h.refresh_due {
            if verdict(h) == fm::Held::Foreign {
                st.ours.remove(&blob_at);
                return drop_head(st, blob_at, "does not hold what was left in it");
            }
            h.refresh_due = !refresh(h.at, h.hdr.count);
        }
        return;
    }
    let already_shared = st.shared_cache == Some((blob_at, true));
    if h.mine && h.applied_sig == sig {
        if head_is_shared(st, base, target_ped, player_ped, copy_ped, target_model, blob_at, now, false) {
            restore_shared_head(st, blob_at);
            return;
        }
        let Some(h) = st.heads.get_mut(&blob_at) else { return };
        if h.refresh_due {
            // the words stand: only the renderer is asked again, the head is not re-deformed or rewritten
            if verdict(h) != fm::Held::Ours {
                st.ours.remove(&blob_at);
                return drop_head(st, blob_at, "does not hold what was left in it");
            }
            h.refresh_due = !refresh(h.at, h.hdr.count);
            return;
        }
        if probe_holds(h.at, &h.probe) {
            return;
        }
        crate::log(&format!("face_mesh: head at {:#x} was reloaded in place, sculpt written again", h.at));
    }
    if head_is_shared(st, base, target_ped, player_ped, copy_ped, target_model, blob_at, now, !already_shared) {
        restore_shared_head(st, blob_at);
        return;
    }
    let Some(h) = st.heads.get_mut(&blob_at) else { return };
    // right before the write: the head must hold the title's words or exactly ours, else it is not written over
    if verdict(h) == fm::Held::Foreign {
        st.ours.remove(&blob_at);
        return drop_head(st, blob_at, "does not hold the title's words or ours");
    }
    let deformed = fm::deform_vertices(&h.hdr, &h.orig, &h.pos, &h.lm, vals);
    if put_words(h.at, &deformed) {
        h.mine = true;
        h.applied_sig = sig;
        h.probe = probe_of(&h.orig, &deformed);
        st.ours.insert(h.at, (h.hdr, h.orig.clone(), deformed.clone()));
        h.last = deformed;
        h.refresh_due = !refresh(h.at, h.hdr.count);
    }
}

pub fn tick() {
    let base = crate::preview_copy::base();
    if base == 0 {
        return;
    }
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let now = crate::preview_copy::now_ms();
    let player_ped = mem::u64(base + RVA_PLAYER_PED).unwrap_or(0) as usize;
    let player_model = if player_ped != 0 {
        crate::face_sculpt::model_of(player_ped).unwrap_or(0)
    } else {
        0
    };
    let switching = loading_or_switching(base);
    let triggered = quiet_trigger(now, st.last_tick_ms, st.last_player_model, player_model, switching);
    st.last_tick_ms = now;
    if player_model != 0 {
        st.last_player_model = player_model;
    }
    if triggered {
        if now >= st.quiet_until_ms && (!st.heads.is_empty() || st.found.is_some()) {
            crate::log("face_mesh: load, character switch, or tick gap - resting 8 s before re-scanning head");
        }
        st.quiet_until_ms = now.saturating_add(QUIET_MS);
        clear_cached_scans(&mut st);
    }
    if switching || now < st.quiet_until_ms {
        return;
    }

    let menu_open = crate::preview_copy::WANT.load(std::sync::atomic::Ordering::Relaxed);
    let debounce = if menu_open { Duration::from_millis(80) } else { Duration::from_millis(500) };
    if st.last_write.is_some_and(|t| t.elapsed() < debounce) {
        return;
    }
    st.last_write = Some(Instant::now());

    let (vals, vals_model, face_on) = {
        let g = fp::lock();
        (g.values, g.model, g.enabled)
    };
    let copy_ped = crate::preview_copy::COPY_PED.load(std::sync::atomic::Ordering::Acquire);
    let target_ped = if menu_open { copy_ped } else { player_ped };
    // the values are one model's (loaded by `face_sculpt` at start and on every model switch from that model's file):
    // never written onto another character's head, as after a Lucia <-> Jason switch with the menu closed
    if target_ped != 0 {
        if !face_on {
            apply_to_ped(&mut st, base, target_ped, player_ped, copy_ped, 0, &fp::Values::default(), now); // switched off: what we wrote is put back
        } else if let Some(target_model) = crate::face_sculpt::model_of(target_ped) {
            if fm::values_fit(vals_model, Some(target_model)) {
                apply_to_ped(&mut st, base, target_ped, player_ped, copy_ped, target_model, &vals, now);
            } else if fm::any_mesh_active(&vals) {
                say_idle(&mut st, target_ped, target_model, "the sliders are set for another model");
            }
        }
    }
}

pub fn unload() {
    if let Ok(mut st) = STATE.try_lock() {
        for h in st.heads.values_mut() {
            if h.mine && verdict(h) == fm::Held::Ours && put_words(h.at, &h.orig) {
                let _ = refresh(h.at, h.hdr.count);
                h.mine = false;
            }
        }
        st.heads.clear();
        st.ours.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_trigger_conditions() {
        assert!(!quiet_trigger(1_000, 0, 0, 0x1111, false));
        assert!(!quiet_trigger(2_000, 1_000, 0x1111, 0x1111, false));
        assert!(quiet_trigger(2_001, 1_000, 0x1111, 0x1111, false));
        assert!(quiet_trigger(1_100, 1_000, 0x1111, 0x2222, false));
        assert!(!quiet_trigger(1_100, 1_000, 0x1111, 0, false));
        assert!(quiet_trigger(1_100, 1_000, 0x1111, 0x1111, true));
    }
}
