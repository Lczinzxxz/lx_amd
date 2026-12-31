//! LARP on PengVIn: Lucia's fur copies take the edits LARP serves on their originals (larp-extension 0.1.0, GPL-3.0-
//! or-later, vendored in `larp/`: its own crate reads the player's mods and list, so the edits are exactly LARP's).
//! LARP serves a mod's changes as the title reads its files; our copies are our own files, so this does the same for
//! them: at start-up the merged copies (`fur_larp_logic`) are made in memory, and a file watcher serves them as the
//! title reads the copy files. No file is written.
//!
//! LARP counts as on when PengVIn's mods folder holds `LARP.so` and PengVIn's state switches the mod `LARP` on. The
//! mods folder and the game's folder are found by LARP's rules (`LARP.ini`, else the `LARP` folder; the game's
//! folder from `LARP.ini`, else from the title's own GetModuleFileNameW + CreateFileW, as LARP finds it). fur_copies
//! registers its files only once this has settled.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

use larp_mods::check::{Folder, GameFiles, NoExtension};
use larp_mods::index::{Decoding, Source as Chunk};
use larp_mods::pengvin::{FOLDER, LIBRARY, SETTINGS};
use pengvin_mod::events::{COMPRESSION_NONE, FileWatcher, ReadInfo};

use crate::fur_larp_logic::{self as fl, Source, Tally};

const PACKS: &str = "packs.rpf";
/// PengVIn's mod id of a loose `LARP.so`.
const LARP_ID: &str = "LARP";

static SETTLED: AtomicBool = AtomicBool::new(false);
/// The merged copy files, by file name; set once, before SETTLED.
static MERGED: OnceLock<Vec<(String, Vec<u8>)>> = OnceLock::new();
static SERVED: AtomicU64 = AtomicU64::new(0);
static SAID_PACKED: AtomicBool = AtomicBool::new(false);

fn log(s: &str) {
    crate::log(&format!("fur_larp: {s}"));
}

/// Whether the merged copies are made (or there is nothing to merge): fur_copies registers its files after this.
pub fn settled() -> bool {
    SETTLED.load(Acquire)
}

/// Start-up, on the mod's entry thread (where LARP itself starts). `furcopies` = the fur copies' folder, None when
/// they are off.
pub fn begin(furcopies: Option<&Path>) {
    let found = furcopies.and_then(|f| larp_here().map(|(mods, game)| (mods, game, f.to_path_buf())));
    let Some((mods, game, dir)) = found else {
        SETTLED.store(true, Release);
        return;
    };
    let Some(host) = crate::host() else {
        SETTLED.store(true, Release);
        return;
    };
    if host.world().watch_files(&WATCHER, 0).is_none() {
        log("the host refused the file watcher: the copies keep their own shape");
        SETTLED.store(true, Release);
        return;
    }
    std::thread::spawn(move || {
        let made = std::panic::catch_unwind(|| merge_copies(&mods, &game, &dir)).unwrap_or_else(|_| {
            log("making the merged copies failed: the copies keep their own shape");
            Vec::new()
        });
        let _ = MERGED.set(made.into_iter().map(|(f, b, _)| (f, b)).collect());
        SETTLED.store(true, Release);
    });
}

/// LARP's mods folder and the game's folder, when LARP is on.
fn larp_here() -> Option<(PathBuf, PathBuf)> {
    let root = crate::data_dir().and_then(crate::mods_root_from_data_dir)?;
    if !root.join(LIBRARY).is_file() {
        return None;
    }
    let state = std::fs::read_to_string(root.join(".pengvin").join("state.toml")).unwrap_or_default();
    if !fl::switched_on(&state, LARP_ID) {
        log("LARP is installed but switched off");
        return None;
    }
    let home = larp_mods::pengvin::home();
    let (ini, _) = larp_mods::pengvin::read(&root.join(SETTINGS), home.as_deref());
    let mods = ini.mods.clone().unwrap_or_else(|| root.join(FOLDER));
    if !mods.is_dir() {
        log(&format!("LARP's mods folder {} is not there", mods.display()));
        return None;
    }
    let game = match ini.game.clone() {
        Some(g) if g.is_dir() => g,
        Some(g) => {
            log(&format!("the game folder LARP.ini names ({}) is not there", g.display()));
            return None;
        }
        None => match game_folder() {
            Ok(g) => g,
            Err(e) => {
                log(&format!("the game's folder was not found ({e})"));
                return None;
            }
        },
    };
    log(&format!("LARP is on: mods {}, game {}", mods.display(), game.display()));
    Some((mods, game))
}

/// The game's folder through the title's own GetModuleFileNameW, CreateFileW and CloseHandle (LARP's game.rs).
fn game_folder() -> Result<PathBuf, String> {
    type ModuleFileName = unsafe extern "win64" fn(*mut std::ffi::c_void, *mut u16, u32) -> u32;
    type CreateFile = unsafe extern "win64" fn(*const u16, u32, u32, *const std::ffi::c_void, u32, u32, *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    type CloseHandle = unsafe extern "win64" fn(*mut std::ffi::c_void) -> i32;
    let host = crate::host().ok_or("no host")?;
    let base = host.title_base();
    let read = |at: usize, out: &mut [u8]| crate::mem::bytes(at, out);
    let function = |name: &str| match fl::import(&read, base, name) {
        Some(0) | None => Err(format!("the title's import table has no {name}")),
        Some(a) => Ok(a),
    };
    let (mfn, create, close) = (function("GetModuleFileNameW")?, function("CreateFileW")?, function("CloseHandle")?);
    // SAFETY: the host bound these import slots to its own Win64 functions of these names (Windows' signatures).
    let (mfn, create, close) = unsafe {
        (std::mem::transmute::<usize, ModuleFileName>(mfn), std::mem::transmute::<usize, CreateFile>(create), std::mem::transmute::<usize, CloseHandle>(close))
    };
    let mut buf = [0u16; 1024];
    // SAFETY: a null module asks for the title's own path; the buffer holds 1024 units.
    let len = unsafe { mfn(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("GetModuleFileNameW gave no path".into());
    }
    let path = String::from_utf16_lossy(&buf[..len]);
    let name = fl::base_name(&path).to_string();
    let wide: Vec<u16> = buf[..len].iter().copied().chain([0]).collect();
    // SAFETY: a nul-terminated path, read-only, existing file only.
    let h = unsafe { create(wide.as_ptr(), 0x8000_0000, 1, std::ptr::null(), 3, 0x80, std::ptr::null_mut()) };
    if h.is_null() || h as usize == usize::MAX {
        return Err(format!("{path} could not be opened"));
    }
    let found = fl::opened_as(Path::new("/proc/self/fd"), &name);
    // SAFETY: the handle came from the title's CreateFileW and is closed once.
    unsafe { close(h) };
    found?.parent().map(Path::to_path_buf).ok_or_else(|| "the title's file has no folder".into())
}

/// The original chunk of `row`, decoded, checked against the copy's own record of it.
fn stock(folder: &Folder, row: &Source) -> Result<Vec<u8>, String> {
    let raw = folder.read(PACKS, row.offset, row.stored).map_err(|e| format!("{PACKS} at {}: {e}", row.offset))?;
    let decoding = if row.zlib { Decoding::Zlib } else { Decoding::Stored };
    let b = larp_mods::check::decode(decoding, &raw, row.size).map_err(|e| e.to_string())?;
    if cac_garment::sha256::sha256(&b) != row.sha256 {
        return Err(format!("the title's chunk at {} is not the one the copy was made from", row.offset));
    }
    Ok(b)
}

/// LARP's bytes of a chunk: the stock bytes with every used edit applied in order, as LARP's loader applies them
/// (none when the mod was made from other bytes, as LARP then serves the chunk unchanged).
fn larp_bytes(stock: &[u8], patch: Option<&larp_mods::Patch>) -> Result<Vec<u8>, String> {
    let mut out = stock.to_vec();
    let Some(p) = patch else { return Ok(out) };
    let Chunk::Game { original } = p.source else { return Ok(out) };
    if p.grown_size.is_some() || blake3::hash(stock).as_bytes() != &original {
        return Ok(out);
    }
    for e in &p.edits {
        larp_mods::edit::apply(&e.data, &mut out).map_err(|r| r.to_string())?;
    }
    Ok(out)
}

/// Every copy file in `dir` whose original LARP edits, merged: (file name, merged file, tally). Logs each.
pub fn merge_copies(mods: &Path, game: &Path, dir: &Path) -> Vec<(String, Vec<u8>, Tally)> {
    let folder = Folder(game.to_path_buf());
    let session = larp_mods::load(mods, &folder, &larp_mods::Capabilities::shipped(), &NoExtension);
    let patches = session.patches(PACKS);
    let text = std::fs::read_to_string(dir.join(fl::SOURCES)).unwrap_or_default();
    let (rows, warn) = fl::parse_sources(&text);
    for w in warn.iter().take(4) {
        log(w);
    }
    let patch_at = |r: &Source| patches.iter().find(|p| p.offset == r.offset && p.decoded_size == r.size).map(|p| &**p);
    let mut files: Vec<&str> = rows.iter().filter(|r| patch_at(r).is_some()).map(|r| r.file.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    let mut out = Vec::new();
    for f in files {
        let row = |physical: bool| rows.iter().find(|r| r.file == f && r.physical == physical);
        let (Some(rv), Some(rp)) = (row(false), row(true)) else { continue };
        let made = (|| {
            let (sv, sp) = (stock(&folder, rv)?, stock(&folder, rp)?);
            let (lv, lp) = (larp_bytes(&sv, patch_at(rv))?, larp_bytes(&sp, patch_at(rp))?);
            if lv == sv && lp == sp {
                return Err("LARP's mod was made from other bytes".to_string());
            }
            let file = std::fs::read(dir.join(f)).map_err(|e| e.to_string())?;
            fl::merge_file(f, &file, (&sv, &sp), (&lv, &lp))
        })();
        match made {
            Ok((b, t)) => {
                log(&format!("{f}: LARP's edits carried ({} moved, {} taken, {} both changed, {} left)", t.moved, t.taken, t.conflicts, t.left));
                out.push((f.to_string(), b, t));
            }
            Err(e) => log(&format!("{f}: left as it is ({e})")),
        }
    }
    if out.is_empty() {
        log("LARP edits none of the copies' originals");
    }
    out
}

/// The title opened a file: a merged copy file (by name and size) is claimed.
unsafe extern "C" fn on_open(_user: usize, path: *const u8, len: usize, file_len: u64) -> u64 {
    let Some(m) = MERGED.get() else { return 0 };
    if path.is_null() {
        return 0;
    }
    // SAFETY: the host lends the path for this call.
    let Ok(p) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(path, len) }) else { return 0 };
    let name = fl::base_name(p);
    m.iter().position(|(n, b)| n.eq_ignore_ascii_case(name) && b.len() as u64 == file_len).map_or(0, |i| i as u64 + 1)
}

/// Before a read of a claimed copy: skip redundant disk I/O for uncompressed reads fully covered by our in-memory
/// merged copy (the host passes `cookie = 1` straight to `after_read` to fill `out` from `MERGED`).
unsafe extern "C" fn before_read(_user: usize, token: u64, read: *const ReadInfo) -> pengvin_mod::events::ReadPlan {
    use pengvin_mod::events::ReadPlan;
    let Some((_, b)) = MERGED.get().and_then(|m| m.get((token as usize).wrapping_sub(1))) else {
        return ReadPlan::as_usual(0);
    };
    if read.is_null() {
        return ReadPlan::as_usual(0);
    }
    // SAFETY: the host lends `read` for this call.
    let r = unsafe { &*read };
    if r.compression == COMPRESSION_NONE {
        if let Ok(off) = usize::try_from(r.offset) {
            if off <= b.len() {
                return ReadPlan::skip(1);
            }
        }
    }
    ReadPlan::as_usual(0)
}

/// After a read of a claimed copy: the merged bytes over the read's range (stored reads only; the copies are stored).
unsafe extern "C" fn after_read(_user: usize, token: u64, read: *const ReadInfo, out: *mut u8, out_len: usize, filled: usize, cookie: u64) -> i64 {
    let served = filled as i64;
    let Some((_, b)) = MERGED.get().and_then(|m| m.get((token as usize).wrapping_sub(1))) else { return served };
    if read.is_null() || out.is_null() {
        return served;
    }
    // SAFETY: the host lends the read for this call.
    let r = unsafe { &*read };
    if r.compression != COMPRESSION_NONE {
        if !SAID_PACKED.swap(true, Relaxed) {
            log("a copy file was read packed: served as it is");
        }
        return served;
    }
    let Ok(off) = usize::try_from(r.offset) else { return served };
    let want = if cookie == 1 {
        let req = usize::try_from(r.destination_size).unwrap_or(out_len);
        out_len.min(req)
    } else {
        filled.min(out_len)
    };
    let end = off.saturating_add(want).min(b.len());
    if off < end {
        // SAFETY: `out` holds `out_len` bytes and `end - off` <= `want <= out_len`.
        unsafe { std::ptr::copy_nonoverlapping(b[off..end].as_ptr(), out, end - off) };
        SERVED.fetch_add(1, Relaxed);
        if cookie == 1 {
            return (end - off) as i64;
        }
    } else if cookie == 1 {
        return 0;
    }
    served
}

static WATCHER: FileWatcher = FileWatcher { size: FileWatcher::SIZE_V1, on_open: Some(on_open), on_close: None, before_read: Some(before_read), on_object: None, after_read: Some(after_read) };

#[cfg(test)]
mod tests {
    use super::*;

    /// zlib-rs as larp-mods builds it (no `std`, so no AVX2 dispatch): what it packs at any level, LARP's own inflate
    /// gives back byte for byte, from empty to past 1 MiB; a damaged stream is refused.
    #[test]
    fn zlib_round_trips_through_larps_inflate() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let noise: Vec<u8> = (0..300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            vec![7],
            b"the title ".repeat(1000),
            vec![0; 65_536],
            noise,
            (0..(1 << 20) + 17).map(|i| (i % 251) as u8).collect(),
        ];
        for plain in &cases {
            for level in [1, 6, 9] {
                let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
                let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(level));
                assert_eq!(rc, zlib_rs::ReturnCode::Ok, "len {} level {level}", plain.len());
                let back = larp_mods::check::decode(Decoding::Zlib, packed, plain.len() as u32).expect("inflate");
                assert!(back == *plain, "len {} level {level}", plain.len());
                if packed.len() > 8 {
                    let mut bad = packed.to_vec();
                    let mid = bad.len() / 2;
                    bad[mid] ^= 0xFF;
                    bad.truncate(bad.len() - 3);
                    assert!(larp_mods::check::decode(Decoding::Zlib, &bad, plain.len() as u32).is_err(), "damaged, len {}", plain.len());
                }
            }
        }
    }

    /// The watcher claims a merged copy by name and size only, and serves the merged bytes over a stored read's range.
    #[test]
    fn watcher_serves_merged_bytes() {
        let merged: Vec<u8> = (0..64u8).collect();
        let _ = MERGED.set(vec![("x_fx1_.zdd".into(), merged)]);
        let open = |p: &str, n: u64| unsafe { on_open(0, p.as_ptr(), p.len(), n) };
        assert_eq!(open("/a/villain-wear-furcopies/X_FX1_.zdd", 64), 1);
        assert_eq!(open("G:\\b\\x_fx1_.zdd", 63), 0);
        assert_eq!(open("/a/other.zdd", 64), 0);
        let info = |offset: u64, compression: u32| ReadInfo { size: size_of::<ReadInfo>() as u32, path_kind: 1, compression, offset, source_size: 8, destination_size: 8, destination: 0, name: std::ptr::null(), name_len: 0 };
        let mut out = [0xEEu8; 8];
        let r = info(60, COMPRESSION_NONE);
        assert_eq!(unsafe { after_read(0, 1, &r, out.as_mut_ptr(), 8, 8, 0) }, 8);
        assert_eq!(out, [60, 61, 62, 63, 0xEE, 0xEE, 0xEE, 0xEE]);
        let mut out = [0xEEu8; 8];
        let r = info(0, 1);
        assert_eq!(unsafe { after_read(0, 1, &r, out.as_mut_ptr(), 8, 8, 0) }, 8);
        assert_eq!(out, [0xEE; 8], "a packed read is served as it is");
    }

    /// Max's "My Fursuit" (LARP 0.1.0's sample mod) on our game copy and our fur copies: every copy whose original
    /// it edits carries the edit. Local data only (game files, the mod): skipped when absent.
    #[test]
    fn my_fursuit_reaches_the_copies() {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let mods = home.join("larp-test/cac-menu/findings/EO-larp-010-compat/mods");
        let game = Path::new("/mnt/game/Games/Goose");
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("data").join(crate::fur_copies::DIR);
        if !mods.is_dir() || !game.join(PACKS).is_file() || !dir.join(fl::SOURCES).is_file() {
            eprintln!("SKIP: no LARP mods / game files / sources.tsv");
            return;
        }
        let made = merge_copies(&mods, game, &dir);
        let names: Vec<&str> = made.iter().map(|(f, _, _)| f.as_str()).collect();
        for stem in ["glovesnovelty_fx1_000_large_short_full", "beltattachmentnovelty_fx1_000_large_ws00_full"] {
            for sfx in ["", "+hi", "+lo"] {
                assert!(names.contains(&format!("{stem}{sfx}.zdd").as_str()), "{stem}{sfx}.zdd not merged: {names:?}");
            }
        }
        for (f, b, t) in &made {
            let copy = std::fs::read(dir.join(f)).unwrap();
            eprintln!("{f}: {t:?}, {} bytes changed", b.iter().zip(&copy).filter(|(x, y)| x != y).count());
            assert_eq!(b.len(), copy.len(), "{f}");
            // one word at most: a low glove's box, which our fit and LARP both changed (ours fits our glove)
            assert!(t.moved > 0 && t.conflicts <= 1, "{f}: {t:?}");
        }
        let strands = made.iter().filter(|(f, _, _)| f.ends_with(".zsm")).count();
        assert_eq!(strands, 16, "{names:?}");
        check_geometry(&mods, game, &dir, &made);
    }

    /// Every merged vertex / point sits at copy + (LARP - stock) (within a quantum), and every other stream holds
    /// LARP's element where only LARP changed it, ours where only we did.
    fn check_geometry(mods: &Path, game: &Path, dir: &Path, made: &[(String, Vec<u8>, Tally)]) {
        use cac_garment::drawable::half_to_float;
        use cac_garment::resource::Drawable;
        let folder = Folder(game.to_path_buf());
        let session = larp_mods::load(mods, &folder, &larp_mods::Capabilities::shipped(), &NoExtension);
        let patches = session.patches(PACKS);
        let (rows, _) = fl::parse_sources(&std::fs::read_to_string(dir.join(fl::SOURCES)).unwrap());
        for (f, merged, _) in made {
            let row = |ph: bool| rows.iter().find(|r| &r.file == f && r.physical == ph).unwrap();
            let pat = |r: &Source| patches.iter().find(|p| p.offset == r.offset).map(|p| &**p);
            let (sv, sp) = (stock(&folder, row(false)).unwrap(), stock(&folder, row(true)).unwrap());
            let (lv, lp) = (larp_bytes(&sv, pat(row(false))).unwrap(), larp_bytes(&sp, pat(row(true))).unwrap());
            let copy = std::fs::read(dir.join(f)).unwrap();
            let (vs, ps) = fl::rsc8_sizes(&copy).unwrap();
            let split = |b: &[u8]| (b[16..16 + vs].to_vec(), b[16 + vs..16 + vs + ps].to_vec());
            let ((cv, cp), (mv, mp)) = (split(&copy), split(merged));
            let (mut worst, mut n) = (0f32, 0usize);
            if f.ends_with(".zdd") {
                let d = |v: &[u8], p: &[u8]| Drawable::new(&[v, p].concat(), v.len(), f).unwrap();
                let (ds, dl, dc, dm) = (d(&sv, &sp), d(&lv, &lp), d(&cv, &cp), d(&mv, &mp));
                // positions and streams straight from the vertex blocks (index blocks are not needed here)
                let vb = |d: &Drawable, g: usize| d.buf_bytes(d.geos[g].vb);
                for g in 0..ds.geos.len() {
                    let (bs, bl, bc, bm) = (vb(&ds, g), vb(&dl, g), vb(&dc, g), vb(&dm, g));
                    let hs = [&bs, &bl, &bc, &bm].map(|b| cac_garment::drawable::parse_blob(b));
                    let nv = hs[0].nv;
                    let pos = |b: &[u8], i: usize, v: usize| {
                        let w = u64::from_le_bytes(b[0x80 + 8 * v..0x88 + 8 * v].try_into().unwrap());
                        cac_garment::drawable::decode_position(w, hs[i].base, hs[i].step)
                    };
                    for v in 0..nv {
                        let (ps, pl, pc, pm) = (pos(&bs, 0, v), pos(&bl, 1, v), pos(&bc, 2, v), pos(&bm, 3, v));
                        for k in 0..3 {
                            worst = worst.max((pm[k] - (pc[k] + pl[k] - ps[k])).abs());
                        }
                        n += 1;
                    }
                    let size_of = cac_garment::drawable::fmt_size;
                    let own_skin = hs[0].sections.iter().any(|x| fl::SKIN_SLOTS.contains(&x.slot) && (x.off..x.off + nv * size_of(x.fmt)).any(|i| bs[i] != bc[i]));
                    for sec in hs[0].sections.iter().filter(|x| x.slot != 0) {
                        let size = size_of(sec.fmt);
                        let ours = own_skin && fl::SKIN_SLOTS.contains(&sec.slot);
                        for e in 0..nv {
                            let r = sec.off + e * size..sec.off + (e + 1) * size;
                            let (s, l, c, m) = (&bs[r.clone()], &bl[r.clone()], &bc[r.clone()], &bm[r.clone()]);
                            let want = if ours || l == s || (c != s && c != l) { c } else { l };
                            assert_eq!(m, want, "{f} geometry {g} slot {} vertex {e}", sec.slot);
                        }
                    }
                }
                if cv.len() == sv.len() {
                    for i in (0..sv.len()).step_by(4) {
                        let (s, l, c, m) = (&sv[i..i + 4], &lv[i..i + 4], &cv[i..i + 4], &mv[i..i + 4]);
                        let want = if l == s || (c != s && c != l) { c } else { l };
                        assert_eq!(m, want, "{f} system word {i:#x}");
                    }
                } else {
                    assert_eq!(mv, cv, "{f}: a grown system block is the copy's");
                }
                // positions are stored to a few micrometres; one quantum is far below 0.1 mm
                assert!(worst < 1e-4, "{f}: off by {worst} m");
            } else {
                let (pos, cnt) = crate::mesh_patch_logic::strand_layout(&sp[..0x60]).unwrap();
                let h = |b: &[u8], at: usize| half_to_float(u16::from_le_bytes([b[at], b[at + 1]]));
                for i in 0..cnt as usize {
                    for k in 0..3 {
                        let at = pos as usize + 8 * i + 2 * k;
                        let (c, l, s) = (h(&cp, at), h(&lp, at), h(&sp, at));
                        let want = c + l - s;
                        // half floats: one rounding step is at most 1/1024 of the largest value taking part
                        let step = c.abs().max(l.abs()).max(s.abs()).max(want.abs()).max(1e-4) / 1024.0;
                        worst = worst.max((h(&mp, at) - want).abs() / step);
                    }
                    n += 1;
                }
                assert!(worst <= 1.0, "{f}: off by {worst} half-float steps");
                let (b, e) = (fl::STRAND_BOX, fl::strand_extent(&mp, pos as usize, cnt as usize));
                assert!(mv[..b.start] == lv[..b.start] && mv[b.end..sv.len()] == lv[b.end..], "{f}: the strand virtual block is LARP's");
                let sides = fl::strand_box(&mv).unwrap();
                assert!((0..3).all(|k| sides[0][k] < e[0][k] && e[1][k] < sides[1][k]), "{f}: points {e:?} outside the box {sides:?}");
            }
            eprintln!("{f}: {n} checked, worst {worst:e}");
        }
    }
}
