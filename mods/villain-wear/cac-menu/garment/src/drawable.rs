//! The clothing drawable codec layer (game build 1.0.2.1): half floats, the 0x4042 vertex blob header, quantised
//! position words, octahedral normals, tangents, and meshlet index buffers. Port of the codec parts of Modmee 0.41.1
//! garment_studio/gs_drawable.hpp and gs_kit.hpp build_ib (GPL-3.0-or-later), which follow SixNG's drawable.rs
//! (holdmysocks, GPL-3.0) and the vicerpf format notes: that credit stays. The position word packing is shared with
//! VW's own reader/writer in cac-body-pure face_mesh (cross-checked in the tests); the whole-resource editing
//! (system/graphics blocks, kit records) is still to port and needs the game's decoded reference pieces.

use crate::util::*;
use cac_body_pure::face_mesh::{decode_word, encode_word};
use std::collections::HashMap;

pub const SYS_BASE: u64 = 0x5000_0000;
pub const GFX_BASE: u64 = 0x6000_0000;
pub const VB_MAGIC: u32 = 0x4042;

/// Bytes per element of a vertex format code (0 when unknown).
pub fn fmt_size(fmt: u32) -> usize {
    match fmt {
        0x21 | 0x25 | 0x26 | 0x27 | 0x28 => 4,
        0x42 | 0x4A | 0x4B => 8,
        0x8C | 0x84 => 16,
        _ => 0,
    }
}

/// Blob stream slot -> vertex declaration slot (writer.py DECL_SLOT).
pub fn decl_slot(slot: u32) -> Option<u32> {
    Some(match slot {
        0 => 0,
        2 => 4,
        11 => 9,
        19 => 11,
        6 => 16,
        7 => 17,
        8 => 20,
        9 => 21,
        1 => 24,
        12 => 25,
        13 => 26,
        3 => 28,
        4 => 29,
        14 => 30,
        15 => 31,
        17 => 33,
        18 => 10,
        _ => return None,
    })
}

pub fn half_to_float(h: u16) -> f32 {
    let (s, e, m) = (u32::from(h >> 15) << 31, u32::from((h >> 10) & 31), u32::from(h & 1023));
    let bits = if e == 0 {
        if m == 0 {
            s
        } else {
            let f = m as f32 * 2f32.powi(-24);
            return if s != 0 { -f } else { f };
        }
    } else if e == 31 {
        s | 0x7f80_0000 | (m << 13)
    } else {
        s | ((e + 112) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

/// Positive values only (radii): non-positive gives 0, too large the largest finite half.
pub fn float_to_half(f: f32) -> u16 {
    if !f.is_finite() {
        return 0x7c00;
    }
    if f >= 65504.0 {
        return 0x7bff;
    }
    if f <= 0.0 {
        return 0;
    }
    // f = m * 2^e with m in [0.5, 1)
    let e = f.log2().floor() as i32 + 1;
    let m = f / 2f32.powi(e);
    let mut exp = e + 14;
    if exp <= 0 {
        let sub = (f * 2f32.powi(24)).round() as i32;
        return sub.min(1023) as u16;
    }
    let mut mant = ((m * 2.0 - 1.0) * 1024.0).round() as i32;
    if mant == 1024 {
        mant = 0;
        exp += 1;
    }
    if exp >= 31 {
        return 0x7bff;
    }
    ((exp << 10) | mant) as u16
}

// ------------------------------------------------------------------------------------------ the vertex blob header

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section {
    pub slot: u32,
    pub fmt: u32,
    pub off: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Blob {
    pub ok: bool,
    pub sections: Vec<Section>,
    pub base: [f32; 3],
    pub step: [f32; 3],
    pub mode: u32,
    pub nv: usize,
}

impl Blob {
    pub fn find(&self, slot: u32) -> Option<&Section> {
        self.sections.iter().find(|s| s.slot == slot)
    }
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn lef(b: &[u8], at: usize) -> f32 {
    f32::from_bits(le32(b, at))
}

/// Header of a 0x4042 vertex blob: 23 slot words (offset/2 << 8 | format), base f32x3 at 0x60, axis mode at 0x6C,
/// step f32x3 at 0x70, 8-byte position words from 0x80.
pub fn parse_blob(b: &[u8]) -> Blob {
    let mut h = Blob::default();
    if b.len() < 0x80 || le32(b, 0) != VB_MAGIC {
        return h;
    }
    let mut least = usize::MAX;
    for slot in 0..23u32 {
        let v = le32(b, slot as usize * 4);
        if v == 0 {
            continue;
        }
        let s = Section { slot, off: (v >> 8) as usize * 2, fmt: v & 0xff };
        h.sections.push(s);
        if s.off > 0x80 && s.off <= b.len() {
            least = least.min(s.off);
        }
    }
    for k in 0..3 {
        h.base[k] = lef(b, 0x60 + k * 4);
        h.step[k] = lef(b, 0x70 + k * 4);
    }
    h.mode = le32(b, 0x6C);
    h.nv = if least == usize::MAX { 0 } else { (least - 0x80) / 8 };
    h.ok = true;
    h
}

// ------------------------------------------------------------------------------------------ positions

/// Quantiser slot k holds model axis order[k] (drawable.py AXIS_ORDERS).
pub fn axis_order(mode: u32) -> [usize; 3] {
    match mode {
        1 => [2, 0, 1],
        0 => [2, 1, 0],
        _ => [0, 1, 2],
    }
}

pub fn slots_to_model(s: V3, mode: u32) -> V3 {
    let o = axis_order(mode);
    let mut m = [0.0; 3];
    for k in 0..3 {
        m[o[k]] = s[k];
    }
    m
}

pub fn model_to_slots(m: V3, mode: u32) -> V3 {
    let o = axis_order(mode);
    [m[o[0]], m[o[1]], m[o[2]]]
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quant {
    pub base: [f32; 3],
    pub step: [f32; 3],
}

const LIM: [f64; 3] = [16_777_215.0, 16_777_215.0, 65_535.0];

fn next_up(x: f32) -> f32 {
    if x.is_nan() || x == f32::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f32::from_bits(1);
    }
    let b = x.to_bits();
    f32::from_bits(if x > 0.0 { b + 1 } else { b - 1 })
}
fn next_down(x: f32) -> f32 {
    -next_up(-x)
}

/// base = box min, step = extent / (2^bits - 1), nudged so every point fits after float32 rounding (drawable.py
/// fit_quantiser). `slots` are positions in slot order.
pub fn fit_quantiser(slots: &[V3]) -> Res<Quant> {
    let (mut lo, mut hi) = ([1e30f64; 3], [-1e30f64; 3]);
    for s in slots {
        for k in 0..3 {
            lo[k] = lo[k].min(f64::from(s[k]));
            hi[k] = hi[k].max(f64::from(s[k]));
        }
    }
    let fits = |t: &Quant| {
        slots.iter().all(|s| (0..3).all(|k| {
            let f = ((f64::from(s[k]) - f64::from(t.base[k])) / f64::from(t.step[k])).round_ties_even();
            f >= 0.0 && f <= LIM[k]
        }))
    };
    let mut q = Quant::default();
    for k in 0..3 {
        let ext = (hi[k] - lo[k]).max(1e-6);
        q.base[k] = lo[k] as f32;
        q.step[k] = next_up((ext / LIM[k]) as f32);
    }
    if fits(&q) {
        return Ok(q);
    }
    for k in 0..3 {
        if f64::from(q.base[k]) > lo[k] {
            q.base[k] = next_down(q.base[k]);
        }
        let ext = (hi[k] - f64::from(q.base[k])).max(1e-6);
        q.step[k] = next_up((ext / LIM[k]) as f32);
    }
    if !fits(&q) {
        return fail("the garment's size cannot be stored (position range)");
    }
    Ok(q)
}

/// The 8-byte position word of a point given in slot order.
pub fn encode_position(slots: V3, q: &Quant) -> Res<u64> {
    let mut f = [0u32; 3];
    for k in 0..3 {
        let v = ((f64::from(slots[k]) - f64::from(q.base[k])) / f64::from(q.step[k])).round_ties_even();
        if !(v >= 0.0 && v <= LIM[k]) {
            return fail("a garment point lies outside the stored range");
        }
        f[k] = v as u32;
    }
    Ok(encode_word(f[0], f[1], f[2]))
}

/// float32 arithmetic as the Python reference (raw * step(f32) + base(f32), then to f32).
pub fn decode_position(w: u64, base: [f32; 3], step: [f32; 3]) -> V3 {
    let (a, b, c) = decode_word(w);
    let f = [a, b, c];
    std::array::from_fn(|k| (f64::from(f[k]) * f64::from(step[k]) + f64::from(base[k])) as f32)
}

// ------------------------------------------------------------------------------------------ normals and tangents

/// Octahedral normal word; the second value is the "valid" top bit.
pub fn octa_decode(w: u32) -> (V3, bool) {
    let mut x = (w & 1023) as f32 / 1023.0 * 2.0 - 1.0;
    let mut y = ((w >> 10) & 1023) as f32 / 1023.0 * 2.0 - 1.0;
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    x += if x >= 0.0 { -t } else { t };
    y += if y >= 0.0 { -t } else { t };
    (unit([x, y, z]), w >> 31 == 1)
}

/// `keep` carries the word's own bits 20..30 over (they are not part of the normal).
pub fn octa_encode(mut n: V3, keep: u32) -> u32 {
    let s = n[0].abs() + n[1].abs() + n[2].abs();
    if s > 1e-12 {
        n = mul(n, 1.0 / s);
    }
    let (mut ox, mut oy) = (n[0], n[1]);
    if n[2] < 0.0 {
        ox = (1.0 - n[1].abs()) * if n[0] >= 0.0 { 1.0 } else { -1.0 };
        oy = (1.0 - n[0].abs()) * if n[1] >= 0.0 { 1.0 } else { -1.0 };
    }
    let q = |v: f32| ((v + 1.0) / 2.0 * 1023.0).round_ties_even().clamp(0.0, 1023.0) as u32;
    q(ox) | (q(oy) << 10) | (1 << 31) | (keep & 0x7FF0_0000)
}

pub fn tangent_encode(t: V3, sign: f32) -> u32 {
    let q = |v: f32| ((v + 1.0) / 2.0 * 1023.0).round_ties_even().clamp(0.0, 1023.0) as u32;
    q(t[0]) | (q(t[1]) << 10) | (q(t[2]) << 20) | (if sign < 0.0 { 3u32 } else { 0 } << 30)
}

// ------------------------------------------------------------------------------------------ meshlets

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshletDesc {
    pub a: u32,
    pub remap: u16,
    pub tri: u16,
    pub c: u32,
    pub d: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Meshlets {
    pub unk2: u16,
    pub desc: Vec<MeshletDesc>,
    pub words: Vec<u32>,
    pub remap: Vec<u16>,
}

fn le16(b: &[u8], at: usize) -> Res<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| Error("a mesh has a damaged index buffer".into()))
}
fn le32r(b: &[u8], at: usize) -> Res<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| Error("a mesh has a damaged index buffer".into()))
}

pub fn parse_meshlets(ib: &[u8]) -> Res<Meshlets> {
    let (n, unk2, ntri, nremap) = (le16(ib, 0)?, le16(ib, 2)?, le32r(ib, 4)? as usize, le32r(ib, 8)? as usize);
    if ntri > 4_000_000 || nremap > 4_000_000 {
        return fail("a mesh has a damaged index buffer");
    }
    let mut m = Meshlets { unk2, ..Meshlets::default() };
    for k in 0..n as usize {
        let at = 0x0C + 16 * k;
        m.desc.push(MeshletDesc { a: le32r(ib, at)?, remap: le16(ib, at + 4)?, tri: le16(ib, at + 6)?, c: le32r(ib, at + 8)?, d: le32r(ib, at + 12)? });
    }
    let t0 = 0x0C + 16 * n as usize;
    for i in 0..ntri {
        m.words.push(le32r(ib, t0 + 4 * i)?);
    }
    let r0 = t0 + 4 * ntri;
    for i in 0..nremap {
        m.remap.push(le16(ib, r0 + 2 * i)?);
    }
    Ok(m)
}

pub fn decode_meshlets(m: &Meshlets, nv: usize) -> Res<Vec<[u32; 3]>> {
    let (mut starts, mut wrap, mut prev) = (vec![], 0usize, 0u16);
    for d in &m.desc {
        if d.remap < prev {
            wrap += 0x10000;
        }
        prev = d.remap;
        starts.push(d.remap as usize + wrap);
    }
    let bad = || Error("a mesh has a damaged meshlet".into());
    let mut out = Vec::with_capacity(m.words.len());
    for &w in &m.words {
        let ml = (w >> 21) as usize;
        let start = *starts.get(ml).ok_or_else(bad)?;
        let mut t = [0u32; 3];
        for (k, x) in t.iter_mut().enumerate() {
            let at = start + ((w >> (7 * k)) & 0x7F) as usize;
            let r = *m.remap.get(at).ok_or_else(bad)?;
            if r as usize >= nv {
                return Err(bad());
            }
            *x = u32::from(r);
        }
        out.push(t);
    }
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct BuiltMeshlet {
    pub tri_start: usize,
    pub ntri: usize,
    pub remap_start: usize,
    pub verts: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Built {
    pub meshlets: Vec<BuiltMeshlet>,
    pub words: Vec<u32>,
    pub remap: Vec<u16>,
}

/// Greedy: triangles in order, a new meshlet when 128 local vertices or triangles would be passed (drawable.py).
pub fn build_meshlets(tris: &[[u32; 3]], max_verts: usize, max_tris: usize) -> Res<Built> {
    let mut b = Built::default();
    let mut local: HashMap<u32, u32> = HashMap::new();
    let mut list: Vec<u32> = vec![];
    let (mut start, mut ntri) = (0usize, 0usize);
    fn flush(b: &mut Built, local: &mut HashMap<u32, u32>, list: &mut Vec<u32>, start: &mut usize, ntri: &mut usize) {
        if *ntri > 0 {
            let m = BuiltMeshlet { tri_start: *start, ntri: *ntri, remap_start: b.remap.len(), verts: list.clone() };
            b.remap.extend(list.iter().map(|v| *v as u16));
            b.meshlets.push(m);
        }
        local.clear();
        list.clear();
        *ntri = 0;
        *start = b.words.len();
    }
    for t in tris {
        if t.iter().any(|v| *v > 0xFFFF) {
            return fail("a garment level has more than 65,535 vertices");
        }
        let mut fresh = 0;
        for k in 0..3 {
            let dup = (0..k).any(|j| t[j] == t[k]);
            if !dup && !local.contains_key(&t[k]) {
                fresh += 1;
            }
        }
        if list.len() + fresh > max_verts || ntri >= max_tris {
            flush(&mut b, &mut local, &mut list, &mut start, &mut ntri);
        }
        for &v in t {
            if !local.contains_key(&v) {
                local.insert(v, list.len() as u32);
                list.push(v);
            }
        }
        let ml = b.meshlets.len();
        if ml >= 1 << 11 {
            return fail("the garment needs more than 2048 meshlets: choose fewer meshes");
        }
        b.words.push(local[&t[0]] | (local[&t[1]] << 7) | (local[&t[2]] << 14) | (ml as u32) << 21);
        ntri += 1;
    }
    flush(&mut b, &mut local, &mut list, &mut start, &mut ntri);
    Ok(b)
}

/// The meshlet index buffer for a garment level (gs_kit build_ib): each meshlet takes its two unknown words from the
/// donor meshlet whose triangles lie nearest, and a bound radius no smaller than the donor's. `donor_centres` is the
/// middle of each donor meshlet's points. Returns the buffer (padded to 16 bytes), meshlet count, triangle words, remap entries.
pub fn encode_meshlet_buffer(donor: &Meshlets, donor_centres: &[V3], tris: &[[u32; 3]], pos: &[V3]) -> Res<(Vec<u8>, u16, u32, u32)> {
    if donor.desc.is_empty() || donor_centres.len() != donor.desc.len() {
        return fail("the carrier has no meshlets");
    }
    let built = build_meshlets(tris, 128, 128)?;
    let all = Boxf::of(pos.iter());
    let gr = len(all.size());
    if built.meshlets.len() >= 1 << 16 {
        return fail("too many meshlets");
    }
    let mut out: Vec<u8> = vec![];
    out.extend_from_slice(&(built.meshlets.len() as u16).to_le_bytes());
    out.extend_from_slice(&donor.unk2.to_le_bytes());
    out.extend_from_slice(&(built.words.len() as u32).to_le_bytes());
    out.extend_from_slice(&(built.remap.len() as u32).to_le_bytes());
    for m in &built.meshlets {
        let bb = Boxf::of(m.verts.iter().map(|v| &pos[*v as usize]));
        let c = bb.centre();
        let rad = m.verts.iter().map(|v| len(sub(pos[*v as usize], c))).fold(0.0f32, f32::max);
        let mut k = 0;
        let mut bestd = f32::MAX;
        for (i, oc) in donor_centres.iter().enumerate() {
            let d = dist2(*oc, c);
            if d < bestd {
                bestd = d;
                k = i;
            }
        }
        let od = donor.desc[k.min(donor.desc.len() - 1)];
        let hi = half_to_float((od.a >> 16) as u16).max(rad * 1.6).max(gr);
        let cnt = ((m.verts.len() - 1) & 0x7F) as u32 | ((((m.ntri - 1) & 0x7F) as u32) << 7);
        let a = (u32::from(float_to_half(hi.min(60000.0))) << 16) | cnt;
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&((m.remap_start & 0xFFFF) as u16).to_le_bytes());
        out.extend_from_slice(&((m.tri_start & 0xFFFF) as u16).to_le_bytes());
        out.extend_from_slice(&od.c.to_le_bytes());
        out.extend_from_slice(&od.d.to_le_bytes());
    }
    for w in &built.words {
        out.extend_from_slice(&w.to_le_bytes());
    }
    for r in &built.remap {
        out.extend_from_slice(&r.to_le_bytes());
    }
    while out.len() % 16 != 0 {
        out.push(0);
    }
    if built.remap.len() > 65535 {
        return fail("the garment needs too many meshlet entries: choose fewer meshes");
    }
    Ok((out, built.meshlets.len() as u16, built.words.len() as u32, built.remap.len() as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cac_body_pure::face_mesh::{decode_word as vw_decode, encode_word as vw_encode};

    #[test]
    fn half_round_trip_for_positive_values() {
        for f in [0.0001f32, 0.5, 1.0, 1.5, 3.25, 100.0, 2048.0, 60000.0] {
            let h = float_to_half(f);
            let back = half_to_float(h);
            assert!((back - f).abs() <= f * 0.001 + 1e-7, "{f} -> {h:#x} -> {back}");
        }
        assert_eq!(half_to_float(0x3c00), 1.0);
        assert_eq!(half_to_float(0xc000), -2.0);
        assert_eq!(float_to_half(1.0), 0x3c00);
        assert_eq!(float_to_half(-3.0), 0);
        assert_eq!(float_to_half(1e9), 0x7bff);
    }

    #[test]
    fn position_words_match_vws_own_packing() {
        let q = Quant { base: [-1.0, -2.0, -0.5], step: [2.0 / 16_777_215.0, 4.0 / 16_777_215.0, 1.0 / 65_535.0] };
        let slots = [0.25, -0.5, 0.125];
        let w = encode_position(slots, &q).unwrap();
        let (a, b, c) = vw_decode(w);
        assert_eq!(w, vw_encode(a, b, c));
        let back = decode_position(w, q.base, q.step);
        for k in 0..3 {
            assert!((back[k] - slots[k]).abs() <= q.step[k], "{k}");
        }
        assert!(encode_position([9.0, 0.0, 0.0], &q).is_err());
    }

    #[test]
    fn fit_quantiser_holds_every_point() {
        let pts: Vec<V3> = (0..200).map(|i| [(i as f32 * 0.37).sin() * 0.4, (i as f32 * 0.11).cos() * 0.9 - 0.2, i as f32 * 0.005]).collect();
        let q = fit_quantiser(&pts).unwrap();
        for p in &pts {
            let w = encode_position(*p, &q).unwrap();
            let d = decode_position(w, q.base, q.step);
            for k in 0..3 {
                assert!((d[k] - p[k]).abs() <= q.step[k] * 1.01 + 1e-7);
            }
        }
    }

    #[test]
    fn axis_orders_are_inverse() {
        for mode in 0..3 {
            let m = [1.0, 2.0, 3.0];
            assert_eq!(slots_to_model(model_to_slots(m, mode), mode), m);
        }
        // mode 0 is VW's head mode: slot 0 is model Z, slot 2 model X
        assert_eq!(model_to_slots([1.0, 2.0, 3.0], 0), [3.0, 2.0, 1.0]);
    }

    #[test]
    fn octa_round_trip() {
        for n in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], unit([1.0, 1.0, 1.0]), unit([-0.3, 0.8, -0.5])] {
            let (d, valid) = octa_decode(octa_encode(n, 0));
            assert!(valid);
            assert!(dot(d, n) > 0.998, "{n:?} -> {d:?}");
        }
        assert_eq!(octa_encode([0.0, 0.0, 1.0], 0x7FF0_0000) & 0x7FF0_0000, 0x7FF0_0000);
        assert_eq!(tangent_encode([1.0, 0.0, -1.0], -1.0) >> 30, 3);
    }

    fn grid_tris(n: u32) -> (Vec<[u32; 3]>, Vec<V3>) {
        let mut pos = vec![];
        for y in 0..=n {
            for x in 0..=n {
                pos.push([x as f32 * 0.01, y as f32 * 0.01, 0.0]);
            }
        }
        let mut t = vec![];
        for y in 0..n {
            for x in 0..n {
                let a = y * (n + 1) + x;
                t.push([a, a + 1, a + n + 2]);
                t.push([a, a + n + 2, a + n + 1]);
            }
        }
        (t, pos)
    }

    #[test]
    fn meshlets_build_serialize_parse_decode() {
        let (tris, pos) = grid_tris(30); // 961 vertices, 1800 triangles: several meshlets
        let donor = Meshlets { unk2: 7, desc: vec![MeshletDesc { a: u32::from(float_to_half(0.5)) << 16, remap: 0, tri: 0, c: 0xAAAA, d: 0xBBBB }], words: vec![], remap: vec![] };
        let (buf, n, ntri, nremap) = encode_meshlet_buffer(&donor, &[[0.0; 3]], &tris, &pos).unwrap();
        assert!(n > 1 && buf.len() % 16 == 0);
        let m = parse_meshlets(&buf).unwrap();
        assert_eq!((m.desc.len() as u16, m.words.len() as u32, m.remap.len() as u32, m.unk2), (n, ntri, nremap, 7));
        assert!(m.desc.iter().all(|d| d.c == 0xAAAA && d.d == 0xBBBB));
        let back = decode_meshlets(&m, pos.len()).unwrap();
        // the same triangles, each as the same cyclic corner order
        assert_eq!(back, tris);
        assert!(parse_meshlets(&buf[..20]).is_err());
        // a vertex past 16 bits is refused
        assert!(build_meshlets(&[[0, 1, 70000]], 128, 128).is_err());
    }

    #[test]
    fn blob_header_is_read() {
        let mut b = vec![0u8; 0x80 + 8 * 4];
        b[0..4].copy_from_slice(&VB_MAGIC.to_le_bytes());
        // slot 2 at offset 0x80+32 (half units), format 0x25
        let slot2 = (((0x80 + 32) / 2) << 8) | 0x25;
        b[8..12].copy_from_slice(&(slot2 as u32).to_le_bytes());
        b[0x60..0x64].copy_from_slice(&1.5f32.to_le_bytes());
        b[0x6C..0x70].copy_from_slice(&0u32.to_le_bytes());
        b[0x70..0x74].copy_from_slice(&0.001f32.to_le_bytes());
        let h = parse_blob(&b);
        assert!(h.ok && h.nv == 4 && h.base[0] == 1.5 && h.step[0] == 0.001);
        assert_eq!(h.find(2).map(|s| (s.fmt, s.off)), Some((0x25, 0xA0)));
        assert!(!parse_blob(&b[..0x40]).ok);
        assert_eq!(fmt_size(0x25), 4);
        assert_eq!(decl_slot(2), Some(4));
    }
}
