//! Per-character fur copies (findings/EA-per-character-copies.md; owner 12-18: "All fur should look right on both
//! characters"). Lucia wears her own model of each male-only fur piece, so the stock male model Jason wears is never
//! shared with her fit and never written.
//!
//! The copies are our own fitted models (`villain-wear-furcopies/`, built by tools/furcopy/make.py): per model three
//! loose resources `<copy>{,+hi,+lo}.zdd`, named `_mr1_` -> `_fx1_`. Method facts (addresses re-checked against our
//! exe, code our own) from the ExtendedShops 1.1.3 research notes ("Per-character copies").
//!
//! - Start (script thread, once): each file is opened by the RawStreamer (`[0x7BC7FC0]`, vtable +0x2A8, path ->
//!   u16 file id) and given a streaming slot (`RegisterStreamingFile` 0x258E220). The original's asset registry
//!   value (`{drawable, +lo, +hi, word}` murmurs, lookup 0x257FE90 on `[0x9DC62C8]`) is read and checked, then
//!   copied with the copy's names into never-freed memory.
//! - The copies are worn as items of their own: add_items makes a hidden female item for every item that names one
//!   of these models (`add_items_logic` "female fur items") whose elements name the copy, and the dress paths put
//!   Lucia in it. The registry lookup answers a copy's own hash with the copy's value (the title's registry does not
//!   hold our names). An original's hash is never answered with a copy: Jason's items name the original and only
//!   ever draw it; nothing guesses a look's body.
//! - Model data 0x694620 (strand parts) is asked under the copy's hash: answered as the original, so the fur strands
//!   stay (they are still shared and fitted in place by `mesh_patch`).
//!
//! `fur_copies = off` in villain-wear-render.txt turns it off (default on).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering::*};

use crate::hook::{self, Regs};

pub const KEY: &str = "fur_copies";
pub const DIR: &str = "villain-wear-furcopies";
pub const LIST: &str = "copies.tsv";

const RAW_STREAMER: usize = 0x07BC_7FC0;
const RAW_VT_ENTRY: usize = 0x2A8;
const REGISTER_FILE: usize = 0x0258_E220;
const REG_LOOKUP: usize = 0x0257_FE90;
const REG_LOOKUP_PROLOGUE: [u8; 5] = [0x48, 0x89, 0xD0, 0x89, 0xCA]; // mov rax, rdx; mov edx, ecx
const REG_TABLE: usize = 0x09DC_62C8;
const MODEL_DATA: usize = 0x0069_4620;
const MODEL_DATA_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x41, 0x56, 0x56]; // push r15; push r14; push rsi
/// Script ticks to keep asking for the registry before giving up (the registry is filled at boot).
const MAX_TRIES: u32 = 600;
/// A strand part's LOD parts: 0x2BD1980 (out {pointer, count, pad}, strand hash) (ExtendedShops 1.1.3 facts).
const STRAND_LODS: usize = 0x02BD_1980;
/// Ticks between strand-list reads, and how many reads are tried.
const STRAND_EVERY: u32 = 300;
const STRAND_READS: u32 = 20;
const COLOUR_AFTER_MS: [u64; 2] = [1_500, 5_000];
const COLOUR_GAP_MS: u64 = 10_000;
/// The strand store (type 88 `zsm`, SecMotionStore): module object, its part name map (entries +0x80 `{hash, slot,
/// next}`, buckets +0x90, bucket count +0x98).
const STRAND_MODULE: usize = 0x0925_1178;
/// The strand LOD table read by `STRAND_LODS`: u32 groups, u32 used, then the groups (16 control bytes + 16 entries of
/// 0x28 `{part hash, 3 LOD hashes, word}`); the title grows it once used reaches groups * 13.92.
const LOD_TABLE: usize = 0x07BE_02B0;
const LOD_GROUP: usize = 0x290;
pub const STRANDS: &str = "strands.tsv";

/// One model: the original's and the copy's murmurs (`name`, `name+lo`, `name+hi`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub copy: String,
    pub original: String,
    pub orig: [u64; 3],
    pub copy_h: [u64; 3],
    pub files: Vec<String>,
    /// The garment kit folder (`villain-wear-garments/<kit>/`, `garment_studio = on`) the files are in; None = the fur
    /// copies' own folder.
    pub kit: Option<String>,
}

impl Model {
    /// Where the model's file `f` is: a kit's own folder under `garments`, else `fur` (the fur copies' folder).
    pub fn file_path(&self, fur: &Path, garments: &Path, f: &str) -> PathBuf {
        match &self.kit {
            Some(k) => garments.join(k).join(f),
            None => fur.join(f),
        }
    }
}

/// The garment kits under `garments` (`villain-wear-garments/<kit>/copies.tsv`, written by the Garment Studio in the
/// fur-copies format): every kit whose three files of each part are there. Folders that are not kits are skipped.
/// `taken`: copy murmurs already used by other models (a kit never replaces one). Pure apart from reading `garments`.
pub fn kit_models(garments: &Path, taken: &[u64]) -> (Vec<Model>, Vec<String>) {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(garments).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.join(LIST).is_file()).collect()).unwrap_or_default();
    dirs.sort();
    let (mut out, mut warn): (Vec<Model>, Vec<String>) = (Vec::new(), Vec::new());
    for d in dirs {
        let Some(name) = d.file_name().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.')).map(str::to_string) else { continue };
        let Ok(text) = std::fs::read_to_string(d.join(LIST)) else { continue };
        let (models, w) = parse_list_of(&text, Some(&name));
        warn.extend(w.into_iter().map(|w| format!("{name}: {w}")));
        for m in models {
            if let Some(f) = m.files.iter().find(|f| !d.join(f).is_file()) {
                warn.push(format!("{name}: {f} is missing, kit part left out"));
            } else if taken.contains(&m.copy_h[0]) || out.iter().any(|o| o.copy_h[0] == m.copy_h[0]) {
                warn.push(format!("{name}: {} is already registered, left out", m.copy));
            } else {
                out.push(m);
            }
        }
    }
    (out, warn)
}

/// copies.tsv: `copy<TAB>suffix<TAB>original<TAB>copy_murmur<TAB>original_murmur<TAB>sha` per file, suffix `-`,
/// `+hi` or `+lo`. Models missing a file are left out (warning).
pub fn parse_list(text: &str) -> (Vec<Model>, Vec<String>) {
    parse_list_of(text, None)
}

/// `parse_list` for the copies.tsv of a garment kit (`kit` = its folder name); the rows are the same format.
pub fn parse_list_of(text: &str, kit: Option<&str>) -> (Vec<Model>, Vec<String>) {
    let mut out: Vec<Model> = Vec::new();
    let mut seen: Vec<(String, u8)> = Vec::new();
    let mut warn = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let hex = |s: &str| u64::from_str_radix(s, 16).ok();
        let (Some(copy), Some(sfx), Some(orig), Some(ch), Some(oh)) =
            (f.first(), f.get(1), f.get(2), f.get(3).and_then(|s| hex(s)), f.get(4).and_then(|s| hex(s)))
        else {
            warn.push(format!("{LIST} line {}: unreadable", n + 1));
            continue;
        };
        let slot = match *sfx {
            "-" => 0,
            "+lo" => 1,
            "+hi" => 2,
            _ => {
                warn.push(format!("{LIST} line {}: suffix {sfx}", n + 1));
                continue;
            }
        };
        let m = match out.iter_mut().find(|m| m.copy == *copy) {
            Some(m) => m,
            None => {
                out.push(Model { copy: copy.to_string(), original: orig.to_string(), orig: [0; 3], copy_h: [0; 3], files: Vec::new(), kit: kit.map(str::to_string) });
                out.last_mut().unwrap()
            }
        };
        m.orig[slot] = oh;
        m.copy_h[slot] = ch;
        m.files.push(format!("{copy}{}.zdd", if slot == 0 { "" } else { sfx }));
        seen.push((copy.to_string(), slot as u8));
    }
    out.retain(|m| {
        let whole = (0..3).all(|s| seen.iter().any(|(c, x)| *c == m.copy && *x == s as u8));
        if !whole {
            warn.push(format!("{LIST}: {} lacks a file, left out", m.copy));
        }
        whole
    });
    (out, warn)
}

/// The copy's registry value from the original's: the three names swapped, the rest kept. None when the original's
/// value does not hold the names this build is known to have (layout check).
pub fn copy_value(orig_value: [u64; 4], m: &Model) -> Option<[u64; 4]> {
    (orig_value[0] == m.orig[0] && orig_value[1] == m.orig[1] && orig_value[2] == m.orig[2])
        .then_some([m.copy_h[0], m.copy_h[1], m.copy_h[2], orig_value[3]])
}

/// One strand file of a copy (strands.tsv, tools/strandcopy/make.py): `copy<TAB>part<TAB>kind<TAB>original_hash
/// <TAB>file<TAB>file_murmur`, kind `part` (slot 0) or `lod0`..`lod2` (slots 1..3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrandFile {
    pub copy: String,
    pub part: u8,
    pub slot: u8,
    pub orig: u64,
    pub file: String,
    pub murmur: u64,
}

pub fn parse_strands(text: &str) -> (Vec<StrandFile>, Vec<String>) {
    let mut out = Vec::new();
    let mut warn = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let hex = |s: &str| u64::from_str_radix(s, 16).ok();
        let slot = match f.get(2).copied() {
            Some("part") => Some(0u8),
            Some("lod0") => Some(1),
            Some("lod1") => Some(2),
            Some("lod2") => Some(3),
            _ => None,
        };
        match (f.first(), f.get(1).and_then(|s| s.parse::<u8>().ok()), slot, f.get(3).and_then(|s| hex(s)), f.get(4), f.get(5).and_then(|s| hex(s))) {
            (Some(copy), Some(part), Some(slot), Some(orig), Some(file), Some(murmur)) if orig != 0 && file.ends_with(".zsm") => {
                out.push(StrandFile { copy: copy.to_string(), part, slot, orig, file: file.to_string(), murmur })
            }
            _ => warn.push(format!("{STRANDS} line {}: unreadable", n + 1)),
        }
    }
    (out, warn)
}

/// One strand part of a copy with its own registered strands: the copy's model murmur, the original part hash and
/// the new hashes (part, LOD 0..2; 0 where the original has no such LOD).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrandPart {
    pub copy: u64,
    pub orig: u64,
    pub new: [u64; 4],
}

/// Whether a part's own strands cover the original: the part itself and every LOD the original has.
pub fn strands_cover(new: &[u64; 4], orig_lods: &[u64; 3]) -> bool {
    new[0] != 0 && (0..3).all(|j| orig_lods[j] == 0 || new[j + 1] != 0)
}

/// The copy's part list: the original's, every part with strands of the copy's own swapped (the others are the
/// original's, fitted to the female body by mesh_patch). Pure.
pub fn copy_parts(orig: &[u64], own: &[StrandPart], copy: u64) -> Vec<u64> {
    orig.iter().map(|p| own.iter().find(|s| s.copy == copy && s.orig == *p).map_or(*p, |s| s.new[0])).collect()
}

/// What the hooks read: original drawable murmur -> the copy's value (never freed), copy murmur -> original.
struct Live {
    /// Copy murmur -> the copy's value. Keyed by the copy: several garment kits share one donor drawable.
    by_copy: Vec<(u64, usize)>,
    copy_to_orig: Vec<(u64, u64)>,
    /// Copy murmurs of the garment kits among `copy_to_orig`: answered like any copy, but never a female fur twin.
    kits: Vec<u64>,
    /// Male-fix copies (`_mx1_`): (original male murmur, fixed male copy murmur, fixed copy's registry value).
    male_fixes: Vec<(u64, u64, usize)>,
}

static ON: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicPtr<Live> = AtomicPtr::new(std::ptr::null_mut());
static MODELS: Mutex<Vec<Model>> = Mutex::new(Vec::new());
static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
/// `<data>/villain-wear-garments`, set when `garment_studio = on` and a kit was found.
static GARMENTS: Mutex<Option<PathBuf>> = Mutex::new(None);
static TRIES: AtomicU32 = AtomicU32::new(0);
static DONE: AtomicBool = AtomicBool::new(false);
/// Strand slot probe: ticks seen, and hashes already logged resident.
static SLOT_TICKS: AtomicU32 = AtomicU32::new(0);
/// The copies' strand files (strands.tsv), read at start.
static STRAND_FILES: Mutex<Vec<StrandFile>> = Mutex::new(Vec::new());
/// Strand copy state: 0 not started, 1 files registered (part lists waiting for the originals' model data), 2 done.
static STRAND_STATE: AtomicU32 = AtomicU32::new(0);
static STRAND_PLAN: Mutex<Vec<StrandPart>> = Mutex::new(Vec::new());
static STRAND_WAIT: AtomicU32 = AtomicU32::new(0);
/// Copy model murmur -> its own model data value (never freed): what model data answers for the copy.
static STRAND_VALUES: [(AtomicU64, AtomicU64); 16] = [const { (AtomicU64::new(0), AtomicU64::new(0)) }; 16];
static SLOT_SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static SLOT_SETTLED_MODELS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static SLOT_SETTLED_PARTS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Models of fur items that have no female copy yet (item, model murmur), probed like the copies' originals so a run
/// logs the strand parts and blocks a copy of them needs (the Cat tail, 12-20).
static UNCOPIED: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

/// Notes the model of a fur item that has no female copy for the strand slot probe.
pub fn note_uncopied(item: u32, model: u64) {
    if let Ok(mut g) = UNCOPIED.lock() {
        if model != 0 && !g.iter().any(|(m, _)| *m == model) {
            g.push((model, format!("{item:08x}:{model:016x}")));
        }
    }
}
/// Copy hashes answered, for the log and the colour rescan.
static ANSWERED: AtomicU64 = AtomicU64::new(0);
static SAID_BODIES_AT: AtomicU64 = AtomicU64::new(0);
static SAID_MODEL: AtomicU32 = AtomicU32::new(0);
/// Strand lists logged (bit per model) and reads tried, for the copies' own strands to come.
static SAID_STRANDS: AtomicU64 = AtomicU64::new(0);
static STRAND_TICKS: AtomicU32 = AtomicU32::new(0);
static SAID_TOTAL: AtomicU64 = AtomicU64::new(0);
/// Copies answered at the last colour check, and when the mask colours look for the copies' materials next
/// (`COLOUR_AFTER_MS` after a new answer, then once more; at most once per `COLOUR_GAP_MS`).
static COLOUR_SEEN: AtomicU64 = AtomicU64::new(0);
static COLOUR_DUE: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static COLOUR_DUE_NONEMPTY: AtomicBool = AtomicBool::new(false);
static UNLOADING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicU32 = AtomicU32::new(0);

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, AcqRel);
    }
}
static COLOUR_ARMED_AT: AtomicU64 = AtomicU64::new(0);

fn log(s: &str) {
    crate::log(&format!("fur_copies: {s}"));
}

fn folder() -> Option<PathBuf> {
    crate::platform::asset_roots().into_iter().map(|r| r.join(DIR)).find(|d| d.join(LIST).is_file())
}

/// The fur copies of `villain-wear-furcopies/` (None, with the reason logged, when they are off or not whole).
fn fur_set(cfg: &str) -> Option<(PathBuf, Vec<Model>)> {
    if crate::probe_logic::config_value(cfg, KEY).is_some_and(|v| v.eq_ignore_ascii_case("off")) {
        log("off (villain-wear-render.txt)");
        return None;
    }
    let Some(dir) = folder() else {
        log(&format!("no {DIR}/{LIST} beside the mod: fur stays on the shared fit"));
        return None;
    };
    let text = match std::fs::read_to_string(dir.join(LIST)) {
        Ok(t) => t,
        Err(e) => {
            log(&format!("{LIST}: {e}"));
            return None;
        }
    };
    let (models, warn) = parse_list(&text);
    for w in warn {
        log(&w);
    }
    let missing: Vec<&String> = models.iter().flat_map(|m| m.files.iter()).filter(|f| !dir.join(f).is_file()).collect();
    if models.is_empty() || !missing.is_empty() {
        log(&format!("{} model(s), missing files {missing:?}: off", models.len()));
        return None;
    }
    Some((dir, models))
}

/// `<data>/villain-wear-garments` beside the mod (where the Garment Studio writes its kits).
fn garments_dir() -> Option<PathBuf> {
    crate::beside(cac_garment::store::DIR)
}

/// Reads the lists and places the hooks (start-up, before the title draws a look). The fur copies are on unless
/// `fur_copies = off`; the garment kits of the Garment Studio only with `garment_studio = on` (a kit made in a session
/// is registered the next time the title starts). Both go through the same hooks, registry values and stream slots.
pub fn configure(game: usize, cfg: &str) {
    let fur = fur_set(cfg);
    // LARP's edits on the originals, carried onto the copies before they are registered (Linux: LARP is PengVIn's)
    #[cfg(target_os = "linux")]
    crate::fur_larp::begin(fur.as_ref().map(|(d, _)| d.as_path()));
    let garments = if crate::garment_studio_logic::enabled(cfg) { garments_dir() } else { None };
    // kits removed while the title had them registered go now, before anything is registered
    if let Some(g) = &garments {
        crate::garment_studio_logic::apply_pending_deletes(g);
    }
    let taken: Vec<u64> = fur.iter().flat_map(|(_, m)| m.iter().map(|m| m.copy_h[0])).collect();
    let (kits, kit_warn) = garments.as_deref().map(|g| kit_models(g, &taken)).unwrap_or_default();
    for w in kit_warn.iter().take(8) {
        log(&format!("garment kits: {w}"));
    }
    if fur.is_none() && kits.is_empty() {
        if garments.is_some() {
            log("garment_studio: no garment kit to register");
        }
        return;
    }
    let patches = [
        hook::hook_entry_skippable_chainable(game + REG_LOOKUP, &REG_LOOKUP_PROLOGUE, registry_lookup, "fur copies: registry lookup"),
        hook::hook_entry_skippable_chainable(game + MODEL_DATA, &MODEL_DATA_PROLOGUE, model_data, "fur copies: model data"),
    ];
    let mut ok = Vec::new();
    for p in patches {
        match p {
            Ok((p, _)) => ok.push(p),
            Err(e) => return log(&format!("hook not placed ({e}): off")),
        }
    }
    if let Err(e) = hook::write_live(&ok) {
        return log(&format!("hooks not written ({}): off", e.reason));
    }
    if let Ok(mut g) = HOOK_PATCHES.lock() {
        *g = ok;
    }
    let (dir, mut models) = fur.unwrap_or_default();
    let strands = if dir.as_os_str().is_empty() { Vec::new() } else { read_strands(&dir) };
    log(&format!(
        "{} models, {} garment kit model(s) and {} strand files, hooks placed; files register on the script thread",
        models.len(),
        kits.len(),
        strands.len(),
    ));
    models.extend(kits);
    if let Ok(mut g) = STRAND_FILES.lock() {
        *g = strands;
    }
    if let Ok(mut g) = MODELS.lock() {
        *g = models;
    }
    if let Ok(mut g) = FOLDER.lock() {
        *g = Some(dir);
    }
    if let Ok(mut g) = GARMENTS.lock() {
        *g = garments;
    }
    ON.store(true, Release);
}

fn read_strands(dir: &Path) -> Vec<StrandFile> {
    match std::fs::read_to_string(dir.join(STRANDS)) {
        Ok(t) => {
            let (f, warn) = parse_strands(&t);
            for w in warn.iter().take(5) {
                log(w);
            }
            let missing: Vec<&String> = f.iter().map(|x| &x.file).filter(|x| !dir.join(x).is_file()).collect();
            if !missing.is_empty() {
                log(&format!("{STRANDS}: missing files {missing:?}: the copies keep the shared strands"));
                Vec::new()
            } else {
                f
            }
        }
        Err(_) => {
            log(&format!("no {STRANDS}: the copies keep the shared strands"));
            Vec::new()
        }
    }
}

/// Script thread: registers the files and builds the copies' registry values once the title has its registry;
/// afterwards logs the look-build counts once.
pub fn tick() {
    if !ON.load(Acquire) {
        return;
    }
    if DONE.load(Acquire) {
        say_bodies();
        say_strands();
        strand_tick();
        let t = SLOT_TICKS.fetch_add(1, Relaxed);
        if t % 300 == 0 && t / 300 < 120 {
            let base = crate::script_host::base();
            if base != 0 {
                probe_strand_slots(base);
            }
        }
        colour_copies();
        return;
    }
    let base = crate::script_host::base();
    if base == 0 {
        return;
    }
    #[cfg(target_os = "linux")]
    if !crate::fur_larp::settled() {
        return;
    }
    if TRIES.fetch_add(1, Relaxed) > MAX_TRIES {
        // the registry never answered: nothing is registered, but a later pack-in still tries again (no global kill,
        // ExtendedShops copies_hooks.cpp keeps per-model state)
        if TRIES.load(Relaxed) == MAX_TRIES + 2 {
            log("the title's registry never answered: no copy registered yet, a pack coming in tries again");
            DONE.store(true, Release);
        }
        return;
    }
    if register_pending(base, true) {
        DONE.store(true, Release);
    }
}

/// Script thread, when a pack of the title's came in (`add_items::fur_after_pack`): the models whose original was not
/// in the registry yet are looked up again; the registered ones are left alone.
pub fn pack_in(base: usize) {
    if !ON.load(Acquire) || !DONE.load(Acquire) {
        return;
    }
    register_pending(base, false);
}

/// Per-model state: waiting for the original to be in the registry.
const ST_PENDING: u8 = 0;
/// Registered (live).
const ST_LIVE: u8 = 1;
/// Refused for good (registry value unexpected, file not registered): not retried.
const ST_FAILED: u8 = 2;
static STATE: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Which models a pass tries: pending ones whose original is present (`present[i]`). Pure.
pub fn pass_picks(state: &[u8], present: &[bool]) -> Vec<usize> {
    (0..state.len()).filter(|&i| state[i] == ST_PENDING && present.get(i).copied().unwrap_or(false)).collect()
}

/// Registers every pending model whose original is in the registry; the absent ones stay pending (logged once
/// per pass at most when the count changes). Returns whether the registry and streamer were ready (the pass ran).
fn register_pending(base: usize, first: bool) -> bool {
    let table = crate::mem::u64(base + REG_TABLE).unwrap_or(0) as usize;
    let streamer = crate::mem::u64(base + RAW_STREAMER).unwrap_or(0) as usize;
    if table == 0 || streamer == 0 {
        return false;
    }
    let models = MODELS.lock().map(|g| g.clone()).unwrap_or_default();
    let Ok(mut state) = STATE.lock() else { return false };
    state.resize(models.len(), ST_PENDING);
    let mut found: Vec<Option<[u64; 4]>> = vec![None; models.len()];
    let mut present = vec![false; models.len()];
    for (i, m) in models.iter().enumerate() {
        if state[i] == ST_PENDING {
            found[i] = registry_value(base, table, m.orig[0]);
            present[i] = found[i].is_some();
        }
    }
    let picks = pass_picks(&state, &present);
    let dir = FOLDER.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
    let garments = GARMENTS.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
    let mut live = match live() {
        Some(l) => Live {
            by_copy: l.by_copy.clone(),
            copy_to_orig: l.copy_to_orig.clone(),
            kits: l.kits.clone(),
            male_fixes: l.male_fixes.clone(),
        },
        None => Live { by_copy: Vec::new(), copy_to_orig: Vec::new(), kits: Vec::new(), male_fixes: Vec::new() },
    };
    let before = live.by_copy.len() + live.male_fixes.len();
    for i in picks {
        let m = &models[i];
        let Some(v) = found[i] else { continue };
        let Some(cv) = copy_value(v, m) else {
            log(&format!("{}: registry value {v:016x?} is not the expected names, left on the shared fit", m.original));
            state[i] = ST_FAILED;
            continue;
        };
        let mut ids = Vec::new();
        for f in &m.files {
            match register_file(base, streamer, &m.file_path(&dir, &garments, f)) {
                Ok(id) => ids.push(id),
                Err(e) => {
                    log(&format!("{}: {f} not registered ({e}), left on the shared fit", m.original));
                    break;
                }
            }
        }
        if ids.len() != m.files.len() {
            state[i] = ST_FAILED;
            continue;
        }
        let value: &'static mut [u64; 4] = Box::leak(Box::new(cv));
        if m.kit.is_none() && m.copy.contains("_mx1_") {
            live.male_fixes.push((m.orig[0], m.copy_h[0], value.as_ptr() as usize));
        } else {
            live.by_copy.push((m.copy_h[0], value.as_ptr() as usize));
            live.copy_to_orig.push((m.copy_h[0], m.orig[0]));
            if m.kit.is_some() {
                live.kits.push(m.copy_h[0]);
            }
        }
        state[i] = ST_LIVE;
        log(&format!("{} -> {} (stream slots {ids:?})", m.original, m.copy));
    }
    let n = live.by_copy.len() + live.male_fixes.len();
    if n > before {
        // the hooks read the old value without a lock: it is leaked, never freed
        LIVE.store(Box::into_raw(Box::new(live)), Release);
    }
    let pending = state.iter().filter(|&&s| s == ST_PENDING).count();
    if first || n > before {
        log(&format!(
            "{n} of {} models live (worn through the female fur items), {pending} waiting for their original's pack",
            models.len()
        ));
    }
    true
}

fn say_bodies() {
    let now = crate::preview_copy::now_ms();
    if now.saturating_sub(SAID_BODIES_AT.load(Relaxed)) < 5_000 {
        return;
    }
    let total = ANSWERED.load(Relaxed);
    if total != SAID_TOTAL.swap(total, Relaxed) {
        SAID_BODIES_AT.store(now, Relaxed);
        log(&format!("copies answered {total}"));
    }
}

/// New copies on a look: the mask colours rescan once the copy has streamed in (its material is its own slot).
fn colour_copies() {
    let answered = ANSWERED.load(Relaxed);
    let seen = COLOUR_SEEN.load(Relaxed);
    if answered == seen && !COLOUR_DUE_NONEMPTY.load(Acquire) {
        return;
    }
    let now = crate::preview_copy::now_ms();
    let Ok(mut due) = COLOUR_DUE.lock() else { return };
    if answered != COLOUR_SEEN.swap(answered, Relaxed) && now.saturating_sub(COLOUR_ARMED_AT.load(Relaxed)) >= COLOUR_GAP_MS {
        COLOUR_ARMED_AT.store(now, Relaxed);
        *due = COLOUR_AFTER_MS.iter().map(|d| now + d).collect();
        COLOUR_DUE_NONEMPTY.store(!due.is_empty(), Release);
    }
    if due.first().is_some_and(|&t| now >= t) {
        due.remove(0);
        COLOUR_DUE_NONEMPTY.store(!due.is_empty(), Release);
        crate::mat_override::copies_loaded();
    } else if due.is_empty() {
        COLOUR_DUE_NONEMPTY.store(false, Release);
    }
}

/// Logs once per original model its strand parts and each part's LOD parts (the hashes a strand copy has to
/// answer for; offline they have no names). The original's model data object: +0x10 -> u32 header, then
/// `(hdr >> 3) + (hdr & 7)` packed u64 part hashes. Read-only; tried every `STRAND_EVERY` ticks, `STRAND_READS` times.
fn say_strands() {
    let t = STRAND_TICKS.fetch_add(1, Relaxed);
    if t % STRAND_EVERY != 0 || t / STRAND_EVERY >= STRAND_READS {
        return;
    }
    let base = crate::script_host::base();
    let models = MODELS.lock().map(|g| g.clone()).unwrap_or_default();
    let data: extern "win64" fn(u64, u32) -> usize = unsafe { std::mem::transmute(base + MODEL_DATA) };
    let lods: extern "win64" fn(*mut [u64; 2], u64) = unsafe { std::mem::transmute(base + STRAND_LODS) };
    for (i, m) in models.iter().enumerate().take(64) {
        if m.kit.is_some() {
            continue;
        }
        if SAID_STRANDS.load(Relaxed) & (1 << i) != 0 {
            continue;
        }
        let Ok(obj) = crate::guard::guarded(|| data(m.orig[0], 0)) else { continue };
        if obj == 0 {
            continue;
        }
        SAID_STRANDS.fetch_or(1 << i, Relaxed);
        let list = crate::mem::u64(obj + 0x10).unwrap_or(0) as usize;
        let hdr = if list == 0 { 0 } else { crate::mem::u32(list).unwrap_or(0) };
        let n = ((hdr >> 3) + (hdr & 7)).min(32) as usize;
        let mut parts = Vec::new();
        for k in 0..n {
            let Some(h) = crate::mem::u64(list + 4 + k * 8) else { break };
            let mut out = [0u64; 2];
            let lod = match crate::guard::guarded(|| lods(&mut out, h)) {
                Ok(()) if out[0] != 0 => (0..(out[1] as u32).min(8) as usize)
                    .filter_map(|j| crate::mem::u64(out[0] as usize + j * 8))
                    .map(|x| format!("{x:016x}"))
                    .collect::<Vec<_>>()
                    .join(","),
                Ok(()) => "-".to_string(),
                Err(f) => format!("fault {:#x}", f.code),
            };
            parts.push(format!("{h:016x}[{lod}]"));
        }
        log(&format!("{} strands hdr {hdr:#x} ({n}): {}", m.original, parts.join(" ")));
    }
}

/// Reads a model's fur strand parts via `MODEL_DATA`; returns `(loaded, parts)` where `loaded` is true once model data is present.
fn strand_parts_checked(base: usize, model: u64) -> (bool, Vec<u64>) {
    let data: extern "win64" fn(u64, u32) -> usize = unsafe { std::mem::transmute(base + MODEL_DATA) };
    let Ok(obj) = crate::guard::guarded(|| data(model, 0)) else {
        return (false, Vec::new());
    };
    if obj == 0 {
        return (false, Vec::new());
    }
    let Some(list) = crate::mem::u64(obj + 0x10).filter(|&p| p != 0).map(|p| p as usize) else {
        return (true, Vec::new());
    };
    let Some(hdr) = crate::mem::u32(list) else {
        return (true, Vec::new());
    };
    let n = ((hdr >> 3) + (hdr & 7)).min(64) as usize;
    let parts: Vec<u64> = (0..n).filter_map(|k| crate::mem::u64(list + 4 + k * 8)).filter(|h| *h != 0).collect();
    (true, parts)
}

/// Strand slot probe (owner 12-19, strand copies): every part hash of the copied models and its LOD hashes through
/// the strand module's name map to a slot, the slot's resident resource (module +0x38 + slot * +0x40, valid bit in
/// +0x60) and every strand block that resource points at, by content key (the mesh_patch index sha256), logged once
/// per hash when resident. Read-only.
fn probe_strand_slots(base: usize) {
    use crate::mesh_patch_logic as ml;
    let hex = |a: usize, n: usize| -> String {
        let mut b = vec![0u8; n];
        if crate::mem::bytes(a, &mut b) { b.iter().map(|x| format!("{x:02x}")).collect() } else { "unreadable".into() }
    };
    let sm = base + 0x925_1178;
    let buckets = crate::mem::u64(sm + 0x90).unwrap_or(0) as usize;
    let nb = crate::mem::u32(sm + 0x98).unwrap_or(0) as u64;
    let ents = crate::mem::u64(sm + 0x80).unwrap_or(0) as usize;
    let slot_of = |h: u64| -> Option<u32> {
        if nb == 0 || buckets == 0 || ents == 0 {
            return None;
        }
        let mut i = crate::mem::u32(buckets + (h % nb) as usize * 4)?;
        for _ in 0..64 {
            if i == u32::MAX {
                return None;
            }
            let e = ents + i as usize * 16;
            if crate::mem::u64(e)? == h {
                return crate::mem::u32(e + 8).filter(|s| *s != u32::MAX).map(|s| s & 0x3F_FFFF);
            }
            i = crate::mem::u32(e + 0xC)?;
        }
        None
    };
    let resident = |slot: u32| -> Option<(usize, usize)> {
        let arr = crate::mem::u64(sm + 0x38)? as usize;
        let size = crate::mem::u32(sm + 0x40)? as usize;
        let bits = crate::mem::u64(sm + 0x60)? as usize;
        let mut byte = [0u8; 1];
        if !crate::mem::bytes(bits + (slot >> 3) as usize, &mut byte) || byte[0] & (1 << (slot & 7)) == 0 {
            return None;
        }
        let e = arr + slot as usize * size;
        crate::mem::u64(e).filter(|r| *r != 0).map(|r| (e, r as usize))
    };
    let lods: extern "win64" fn(*mut [u64; 2], u64) = unsafe { std::mem::transmute(base + STRAND_LODS) };
    let models = MODELS.lock().map(|g| g.clone()).unwrap_or_default();
    let uncopied = UNCOPIED.lock().map(|g| g.clone()).unwrap_or_default();
    let Ok(mut said) = SLOT_SAID.lock() else { return };
    let Ok(mut settled_models) = SLOT_SETTLED_MODELS.lock() else { return };
    let Ok(mut settled_parts) = SLOT_SETTLED_PARTS.lock() else { return };
    let copied = models.iter().flat_map(|m| [(m.orig[0], m.original.clone()), (m.copy_h[0], m.copy.clone())]);
    for (model, name) in copied.chain(uncopied) {
        if settled_models.contains(&model) {
            continue;
        }
        if STRAND_VALUES.iter().any(|(k, v)| k.load(Acquire) == model && v.load(Acquire) != 0) {
            settled_models.push(model);
            continue;
        }
        let (loaded, parts) = strand_parts_checked(base, model);
        if !loaded {
            continue;
        }
        if parts.is_empty() {
            settled_models.push(model);
            continue;
        }
        let mut all_parts_settled = true;
        for (pi, p) in parts.into_iter().enumerate() {
            if settled_parts.contains(&p) {
                continue;
            }
            let mut out = [0u64; 2];
            let mut hs = vec![(p, "part".to_string())];
            if crate::guard::guarded(|| lods(&mut out, p)).is_ok() && out[0] != 0 {
                for j in 0..3usize {
                    if let Some(x) = crate::mem::u64(out[0] as usize + j * 8).filter(|x| *x != 0) {
                        hs.push((x, format!("lod{j}")));
                    }
                }
            }
            let mut part_settled = true;
            for (h, what) in hs {
                if said.contains(&h) {
                    continue;
                }
                let Some(slot) = slot_of(h) else {
                    said.push(h);
                    log(&format!("strand_slot {name} part{pi} {what} {h:016x}: not in the strand map"));
                    continue;
                };
                let Some((e, res)) = resident(slot) else {
                    part_settled = false;
                    continue;
                };
                said.push(h);
                let mut blocks = Vec::new();
                {
                    for o in (0..0x400usize).step_by(8) {
                        let Some(q) = crate::mem::u64(res + o).map(|q| q as usize) else { break };
                        if q < 0x1_0000 || q & 0xF != 0 || q >= 0x7FFF_FFFF_0000 {
                            continue;
                        }
                        let mut hdr = [0u8; ml::HDR];
                        if !crate::mem::bytes(q, &mut hdr) {
                            continue;
                        }
                        let Some((ps, n)) = ml::strand_layout(&hdr) else { continue };
                        let mut body = vec![0u8; 8 * n as usize];
                        if !crate::mem::bytes(q + ps as usize, &mut body) {
                            continue;
                        }
                        let k = ml::key_hash(ml::Kind::Strand, &hdr, &body);
                        blocks.push(format!("+{o:#x}->{q:#x} n={n} key={}", ml::hex(&k)));
                    }
                }
                log(&format!(
                    "strand_slot {} part{pi} {what} {h:016x}: slot {slot:#x} entry {} res {res:#x} head {} blocks [{}]",
                    name,
                    hex(e, 0x20),
                    hex(res, 0x60),
                    blocks.join(" ")
                ));
            }
            if part_settled {
                settled_parts.push(p);
            } else {
                all_parts_settled = false;
            }
        }
        if all_parts_settled {
            settled_models.push(model);
        }
    }
}

/// Script thread, after the drawable copies: registers the strand files once, then builds the copies' own model data
/// (their part lists) as soon as the originals' model data is in.
fn strand_tick() {
    let base = crate::script_host::base();
    if base == 0 {
        return;
    }
    match STRAND_STATE.load(Acquire) {
        0 => {
            STRAND_STATE.store(1, Release);
            strand_register(base);
        }
        1 => {
            let t = STRAND_WAIT.fetch_add(1, Relaxed);
            if t % 60 == 0 && strand_values(base) {
                STRAND_STATE.store(2, Release);
            } else if t > 60 * 600 {
                log("strand copies: the originals' model data never came; the copies keep the shared strands");
                STRAND_STATE.store(2, Release);
            }
        }
        _ => {}
    }
}

/// The strand module's name map: hash -> slot index, as 0x2B9FF20 reads it.
fn strand_slot_of(base: usize, h: u64) -> Option<u32> {
    let sm = base + STRAND_MODULE;
    let buckets = crate::mem::u64(sm + 0x90)? as usize;
    let nb = crate::mem::u32(sm + 0x98)? as u64;
    let ents = crate::mem::u64(sm + 0x80)? as usize;
    if nb == 0 || buckets == 0 || ents == 0 {
        return None;
    }
    let mut i = crate::mem::u32(buckets + (h % nb) as usize * 4)?;
    for _ in 0..256 {
        if i == u32::MAX {
            return None;
        }
        let e = ents + i as usize * 16;
        if crate::mem::u64(e)? == h {
            return crate::mem::u32(e + 8).filter(|s| *s != u32::MAX).map(|s| s & 0x3F_FFFF);
        }
        i = crate::mem::u32(e + 0xC)?;
    }
    None
}

/// The name the strand map holds for a slot index (when it is not the file murmur): every bucket's chain.
fn strand_name_of_slot(base: usize, slot: u32) -> Option<u64> {
    let sm = base + STRAND_MODULE;
    let buckets = crate::mem::u64(sm + 0x90)? as usize;
    let nb = crate::mem::u32(sm + 0x98)? as usize;
    let ents = crate::mem::u64(sm + 0x80)? as usize;
    let mut heads = vec![0u8; nb.min(1 << 20) * 4];
    if !crate::mem::bytes(buckets, &mut heads) {
        return None;
    }
    for c in heads.chunks_exact(4) {
        let mut i = u32::from_le_bytes(c.try_into().ok()?);
        for _ in 0..256 {
            if i == u32::MAX {
                break;
            }
            let e = ents + i as usize * 16;
            if crate::mem::u32(e + 8).map(|s| s & 0x3F_FFFF) == Some(slot) {
                return crate::mem::u64(e);
            }
            i = crate::mem::u32(e + 0xC)?;
        }
    }
    None
}

/// Puts `key -> lods, word` into the title's strand LOD table the way its own insert does (group by the hash's low
/// 32 bits >> 7, the first free control byte, the entry before its control byte, used + 1). Never grows the table.
fn lod_insert(base: usize, key: u64, lods: [u64; 3], word: u64) -> Result<&'static str, &'static str> {
    let groups = crate::mem::u32(base + LOD_TABLE).ok_or("unreadable")?;
    let used = crate::mem::u32(base + LOD_TABLE + 4).ok_or("unreadable")?;
    let tbl = crate::mem::u64(base + LOD_TABLE + 8).ok_or("unreadable")? as usize;
    if groups == 0 || !groups.is_power_of_two() || tbl == 0 {
        return Err("no table");
    }
    if (used as u64 + 1) * 100 >= groups as u64 * 0x570 {
        return Err("table full (the title grows it)");
    }
    let tag = (key as u8) & 0x7F;
    let mut g = ((key as u32) >> 7) & (groups - 1);
    for _ in 0..groups {
        let ga = tbl + g as usize * LOD_GROUP;
        let mut ctrl = [0u8; 16];
        if !crate::mem::bytes(ga, &mut ctrl) {
            return Err("group unreadable");
        }
        if (0..16).any(|i| ctrl[i] == tag && crate::mem::u64(ga + 0x10 + i * 0x28) == Some(key)) {
            return Ok("already there");
        }
        if let Some(i) = ctrl.iter().position(|c| c & 0x80 != 0) {
            let e = ga + 0x10 + i * 0x28;
            let mut buf = [0u8; 0x28];
            buf[0..8].copy_from_slice(&key.to_le_bytes());
            for (j, l) in lods.iter().enumerate() {
                buf[8 + j * 8..16 + j * 8].copy_from_slice(&l.to_le_bytes());
            }
            buf[0x20..0x28].copy_from_slice(&word.to_le_bytes());
            if !crate::mem::write_bytes(e, &buf) || !crate::mem::write_bytes(ga + i, &[tag]) {
                return Err("not written");
            }
            crate::mem::write_bytes(base + LOD_TABLE + 4, &(used + 1).to_le_bytes());
            return Ok("added");
        }
        g = (g + 1) & (groups - 1);
    }
    Err("no free entry")
}

/// Registers every strand file (type 88 by its `.zsm` name), reads the name the strand map gave it, and for every
/// part whose files cover the original (part + each LOD it has) puts the part's LOD entry in the LOD table.
fn strand_register(base: usize) {
    let files = STRAND_FILES.lock().map(|g| g.clone()).unwrap_or_default();
    if files.is_empty() || live().is_none() {
        return;
    }
    let streamer = crate::mem::u64(base + RAW_STREAMER).unwrap_or(0) as usize;
    let dir = FOLDER.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
    let models = MODELS.lock().map(|g| g.clone()).unwrap_or_default();
    let mut names: Vec<(&StrandFile, u64)> = Vec::new();
    let (mut by_murmur, mut other, mut failed) = (0, 0, Vec::new());
    // REGISTER_FILE answers the streaming index: the module's first index ([module+8]) + its local slot, which is
    // what the module's name map holds (0x144D9EDB0)
    let first = crate::mem::u32(base + STRAND_MODULE + 8).unwrap_or(0) & 0x0FFF_FFFF;
    for f in &files {
        let slot = match register_file(base, streamer, &dir.join(&f.file)) {
            Ok(s) if (s & 0x0FFF_FFFF) >= first && (s & 0x0FFF_FFFF) - first < 0x3F_FFFF => (s & 0x0FFF_FFFF) - first,
            Ok(s) => {
                failed.push(format!("{} (index {s:#x} is not the strand module's, which starts at {first:#x})", f.file));
                continue;
            }
            Err(e) => {
                failed.push(format!("{} ({e})", f.file));
                continue;
            }
        };
        let name = if strand_slot_of(base, f.murmur) == Some(slot) {
            by_murmur += 1;
            Some(f.murmur)
        } else {
            other += 1;
            strand_name_of_slot(base, slot)
        };
        match name {
            Some(n) => names.push((f, n)),
            None => failed.push(format!("{} (slot {slot:#x} not in the strand map)", f.file)),
        }
    }
    log(&format!(
        "strand copies: {} of {} files in the strand map ({by_murmur} under their file murmur, {other} found by slot){}",
        names.len(),
        files.len(),
        if failed.is_empty() { String::new() } else { format!("; not: {}", failed.join(", ")) }
    ));
    let lods: extern "win64" fn(*mut [u64; 2], u64) = unsafe { std::mem::transmute(base + STRAND_LODS) };
    let mut plan = Vec::new();
    let mut keep = Vec::new();
    let mut parts: Vec<(&str, u8, u64)> = names.iter().map(|(f, _)| (f.copy.as_str(), f.part, f.orig)).collect();
    parts.sort();
    parts.dedup();
    for (copy, part, _) in parts {
        let Some(m) = models.iter().find(|m| m.copy == copy) else { continue };
        let mut new = [0u64; 4];
        let mut orig = 0;
        for (f, n) in names.iter().filter(|(f, _)| f.copy == copy && f.part == part) {
            new[f.slot as usize] = *n;
            if f.slot == 0 {
                orig = f.orig;
            }
        }
        if orig == 0 {
            keep.push(format!("{copy} part {part} (no part file)"));
            continue;
        }
        let mut out = [0u64; 2];
        let entry = match crate::guard::guarded(|| lods(&mut out, orig)) {
            Ok(()) if out[0] != 0 => {
                let e = out[0] as usize;
                let l = [0, 1, 2].map(|j| crate::mem::u64(e + j * 8).unwrap_or(0));
                Some((l, crate::mem::u64(e + 0x18).unwrap_or(0)))
            }
            _ => None,
        };
        let orig_lods = entry.map_or([0; 3], |e| e.0);
        if !strands_cover(&new, &orig_lods) {
            keep.push(format!("{copy} part {part} (LOD files missing)"));
            continue;
        }
        for j in 0..3 {
            if orig_lods[j] == 0 {
                new[j + 1] = 0;
            }
        }
        if let Some((_, word)) = entry {
            if let Err(e) = lod_insert(base, new[0], [new[1], new[2], new[3]], word) {
                keep.push(format!("{copy} part {part} (LOD entry: {e})"));
                continue;
            }
        }
        plan.push(StrandPart { copy: m.copy_h[0], orig, new });
    }
    log(&format!(
        "strand copies: {} part(s) with strands of their own{}",
        plan.len(),
        if keep.is_empty() { String::new() } else { format!("; shared: {}", keep.join(", ")) }
    ));
    if let Ok(mut g) = STRAND_PLAN.lock() {
        *g = plan;
    }
}

/// Builds each copy's own model data value from the original's (`{word, word, part list}`, the part list with the
/// copy's parts swapped) and publishes it for the model data hook. True once every copy with own parts has one.
fn strand_values(base: usize) -> bool {
    let plan = STRAND_PLAN.lock().map(|g| g.clone()).unwrap_or_default();
    let models = MODELS.lock().map(|g| g.clone()).unwrap_or_default();
    let data: extern "win64" fn(u64, u32) -> usize = unsafe { std::mem::transmute(base + MODEL_DATA) };
    let mut all = true;
    for m in &models {
        let copy = m.copy_h[0];
        if !plan.iter().any(|p| p.copy == copy) || STRAND_VALUES.iter().any(|(k, _)| k.load(Acquire) == copy) {
            continue;
        }
        let obj = crate::guard::guarded(|| data(m.orig[0], 1)).unwrap_or(0);
        let list = if obj == 0 { 0 } else { crate::mem::u64(obj + 0x10).unwrap_or(0) as usize };
        let hdr = if list == 0 { 0 } else { crate::mem::u32(list).unwrap_or(0) };
        let n = ((hdr >> 3) + (hdr & 7)) as usize;
        let orig: Vec<u64> = (0..n.min(64)).filter_map(|k| crate::mem::u64(list + 4 + k * 8)).collect();
        if orig.is_empty() || orig.len() != n {
            all = false;
            continue;
        }
        let parts = copy_parts(&orig, &plan, copy);
        let mut bytes = hdr.to_le_bytes().to_vec();
        for p in &parts {
            bytes.extend_from_slice(&p.to_le_bytes());
        }
        let words: &'static mut [u64] = Box::leak(vec![0u64; bytes.len().div_ceil(8)].into_boxed_slice());
        // SAFETY: `words` holds at least `bytes.len()` bytes
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), words.as_mut_ptr() as *mut u8, bytes.len()) };
        let value: &'static mut [u64; 3] =
            Box::leak(Box::new([crate::mem::u64(obj).unwrap_or(0), crate::mem::u64(obj + 8).unwrap_or(0), words.as_ptr() as u64]));
        let Some((k, v)) = STRAND_VALUES.iter().find(|(k, _)| k.load(Acquire) == 0) else {
            log("strand copies: no room for another copy's model data");
            return true;
        };
        v.store(value.as_ptr() as u64, Release);
        k.store(copy, Release);
        let own = parts.iter().zip(&orig).filter(|(a, b)| a != b).count();
        log(&format!("strand copies: {} draws {own} of {} strand parts of its own (model data {:#x?})", m.copy, parts.len(), [value[0], value[1]]));
    }
    all
}

/// The original's registry value (its 0x20 bytes) through the title's own lookup.
fn registry_value(base: usize, table: usize, key: u64) -> Option<[u64; 4]> {
    let groups = crate::mem::u32(table)?;
    let slots = crate::mem::u64(table + 8)?;
    let f: extern "win64" fn(u32, u64, u64) -> usize = unsafe { std::mem::transmute(base + REG_LOOKUP) };
    let at = crate::guard::guarded(|| f(groups, slots, key)).ok()?;
    if at == 0 {
        return None;
    }
    let mut v = [0u64; 4];
    for (i, w) in v.iter_mut().enumerate() {
        *w = crate::mem::u64(at + i * 8)?;
    }
    Some(v)
}

/// RawStreamer path -> file id, then a streaming slot for it. Returns the slot.
fn register_file(base: usize, streamer: usize, path: &Path) -> Result<u32, String> {
    let s = path.to_str().ok_or("path not UTF-8")?;
    let c = std::ffi::CString::new(s).map_err(|_| "path holds a NUL")?;
    let vt = crate::mem::u64(streamer).ok_or("streamer unreadable")? as usize;
    let entry = crate::mem::u64(vt + RAW_VT_ENTRY).ok_or("streamer vtable unreadable")? as usize;
    let image = base..base + 0x0B00_0000;
    if !image.contains(&entry) {
        return Err(format!("streamer entry {entry:#x} outside the title"));
    }
    let open: extern "win64" fn(usize, *const std::ffi::c_char) -> u32 = unsafe { std::mem::transmute(entry) };
    let id = crate::guard::guarded(|| open(streamer, c.as_ptr())).map_err(|f| format!("fault {:#x}", f.code))? & 0xFFFF;
    if id == 0xFFFF {
        return Err("the title did not open the file".into());
    }
    let reg: extern "win64" fn(*mut u32, u32) -> *mut u32 = unsafe { std::mem::transmute(base + REGISTER_FILE) };
    let mut slot = 0x0FFF_FFFFu32;
    crate::guard::guarded(|| reg(&mut slot, id)).map_err(|f| format!("fault {:#x}", f.code))?;
    if slot & 0x0FFF_FFFF == 0x0FFF_FFFF {
        return Err(format!("file id {id} got no streaming slot"));
    }
    Ok(slot)
}

fn live() -> Option<&'static Live> {
    let p = LIVE.load(Acquire);
    // SAFETY: published once, never freed
    (!p.is_null()).then(|| unsafe { &*p })
}

/// 0x257FE90 (groups, table, key) -> value pointer: a copy's own hash answers with the copy's value, and a male-fix
/// (`_mx1_`) original hash answers with its fixed male copy's value. Every other key is the title's.
unsafe extern "win64" fn registry_lookup(regs: *mut Regs) {
    let r = unsafe { &mut *regs };
    r.rax = 0;
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    let Some(l) = live() else { return };
    if let Some(i) = l.copy_to_orig.iter().position(|(c, _)| *c == r.r8) {
        let Some(v) = value_of_copy(l, r.r8) else { return };
        r.rax = v as u64;
        ANSWERED.fetch_add(1, Relaxed);
        if i < 32 && SAID_MODEL.fetch_or(1 << i, Relaxed) & (1 << i) == 0 {
            log(&format!("the copy {:016x} is drawn", r.r8));
        }
        return;
    }
    if let Some((j, &(_, _, v))) = l.male_fixes.iter().enumerate().find(|(_, (o, _, _))| *o == r.r8) {
        static SAID_MALE_FIX: AtomicU32 = AtomicU32::new(0);
        r.rax = v as u64;
        ANSWERED.fetch_add(1, Relaxed);
        if j < 32 && SAID_MALE_FIX.fetch_or(1u32 << j, Relaxed) & (1u32 << j) == 0 {
            log(&format!("the male-fix copy for {:016x} is drawn", r.r8));
        }
    }
}

/// A copy's murmur (named by the female fur items) -> the copy's registry value.
fn value_of_copy(l: &Live, key: u64) -> Option<usize> {
    l.by_copy.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Male fur models the title already ships a female model of: (male model murmur, the title's female model murmur).
/// The female item names the title's own model, so no copy and no registry answer is needed.
pub const TITLE_FEMALE: [(u64, u64); 1] = [
    // masksnovelty_mr1_048_fc_un_full -> masksnovelty_fr1_048_fc_un_full (the animal head masks)
    (0x8966_2431_ec74_4368, 0x0b9d_9cfc_1ac3_870c),
];

/// (original model murmur, female model murmur) of every live copy plus `TITLE_FEMALE`: what the female fur items
/// swap. Empty until the copies are registered (or when `fur_copies = off`).
static HOOK_PATCHES: Mutex<Vec<hook::Patch>> = Mutex::new(Vec::new());

/// Unhooks `REG_LOOKUP` and `MODEL_DATA` on unload and waits for in-flight hook callbacks to drain.
pub fn unload() {
    UNLOADING.store(true, Release);
    if let Ok(mut g) = HOOK_PATCHES.try_lock() {
        if !g.is_empty() {
            let undo: Vec<hook::Patch> = g.iter().map(hook::undo).collect();
            if hook::write_live(&undo).is_ok() {
                g.clear();
            }
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
    while BUSY.load(Acquire) > 0 && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
}

pub fn drawable_pairs() -> Vec<(u64, u64)> {
    live().map(|l| l.copy_to_orig.iter().filter(|(c, _)| !l.kits.contains(c)).map(|&(c, o)| (o, c)).chain(TITLE_FEMALE).collect()).unwrap_or_default()
}

pub fn has_drawable_pairs() -> bool {
    !TITLE_FEMALE.is_empty() || live().is_some_and(|l| l.copy_to_orig.iter().any(|(c, _)| !l.kits.contains(c)))
}

/// (donor drawable murmur, the kit's drawable murmur) of every live garment kit (`garment_studio = on`): what a wardrobe
/// item made from a kit swaps. Never part of `drawable_pairs` (a kit is not a female fur twin). Empty until registered.
pub fn kit_pairs() -> Vec<(u64, u64)> {
    live().map(|l| l.copy_to_orig.iter().filter(|(c, _)| l.kits.contains(c)).map(|&(c, o)| (o, c)).collect()).unwrap_or_default()
}

/// Whether the copies are settled: registered, failed or off (nothing more will come).
pub fn settled() -> bool {
    !ON.load(Acquire) || DONE.load(Acquire)
}

/// A copy of this original model (by name) is live: Lucia draws her own fitted copy of it.
pub fn has_copy(original: &str) -> bool {
    live().is_some()
        && MODELS.lock().is_ok_and(|g| g.iter().any(|m| m.kit.is_none() && !m.copy.contains("_mx1_") && m.original == original))
}

/// 0x694620 (hash, flags): a copy with strands of its own answers its own model data (the original's with the copy's
/// part list); any other copy's is the original's (shared strand parts).
unsafe extern "win64" fn model_data(regs: *mut Regs) {
    let r = unsafe { &mut *regs };
    r.rax = 0;
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if r.rcx != 0 {
        for (k, v) in &STRAND_VALUES {
            if k.load(Acquire) == r.rcx {
                let p = v.load(Acquire);
                if p != 0 {
                    r.rax = p;
                    return;
                }
            }
        }
    }
    let Some(l) = live() else { return };
    if let Some((_, o)) = l.copy_to_orig.iter().find(|(c, _)| *c == r.rcx) {
        r.rcx = *o;
    } else if let Some(&(o, _, _)) = l.male_fixes.iter().find(|&&(_, c, _)| c == r.rcx) {
        r.rcx = o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_registers_present_models_and_skips_absent_ones() {
        let state = [ST_PENDING, ST_PENDING, ST_LIVE, ST_FAILED, ST_PENDING];
        let present = [true, false, true, true, true];
        assert_eq!(pass_picks(&state, &present), vec![0, 4]);
        // the skipped one is picked once its pack is in
        assert_eq!(pass_picks(&[ST_LIVE, ST_PENDING, ST_LIVE, ST_FAILED, ST_LIVE], &[true, true, true, true, true]), vec![1]);
        assert!(pass_picks(&state, &[]).is_empty());
    }

    /// The fur copy set as shipped (data/villain-wear-furcopies: built by tools/furcopy and
    /// tools/strandcopy): every list row parses, every model has all three files and every file named in a list is on
    /// disk and not empty, every strand file belongs to a listed copy, sits on disk and covers the LODs in order, and
    /// no two rows claim one strand slot. Skips (passes) where the set is not present, as in a fresh checkout.
    #[test]
    fn shipped_fur_copy_set_is_whole() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/villain-wear-furcopies");
        let Ok(strands_text) = std::fs::read_to_string(dir.join(STRANDS)) else {
            eprintln!("SKIP: no {STRANDS} in {}", dir.display());
            return;
        };
        let list_text = std::fs::read_to_string(dir.join(LIST)).expect("copies.tsv beside strands.tsv");
        let (models, warn) = parse_list(&list_text);
        assert!(warn.is_empty(), "{LIST}: {warn:?}");
        assert!(!models.is_empty());
        let size = |f: &str| std::fs::metadata(dir.join(f)).map(|m| m.len()).unwrap_or(0);
        for m in &models {
            assert_eq!(m.files.len(), 3, "{}: {:?}", m.copy, m.files);
            for f in &m.files {
                assert!(size(f) > 0, "{}: {f} missing or empty", m.copy);
            }
            assert!(m.orig.iter().chain(&m.copy_h).all(|&h| h != 0), "{}: a zero murmur", m.copy);
            assert_ne!(m.orig, m.copy_h, "{}: copy murmurs equal the original's", m.copy);
        }
        let (strands, warn) = parse_strands(&strands_text);
        assert!(warn.is_empty(), "{STRANDS}: {warn:?}");
        let mut slots = std::collections::HashSet::new();
        for s in &strands {
            assert!(models.iter().any(|m| m.copy == s.copy), "{}: strand copy not in {LIST}", s.copy);
            assert!(size(&s.file) > 0, "{}: {} missing or empty", s.copy, s.file);
            assert!(slots.insert((s.copy.clone(), s.part, s.slot)), "{} part {} slot {} twice", s.copy, s.part, s.slot);
        }
        // a part with LOD rows has its part row, and its LODs run from lod0 without a gap
        for s in strands.iter().filter(|s| s.slot == 0) {
            let lods: Vec<u8> = strands.iter().filter(|t| t.copy == s.copy && t.part == s.part && t.slot > 0).map(|t| t.slot).collect();
            let mut sorted = lods.clone();
            sorted.sort_unstable();
            assert!(sorted.iter().enumerate().all(|(i, &l)| l as usize == i + 1), "{} part {}: LODs {lods:?}", s.copy, s.part);
        }
        for s in strands.iter().filter(|s| s.slot > 0) {
            assert!(slots.contains(&(s.copy.clone(), s.part, 0)), "{} part {}: LOD row without its part row", s.copy, s.part);
        }
        let on_disk = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().extension().is_some_and(|x| x == "zsm")).count();
        assert_eq!(on_disk, strands.len(), "{on_disk} .zsm files on disk, {} rows in {STRANDS}", strands.len());
    }

    const LIST_TEXT: &str = "# header\n\
        glovesnovelty_fx1_000_large_short_full\t+hi\tglovesnovelty_mr1_000_large_short_full\t11\t21\tx\n\
        glovesnovelty_fx1_000_large_short_full\t-\tglovesnovelty_mr1_000_large_short_full\t10\t20\tx\n\
        glovesnovelty_fx1_000_large_short_full\t+lo\tglovesnovelty_mr1_000_large_short_full\t12\t22\tx\n\
        shoesnovelty_fx1_000_low_fh_full\t-\tshoesnovelty_mr1_000_low_fh_full\t30\t40\tx\n";

    #[test]
    fn strand_files_parse_with_their_slot() {
        let (f, warn) = parse_strands("# h\nc\t0\tpart\t10\tc_s0.zsm\t20\nc\t0\tlod2\t11\tc_s0_l2.zsm\t21\nc\t1\tlod9\t12\tx.zsm\t22\nc\t1\tpart\t0\tx.zsm\t22\n");
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].slot, f[0].orig, f[0].murmur), (0, 0x10, 0x20));
        assert_eq!((f[1].part, f[1].slot), (0, 3));
        assert_eq!(warn.len(), 2, "{warn:?}");
    }

    #[test]
    fn own_strands_cover_every_lod_the_original_has() {
        assert!(strands_cover(&[1, 2, 3, 4], &[9, 9, 9]));
        assert!(strands_cover(&[1, 0, 0, 0], &[0, 0, 0]));
        assert!(!strands_cover(&[1, 2, 0, 4], &[9, 9, 9]));
        assert!(!strands_cover(&[0, 2, 3, 4], &[9, 9, 9]));
        assert!(strands_cover(&[1, 2, 3, 0], &[9, 9, 0]));
    }

    #[test]
    fn the_copy_part_list_swaps_only_its_own_parts() {
        let own = [StrandPart { copy: 7, orig: 0xA, new: [0xAA, 0, 0, 0] }, StrandPart { copy: 8, orig: 0xB, new: [0xBB, 0, 0, 0] }];
        assert_eq!(copy_parts(&[0xA, 0xB, 0xC], &own, 7), vec![0xAA, 0xB, 0xC]);
        assert_eq!(copy_parts(&[0xA, 0xB], &own, 9), vec![0xA, 0xB]);
    }

    #[test]
    fn a_model_needs_all_three_files() {
        let (m, warn) = parse_list(LIST_TEXT);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].orig, [0x20, 0x22, 0x21]);
        assert_eq!(m[0].copy_h, [0x10, 0x12, 0x11]);
        assert_eq!(m[0].files.len(), 3);
        assert!(m[0].files.contains(&"glovesnovelty_fx1_000_large_short_full+hi.zdd".to_string()));
        assert_eq!(warn.len(), 1, "{warn:?}");
    }

    #[test]
    fn the_copy_value_swaps_the_names_only_when_they_match() {
        let (m, _) = parse_list(LIST_TEXT);
        assert_eq!(copy_value([0x20, 0x22, 0x21, 7], &m[0]), Some([0x10, 0x12, 0x11, 7]));
        assert_eq!(copy_value([0x20, 0x21, 0x22, 7], &m[0]), None);
    }

    fn fake_kit(name: &str, part_copy: &str) -> cac_garment::kit::Kit {
        let files = ["", "+hi", "+lo"].iter().map(|t| cac_garment::kit::KitFile { name: format!("{part_copy}{t}.zdd"), data: vec![1, 2, 3, t.len() as u8], joaat_at: 0 }).collect();
        cac_garment::kit::Kit {
            name: name.into(),
            garment: format!("modmee_imp_{name}_m"),
            label: "x".into(),
            files,
            maps: vec![(0, part_copy.into(), cac_garment::util::name64(part_copy))],
            additem: String::new(),
            manifest: String::new(),
            manifest_sha256: String::new(),
            notes: vec![],
        }
    }

    /// A temp `villain-wear-garments` with the given kits written the way the Garment Studio writes them.
    fn garments_with(tag: &str, kits: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("vw-kit-models-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (name, copy) in kits {
            let kit = fake_kit(name, copy);
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            for f in &kit.files {
                std::fs::write(dir.join(&f.name), &f.data).unwrap();
            }
            std::fs::write(dir.join(LIST), cac_garment::store::copies_rows(&kit, "hatbucket_mr1_000_regular_ws00", &["full"])).unwrap();
        }
        std::fs::create_dir_all(root.join("sources")).unwrap();
        std::fs::create_dir_all(root.join("reference")).unwrap();
        root
    }

    #[test]
    fn a_kit_is_a_copy_of_its_donor_with_its_own_files() {
        let root = garments_with("one", &[("gabc", "modmee_imp_gabc_m_full")]);
        let (ms, warn) = kit_models(&root, &[]);
        assert!(warn.is_empty(), "{warn:?}");
        assert_eq!(ms.len(), 1, "sources/ and reference/ are not kits");
        let m = &ms[0];
        assert_eq!((m.kit.as_deref(), m.copy.as_str(), m.original.as_str()), (Some("gabc"), "modmee_imp_gabc_m_full", "hatbucket_mr1_000_regular_ws00_full"));
        assert_eq!(m.files, ["modmee_imp_gabc_m_full.zdd", "modmee_imp_gabc_m_full+hi.zdd", "modmee_imp_gabc_m_full+lo.zdd"].map(String::from));
        let n = cac_garment::util::name64;
        assert_eq!(m.copy_h, [n("modmee_imp_gabc_m_full"), n("modmee_imp_gabc_m_full+lo"), n("modmee_imp_gabc_m_full+hi")]);
        assert_eq!(m.orig, [n("hatbucket_mr1_000_regular_ws00_full"), n("hatbucket_mr1_000_regular_ws00_full+lo"), n("hatbucket_mr1_000_regular_ws00_full+hi")]);
        // the files live in the kit's folder, not the fur copies'
        let p = m.file_path(Path::new("/fur"), &root, &m.files[0]);
        assert_eq!(p, root.join("gabc").join("modmee_imp_gabc_m_full.zdd"));
        assert!(p.is_file());
        // the registry check the fur copies use answers a kit: the donor's value with the three names swapped
        let v = copy_value([m.orig[0], m.orig[1], m.orig[2], 7], m).unwrap();
        assert_eq!(v, [m.copy_h[0], m.copy_h[1], m.copy_h[2], 7]);
        assert!(copy_value([1, m.orig[1], m.orig[2], 7], m).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn kits_sharing_a_donor_each_keep_their_own_copy() {
        let root = garments_with("two", &[("gone", "modmee_imp_gone_m_full"), ("gtwo", "modmee_imp_gtwo_m_full")]);
        let (ms, _) = kit_models(&root, &[]);
        assert_eq!(ms.len(), 2);
        assert_eq!(ms[0].orig, ms[1].orig, "one donor");
        assert_ne!(ms[0].copy_h[0], ms[1].copy_h[0]);
        // a copy murmur taken by a fur copy is not taken again
        let (ms2, warn) = kit_models(&root, &[ms[0].copy_h[0]]);
        assert_eq!(ms2.len(), 1);
        assert!(warn.iter().any(|w| w.contains("already registered")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_kit_missing_a_file_or_an_empty_folder_loads_nothing() {
        assert!(kit_models(Path::new("/nonexistent-garments-dir"), &[]).0.is_empty());
        let root = garments_with("miss", &[("gmis", "modmee_imp_gmis_m_full")]);
        assert!(kit_models(&root, &[]).0.len() == 1);
        std::fs::remove_file(root.join("gmis").join("modmee_imp_gmis_m_full+lo.zdd")).unwrap();
        let (ms, warn) = kit_models(&root, &[]);
        assert!(ms.is_empty() && warn.iter().any(|w| w.contains("missing")), "{warn:?}");
        let _ = std::fs::remove_dir_all(&root);
        let empty = garments_with("empty", &[]);
        assert!(kit_models(&empty, &[]).0.is_empty());
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn fur_rows_still_parse_without_a_kit() {
        let (ms, _) = parse_list(LIST_TEXT);
        assert!(ms.iter().all(|m| m.kit.is_none()));
    }
}
