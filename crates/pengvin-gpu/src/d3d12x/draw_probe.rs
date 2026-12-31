//! `dev.draw_probe`: finds which shaders draw a part of the picture, while the title runs.
//!
//! The setting names a folder. A thread looks at it five times a second:
//! - `skip`: program ids in hex (`3648eefc`), one a line, `#` starts a comment. Every draw whose pipeline holds one of
//!   them, and every dispatch of one, is not recorded, from the next list on. Writing the file again changes the set;
//!   an empty or removed file skips nothing. Halving the set and looking at the screen finds the shader that draws a
//!   pixel. Later work reads what a skipped dispatch would have written, so skipping compute can hang the card itself.
//! - `census` (any content, a number of milliseconds or empty for 100): for that long, every draw is counted by its
//!   pipeline's programs and targets and every dispatch by its program, then `census-N.txt` lists them in the order
//!   first drawn or dispatched, and `census` is removed.
//! - `shot` (ours): a name; the next frame shown is written to `NAME.png` in the folder.
//! - `dump`: program ids as in `skip`. The next draw that uses one writes its code as the card's machine code,
//!   `program-ID-STAGE-wave32|wave64.bin`, once each; then `dump` is removed.
//!
//! Off (no folder), a draw reads one atomic.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use pengvin_probe::Mutex;

use super::pipeline::{CodeBlob, Targets};
use pengvin_shader::native::HwStage;

static ON: AtomicBool = AtomicBool::new(false);
static SKIPPING: AtomicBool = AtomicBool::new(false);
static COUNTING: AtomicBool = AtomicBool::new(false);
static DUMPING: AtomicBool = AtomicBool::new(false);
static DUMP: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
static READY: Mutex<Vec<(HwStage, CodeBlob, bool)>> = Mutex::new(Vec::new());
static SKIP: RwLock<Option<Arc<HashSet<u32>>>> = RwLock::new(None);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    programs: [u32; 4],
    colors: [u32; 8],
    count: u8,
    depth: u32,
    samples: u32,
}

static COUNTS: Mutex<BTreeMap<Key, (u64, u64)>> = Mutex::new(BTreeMap::new());
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// Compute programs counted for the census: (order first dispatched, dispatches).
static DISPATCHES: Mutex<BTreeMap<u32, (u64, u64)>> = Mutex::new(BTreeMap::new());

/// Starts the folder's watcher: once, from the settings.
pub fn start(dir: Option<PathBuf>) {
    static STARTED: OnceLock<()> = OnceLock::new();
    let Some(dir) = dir else { return };
    let _ = DIR.set(dir.clone());
    STARTED.get_or_init(|| {
        if let Err(why) = std::fs::create_dir_all(&dir) {
            tracing::warn!(dir = %dir.display(), %why, "dev.draw_probe: the folder could not be made; the probe is off");
            return;
        }
        tracing::info!(dir = %dir.display(), "dev.draw_probe: watching skip and census");
        let spawned = std::thread::Builder::new().name("draw-probe".into()).spawn(move || watch(&dir));
        if let Err(why) = spawned {
            tracing::warn!(%why, "dev.draw_probe: no watcher thread");
        } else {
            ON.store(true, Relaxed);
        }
    });
}

#[inline]
pub(super) fn active() -> bool {
    ON.load(Relaxed)
}

/// Whether the next draw with one of these programs is to be described: it is one `dump` asks for.
pub(super) fn describes(programs: [u32; 4]) -> bool {
    DUMPING.load(Relaxed)
        && DUMP.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|ids| programs.iter().any(|p| ids.contains(p)))
}

/// The binaries `try-NN.bin` of the folder, in the order of their numbers.
pub(super) fn tries() -> Vec<(u32, Vec<u8>)> {
    let Some(files) = DIR.get().and_then(|dir| std::fs::read_dir(dir).ok()) else { return Vec::new() };
    let mut tries: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let step = name.strip_prefix("try-")?.strip_suffix(".bin")?.parse().ok()?;
            Some((step, std::fs::read(file.path()).ok()?))
        })
        .collect();
    tries.sort_by_key(|&(step, _)| step);
    tries
}

/// Writes what the driver holds for a described draw's shader objects: `object-PROGRAM-STAGEBIT.bin`.
pub(super) fn objects(programs: [u32; 4], stages: impl Iterator<Item = (u32, u64)>) {
    let (Some(dir), Some(vk)) = (DIR.get(), super::backend::get()) else { return };
    for (bit, shader) in stages.filter(|&(_, shader)| shader != 0) {
        match vk.shader_object_binary(shader) {
            Ok(binary) => {
                let _ = std::fs::write(dir.join(format!("object-{:08x}-{bit:x}.bin", programs[0])), binary);
            }
            Err(why) => tracing::warn!(%why, bit, "dev.draw_probe: a shader object's binary"),
        }
    }
}

/// The image descriptors (T#, 8 words) in the title's tables a draw's user words point to, as the CPU sees them now.
pub(super) fn tables(user: &[u32]) -> String {
    let mut text = String::new();
    for (k, &at) in user.iter().enumerate() {
        if at < 0x1_0000 || at & 3 != 0 {
            continue;
        }
        for row in 0..32u64 {
            let mut words = [0u32; 8];
            if !super::crumbs::peek(u64::from(at) + row * 32, bytemuck::cast_slice_mut(&mut words)) {
                break;
            }
            let _ = write!(text, "\n  u{k} {at:08x}+{:#05x}:", row * 32);
            for w in words {
                let _ = write!(text, " {w:08x}");
            }
        }
    }
    text
}

pub(super) fn skipped(programs: [u32; 4], targets: &Targets, pipeline: &super::pipeline::PipelineState) -> bool {
    if COUNTING.load(Relaxed) {
        count(programs, targets);
    }
    if DUMPING.load(Relaxed) {
        dump(programs, pipeline);
    }
    if !SKIPPING.load(Relaxed) {
        return false;
    }
    let set = SKIP.read().unwrap_or_else(|e| e.into_inner()).clone();
    let out = set.is_some_and(|set| programs.iter().any(|p| *p != 0 && set.contains(p)));
    if out {
        SKIPPED.fetch_add(1, Relaxed);
    }
    out
}

/// Whether a dispatch of this compute program is left out; counts it for a census.
pub(super) fn skips_dispatch(program: u32) -> bool {
    if COUNTING.load(Relaxed) {
        let mut counts = DISPATCHES.lock().unwrap_or_else(|e| e.into_inner());
        if COUNTING.load(Relaxed) {
            let order = counts.len() as u64;
            counts.entry(program).or_insert((order, 0)).1 += 1;
        }
    }
    if !SKIPPING.load(Relaxed) {
        return false;
    }
    let out = SKIP.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|set| set.contains(&program));
    if out {
        SKIPPED.fetch_add(1, Relaxed);
    }
    out
}

fn dump(programs: [u32; 4], pipeline: &super::pipeline::PipelineState) {
    let mut asked = DUMP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ids) = asked.as_mut() else { return };
    if !programs.iter().any(|p| ids.contains(p)) {
        return;
    }
    let Some(stages) = pipeline.graphics_programs() else { return };
    for (stage, code, opts) in stages.iter() {
        let id = code.program_id();
        if !ids.remove(&id) {
            continue;
        }
        READY.lock().unwrap_or_else(|e| e.into_inner()).push((*stage, code.clone(), opts.wave64));
    }
    if ids.is_empty() {
        *asked = None;
        DUMPING.store(false, Relaxed);
    }
}

fn count(programs: [u32; 4], targets: &Targets) {
    let key = Key { programs, colors: targets.colors, count: targets.count, depth: targets.depth, samples: targets.samples };
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    if !COUNTING.load(Relaxed) {
        return;
    }
    let order = counts.len() as u64;
    counts.entry(key).or_insert((order, 0)).1 += 1;
}

fn write_programs(dir: &Path) {
    let ready = std::mem::take(&mut *READY.lock().unwrap_or_else(|e| e.into_inner()));
    for (stage, code, wave64) in ready {
        let id = code.program_id();
        let out = dir.join(format!("program-{id:08x}-{stage:?}-wave{}.bin", if wave64 { 64 } else { 32 }));
        let write = || -> std::io::Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(&code.bytes())?;
            file.persist(&out)?;
            Ok(())
        };
        match write() {
            Ok(()) => tracing::info!(file = %out.display(), "dev.draw_probe: program written"),
            Err(why) => tracing::warn!(file = %out.display(), %why, "dev.draw_probe: program not written"),
        }
    }
}

fn request(dir: &Path, name: &str) -> Option<String> {
    let path = dir.join(name);
    if !path.is_file() {
        return None;
    }
    let pending = tempfile::NamedTempFile::new_in(dir).ok()?.into_temp_path();
    std::fs::rename(&path, &pending).ok()?;
    match std::fs::read_to_string(&pending) {
        Ok(text) => Some(text),
        Err(why) => {
            tracing::warn!(name, %why, "dev.draw_probe: request not read");
            let _ = pending.persist_noclobber(&path);
            None
        }
    }
}

fn read_skip(path: &Path) {
    let set = match std::fs::read_to_string(path) {
        Ok(text) => parse_ids(&text),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
        Err(_) => return,
    };
    let mut skip = SKIP.write().unwrap_or_else(|e| e.into_inner());
    if skip.as_deref().map_or(set.is_empty(), |old| *old == set) {
        return;
    }
    let size = set.len();
    *skip = (!set.is_empty()).then(|| Arc::new(set));
    SKIPPING.store(size != 0, Relaxed);
    let was = SKIPPED.swap(0, Relaxed);
    tracing::info!(programs = size, skipped_before = was, "dev.draw_probe: skip set read");
}

fn write_census(dir: &Path, serial: &mut u64, ms: u64) -> std::io::Result<()> {
    COUNTING.store(false, Relaxed);
    let counts = std::mem::take(&mut *COUNTS.lock().unwrap_or_else(|e| e.into_inner()));
    let dispatches = std::mem::take(&mut *DISPATCHES.lock().unwrap_or_else(|e| e.into_inner()));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(census_text(&counts, &dispatches, ms).as_bytes())?;
    loop {
        *serial += 1;
        let out = dir.join(format!("census-{serial}.txt"));
        match file.persist_noclobber(&out) {
            Ok(_) => {
                tracing::info!(file = %out.display(), kinds = counts.len(), "dev.draw_probe: census written");
                return Ok(());
            }
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
            Err(e) => return Err(e.error),
        }
    }
}

fn watch(dir: &Path) {
    let skip = dir.join("skip");
    let mut serial = 0;
    let mut census = None;
    let interval = Duration::from_millis(200);
    loop {
        if let Some((end, ms)) = census && Instant::now() >= end {
            if let Err(why) = write_census(dir, &mut serial, ms) {
                tracing::warn!(%why, "dev.draw_probe: census not written");
            }
            census = None;
        }
        read_skip(&skip);
        write_programs(dir);
        if let Some(text) = request(dir, "dump") {
            let ids = parse_ids(&text);
            tracing::info!(programs = ids.len(), "dev.draw_probe: dumping the next draws' programs");
            let mut asked = DUMP.lock().unwrap_or_else(|e| e.into_inner());
            *asked = (!ids.is_empty()).then_some(ids);
            DUMPING.store(asked.is_some(), Relaxed);
        }
        // Ours: `shot` (a name): the next frame shown is written to NAME.png here, as a scene's shot.
        if let Some(text) = request(dir, "shot") {
            let name = text.trim();
            let name = if name.is_empty() { "shot" } else { name };
            let out = dir.join(format!("{name}.png"));
            let _ = std::thread::Builder::new().name("draw-probe-shot".into()).spawn(move || {
                let Some(take) = SHOT.get() else {
                    tracing::warn!("dev.draw_probe: shot not written (no shot taker registered)");
                    return;
                };
                match take(out, Duration::from_secs(10)) {
                    Ok(path) => tracing::info!(file = %path.display(), "dev.draw_probe: shot written"),
                    Err(why) => tracing::warn!(%why, "dev.draw_probe: shot not written"),
                }
            });
        }
        if census.is_none() && let Some(asked) = request(dir, "census") {
            let ms = asked.trim().parse::<u64>().unwrap_or(100).clamp(10, 300_000);
            census = Some((Instant::now() + Duration::from_millis(ms), ms));
            COUNTING.store(true, Relaxed);
        }
        let delay = census.map_or(interval, |(end, _)| end.saturating_duration_since(Instant::now()).min(interval));
        std::thread::park_timeout(delay);
    }
}

fn parse_ids(text: &str) -> HashSet<u32> {
    text.lines()
        .filter_map(|line| line.split('#').next())
        .flat_map(|line| line.split([' ', ',', '\t']))
        .filter_map(|word| {
            let word = word.trim();
            let word = word.rsplit('-').next().unwrap_or(word);
            u32::from_str_radix(word.trim_start_matches("0x"), 16).ok()
        })
        .collect()
}

fn census_text(counts: &BTreeMap<Key, (u64, u64)>, dispatches: &BTreeMap<u32, (u64, u64)>, ms: u64) -> String {
    let mut rows: Vec<_> = counts.iter().collect();
    rows.sort_by_key(|(_, (first, _))| *first);
    let draws: u64 = rows.iter().map(|(_, (_, n))| n).sum();
    let mut text = format!("# {draws} draws in {ms} ms, {} kinds, in the order first drawn\n", rows.len());
    text.push_str("# programs (stage order of the pipeline) | draws | colour formats | depth format | samples\n");
    for (key, (_, n)) in rows {
        let programs: Vec<String> = key.programs.iter().filter(|p| **p != 0).map(|p| format!("{p:08x}")).collect();
        let colors: Vec<String> = key.colors[..usize::from(key.count).min(8)].iter().map(|c| c.to_string()).collect();
        let _ = writeln!(text, "{} | {n} | [{}] | {} | {}", programs.join(" "), colors.join(","), key.depth, key.samples);
    }
    let mut rows: Vec<_> = dispatches.iter().collect();
    rows.sort_by_key(|(_, (first, _))| *first);
    let total: u64 = rows.iter().map(|(_, (_, n))| n).sum();
    let _ = writeln!(text, "# {total} dispatches, {} compute programs, in the order first dispatched", rows.len());
    text.push_str("# program | dispatches\n");
    for (program, (_, n)) in rows {
        let _ = writeln!(text, "{program:08x} | {n}");
    }
    text
}


/// Ours (debug): at the water patch generator's dispatch, every ~3 s, the user words, the water body records
/// (stride 0x54, texture indices at +0x1c and +0x34) and their T#s from the bindless heap. Read through
/// `process_vm_readv`, so an address that is not mapped gives nothing instead of a fault.
pub(super) fn water_bodies(user: &[u32], heaps: [u64; 2]) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if now < LAST.load(Relaxed) + 3 {
        return;
    }
    LAST.store(now, Relaxed);
    fn read(addr: u64, n: usize) -> Option<Vec<u32>> {
        if addr < 0x10000 {
            return None;
        }
        let mut out = vec![0u32; n];
        // SAFETY: a byte view of our own buffer.
        let bytes = unsafe { std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<u8>(), n * 4) };
        super::crumbs::peek(addr, bytes).then_some(out)
    }
    let hex = |w: &[u32]| w.iter().map(|x| format!("{x:08x}")).collect::<Vec<_>>().join(" ");
    let mut text = format!("user {} heaps {:#x} {:#x}\n", hex(&user[..user.len().min(16)]), heaps[0], heaps[1]);
    for (k, &table) in user.iter().enumerate().take(16) {
        let Some(t) = read(u64::from(table), 16) else { continue };
        text += &format!("table u{k} {table:08x}: {}\n", hex(&t));
    }
    // The generator's constants (V#s at its table +0x140/+0x160; s45 at +0x160's dword 1 scales patches).
    for vk in [0x140u64, 0x160] {
        let Some(t) = read(u64::from(user[5]) + vk, 4) else { continue };
        let base = u64::from(t[0]) | (u64::from(t[1] & 0xffff) << 32);
        if let Some(c) = read(base, 64) {
            let floats = c.iter().map(|x| format!("{:.4}", f32::from_bits(*x))).collect::<Vec<_>>().join(" ");
            text += &format!("u5+{vk:#x}: V# base {base:#x} size {:#x}\n  words {}\n  floats {floats}\n", t[2], hex(&c));
        }
    }
    for tk in [4usize, 5] {
        let table = u64::from(user[tk]);
        for vk in [0u64, 0x20, 0x40, 0x60, 0x80, 0xa0, 0xc0] {
            let Some(t) = read(table + vk, 4) else { continue };
            let base = u64::from(t[0]) | (u64::from(t[1] & 0xffff) << 32);
            let stride = (t[1] >> 16) & 0x3fff;
            text += &format!("u{tk}+{vk:#x}: V# base {base:#x} stride {stride:#x} records {}\n", t[2]);
            if stride != 0x54 {
                continue;
            }
            for i in 0..u64::from(t[2]).min(48) {
                let Some(r) = read(base + i * 0x54, 21) else { break };
                text += &format!("record {i}: {}\n", hex(&r));
                for idx in [r[3], r[13]] {
                    for hk in [0usize, 1] {
                        if idx == 0 || idx >= 0x100000 || i >= 8 { continue }
                        let Some(d) = read(u64::from(heaps[hk] as u32) + u64::from(idx) * 32, 8) else { continue };
                        let w = ((d[1] >> 30) | ((d[2] & 0xfff) << 2)) + 1;
                        let h = ((d[2] >> 14) & 0x3fff) + 1;
                        if hk == 0 && d[3] >> 28 == 9 {
                            let va = (u64::from(d[0]) | (u64::from(d[1] & 0xff) << 32)) << 8;
                            let w = ((d[1] >> 30) | ((d[2] & 0xfff) << 2)) + 1;
                            let h = ((d[2] >> 14) & 0x3fff) + 1;
                            let n = ((w * h) as usize).div_ceil(4).min(1 << 18);
                            // Ours (debug): `PENGVIN_ATLAS_FILL=<byte>` writes the atlas's first 4 KB (its top-left
                            // tile, every row the near bodies use) once: does its content shape the sheet?
                            if let Some(fill) = std::env::var("PENGVIN_ATLAS_FILL").ok().and_then(|v| u8::from_str_radix(v.trim_start_matches("0x"), 16).ok()) {
                                let mut probe = [0u8; 4];
                                if super::crumbs::peek(va, &mut probe) && probe[0] != fill {
                                    // SAFETY: the atlas's mapped title memory (the peek read it); debug only.
                                    unsafe { std::ptr::write_bytes(va as *mut u8, fill, 4096) };
                                    tracing::warn!("atlas {idx:#x} first 4 KB filled with {fill:#x}");
                                }
                            }
                            if let (Some(texels), Some(dir)) = (read(va, n), DIR.get()) {
                                let bytes: Vec<u8> = texels.iter().flat_map(|x| x.to_le_bytes()).collect();
                                let _ = std::fs::write(dir.join(format!("atlas-{idx:x}-{w}x{h}.bin")), bytes);
                                tracing::warn!("generator atlas {idx:#x} words {:08x?} held as:{}", d, super::textures::describe_at(va, 1));
                                if let Some(table) = read(va + 0x10000, (w * 4) as usize) {
                                    let _ = std::fs::write(dir.join(format!("table-{idx:x}-{now}.txt")), hex(&table));
                                }
                            }
                        }
                        text += &format!("  T# {idx:#x} at heap{hk}: {} | fmt {} {w}x{h} base {} last {} sel {:o} type {}\n",
                            hex(&d), (d[1] >> 20) & 0x1ff, (d[3] >> 12) & 15, (d[3] >> 16) & 15, d[3] & 0xfff, d[3] >> 28);
                    }
                }
            }
        }
    }
    if let Some(dir) = DIR.get() {
        let _ = std::fs::write(dir.join(format!("water-{now}.txt")), text);
    }
}

/// Ours (debug): `PENGVIN_WATER_BLANK=A-B,C,...` (record indices) points the listed water body records' curve atlas
/// (dword 3) at descriptor 0 before the patch generator runs, at every one of its dispatches: a null T# reads 0, so
/// both edges read 1 and the body makes no patch. Finds which body draws a sheet.
pub(super) fn water_blank(user: &[u32]) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static SET: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
    static SAID: AtomicU32 = AtomicU32::new(0);
    let set = SET.get_or_init(|| {
        std::env::var("PENGVIN_WATER_BLANK").ok().map_or_else(Vec::new, |v| {
            v.split(',').filter_map(|p| {
                let (a, b) = p.split_once('-').unwrap_or((p, p));
                Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
            }).collect()
        })
    });
    if set.is_empty() {
        return;
    }
    let mut blanked = 0u32;
    for tk in [4usize, 5] {
        let Some(&table) = user.get(tk) else { continue };
        for vk in [0u64, 0x20, 0x40, 0x60, 0x80, 0xa0, 0xc0] {
            let mut t = [0u8; 12];
            if !super::crumbs::peek(u64::from(table) + vk, &mut t) {
                continue;
            }
            let w = |i: usize| u32::from_le_bytes(t[i * 4..i * 4 + 4].try_into().unwrap_or_default());
            let base = u64::from(w(0)) | (u64::from(w(1) & 0xffff) << 32);
            if (w(1) >> 16) & 0x3fff != 0x54 {
                continue;
            }
            for &(a, b) in set {
                for i in a..=b.min(u64::from(w(2)).saturating_sub(1)) {
                    let at = base + i * 0x54 + 3 * 4;
                    let mut cur = [0u8; 4];
                    if super::crumbs::peek(at, &mut cur) && cur != [0; 4] {
                        // SAFETY: a mapped word of the title's own record buffer (the peek read it); debug only.
                        unsafe { std::ptr::write_volatile(at as *mut u32, 0) };
                        blanked += 1;
                    }
                }
            }
        }
    }
    if blanked > 0 && SAID.fetch_add(1, Relaxed) < 5 {
        tracing::warn!("water blank: {blanked} records' atlas set to 0");
    }
}

/// Ours (debug): `PENGVIN_WATCH_VA=START:LEN` (hex) logs, up to 400 times, each copy, fill, clear and view whose
/// destination starts in the range.
static WATCH_RANGE: OnceLock<Option<(u64, u64)>> = OnceLock::new();

/// Ours (debug): what takes a `shot` (the runtime's scene marks, registered at its start: this crate cannot name it).
pub type ShotTaker = fn(PathBuf, Duration) -> Result<PathBuf, String>;
static SHOT: OnceLock<ShotTaker> = OnceLock::new();

pub fn set_shot_taker(take: ShotTaker) {
    let _ = SHOT.set(take);
}

pub(crate) fn watch_range() -> Option<(u64, u64)> {
    *WATCH_RANGE.get_or_init(|| {
        let v = std::env::var("PENGVIN_WATCH_VA").ok()?;
        let (a, b) = v.split_once(':')?;
        Some((u64::from_str_radix(a.trim_start_matches("0x"), 16).ok()?, u64::from_str_radix(b.trim_start_matches("0x"), 16).ok()?))
    })
}

pub(crate) fn watch_hit(what: &str, dst: u64, len: u64, detail: impl FnOnce() -> String) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static SAID: AtomicU32 = AtomicU32::new(0);
    let Some((start, n)) = watch_range() else { return };
    let end = dst.saturating_add(len.max(1));
    if end <= start || dst >= start + n || SAID.fetch_add(1, Relaxed) >= 400 {
        return;
    }
    tracing::warn!("watch: {what} at {dst:#x} len {len:#x}: {}", detail());
}

/// Ours (debug): the water shape atlas passes (reset, fill, blit): their table's T#s, decoded. A stand-in for a
/// texture not yet streamed shows `sel 0` (all four channels ZERO).
pub(super) fn atlas_barrier() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PENGVIN_ATLAS_BARRIER").is_some_and(|v| v == "1"))
}

pub(super) fn atlas_pass(program: u32, user: &[u32], dispatches: u32) {
    let name = match program { 0xf123abbd => "reset", 0xeb9c3206 => "fill", _ => "blit" };
    let mut line = format!("atlas pass {name} ({dispatches} dispatches) user {:08x?}:", &user[..8.min(user.len())]);
    let table = u64::from(user[4]);
    for k in 0..2u64 {
        let mut raw = [0u8; 32];
        if table < 0x10000 || !super::crumbs::peek(table + k * 32, &mut raw) {
            line += " (unreadable)";
            break;
        }
        let d: [u32; 8] = std::array::from_fn(|i| u32::from_le_bytes(raw[4 * i..4 * i + 4].try_into().unwrap()));
        let va = (u64::from(d[0]) | u64::from(d[1] & 0xff) << 32) << 8;
        let w = ((d[1] >> 30) | ((d[2] & 0xfff) << 2)) + 1;
        let h = ((d[2] >> 14) & 0x3fff) + 1;
        line += &format!(" | T#{k} va {va:#x} fmt {} {w}x{h} sel {:o} sw {} type {} words {d:08x?}", (d[1] >> 20) & 0x1ff, d[3] & 0xfff, (d[3] >> 20) & 0x1f, d[3] >> 28);
        line += &format!(" held:{}", super::textures::describe_at(va, 1));
        if name == "fill" && k == 0 {
            use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Relaxed);
            let len = ((w * h) as usize).min(4 << 20);
            let mut bytes = vec![0u8; len];
            if n < 12 && super::crumbs::peek(va, &mut bytes) && let Some(dir) = DIR.get() {
                let nonzero = bytes.iter().filter(|&&b| b != 0).count();
                line += &format!(" (source nonzero bytes {nonzero} of {len})");
                let _ = std::fs::write(dir.join(format!("source-{n}-{va:x}-{w}x{h}.bin")), &bytes);
                // The same bytes later, when the GPU has likely run the fill.
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for ms in [50u64, 200, 1000, 3000] {
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                        let mut later = vec![0u8; len];
                        if super::crumbs::peek(va, &mut later) {
                            let mut seen = [false; 256];
                            later.iter().for_each(|&b| seen[b as usize] = true);
                            let distinct = seen.iter().filter(|&&s| s).count();
                            let nonzero = later.iter().filter(|&&b| b != 0).count();
                            tracing::warn!("atlas source {n} at {va:#x} +{ms} ms: nonzero {nonzero} distinct {distinct}");
                            let _ = std::fs::write(dir.join(format!("source-{n}-{va:x}-{w}x{h}-later{ms}.bin")), &later);
                        }
                    }
                });
            }
        }
    }
    if name == "blit" {
        let mut raw = [0u8; 8];
        if super::crumbs::peek(table, &mut raw) {
            let d0 = u32::from_le_bytes(raw[0..4].try_into().unwrap());
            let d1 = u32::from_le_bytes(raw[4..8].try_into().unwrap());
            let va = (u64::from(d0) | u64::from(d1 & 0xff) << 32) << 8;
            line += &format!(" | atlas held as:{}", super::textures::describe_at(va, 1));
        }
    }
    // The pass constants (a V# at table +0x40): width, shift or row.
    let mut v = [0u8; 16];
    if table >= 0x10000 && super::crumbs::peek(table + 0x40, &mut v) {
        let w0 = u32::from_le_bytes(v[0..4].try_into().unwrap());
        let w1 = u32::from_le_bytes(v[4..8].try_into().unwrap());
        let base = u64::from(w0) | (u64::from(w1 & 0xffff) << 32);
        let mut c = [0u8; 16];
        if base >= 0x10000 && super::crumbs::peek(base, &mut c) {
            let c: [u32; 4] = std::array::from_fn(|i| u32::from_le_bytes(c[4 * i..4 * i + 4].try_into().unwrap()));
            line += &format!(" | constants at {base:#x}: {c:?}");
        }
    }
    tracing::warn!("{line}");
}
