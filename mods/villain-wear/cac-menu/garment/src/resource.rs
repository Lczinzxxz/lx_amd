//! A clothing drawable as the title stores it: a system block (pointers 0x5xxxxxxx) and a graphics block (0x6xxxxxxx),
//! found buffers and geometries, joint tables, and the writer that repacks the graphics block. Port of Modmee 0.41.1
//! garment_studio/gs_drawable.hpp class Drawable (GPL-3.0-or-later), which follows SixNG's writer.py (GPL-3.0).

use crate::drawable::*;
use crate::util::*;
use cac_body_pure::face_mesh::decode_word;
use std::collections::BTreeMap;

pub const DECL_TAIL: usize = 0x138;

fn u16at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}
fn put(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

#[derive(Clone, Debug, Default)]
pub struct Buffer {
    pub struct_off: usize,
    pub gfx_off: usize,
    pub bytes: usize,
    pub flags: u32,
    pub kind: u16,
    pub blob: Blob,
}

#[derive(Clone, Copy, Debug)]
pub struct GeomRef {
    pub vb: usize,
    pub ib: usize,
    pub record: usize,
    pub holder: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub at: usize,
    pub n: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub header: Blob,
    pub nv: usize,
    pub pos: Vec<V3>,
    /// The raw position words' three fields per vertex.
    pub fields: Vec<[u32; 3]>,
    /// Slot -> (format, bytes) for every stream.
    pub raw: BTreeMap<u32, (u32, Vec<u8>)>,
    pub normal: Vec<V3>,
    pub uv0: Vec<V2>,
    pub meshlets: Meshlets,
    pub tris: Vec<[u32; 3]>,
}

impl Geometry {
    pub fn fmt(&self, slot: u32) -> u32 {
        self.raw.get(&slot).map_or(0, |x| x.0)
    }
    pub fn stream(&self, slot: u32) -> Option<&Vec<u8>> {
        self.raw.get(&slot).map(|x| &x.1)
    }
}

#[derive(Clone, Debug)]
pub struct Change {
    pub vb: Vec<u8>,
    pub ib: Vec<u8>,
    pub nv: usize,
    pub n: u16,
    pub ntri: u32,
    pub nremap: u32,
    pub bbox: Boxf,
}

#[derive(Clone, Debug)]
pub struct Drawable {
    pub name: String,
    pub sys: Vec<u8>,
    pub gfx: Vec<u8>,
    pub bufs: Vec<Buffer>,
    pub geos: Vec<GeomRef>,
    pub changes: BTreeMap<usize, Change>,
}

impl Drawable {
    /// `decoded` = system block then graphics block; `virtual_size` the system block's length.
    pub fn new(decoded: &[u8], virtual_size: usize, name: &str) -> Res<Drawable> {
        if virtual_size < 0x40 || virtual_size > decoded.len() || virtual_size % 16 != 0 {
            return fail(format!("a reference file has the wrong size ({name})"));
        }
        let mut d = Drawable { name: name.into(), sys: decoded[..virtual_size].to_vec(), gfx: decoded[virtual_size..].to_vec(), bufs: vec![], geos: vec![], changes: BTreeMap::new() };
        d.find_buffers();
        d.find_geometries();
        if d.geos.is_empty() {
            return fail(format!("a reference file has no meshes ({name})"));
        }
        Ok(d)
    }

    pub fn sys_off(&self, p: u64) -> Option<usize> {
        if p >> 28 == 5 {
            let o = (p & 0x0FFF_FFFF) as usize;
            if o < self.sys.len() {
                return Some(o);
            }
        }
        None
    }
    pub fn gfx_off(&self, p: u64) -> Option<usize> {
        if p >> 28 == 6 {
            let o = (p & 0x0FFF_FFFF) as usize;
            if o <= self.gfx.len() {
                return Some(o);
            }
        }
        None
    }

    fn find_buffers(&mut self) {
        let mut p = 0;
        while p + 0x20 <= self.sys.len() {
            let ptr = u64at(&self.sys, p + 0x18);
            let k = u16at(&self.sys, p + 0x0E);
            if ptr >> 28 == 6 && u16at(&self.sys, p + 0x0C) == 4 && (k == 8 || k == 9) {
                if let Some(go) = self.gfx_off(ptr) {
                    let bytes = u32at(&self.sys, p + 8) as usize * 4;
                    let end = self.gfx.len().min(go + bytes);
                    let blob = parse_blob(&self.gfx[go..end]);
                    self.bufs.push(Buffer { struct_off: p, gfx_off: go, bytes, flags: u32at(&self.sys, p + 0x10), kind: k, blob });
                    p += 0x20;
                    continue;
                }
            }
            p += 8;
        }
    }

    fn target(&self, ptr: u64) -> Option<usize> {
        let o = self.sys_off(ptr)?;
        self.bufs.iter().position(|b| b.struct_off == o)
    }

    fn find_geometries(&mut self) {
        let mut out: BTreeMap<usize, GeomRef> = BTreeMap::new();
        let mut o = 0;
        while o + 0x40 <= self.sys.len() {
            let step = 8;
            if let Some(vb) = self.target(u64at(&self.sys, o)) {
                if self.bufs[vb].blob.ok && !out.contains_key(&vb) {
                    if let Some(holder) = self.sys_off(u64at(&self.sys, o + 0x38)) {
                        if holder + 0x10 <= self.sys.len() {
                            if let Some(ib) = self.target(u64at(&self.sys, holder)) {
                                if !self.bufs[ib].blob.ok {
                                    out.insert(vb, GeomRef { vb, ib, record: o, holder });
                                }
                            }
                        }
                    }
                }
            }
            o += step;
        }
        self.geos = out.into_values().collect();
    }

    pub fn buf_bytes(&self, i: usize) -> Vec<u8> {
        let b = &self.bufs[i];
        let end = self.gfx.len().min(b.gfx_off + b.bytes);
        self.gfx[b.gfx_off.min(end)..end].to_vec()
    }

    pub fn geometry(&self, gi: usize) -> Res<Geometry> {
        let g = self.geos[gi];
        let (vb, ib) = (self.buf_bytes(g.vb), self.buf_bytes(g.ib));
        let header = parse_blob(&vb);
        if !header.ok {
            return fail(format!("a reference mesh is damaged ({})", self.name));
        }
        let nv = header.nv;
        if vb.len() < 0x80 + 8 * nv {
            return fail(format!("a reference mesh is damaged ({})", self.name));
        }
        let mut geo = Geometry { header: header.clone(), nv, ..Geometry::default() };
        for i in 0..nv {
            let w = u64at(&vb, 0x80 + 8 * i);
            let (a, b, c) = decode_word(w);
            geo.fields.push([a, b, c]);
            geo.pos.push(slots_to_model(decode_position(w, header.base, header.step), header.mode));
        }
        for s in &header.sections {
            if s.slot == 0 {
                continue;
            }
            let bpv = fmt_size(s.fmt);
            if bpv == 0 || s.off + bpv * nv > vb.len() {
                continue;
            }
            geo.raw.insert(s.slot, (s.fmt, vb[s.off..s.off + bpv * nv].to_vec()));
        }
        if let Some(n) = geo.stream(2) {
            geo.normal = (0..nv).map(|i| octa_decode(u32at(n, 4 * i)).0).collect();
        }
        if let Some(u) = geo.stream(3) {
            let f = geo.fmt(3);
            geo.uv0 = (0..nv)
                .map(|i| match f {
                    0x28 => [f32::from(u16at(u, 4 * i) as i16) / 8192.0, f32::from(u16at(u, 4 * i + 2) as i16) / 8192.0],
                    0x42 => [f32::from_bits(u32at(u, 8 * i)), f32::from_bits(u32at(u, 8 * i + 4))],
                    _ => [0.0; 2],
                })
                .collect();
        }
        geo.meshlets = parse_meshlets(&ib)?;
        geo.tris = decode_meshlets(&geo.meshlets, nv)?;
        Ok(geo)
    }

    /// The sorted joint tables, one per geometry in order (autokit.palettes).
    pub fn palettes(&self) -> Res<Vec<Palette>> {
        let sizes: Vec<usize> = self.geos.iter().map(|g| u16at(&self.sys, g.record + 36) as usize).collect();
        let mut rows = vec![];
        let mut off = 4;
        while off + 28 < self.sys.len() {
            let n = u16at(&self.sys, off) as usize;
            if sizes.contains(&n) && u32at(&self.sys, off - 4) == 0x10001 && u16at(&self.sys, off + 2) == 1 {
                if let Some(a) = self.sys_off(u64at(&self.sys, off + 20)) {
                    if a + 4 * n <= self.sys.len() && self.sys_off(u64at(&self.sys, off + 4)).is_some() && self.sys_off(u64at(&self.sys, off + 12)).is_some() {
                        let sorted = n > 0 && (1..n).all(|i| u32at(&self.sys, a + 4 * i) > u32at(&self.sys, a + 4 * (i - 1)));
                        if sorted {
                            rows.push(Palette { at: a, n });
                        }
                    }
                }
            }
            off += 8;
        }
        if rows.len() != sizes.len() || rows.iter().zip(&sizes).any(|(r, s)| r.n != *s) {
            return fail(format!("the reference's joint tables have an unknown layout ({})", self.name));
        }
        Ok(rows)
    }

    pub fn palette_values(&self, p: &Palette) -> Vec<u32> {
        (0..p.n).map(|i| u32at(&self.sys, p.at + 4 * i)).collect()
    }

    pub fn set_palette(&mut self, p: &Palette, table: &[u32]) -> Res<()> {
        if table.len() != p.n {
            return fail("internal: joint table size");
        }
        for (i, v) in table.iter().enumerate() {
            put(&mut self.sys, p.at + 4 * i, &v.to_le_bytes());
        }
        Ok(())
    }

    /// Serialise: decoded bytes (system + graphics) and the virtual size (writer.py Drawable.write).
    pub fn write(&self) -> Res<(Vec<u8>, usize)> {
        let mut sys = self.sys.clone();
        let mut items: Vec<usize> = (0..self.bufs.len()).collect();
        items.sort_by_key(|i| self.bufs[*i].gfx_off);
        let mut data: BTreeMap<usize, Vec<u8>> = items.iter().map(|i| (*i, self.buf_bytes(*i))).collect();
        for (gi, c) in &self.changes {
            data.insert(self.geos[*gi].vb, c.vb.clone());
            data.insert(self.geos[*gi].ib, c.ib.clone());
        }
        let sizes: Vec<usize> = items.iter().map(|i| data[i].len()).collect();
        let hint: Vec<usize> = items.iter().map(|i| self.bufs[*i].gfx_off).collect();
        let (offs, mut total) = pack_layout(&sizes, &hint);
        let Some(pm) = self.sys_off(u64at(&sys, 8)).filter(|p| p + 10 <= sys.len()) else {
            return fail(format!("the reference has no page map ({})", self.name));
        };
        let orig_np = sys[pm + 9];
        if block_count(total) > usize::from(orig_np) {
            total = (total + 0xFFFF) & !0xFFFF;
        }
        sys[pm + 9] = block_count(total) as u8;
        let mut gfx = vec![0u8; total];
        for (k, i) in items.iter().enumerate() {
            let d = &data[i];
            if offs[k] + d.len() > gfx.len() {
                return fail("internal: graphics layout");
            }
            gfx[offs[k]..offs[k] + d.len()].copy_from_slice(d);
            let st = self.bufs[*i].struct_off;
            put(&mut sys, st + 0x08, &((d.len() / 4) as u32).to_le_bytes());
            put(&mut sys, st + 0x18, &(GFX_BASE + offs[k] as u64).to_le_bytes());
        }
        let old_boxes: Vec<Boxf> = (0..self.geos.len()).map(|gi| self.geometry(gi).map(|g| Boxf::of(g.pos.iter()))).collect::<Res<_>>()?;
        for (gi, c) in &self.changes {
            let g = self.geos[*gi];
            let h = parse_blob(&c.vb);
            let Some(decl) = self.sys_off(u64at(&sys, self.bufs[g.vb].struct_off + 0x40)).filter(|d| d + DECL_TAIL + 4 <= sys.len()) else {
                return fail(format!("the reference has no vertex declaration ({})", self.name));
            };
            for s in &h.sections {
                let Some(d) = decl_slot(s.slot) else { return fail(format!("the reference uses an unknown vertex stream ({})", self.name)) };
                put(&mut sys, decl + 4 * d as usize, &(s.off as u32).to_le_bytes());
            }
            let tail = u32at(&sys, decl + DECL_TAIL);
            put(&mut sys, decl + DECL_TAIL, &(((c.nv as u32) << 10) | (tail & 0x3FF)).to_le_bytes());
            if c.ntri > 0xFFFF || u32::from(c.n) > 0xFFFF {
                return fail("a garment level has more than 65,535 triangles: choose fewer meshes");
            }
            put(&mut sys, g.holder + 0x08, &c.n.to_le_bytes());
            put(&mut sys, g.holder + 0x0A, &(c.ntri as u16).to_le_bytes());
            put(&mut sys, g.holder + 0x0C, &(c.nremap << 8).to_le_bytes());
        }
        if !self.changes.is_empty() {
            self.update_bounds(&mut sys, &old_boxes);
        }
        let virt = sys.len();
        sys.extend_from_slice(&gfx);
        Ok((sys, virt))
    }

    /// Grow (never shrink) every stored box covering a changed geometry; also the drawable record (writer.py update_bounds).
    fn update_bounds(&self, sys: &mut [u8], old: &[Boxf]) {
        let tol = 2e-4f64;
        let nw: BTreeMap<usize, Boxf> = self.changes.iter().map(|(g, c)| (*g, c.bbox)).collect();
        let rf = |s: &[u8], o: usize| f64::from(f32::from_bits(u32at(s, o)));
        let mut o = 0;
        while o + 32 <= sys.len() {
            let v: [f64; 8] = std::array::from_fn(|k| rf(sys, o + 4 * k));
            let step = 16;
            if v.iter().all(|x| x.is_finite()) && v[3] == v[0] && v[7] == v[4] && v[0] < v[4] && v[1] < v[5] && v[2] < v[6] {
                let s: Vec<usize> = (0..old.len()).filter(|g| (0..3).all(|k| f64::from(old[*g].lo[k]) >= v[k] - tol && f64::from(old[*g].hi[k]) <= v[4 + k] + tol)).collect();
                if !s.is_empty() {
                    let (mut ulo, mut uhi) = ([1e30f64; 3], [-1e30f64; 3]);
                    for g in &s {
                        for k in 0..3 {
                            ulo[k] = ulo[k].min(f64::from(old[*g].lo[k]));
                            uhi[k] = uhi[k].max(f64::from(old[*g].hi[k]));
                        }
                    }
                    if (0..3).all(|k| (ulo[k] - v[k]).abs() < tol && (uhi[k] - v[4 + k]).abs() < tol) {
                        let (mut nlo, mut nhi, mut any) = ([v[0], v[1], v[2]], [v[4], v[5], v[6]], false);
                        for g in &s {
                            if let Some(b) = nw.get(g) {
                                any = true;
                                for k in 0..3 {
                                    nlo[k] = nlo[k].min(f64::from(b.lo[k]));
                                    nhi[k] = nhi[k].max(f64::from(b.hi[k]));
                                }
                            }
                        }
                        if any {
                            let out = [nlo[0], nlo[1], nlo[2], nlo[0], nhi[0], nhi[1], nhi[2], nhi[0]];
                            for (k, f) in out.iter().enumerate() {
                                put(sys, o + 4 * k, &(*f as f32).to_le_bytes());
                            }
                        }
                    }
                }
            }
            o += step;
        }
        if nw.is_empty() {
            return;
        }
        let (mut alo, mut ahi, mut olo, mut ohi) = ([1e30f64; 3], [-1e30f64; 3], [1e30f64; 3], [-1e30f64; 3]);
        for (g, ob) in old.iter().enumerate() {
            let b = nw.get(&g).unwrap_or(ob);
            for k in 0..3 {
                alo[k] = alo[k].min(f64::from(b.lo[k]));
                ahi[k] = ahi[k].max(f64::from(b.hi[k]));
                olo[k] = olo[k].min(f64::from(ob.lo[k]));
                ohi[k] = ohi[k].max(f64::from(ob.hi[k]));
            }
        }
        let mut o = 0;
        while o + 48 <= sys.len() {
            let f: [f64; 12] = std::array::from_fn(|k| rf(sys, o + 4 * k));
            if f.iter().all(|x| x.is_finite()) && f[7] == 0.0 && f[11] == 0.0 && f[3] > 0.0 {
                for dz in [1.0f64, 0.0] {
                    let sh = |k: usize| if k == 2 { dz } else { 0.0 };
                    if !(0..3).all(|k| (f[4 + k] - (olo[k] + sh(k))).abs() < 1e-3 && (f[8 + k] - (ohi[k] + sh(k))).abs() < 1e-3) {
                        continue;
                    }
                    let (mut nlo, mut nhi, mut unchanged) = ([0f64; 3], [0f64; 3], true);
                    for k in 0..3 {
                        nlo[k] = f[4 + k].min(alo[k] + sh(k));
                        nhi[k] = f[8 + k].max(ahi[k] + sh(k));
                        unchanged &= nlo[k] == f[4 + k] && nhi[k] == f[8 + k];
                    }
                    if unchanged {
                        break;
                    }
                    let c = [(nlo[0] + nhi[0]) / 2.0, (nlo[1] + nhi[1]) / 2.0, (nlo[2] + nhi[2]) / 2.0];
                    let diag = ((nhi[0] - nlo[0]).powi(2) + (nhi[1] - nlo[1]).powi(2) + (nhi[2] - nlo[2]).powi(2)).sqrt();
                    let rr = f[3].max(diag / 2.0);
                    let out = [c[0], c[1], c[2], rr, nlo[0], nlo[1], nlo[2], 0.0, nhi[0], nhi[1], nhi[2], 0.0];
                    for (k, x) in out.iter().enumerate() {
                        put(sys, o + 4 * k, &(*x as f32).to_le_bytes());
                    }
                    break;
                }
            }
            o += 16;
        }
    }
}

fn align(x: usize, a: usize) -> usize {
    x.div_ceil(a) * a
}
pub fn block_count(n: usize) -> usize {
    usize::from(n & 0x7FFF_0000 != 0) + usize::from(n & 0xFFF0 != 0)
}

/// The game's own packer order (writer.py pack_layout).
pub fn pack_layout(sizes: &[usize], hint: &[usize]) -> (Vec<usize>, usize) {
    let n = sizes.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        let (sa, sb) = (align(sizes[a], 16), align(sizes[b], 16));
        if sa != sb { sb.cmp(&sa) } else { hint[a].cmp(&hint[b]) }
    });
    let mut seq = vec![0usize; n];
    let mut pos = 0usize;
    for &i in &order {
        seq[i] = align(pos, 16);
        pos = seq[i] + sizes[i];
    }
    let t = align(pos, 16);
    let b = t & 0xFFFF_0000;
    let crossing = order.iter().any(|&i| b != 0 && seq[i] < b && b < seq[i] + sizes[i]);
    if !crossing {
        return (seq, t);
    }
    let mut offs = vec![usize::MAX; n];
    let mut pending: Vec<usize> = order.clone();
    pos = 0;
    while !pending.is_empty() {
        let i = pending[0];
        let start = align(pos, 16);
        if start < b && b < start + sizes[i] {
            let mut k = 1;
            while k < pending.len() {
                let j = pending[k];
                let s2 = align(pos, 16);
                if s2 + sizes[j] <= b {
                    offs[j] = s2;
                    pos = s2 + sizes[j];
                    pending.remove(k);
                } else {
                    k += 1;
                }
            }
            pos = b;
            continue;
        }
        offs[i] = start;
        pos = start + sizes[i];
        pending.remove(0);
    }
    let t2 = align(pos, 16);
    if t2 & 0xFFFF_0000 == b {
        return (offs, t2);
    }
    (seq, align(t, 0x10000))
}

/// 16-byte RSC8 header of a loose resource (writer.py rsc8_header: stored raw, version 0x1F..).
pub fn rsc8_header(virt: usize, phys: usize) -> Res<Vec<u8>> {
    if virt % 16 != 0 || phys % 16 != 0 {
        return fail("internal: block sizes");
    }
    let (w0, w1) = (virt as u32 | 0xB, phys as u32 | 0x1);
    let ver = (0x1Fu32 << 8) | ((w0 & 0xF) << 4) | (w1 & 0xF);
    let mut h = b"RSC8".to_vec();
    for v in [ver, w0, w1] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    Ok(h)
}

pub fn loose_file(decoded: &[u8], virt: usize) -> Res<Vec<u8>> {
    let mut out = rsc8_header(virt, decoded.len() - virt)?;
    out.extend_from_slice(decoded);
    Ok(out)
}

/// The one embedded base name hash, src -> dst (cleanvest.rename); returns its offset in the system block.
pub fn rename(decoded: &mut [u8], virt: usize, src: &str, dst: &str) -> Res<usize> {
    let key = |n: &str| joaat(n.split('+').next().unwrap_or(n));
    let (old, now) = (key(src).to_le_bytes(), key(dst).to_le_bytes());
    let hits: Vec<usize> = (0..virt.saturating_sub(3)).filter(|o| decoded[*o..*o + 4] == old).collect();
    if hits.len() != 1 {
        return fail(format!("the reference's embedded name is missing or ambiguous ({src})"));
    }
    decoded[hits[0]..hits[0] + 4].copy_from_slice(&now);
    Ok(hits[0])
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn pack_layout_simple_and_crossing() {
        let (o, t) = pack_layout(&[100, 20, 40], &[0, 100, 200]);
        assert_eq!(t % 16, 0);
        assert!(o.iter().all(|x| x % 16 == 0));
        // a buffer that would straddle the 64 KiB line makes smaller ones fill in before it
        let (o, t) = pack_layout(&[0x9000, 0x9000, 0x100], &[0, 1, 2]);
        assert!(t >= 0x12000);
        for (i, s) in [0x9000usize, 0x9000, 0x100].iter().enumerate() {
            assert!(o[i] / 0x10000 == (o[i] + s - 1) / 0x10000 || o[i] % 0x10000 == 0, "{i} {o:?}");
        }
    }

    #[test]
    fn rsc8_header_layout() {
        let h = rsc8_header(0x1230, 0x4560).unwrap();
        assert_eq!(&h[..4], b"RSC8");
        assert_eq!(u32::from_le_bytes(h[8..12].try_into().unwrap()), 0x1230 | 0xB);
        assert!(rsc8_header(0x1231, 0x10).is_err());
    }

    #[test]
    fn rename_needs_exactly_one_hit() {
        let mut d = vec![0u8; 64];
        d[8..12].copy_from_slice(&joaat("old_x").to_le_bytes());
        assert_eq!(rename(&mut d, 64, "old_x+hi", "new_y").unwrap(), 8);
        assert_eq!(&d[8..12], &joaat("new_y").to_le_bytes());
        assert!(rename(&mut d, 64, "old_x", "z").is_err());
    }

    /// Real drawables exported outside the repo (tools: ~/vw-wt/garment-fixtures/export.py). Skips when absent.
    pub fn fixture(name: &str) -> Option<(Vec<u8>, usize)> {
        fixture_level(name, 0)
    }

    /// Level 0 "", 1 "+hi", 2 "+lo" (the manifest keeps the file order; sizes and hashes match Modmee's pins).
    pub fn fixture_level(name: &str, level: usize) -> Option<(Vec<u8>, usize)> {
        let dir = std::path::PathBuf::from(std::env::var_os("HOME")?).join("vw-wt/garment-fixtures");
        let man = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
        let v: serde_json::Value = serde_json::from_str(&man).ok()?;
        let e = v.get(name)?.as_array()?.get(level)?["entry"].as_u64()?;
        let virt = std::fs::read(dir.join(format!("{name}.{e}.v"))).ok()?;
        let phys = std::fs::read(dir.join(format!("{name}.{e}.p"))).ok()?;
        let n = virt.len();
        Some(([virt, phys].concat(), n))
    }

    #[test]
    fn real_drawables_decode_and_rewrite_identically() {
        let names = ["hand_mr1_000_nude_cull", "feet_mr1_000_nude_cull", "hand_fr1_000_nude_cull", "feet_fr1_000_nude_cull", "player_story000_01_head_mr1_cau_000_m", "player_story000_00_head_fr1_lat_000_m"];
        let mut ran = 0;
        for n in names {
            let Some((dec, virt)) = fixture(n) else {
                eprintln!("SKIP {n}: no fixtures in ~/vw-wt/garment-fixtures (run export.py)");
                continue;
            };
            let d = Drawable::new(&dec, virt, n).unwrap();
            assert!(!d.geos.is_empty());
            for gi in 0..d.geos.len() {
                let g = d.geometry(gi).unwrap();
                assert!(g.nv > 100 && !g.tris.is_empty(), "{n} {gi}");
                assert!(g.pos.iter().all(|p| p.iter().all(|x| x.is_finite() && x.abs() < 10.0)));
                assert!(g.tris.iter().all(|t| t.iter().all(|i| (*i as usize) < g.nv)));
                // the quantised words survive decode -> re-encode of their fields
                let vb = d.buf_bytes(d.geos[gi].vb);
                for (i, f) in g.fields.iter().enumerate().take(50) {
                    assert_eq!(u64at(&vb, 0x80 + 8 * i), cac_body_pure::face_mesh::encode_word(f[0], f[1], f[2]));
                }
            }
            let (out, v2) = d.write().unwrap();
            assert_eq!(v2, virt, "{n}: system block size");
            // Rewriting with no change reproduces the sizes and every decoded mesh
            let d2 = Drawable::new(&out, v2, n).unwrap();
            for gi in 0..d.geos.len() {
                let (a, b) = (d.geometry(gi).unwrap(), d2.geometry(gi).unwrap());
                assert_eq!((a.pos, a.tris), (b.pos, b.tris), "{n} geometry {gi}");
            }
            if out == dec {
                eprintln!("{n}: byte-identical");
            } else {
                eprintln!("{n}: same meshes, bytes differ ({} vs {})", out.len(), dec.len());
            }
            ran += 1;
        }
        eprintln!("real drawables checked: {ran}/{}", names.len());
    }
}
