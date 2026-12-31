//! LARP mods on Villain Wear's fur copies, the pure part (`fur_larp` runs it on PengVIn). LARP (larp-extension 0.1.0,
//! GPL-3.0-or-later) edits the title's chunks as the title reads them, so Jason's fur takes a mod's shape; Lucia's
//! copies are our own files, built from those same chunks, and would keep the stock shape. Each copy takes the mod's
//! change instead: copy + (LARP - stock), element by element.
//!
//! - Shells (`.zdd`): per geometry, the vertex positions move by LARP's per-vertex move (each block decoded with its
//!   own quantiser, written with the copy's, which is refitted only when a moved vertex leaves its box); the other
//!   vertex streams and the index block merge element by element. The system block merges word by word when the
//!   copy's is the original's size (LARP's bounds, where the copy kept the original's); a copy whose system block
//!   grew (fitted skin lists) keeps its own, LARP's changes there counted as left.
//! - Skin: a geometry's bone weights, bone numbers and joint table only make sense together, so a copy with a skin of
//!   its own keeps all of it, LARP's changes there counted as left.
//! - Strands (`.zsm`): the points move by LARP's per-point move (half floats), and the copy's box moves with them; every
//!   other byte merges word by word.
//! - Element rule: unchanged by LARP = the copy's; changed by LARP only = LARP's; changed by both (other than a
//!   position or point) = the copy's, counted as a conflict.
//!
//! A layout that does not match (geometry count, vertex count, streams, quantiser axes, strand tables) refuses the
//! whole file: the copy is then served as it is.

use cac_garment::drawable::{Quant, decode_position, encode_position, fit_quantiser, float_to_half, fmt_size, half_to_float, parse_blob};
use cac_garment::resource::Drawable;

pub const SOURCES: &str = "sources.tsv";

/// One original chunk of a copy file (sources.tsv, tools/furcopy/sources.py).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub file: String,
    pub physical: bool,
    /// Offset of the chunk in packs.rpf, its stored and decoded sizes, whether it is zlib (else stored).
    pub offset: u64,
    pub stored: u32,
    pub size: u32,
    pub zlib: bool,
    pub sha256: [u8; 32],
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// sources.tsv: file, virtual|physical, packs.rpf offset, stored size, decoded size, zlib|stored, sha256.
pub fn parse_sources(text: &str) -> (Vec<Source>, Vec<String>) {
    let (mut out, mut warn) = (Vec::new(), Vec::new());
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let row = (|| {
            let physical = match *f.get(1)? {
                "virtual" => false,
                "physical" => true,
                _ => return None,
            };
            let zlib = match *f.get(5)? {
                "zlib" => true,
                "stored" => false,
                _ => return None,
            };
            Some(Source {
                file: f.first()?.to_string(),
                physical,
                offset: f.get(2)?.parse().ok()?,
                stored: f.get(3)?.parse().ok()?,
                size: f.get(4)?.parse().ok()?,
                zlib,
                sha256: hex32(f.get(6)?)?,
            })
        })();
        match row {
            Some(r) => out.push(r),
            None => warn.push(format!("{SOURCES} line {}: unreadable", n + 1)),
        }
    }
    (out, warn)
}

/// What a merge did: vertices / points moved, elements taken from LARP, elements both changed (the copy's kept),
/// and LARP changes not carried (the copy's own layout there).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub moved: usize,
    pub taken: usize,
    pub conflicts: usize,
    pub left: usize,
}

/// An RSC8 head's virtual and physical block sizes (stored uncompressed, as the copies are).
pub fn rsc8_sizes(head: &[u8]) -> Option<(usize, usize)> {
    if head.len() < 16 || &head[..4] != b"RSC8" {
        return None;
    }
    let w0 = u32::from_le_bytes(head[8..12].try_into().ok()?);
    let w1 = u32::from_le_bytes(head[12..16].try_into().ok()?);
    Some(((w0 & 0x7FFF_FFF0) as usize, (w1 & !0xF) as usize))
}

/// Three-way merge of `n` elements of `size` bytes: stock at `s`, LARP at `l`, the copy (written) at `c`.
#[allow(clippy::too_many_arguments)]
fn merge_elems(stock: &[u8], larp: &[u8], copy: &mut [u8], s: usize, l: usize, c: usize, n: usize, size: usize, t: &mut Tally) {
    for i in 0..n {
        let (a, b, d) = (s + i * size, l + i * size, c + i * size);
        let (Some(es), Some(el)) = (stock.get(a..a + size), larp.get(b..b + size)) else { return };
        if es == el {
            continue;
        }
        let Some(ec) = copy.get_mut(d..d + size) else { return };
        if ec == es {
            ec.copy_from_slice(el);
            t.taken += 1;
        } else if ec != el {
            t.conflicts += 1;
        }
    }
}

/// Three-way merge of `[from, to)` at the same offsets: 4-byte words, the tail byte by byte.
fn merge_words(stock: &[u8], larp: &[u8], copy: &mut [u8], from: usize, to: usize, t: &mut Tally) {
    let to = to.min(stock.len()).min(larp.len()).min(copy.len());
    if from >= to {
        return;
    }
    let words = (to - from) / 4;
    merge_elems(stock, larp, copy, from, from, from, words, 4, t);
    let tail = from + words * 4;
    merge_elems(stock, larp, copy, tail, tail, tail, to - tail, 1, t);
}

/// LARP's changed words in `[from, to)` (stock and LARP at the same offsets), counted as left.
fn count_left(stock: &[u8], larp: &[u8], from: usize, to: usize) -> usize {
    let to = to.min(stock.len()).min(larp.len());
    (from..to).step_by(4).filter(|&i| stock[i..(i + 4).min(to)] != larp[i..(i + 4).min(to)]).count()
}

fn word(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// The vertex streams of a skin: weights (two of four each), then bone numbers.
pub const SKIN_SLOTS: std::ops::RangeInclusive<u32> = 6..=9;

/// One vertex block: stock `s`, LARP `l`, the copy `c` (written). `own_joints`: the copy's joint table is not the
/// original's. Returns whether the copy has a skin of its own (kept whole).
fn merge_vb(s: &[u8], l: &[u8], c: &mut [u8], own_joints: bool, t: &mut Tally) -> Result<bool, String> {
    let (bs, bl, bc) = (parse_blob(s), parse_blob(l), parse_blob(c));
    if !(bs.ok && bl.ok && bc.ok) {
        return Err("a vertex block has no header".into());
    }
    let n = bs.nv;
    let layout = |b: &cac_garment::drawable::Blob| b.sections.iter().map(|x| (x.slot, x.fmt, x.off)).collect::<Vec<_>>();
    if n == 0 || bl.nv != n || bc.nv != n || layout(&bs) != layout(&bl) || layout(&bs) != layout(&bc) {
        return Err(format!("vertex layouts differ ({n} / {} / {} vertices)", bl.nv, bc.nv));
    }
    if bs.mode != bl.mode || bs.mode != bc.mode {
        return Err("quantiser axes differ".into());
    }
    if c.len() < 0x80 + 8 * n || s.len() < 0x80 + 8 * n || l.len() < 0x80 + 8 * n {
        return Err("a vertex block is short".into());
    }
    let mut pos: Vec<[f32; 3]> = (0..n).map(|v| decode_position(word(c, 0x80 + 8 * v), bc.base, bc.step)).collect();
    let mut moved = Vec::new();
    for (v, p) in pos.iter_mut().enumerate() {
        let (ws, wl) = (word(s, 0x80 + 8 * v), word(l, 0x80 + 8 * v));
        if ws == wl {
            continue;
        }
        let (a, b) = (decode_position(ws, bs.base, bs.step), decode_position(wl, bl.base, bl.step));
        for k in 0..3 {
            p[k] += b[k] - a[k];
        }
        moved.push(v);
    }
    if !moved.is_empty() {
        let own = Quant { base: bc.base, step: bc.step };
        let words: Option<Vec<u64>> = moved.iter().map(|&v| encode_position(pos[v], &own).ok()).collect();
        match words {
            Some(w) => {
                for (&v, w) in moved.iter().zip(w) {
                    c[0x80 + 8 * v..0x88 + 8 * v].copy_from_slice(&w.to_le_bytes());
                }
            }
            None => {
                // a moved vertex left the copy's box: one quantiser for the whole block, every vertex written again
                let q = fit_quantiser(&pos).map_err(|e| e.0)?;
                for (v, p) in pos.iter().enumerate() {
                    let w = encode_position(*p, &q).map_err(|e| e.0)?;
                    c[0x80 + 8 * v..0x88 + 8 * v].copy_from_slice(&w.to_le_bytes());
                }
                for k in 0..3 {
                    c[0x60 + 4 * k..0x64 + 4 * k].copy_from_slice(&q.base[k].to_le_bytes());
                    c[0x70 + 4 * k..0x74 + 4 * k].copy_from_slice(&q.step[k].to_le_bytes());
                }
            }
        }
        t.moved += moved.len();
    }
    let bytes = |sec: &cac_garment::drawable::Section| sec.off..sec.off + n * fmt_size(sec.fmt);
    let own_skin = own_joints || bs.sections.iter().any(|x| SKIN_SLOTS.contains(&x.slot) && s.get(bytes(x)) != c.get(bytes(x)));
    for sec in bs.sections.iter().filter(|x| x.slot != 0) {
        let size = fmt_size(sec.fmt);
        if own_skin && SKIN_SLOTS.contains(&sec.slot) {
            t.left += count_left(s, l, sec.off, sec.off + n * size);
            continue;
        }
        if size == 0 {
            t.left += count_left(s, l, sec.off, sec.off + 4);
            continue;
        }
        merge_elems(s, l, c, sec.off, sec.off, sec.off, n, size, t);
    }
    // the header beside the quantiser (0x60..0x7C) is the copy's
    t.left += count_left(s, l, 0, 0x60);
    Ok(own_skin)
}

/// Three-way merge of what lies outside `covered` (at the same offsets in all three); with `same` false the copy has
/// its own layout there and LARP's changes are counted as left.
fn merge_rest(stock: &[u8], larp: &[u8], copy: &mut [u8], mut covered: Vec<(usize, usize)>, same: bool, t: &mut Tally) {
    covered.sort_unstable();
    let mut at = 0;
    for (a, b) in covered.into_iter().chain([(stock.len(), stock.len())]) {
        if a > at {
            if same {
                merge_words(stock, larp, copy, at, a, t);
            } else {
                t.left += count_left(stock, larp, at, a);
            }
        }
        at = at.max(b);
    }
}

/// A half float of either sign (`float_to_half` takes positive values only).
fn to_half(f: f32) -> u16 {
    let h = float_to_half(f.abs());
    if f.is_sign_negative() && h != 0 { h | 0x8000 } else { h }
}

fn joined(v: &[u8], p: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(v.len() + p.len());
    b.extend_from_slice(v);
    b.extend_from_slice(p);
    b
}

/// A shell (`.zdd`): stock, LARP and copy (virtual, physical) blocks. Returns the copy's merged (virtual, physical)
/// blocks (their sizes unchanged).
pub fn merge_shell(stock: (&[u8], &[u8]), larp: (&[u8], &[u8]), copy: (&[u8], &[u8])) -> Result<(Vec<u8>, Vec<u8>, Tally), String> {
    let parse = |(v, p): (&[u8], &[u8]), who: &str| Drawable::new(&joined(v, p), v.len(), who).map_err(|e| e.0);
    let (ds, dl, dc) = (parse(stock, "original")?, parse(larp, "LARP")?, parse(copy, "copy")?);
    if ds.geos.len() != dl.geos.len() || ds.geos.len() != dc.geos.len() {
        return Err(format!("{} / {} / {} geometries", ds.geos.len(), dl.geos.len(), dc.geos.len()));
    }
    let (sp, lp) = (&ds.gfx, &dl.gfx);
    let mut out = dc.gfx.clone();
    let mut t = Tally::default();
    let mut covered: Vec<(usize, usize)> = Vec::new();
    // one joint table per geometry; none where the layout is not known
    let (js, jc) = (ds.palettes().unwrap_or_default(), dc.palettes().unwrap_or_default());
    let mut own_joints: Vec<(usize, usize)> = Vec::new();
    let range = |d: &Drawable, i: usize| {
        let b = &d.bufs[i];
        (b.gfx_off, d.gfx.len().min(b.gfx_off + b.bytes))
    };
    for g in 0..ds.geos.len() {
        let (gs, gl, gc) = (ds.geos[g], dl.geos[g], dc.geos[g]);
        let (vs, vl, vc) = (range(&ds, gs.vb), range(&dl, gl.vb), range(&dc, gc.vb));
        if vs != vl {
            return Err(format!("geometry {g}: LARP moved the vertex block"));
        }
        let refitted = js.get(g).zip(jc.get(g)).is_some_and(|(a, b)| ds.palette_values(a) != dc.palette_values(b));
        let own_skin = merge_vb(&sp[vs.0..vs.1], &lp[vl.0..vl.1], &mut out[vc.0..vc.1], refitted, &mut t).map_err(|e| format!("geometry {g}: {e}"))?;
        own_joints.extend(js.get(g).filter(|_| own_skin).map(|p| (p.at, p.at + 4 * p.n)));
        covered.push(vs);
        let (is, il, ic) = (range(&ds, gs.ib), range(&dl, gl.ib), range(&dc, gc.ib));
        if is != il {
            return Err(format!("geometry {g}: LARP moved the index block"));
        }
        if is.1 - is.0 == ic.1 - ic.0 {
            let n = (is.1 - is.0) / 4;
            merge_elems(sp, lp, &mut out, is.0, il.0, ic.0, n, 4, &mut t);
        } else {
            t.left += count_left(sp, lp, is.0, is.1);
        }
        covered.push(is);
    }
    // the rest of the block: at the same offsets only when the copy kept the original's layout (same size)
    let same = out.len() >= sp.len() && out.len() - sp.len() < 16;
    merge_rest(sp, lp, &mut out, covered, same, &mut t);
    let mut sys = dc.sys.clone();
    let same = sys.len() == ds.sys.len() && dl.sys.len() == ds.sys.len();
    t.left += own_joints.iter().filter(|_| same).map(|&(a, b)| count_left(&ds.sys, &dl.sys, a, b)).sum::<usize>();
    merge_rest(&ds.sys, &dl.sys, &mut sys, if same { own_joints } else { Vec::new() }, same, &mut t);
    Ok((sys, out, t))
}

/// Where a strand's virtual block holds the box around its points: least x, y, z, 0, greatest x, y, z, 0.
pub const STRAND_BOX: std::ops::Range<usize> = 0x30..0x50;

/// The box in `STRAND_BOX`, when there is one.
pub fn strand_box(v: &[u8]) -> Option<[[f32; 3]; 2]> {
    let b = v.get(STRAND_BOX)?;
    let f = |at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let sides = [0, 16].map(|o| [f(o), f(o + 4), f(o + 8)]);
    (0..3).all(|k| sides[0][k] < sides[1][k]).then_some(sides)
}

/// The least and greatest x, y, z of the `n` points at `ps`.
pub fn strand_extent(p: &[u8], ps: usize, n: usize) -> [[f32; 3]; 2] {
    let mut e = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for i in 0..n {
        for k in 0..3 {
            let at = ps + 8 * i + 2 * k;
            let x = half_to_float(u16::from_le_bytes([p[at], p[at + 1]]));
            e[0][k] = e[0][k].min(x);
            e[1][k] = e[1][k].max(x);
        }
    }
    e
}

/// A strand resource (`.zsm`): stock, LARP and copy (virtual, physical) blocks. Returns the merged (virtual,
/// physical) blocks, the copy's sizes.
pub fn merge_strand(stock: (&[u8], &[u8]), larp: (&[u8], &[u8]), copy: (&[u8], &[u8])) -> Result<(Vec<u8>, Vec<u8>, Tally), String> {
    let padded = |c: usize, s: usize| c >= s && c - s < 16;
    if !padded(copy.0.len(), stock.0.len()) || !padded(copy.1.len(), stock.1.len()) || larp.0.len() != stock.0.len() || larp.1.len() != stock.1.len() {
        return Err("the copy's blocks are not the original's size".into());
    }
    let layout = |p: &[u8]| p.get(..0x60).and_then(crate::mesh_patch_logic::strand_layout);
    let Some((ps, n)) = layout(stock.1) else { return Err("no strand table".into()) };
    if layout(larp.1) != Some((ps, n)) || layout(copy.1) != Some((ps, n)) {
        return Err("strand tables differ".into());
    }
    let mut t = Tally::default();
    let mut v = copy.0.to_vec();
    let own_box = strand_box(copy.0);
    merge_rest(stock.0, larp.0, &mut v, own_box.iter().map(|_| (STRAND_BOX.start, STRAND_BOX.end)).collect(), true, &mut t);
    let (sp, lp) = (stock.1, larp.1);
    let mut p = copy.1.to_vec();
    let (ps, n) = (ps as usize, n as usize);
    merge_words(sp, lp, &mut p, 0, ps, &mut t);
    merge_words(sp, lp, &mut p, ps + 8 * n, sp.len(), &mut t);
    let half = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    for i in 0..n {
        let at = ps + 8 * i;
        if sp[at..at + 8] == lp[at..at + 8] {
            continue;
        }
        for k in 0..3 {
            let o = at + 2 * k;
            let moved = half_to_float(half(&p, o)) + half_to_float(half(lp, o)) - half_to_float(half(sp, o));
            p[o..o + 2].copy_from_slice(&to_half(moved).to_le_bytes());
        }
        merge_elems(sp, lp, &mut p, at + 6, at + 6, at + 6, 1, 2, &mut t);
        t.moved += 1;
    }
    if let Some(sides) = own_box {
        // each side keeps its distance to the outermost point
        let (was, is) = (strand_extent(copy.1, ps, n), strand_extent(&p, ps, n));
        for (s, side) in sides.iter().enumerate() {
            for (k, x) in side.iter().enumerate() {
                let at = STRAND_BOX.start + 16 * s + 4 * k;
                v[at..at + 4].copy_from_slice(&(x + is[s][k] - was[s][k]).to_le_bytes());
            }
        }
    }
    Ok((v, p, t))
}

/// A whole copy file with its original's stock and LARP (virtual, physical) blocks: the merged file, same size.
pub fn merge_file(name: &str, file: &[u8], stock: (&[u8], &[u8]), larp: (&[u8], &[u8])) -> Result<(Vec<u8>, Tally), String> {
    let (vs, ps) = rsc8_sizes(file).ok_or("not an RSC8 file")?;
    if file.len() < 16 + vs + ps {
        return Err("the file is shorter than its head says".into());
    }
    let (cv, cp) = (&file[16..16 + vs], &file[16 + vs..16 + vs + ps]);
    let mut out = file.to_vec();
    let t = if name.ends_with(".zdd") {
        let (v, p, t) = merge_shell(stock, larp, (cv, cp))?;
        out[16..16 + vs].copy_from_slice(&v);
        out[16 + vs..16 + vs + ps].copy_from_slice(&p);
        t
    } else if name.ends_with(".zsm") {
        let (v, p, t) = merge_strand(stock, larp, (cv, cp))?;
        out[16..16 + vs].copy_from_slice(&v);
        out[16 + vs..16 + vs + ps].copy_from_slice(&p);
        t
    } else {
        return Err("neither a shell nor a strand file".into());
    };
    Ok((out, t))
}

// ------------------------------------------------------------------------------------------ the game's folder

/// The address the image at `base` holds in its import table for the function `name` (port of LARP's
/// loaders/pengvin/src/game.rs `import`, larp-extension 0.1.0, GPL-3.0-or-later). `read` fills a buffer from the
/// mapped image and says whether it could.
pub fn import(read: &dyn Fn(usize, &mut [u8]) -> bool, base: usize, name: &str) -> Option<usize> {
    const MOST_LIBRARIES: usize = 512;
    const MOST_NAMES: usize = 8192;
    let u16_at = |rva: usize| {
        let mut b = [0u8; 2];
        read(base.checked_add(rva)?, &mut b).then(|| u16::from_le_bytes(b))
    };
    let u32_at = |rva: usize| {
        let mut b = [0u8; 4];
        read(base.checked_add(rva)?, &mut b).then(|| u32::from_le_bytes(b) as usize)
    };
    let u64_at = |rva: usize| {
        let mut b = [0u8; 8];
        read(base.checked_add(rva)?, &mut b).then(|| u64::from_le_bytes(b))
    };
    let named = |rva: usize| {
        let mut b = vec![0u8; name.len() + 1];
        base.checked_add(rva).and_then(|at| at.checked_add(2)).is_some_and(|at| read(at, &mut b))
            && b[..name.len()] == *name.as_bytes()
            && b[name.len()] == 0
    };
    let headers = u32_at(0x3c)?;
    let optional = headers.checked_add(4 + 20)?;
    if u16_at(optional)? != 0x20b || u32_at(optional + 108)? < 2 {
        return None;
    }
    let table = u32_at(optional + 120)?;
    if table == 0 {
        return None;
    }
    for library in 0..MOST_LIBRARIES {
        let descriptor = table.checked_add(20 * library)?;
        let names = u32_at(descriptor)?;
        let addresses = u32_at(descriptor + 16)?;
        if u32_at(descriptor + 12)? == 0 && addresses == 0 {
            return None;
        }
        let names = if names != 0 { names } else { addresses };
        for entry in 0..MOST_NAMES {
            let thunk = u64_at(names.checked_add(8 * entry)?)?;
            if thunk == 0 {
                break;
            }
            if thunk >> 63 == 0 && named((thunk & 0x7fff_ffff) as usize) {
                return usize::try_from(u64_at(addresses.checked_add(8 * entry)?)?).ok();
            }
        }
    }
    None
}

#[cfg(unix)]
/// The one path the links in `fds` (`/proc/self/fd`) point to whose file name is `file_name`, ASCII case ignored
/// (LARP's `opened_as`).
pub fn opened_as(fds: &std::path::Path, file_name: &str) -> Result<std::path::PathBuf, String> {
    use std::os::unix::ffi::OsStrExt;
    let entries = std::fs::read_dir(fds).map_err(|e| format!("the open files in {} could not be listed ({e})", fds.display()))?;
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let Ok(path) = std::fs::read_link(entry.path()) else { continue };
        if path.file_name().is_some_and(|n| n.as_bytes().eq_ignore_ascii_case(file_name.as_bytes())) && !found.contains(&path) {
            found.push(path);
        }
    }
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("no open file named {file_name} was found")),
        several => Err(format!("{} open files are named {file_name}", several.len())),
    }
}

/// Whether PengVIn's state file (`<mods>/.pengvin/state.toml`) switches the mod `id` on (`[enabled] id = true`).
pub fn switched_on(state: &str, id: &str) -> bool {
    let mut section = "";
    for line in state.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s.trim();
            continue;
        }
        if section != "enabled" {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().trim_matches('"') == id {
                return v.trim() == "true";
            }
        }
    }
    false
}

/// The base name of a path as the title names it (`\` or `/` between parts).
pub fn base_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_rows_parse_and_bad_rows_warn() {
        let h = "ab".repeat(32);
        let text = format!("# head\nx.zdd\tvirtual\t10\t5\t16\tzlib\t{h}\nx.zdd\tphysical\t20\t32\t32\tstored\t{h}\ny.zsm\tother\t1\t1\t1\tzlib\t{h}\n");
        let (rows, warn) = parse_sources(&text);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].physical && rows[0].zlib && rows[0].offset == 10 && rows[0].stored == 5 && rows[0].size == 16);
        assert!(rows[1].physical && !rows[1].zlib && rows[1].sha256 == [0xab; 32]);
        assert_eq!(warn.len(), 1);
    }

    #[test]
    fn elements_merge_three_way() {
        let stock = [1u8, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4];
        let larp = [1u8, 1, 1, 1, 9, 9, 9, 9, 3, 3, 3, 3, 8, 8, 8, 8];
        let mut copy = [5u8, 5, 5, 5, 2, 2, 2, 2, 3, 3, 3, 3, 7, 7, 7, 7];
        let mut t = Tally::default();
        merge_words(&stock, &larp, &mut copy, 0, 16, &mut t);
        // ours kept, LARP's taken, untouched stays, both changed keeps ours
        assert_eq!(copy, [5, 5, 5, 5, 9, 9, 9, 9, 3, 3, 3, 3, 7, 7, 7, 7]);
        assert_eq!((t.taken, t.conflicts), (1, 1));
    }

    fn strand(points: &[[f32; 4]], extra: u8) -> Vec<u8> {
        // a 0x60 header, points at 0x60 (2 strands x n/2 points), then 16 bytes of another table
        let n = points.len() as u32;
        let mut b = vec![0u8; 0x60 + 8 * n as usize + 16];
        b[0x44..0x48].copy_from_slice(&0x60u32.to_le_bytes());
        b[0x48..0x4C].copy_from_slice(&(0x60 + 8 * n).to_le_bytes());
        b[0x58..0x5A].copy_from_slice(&2u16.to_le_bytes());
        b[0x5C..0x60].copy_from_slice(&(n / 2).to_le_bytes());
        for (i, p) in points.iter().enumerate() {
            for (k, x) in p.iter().enumerate() {
                b[0x60 + 8 * i + 2 * k..0x62 + 8 * i + 2 * k].copy_from_slice(&to_half(*x).to_le_bytes());
            }
        }
        let tail = b.len() - 4;
        b[tail] = extra;
        b
    }

    #[test]
    fn strand_points_take_larps_move_on_our_fit() {
        let s = strand(&[[0.0, 0.0, 1.0, 0.5], [0.0, -0.25, 1.25, 0.5], [1.0, 0.0, 0.0, 0.5], [1.0, 0.0, 0.25, 0.5]], 0);
        // LARP moves the first strand's tip up 0.125 and out to -0.5 and changes a later table
        let l = strand(&[[0.0, 0.0, 1.0, 0.5], [0.0, -0.5, 1.375, 0.5], [1.0, 0.0, 0.0, 0.5], [1.0, 0.0, 0.25, 0.5]], 7);
        // our fit moved every point 0.5 along x
        let c = strand(&[[0.5, 0.0, 1.0, 0.5], [0.5, -0.25, 1.25, 0.5], [1.5, 0.0, 0.0, 0.5], [1.5, 0.0, 0.25, 0.5]], 0);
        let v = [0u8; 32];
        let (mv, mp, t) = merge_strand((&v, &s), (&v, &l), (&v, &c)).unwrap();
        let want = strand(&[[0.5, 0.0, 1.0, 0.5], [0.5, -0.5, 1.375, 0.5], [1.5, 0.0, 0.0, 0.5], [1.5, 0.0, 0.25, 0.5]], 7);
        assert_eq!(mp, want);
        assert_eq!(mv, v);
        assert_eq!((t.moved, t.conflicts), (1, 0));
        // the box around our points follows them, whatever LARP wrote there
        let boxed = |b: [f32; 8]| [vec![0u8; STRAND_BOX.start], b.iter().flat_map(|x| x.to_le_bytes()).collect(), vec![0u8; 16]].concat();
        let ours = boxed([0.25, -0.5, -0.25, 0.0, 1.75, 0.25, 1.5, 0.0]);
        let theirs = boxed([9.0; 8]);
        let (mv, _, t) = merge_strand((&boxed([0.0; 8]), &s), (&theirs, &l), (&ours, &c)).unwrap();
        assert_eq!(mv, boxed([0.25, -0.75, -0.25, 0.0, 1.75, 0.25, 1.625, 0.0]));
        assert_eq!(t.conflicts, 0);
        // another table layout refuses the file
        let mut odd = c.clone();
        odd[0x5C] = 1;
        assert!(merge_strand((&v, &s), (&v, &l), (&v, &odd)).is_err());
    }

    #[test]
    fn rsc8_head_sizes() {
        let mut h = [0u8; 16];
        h[..4].copy_from_slice(b"RSC8");
        h[8..12].copy_from_slice(&(0x2d0u32 | 6).to_le_bytes());
        h[12..16].copy_from_slice(&(0xb800u32 | 0xA).to_le_bytes());
        assert_eq!(rsc8_sizes(&h), Some((0x2d0, 0xb800)));
        assert_eq!(rsc8_sizes(b"RSC7xxxxxxxxxxxx"), None);
    }

    #[test]
    fn state_file_switches() {
        let s = "[enabled]\nLARP = true\nvillain-wear = true\nother = false\n";
        assert!(switched_on(s, "LARP"));
        assert!(!switched_on(s, "other"));
        assert!(!switched_on("[other]\nLARP = true\n", "LARP"));
        assert!(!switched_on("", "LARP"));
    }

    #[test]
    fn base_names() {
        assert_eq!(base_name("G:\\a\\b.zdd"), "b.zdd");
        assert_eq!(base_name("/x/villain-wear-furcopies/c.zsm"), "c.zsm");
        assert_eq!(base_name("c.zsm"), "c.zsm");
    }

    #[test]
    fn import_finds_a_named_function() {
        // a PE32+ image: headers at 0x40, the import table at 0x200 (one library), names at 0x300, addresses 0x340
        let mut img = vec![0u8; 0x400];
        img[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        let opt = 0x40 + 24;
        img[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        img[opt + 120..opt + 124].copy_from_slice(&0x200u32.to_le_bytes());
        img[0x200..0x204].copy_from_slice(&0x300u32.to_le_bytes());
        img[0x20c..0x210].copy_from_slice(&0x380u32.to_le_bytes());
        img[0x210..0x214].copy_from_slice(&0x340u32.to_le_bytes());
        img[0x300..0x308].copy_from_slice(&0x3a0u64.to_le_bytes());
        img[0x308..0x310].copy_from_slice(&0x3c0u64.to_le_bytes());
        img[0x340..0x348].copy_from_slice(&0x1111u64.to_le_bytes());
        img[0x348..0x350].copy_from_slice(&0x2222u64.to_le_bytes());
        img[0x3a2..0x3a2 + 11].copy_from_slice(b"CloseHandle");
        img[0x3c2..0x3c2 + 11].copy_from_slice(b"CreateFileW");
        let base = 0x1_4000_0000usize;
        let read = |at: usize, out: &mut [u8]| {
            let o = at.wrapping_sub(base);
            img.get(o..o + out.len()).map(|s| out.copy_from_slice(s)).is_some()
        };
        assert_eq!(import(&read, base, "CreateFileW"), Some(0x2222));
        assert_eq!(import(&read, base, "CloseHandle"), Some(0x1111));
        assert_eq!(import(&read, base, "CreateFile"), None);
    }
}
