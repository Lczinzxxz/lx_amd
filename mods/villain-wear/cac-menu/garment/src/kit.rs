//! The fitted garment written as an additem kit: a NEW wardrobe piece's drawable files, built on the game's own
//! "carrier" drawable (a vest) so every field the title reads is a real one. Port of Modmee 0.41.1
//! garment_studio/gs_kit.hpp (GPL-3.0-or-later; a port of tools/clothing/app/imp/autokit.py encode/write and
//! cleanvest.py frames/swatch onto the carrier). Differences: the files are returned in memory (the caller writes
//! them), and the region of each vertex goes in the second byte of its first colour (4 * region + 2) as in Modmee;
//! GUESS: whether the carrier's shader reads it needs an in-game check. Every file is read back and compared
//! before the kit is reported.

use crate::body::Body;
use crate::drawable::*;
use crate::fitfile::Fitted;
use crate::garment::*;
use crate::resource::*;
use crate::sha256::{sha256, to_hex};
use crate::util::*;
use std::collections::BTreeMap;

pub const CARRIER: &str = "giletlifevest_mr1_000_regular_c_full_ws20";
pub const LODS: [&str; 3] = ["+hi", "", "+lo"];

/// The game's body pieces to read for a sex: upper, lower, head (all +hi).
pub fn body_names(sex: i32) -> [&'static str; 3] {
    if sex == 2 {
        ["hand_fr1_000_nude_cull+hi", "feet_fr1_000_nude_cull+hi", "player_story000_00_head_fr1_lat_000_m+hi"]
    } else {
        ["hand_mr1_000_nude_cull+hi", "feet_mr1_000_nude_cull+hi", "player_story000_01_head_mr1_cau_000_m+hi"]
    }
}

/// The carrier at three levels of detail: `+hi`, base, `+lo`, each as decoded bytes (system + graphics) and the
/// system block's length.
pub struct Carrier {
    pub levels: [(Vec<u8>, usize); 3],
}

#[derive(Clone, Debug, Default)]
pub struct Lanes {
    pub ids: Vec<[u8; 8]>,
    pub weights: Vec<[u8; 8]>,
}

/// The nearest of a set of points (a uniform grid; exact).
pub struct Nearest<'a> {
    p: &'a [V3],
    lo: V3,
    cell: f32,
    dim: [i32; 3],
    cells: Vec<Vec<u32>>,
}

impl<'a> Nearest<'a> {
    pub fn new(pts: &'a [V3]) -> Nearest<'a> {
        let b = Boxf::of(pts.iter());
        let s = if pts.is_empty() { [0.0; 3] } else { b.size() };
        let vol = (s[0] * s[1] * s[2]).max(1e-9);
        let cell = (vol / pts.len().max(1) as f32 * 4.0).cbrt().max(1e-4);
        let dim: [i32; 3] = std::array::from_fn(|k| ((s[k] / cell) as i32 + 1).clamp(1, 256));
        let mut n = Nearest { p: pts, lo: if pts.is_empty() { [0.0; 3] } else { b.lo }, cell, dim, cells: vec![] };
        n.cells = vec![vec![]; (dim[0] * dim[1] * dim[2]) as usize];
        for (i, p) in pts.iter().enumerate() {
            let c = n.coord(*p);
            let at = n.index(c[0], c[1], c[2]);
            n.cells[at].push(i as u32);
        }
        n
    }
    fn coord(&self, v: V3) -> [i32; 3] {
        std::array::from_fn(|k| {
            let c = (v[k] - self.lo[k]) / self.cell;
            if c.is_finite() { c.floor().clamp(0.0, (self.dim[k] - 1) as f32) as i32 } else { 0 }
        })
    }
    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        ((z * self.dim[1] + y) * self.dim[0] + x) as usize
    }
    pub fn find(&self, q: V3) -> usize {
        if self.p.is_empty() {
            return 0;
        }
        let c = self.coord(q);
        let (mut best, mut bd) = (0usize, f32::MAX);
        let most = self.dim[0].max(self.dim[1]).max(self.dim[2]);
        for r in 0..=most {
            if bd < f32::MAX && (r - 1) as f32 * self.cell > bd.sqrt() {
                break;
            }
            for x in c[0] - r..=c[0] + r {
                for y in c[1] - r..=c[1] + r {
                    for z in c[2] - r..=c[2] + r {
                        if (x - c[0]).abs().max((y - c[1]).abs()).max((z - c[2]).abs()) != r {
                            continue;
                        }
                        if x < 0 || y < 0 || z < 0 || x >= self.dim[0] || y >= self.dim[1] || z >= self.dim[2] {
                            continue;
                        }
                        for &i in &self.cells[self.index(x, y, z)] {
                            let d = dist2(self.p[i as usize], q);
                            if d < bd {
                                bd = d;
                                best = i as usize;
                            }
                        }
                    }
                }
            }
        }
        best
    }
}

/// The joint table: the joints the garment uses most, padded from the body's or the carrier's own (autokit.skinning).
pub fn table(f: &Fitted, pad: &[u32], n: usize) -> Res<Vec<u32>> {
    let mut score: BTreeMap<u32, (f32, f64)> = BTreeMap::new();
    for v in 0..f.pos.len() {
        for k in 0..4 {
            if f.weight[v][k] > 0.0 {
                let s = score.entry(f.joint[v][k]).or_insert((0.0, 0.0));
                s.0 = s.0.max(f.weight[v][k]);
                s.1 += f64::from(f.weight[v][k]);
            }
        }
    }
    let mut order: Vec<(f64, u32)> = score.iter().map(|(j, s)| (f64::from(s.0) + 20.0 * s.1 / f.pos.len().max(1) as f64, *j)).collect();
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    let mut t: Vec<u32> = order.iter().take(n).map(|x| x.1).collect();
    for v in 0..f.pos.len() {
        let kept: f32 = (0..4).filter(|k| t.contains(&f.joint[v][*k])).map(|k| f.weight[v][k]).sum();
        if kept < 0.25 {
            return fail(format!("{n} joints cannot carry this garment"));
        }
    }
    let mut p = pad.to_vec();
    p.sort_unstable();
    for j in p {
        if t.len() >= n {
            break;
        }
        if j != 0 && !t.contains(&j) {
            t.push(j);
        }
    }
    if t.len() != n {
        return fail("the body's joints do not fill the garment's joint table");
    }
    t.sort_unstable();
    if t.windows(2).any(|w| w[0] == w[1]) {
        return fail("internal: joint table");
    }
    Ok(t)
}

/// Weights to 255 by the largest remainder, strongest first, joints as table positions (autokit.skinning rows).
pub fn lanes(f: &Fitted, t: &[u32], ids: &[u32]) -> Lanes {
    let mut l = Lanes { ids: vec![[0; 8]; ids.len()], weights: vec![[0; 8]; ids.len()] };
    let pelvis = t.partition_point(|x| *x < joaat("SKEL_Pelvis")) % t.len().max(1);
    for (i, &v) in ids.iter().enumerate() {
        let v = v as usize;
        let mut w: Vec<(f32, u32)> = vec![];
        for k in 0..4 {
            let (j, x) = (f.joint[v][k], f.weight[v][k]);
            if x <= 0.0 {
                continue;
            }
            let at = t.partition_point(|a| *a < j);
            if at == t.len() || t[at] != j {
                continue; // (a joint left out of the table: its share goes to the others)
            }
            w.push((x, at as u32));
        }
        if w.is_empty() {
            w.push((1.0, pelvis as u32));
        }
        let sum: f32 = w.iter().map(|x| x.0).sum();
        let mut q: Vec<i32> = vec![];
        let mut rem: Vec<f64> = vec![];
        let mut total = 0;
        for x in &w {
            let exact = f64::from(x.0 / sum) * 255.0;
            let fl = exact.floor();
            q.push(fl as i32);
            rem.push(exact - fl);
            total += fl as i32;
        }
        let mut by: Vec<usize> = (0..w.len()).collect();
        by.sort_by(|a, b| rem[*b].partial_cmp(&rem[*a]).unwrap_or(std::cmp::Ordering::Equal));
        let mut k = 0;
        while total < 255 && k < by.len() {
            q[by[k]] += 1;
            total += 1;
            k += 1;
        }
        let mut rank: Vec<usize> = (0..w.len()).collect();
        rank.sort_by(|a, b| q[*b].cmp(&q[*a]));
        let mut n = 0;
        for k in rank {
            if q[k] > 0 && n < 8 {
                l.ids[i][n] = w[k].1 as u8;
                l.weights[i][n] = q[k] as u8;
                n += 1;
            }
        }
        for k in n..8 {
            l.ids[i][k] = if n > 0 { l.ids[i][n - 1] } else { 0 };
            l.weights[i][k] = 0;
        }
        // four lanes: the strongest four, to 255 again
        let four: i32 = (0..4).map(|k| i32::from(l.weights[i][k])).sum();
        if four != 255 && four > 0 {
            l.weights[i][0] = (i32::from(l.weights[i][0]) + 255 - four) as u8;
        }
    }
    l
}

/// The carrier's sample vertex and the garment's UVs packed inside one large fabric triangle (cleanvest.swatch).
pub fn swatch(g: &Geometry, uv: &[V2]) -> Res<(u32, Vec<V2>)> {
    if g.uv0.len() != g.nv || g.tris.is_empty() {
        return fail("the carrier has no texture coordinates");
    }
    let (mut best, mut score, mut plain, mut best_plain) = (0usize, -1.0f64, -1.0f64, 0usize);
    for (t, tr) in g.tris.iter().enumerate() {
        let (a, b, c) = (g.pos[tr[0] as usize], g.pos[tr[1] as usize], g.pos[tr[2] as usize]);
        let area = f64::from(len(cross(sub(b, a), sub(c, a))));
        let (u0, u1, u2) = (g.uv0[tr[0] as usize], g.uv0[tr[1] as usize], g.uv0[tr[2] as usize]);
        let det = (f64::from(u1[0] - u0[0]) * f64::from(u2[1] - u0[1]) - f64::from(u1[1] - u0[1]) * f64::from(u2[0] - u0[0])).abs();
        let ctr = mul(add(add(a, b), c), 1.0 / 3.0);
        let back = ctr[1] > 0.05 && ctr[2] > 0.08 && ctr[2] < 0.35 && ctr[0].abs() < 0.14;
        if area * det > plain {
            plain = area * det;
            best_plain = t;
        }
        if back && area * det > score {
            score = area * det;
            best = t;
        }
    }
    let t = g.tris[if score > 0.0 { best } else { best_plain }];
    let (mut lo, mut hi) = ([1e30f32; 2], [-1e30f32; 2]);
    for u in uv {
        for k in 0..2 {
            lo[k] = lo[k].min(u[k]);
            hi[k] = hi[k].max(u[k]);
        }
    }
    let (s0, s1, s2) = (g.uv0[t[0] as usize], g.uv0[t[1] as usize], g.uv0[t[2] as usize]);
    let mapped = uv
        .iter()
        .map(|u| {
            let tt: [f32; 2] = std::array::from_fn(|k| (u[k] - lo[k]) / (hi[k] - lo[k]).max(1e-9));
            let (b0, b1) = (0.16 + 0.30 * tt[0], 0.16 + 0.30 * tt[1]);
            [s0[0] + b0 * (s1[0] - s0[0]) + b1 * (s2[0] - s0[0]), s0[1] + b0 * (s1[1] - s0[1]) + b1 * (s2[1] - s0[1])]
        })
        .collect();
    Ok((t[0], mapped))
}

pub struct Frames {
    /// Final vertex -> fitted vertex.
    pub ids: Vec<u32>,
    pub tri: Vec<[u32; 3]>,
    pub n: Vec<V3>,
    pub tangent: Vec<u32>,
}

/// Angle-weighted normals, rare folded corners split off, tangents from the mapped UVs (cleanvest.frames).
pub fn frames(p: &[V3], f: &[u32], uv: &[V2]) -> Frames {
    let nt = f.len() / 3;
    let mut fnm = vec![[0.0f32; 3]; nt];
    let mut n = vec![[0.0f32; 3]; p.len()];
    for t in 0..nt {
        let q = [p[f[t * 3] as usize], p[f[t * 3 + 1] as usize], p[f[t * 3 + 2] as usize]];
        fnm[t] = unit(cross(sub(q[1], q[0]), sub(q[2], q[0])));
        for i in 0..3 {
            let (a, b) = (unit(sub(q[(i + 1) % 3], q[i])), unit(sub(q[(i + 2) % 3], q[i])));
            let ang = dot(a, b).clamp(-1.0, 1.0).acos();
            let at = f[t * 3 + i] as usize;
            n[at] = add(n[at], mul(fnm[t], ang));
        }
    }
    for x in &mut n {
        *x = if len(*x) > 1e-20 { unit(*x) } else { [0.0; 3] };
    }
    let mut r = Frames { ids: (0..p.len() as u32).collect(), tri: vec![[0; 3]; nt], n: n.clone(), tangent: vec![] };
    for t in 0..nt {
        let (a, b, c) = (f[t * 3], f[t * 3 + 1], f[t * 3 + 2]);
        let s = add(add(n[a as usize], n[b as usize]), n[c as usize]);
        if dot(fnm[t], s) < 0.1 {
            let base = r.ids.len() as u32;
            for v in [a, b, c] {
                r.ids.push(v);
                r.n.push(fnm[t]);
            }
            r.tri[t] = [base, base + 1, base + 2];
        } else {
            r.tri[t] = [a, b, c];
        }
    }
    for x in &mut r.n {
        if len(*x) < 0.5 {
            *x = [0.0, 0.0, 1.0];
        }
    }
    let mut tt = vec![[0.0f32; 3]; r.ids.len()];
    let mut bb = vec![[0.0f32; 3]; r.ids.len()];
    for t in 0..nt {
        let (a, b, c) = (f[t * 3] as usize, f[t * 3 + 1] as usize, f[t * 3 + 2] as usize);
        let (e0, e1) = (sub(p[b], p[a]), sub(p[c], p[a]));
        let (d00, d01, d10, d11) = (uv[b][0] - uv[a][0], uv[b][1] - uv[a][1], uv[c][0] - uv[a][0], uv[c][1] - uv[a][1]);
        let det = d00 * d11 - d01 * d10;
        let s = if det > 0.0 { 1.0 } else if det < 0.0 { -1.0 } else { 0.0 };
        let uu = unit(mul(sub(mul(e0, d11), mul(e1, d01)), s));
        let vv = unit(mul(sub(mul(e1, d00), mul(e0, d10)), s));
        for i in 0..3 {
            let at = r.tri[t][i] as usize;
            if s != 0.0 {
                tt[at] = add(tt[at], uu);
                bb[at] = add(bb[at], vv);
            }
        }
    }
    r.tangent = (0..r.ids.len())
        .map(|i| {
            let nn = r.n[i];
            let mut t = sub(tt[i], mul(nn, dot(tt[i], nn)));
            if len(t) < 1e-7 {
                let k = if nn[0].abs() <= nn[1].abs() && nn[0].abs() <= nn[2].abs() { 0 } else if nn[1].abs() <= nn[2].abs() { 1 } else { 2 };
                let mut e = [0.0; 3];
                e[k] = 1.0;
                t = cross(nn, e);
            }
            let t = unit(t);
            let hand = dot(cross(nn, t), bb[i]);
            tangent_encode(t, hand)
        })
        .collect();
    r
}

/// The meshlet index buffer for new triangles; culling words from the nearest original meshlet (writer.build_ib, 'wide').
pub fn build_ib(g: &Geometry, tris: &[[u32; 3]], pos: &[V3]) -> Res<(Vec<u8>, u16, u32, u32)> {
    let om = &g.meshlets;
    if om.desc.is_empty() {
        return fail("the carrier has no meshlets");
    }
    let mut boxes: Vec<Option<Boxf>> = vec![None; om.desc.len()];
    for i in 0..g.tris.len().min(om.words.len()) {
        let m = (om.words[i] >> 21) as usize;
        if m < boxes.len() {
            for &v in &g.tris[i] {
                let p = g.pos[v as usize];
                let b = boxes[m].get_or_insert(Boxf { lo: p, hi: p });
                for k in 0..3 {
                    b.lo[k] = b.lo[k].min(p[k]);
                    b.hi[k] = b.hi[k].max(p[k]);
                }
            }
        }
    }
    let centres: Vec<V3> = boxes.iter().map(|b| b.map_or_else(|| g.pos.first().copied().unwrap_or([0.0; 3]), |b| b.centre())).collect();
    let r = encode_meshlet_buffer(om, &centres, tris, pos)?;
    Ok(r)
}

/// A 0x4042 blob with the original's slots in their original order (writer.encode_blob).
pub fn encode_blob(orig: &[u8], nv: usize, rows: &BTreeMap<u32, Vec<u8>>, posq: &[u64], q: &Quant) -> Res<Vec<u8>> {
    let h = parse_blob(orig);
    if !h.ok {
        return fail("the carrier's mesh block is damaged");
    }
    let mut secs = h.sections.clone();
    secs.sort_by_key(|s| s.off);
    let mut out = orig[..0x80].to_vec();
    let mut pos = 0x80usize;
    let mut body: Vec<u8> = vec![];
    for s in &secs {
        let b: Vec<u8> = if s.slot == 0 {
            posq.iter().flat_map(|w| w.to_le_bytes()).collect()
        } else {
            match rows.get(&s.slot) {
                Some(r) => r.clone(),
                None => return fail("internal: a stream was not made"),
            }
        };
        let bpv = if s.slot == 0 { 8 } else { fmt_size(s.fmt) };
        if b.len() != bpv * nv || pos % 2 != 0 || pos / 2 >= 1 << 24 {
            return fail("internal: stream size");
        }
        let w = (((pos / 2) as u32) << 8) | s.fmt;
        out[s.slot as usize * 4..s.slot as usize * 4 + 4].copy_from_slice(&w.to_le_bytes());
        pos += b.len();
        body.extend(b);
    }
    for k in 0..3 {
        out[0x60 + k * 4..0x64 + k * 4].copy_from_slice(&q.base[k].to_le_bytes());
        out[0x70 + k * 4..0x74 + k * 4].copy_from_slice(&q.step[k].to_le_bytes());
    }
    out.extend(body);
    Ok(out)
}

/// The offset of the base hash in a loose file, header included (autokit.base_offset).
pub fn base_offset(file: &[u8], stem: &str) -> Option<usize> {
    let key = joaat(stem.split('+').next().unwrap_or(stem)).to_le_bytes();
    let virt = if file.len() >= 16 { (u32::from_le_bytes([file[8], file[9], file[10], file[11]]) & 0x7fff_fff0) as usize } else { 0 };
    let hits: Vec<usize> = (16..file.len().saturating_sub(3)).filter(|o| *o < 16 + virt && file[*o..*o + 4] == key).collect();
    if hits.len() == 1 { Some(hits[0]) } else { None }
}

#[derive(Clone, Debug)]
pub struct KitFile {
    /// `<garment>_<part><lod>.zdd`.
    pub name: String,
    /// A loose RSC8 file.
    pub data: Vec<u8>,
    pub joaat_at: usize,
}

/// `additem.txt` with the wardrobe id the item keeps for good (`id <hex>` before `end`; an `id` line already there is
/// replaced). The id is chosen once, when the kit is made (`store::write_kit`).
pub fn additem_with_id(text: &str, id: u32) -> String {
    let mut out: String = text.lines().filter(|l| l.split(' ').next() != Some("id") && l.trim() != "end").map(|l| format!("{l}\n")).collect();
    out += &format!("id {id:08x}\nend\n");
    out
}

#[derive(Clone, Debug)]
pub struct Kit {
    pub name: String,
    pub garment: String,
    pub label: String,
    pub files: Vec<KitFile>,
    /// (donor-part base name hash, new name, new name hash) per part.
    pub maps: Vec<(u64, String, u64)>,
    pub additem: String,
    pub manifest: String,
    pub manifest_sha256: String,
    pub notes: Vec<String>,
}

/// Build the kit for a fitted garment (`name`: 3..24 of a-z 0-9).
pub fn build(f: &Fitted, carrier: &Carrier, body_palette: &[u32], name: &str, label: &str, job: &Job) -> Res<Kit> {
    if name.len() < 3 || name.len() > 24 || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return fail("internal: kit name");
    }
    let tag = if f.sex == 2 { 'f' } else { 'm' };
    let garment = format!("modmee_imp_{name}_{tag}");
    let label = format!("{} (import)", label_text(label, 35));
    let donor = donor_of(f.kind);
    let si = usize::from(f.sex == 2);
    let base = format!("{}_{}_{}", donor.host, sex_tag(f.sex), donor.suffix[si]);
    let parts: Vec<&str> = if donor.parts == 4 { vec!["c_full", "c_alt_00", "o_full", "o_alt_00"] } else { vec!["full"] };
    let mut car: Vec<Drawable> = vec![];
    for (i, (d, v)) in carrier.levels.iter().enumerate() {
        car.push(Drawable::new(d, *v, &format!("{CARRIER}{}", LODS[i]))?);
    }
    for (i, d) in car.iter().enumerate() {
        if d.geos.len() != if i == 1 { 2 } else { 1 } {
            return fail("the carrier has an unknown layout of detail levels");
        }
    }
    let ref_pal = car[0].palettes()?;
    let tsize = ref_pal[0].n;
    for d in &car {
        if d.palettes()?.iter().any(|p| p.n != tsize) {
            return fail("the carrier's joint tables differ in size");
        }
    }
    let mut pad = body_palette.to_vec();
    for p in &ref_pal {
        pad.extend(car[0].palette_values(p));
    }
    let t = table(f, &pad, tsize)?;
    // quantised positions (the decoded values the game will see)
    let bx = Boxf::of(f.pos.iter());
    let e = [1e-5f32; 3];
    let corners = [model_to_slots(sub(bx.lo, e), 1), model_to_slots(add(bx.hi, e), 1)];
    let q = fit_quantiser(&corners)?;
    let mut quant = vec![[0.0f32; 3]; f.pos.len()];
    let mut qword = vec![0u64; f.pos.len()];
    for v in 0..f.pos.len() {
        qword[v] = encode_position(model_to_slots(f.pos[v], 1), &q)?;
        quant[v] = slots_to_model(decode_position(qword[v], q.base, q.step), 1);
    }
    let rf = car[0].geometry(0)?;
    let (sample, mapped) = swatch(&rf, &f.uv)?;
    let fr = frames(&quant, &f.idx, &mapped);
    if fr.ids.len() > 65535 || fr.tri.len() > 65535 {
        return fail("the garment has too many points after splitting its corners: choose fewer meshes");
    }
    let l = lanes(f, &t, &fr.ids);
    let pos: Vec<V3> = fr.ids.iter().map(|i| quant[*i as usize]).collect();
    let posq: Vec<u64> = fr.ids.iter().map(|i| qword[*i as usize]).collect();
    let regions = f.colours.len() > 1;
    let mut decoded: Vec<(Vec<u8>, usize)> = vec![];
    for li in 0..3 {
        job.check()?;
        let d = &mut car[li];
        for p in d.palettes()? {
            d.set_palette(&p, &t)?;
        }
        for gi in 0..d.geos.len() {
            let g = d.geometry(gi)?;
            if g.header.mode != 1 || g.fmt(8) != 0x25 || g.stream(6).is_none() {
                return fail("the carrier's mesh is of an unexpected format");
            }
            let eight = g.stream(7).is_some();
            let n = fr.ids.len();
            let mut rows: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
            for (slot, (fmt, bytes)) in &g.raw {
                let (slot, fmt) = (*slot, *fmt);
                let mut a: Vec<u8> = vec![];
                if (6..=9).contains(&slot) {
                    let lane = (slot as usize % 2) * 4;
                    if lane > 0 && !eight {
                        return fail("the carrier's weights are of an unexpected format");
                    }
                    for i in 0..n {
                        for k in 0..4 {
                            a.push(if slot <= 7 { if eight { l.weights[i][lane + k] } else { l.weights[i][k] } } else { l.ids[i][lane + k] });
                        }
                    }
                } else if slot == 2 {
                    let keep = rf.stream(2).map_or(0, |s| u32::from_le_bytes(s[sample as usize * 4..sample as usize * 4 + 4].try_into().unwrap()));
                    for i in 0..n {
                        a.extend_from_slice(&octa_encode(fr.n[i], keep).to_le_bytes());
                    }
                } else if slot == 11 || slot == 19 {
                    if fmt_size(fmt) != 4 {
                        return fail("the carrier's tangents are of an unexpected format");
                    }
                    for i in 0..n {
                        a.extend_from_slice(&fr.tangent[i].to_le_bytes());
                    }
                } else if slot == 3 && fmt == 0x28 {
                    for i in 0..n {
                        for k in 0..2 {
                            let v = (f64::from(mapped[fr.ids[i] as usize][k]) * 8192.0).round().clamp(-32768.0, 32767.0) as i16;
                            a.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                } else if slot == 17 {
                    // GUESS (autokit): opaque per-level words, taken from the nearest carrier point of this level
                    let bpv = fmt_size(fmt);
                    let closest = Nearest::new(&g.pos);
                    for p in pos.iter().take(n) {
                        let best = closest.find(*p);
                        a.extend_from_slice(&bytes[best * bpv..(best + 1) * bpv]);
                    }
                } else {
                    if rf.fmt(slot) != fmt {
                        return fail("the carrier's material streams differ between detail levels");
                    }
                    let bpv = fmt_size(fmt);
                    let Some(src) = rf.stream(slot) else { return fail("the carrier's material streams differ between detail levels") };
                    for i in 0..n {
                        a.extend_from_slice(&src[sample as usize * bpv..(sample as usize + 1) * bpv]);
                        if slot == 1 && bpv == 4 && regions {
                            let at = a.len() - 3;
                            a[at] = 4 * f.region[fr.ids[i] as usize] + 2;
                        }
                    }
                }
                rows.insert(slot, a);
            }
            let vb = encode_blob(&d.buf_bytes(d.geos[gi].vb), n, &rows, &posq, &q)?;
            let (ib, nm, ntri, nremap) = build_ib(&g, &fr.tri, &pos)?;
            d.changes.insert(gi, Change { vb, ib, nv: n, n: nm, ntri, nremap, bbox: Boxf::of(pos.iter()) });
        }
        decoded.push(d.write()?);
    }
    // the files: each donor part gets the three levels under its own name
    let mut files = vec![];
    let mut plan = format!("item {tag}\nlabel {label}\nkit {:08x} {garment}\ndonor {}\nsex {}\n", joaat(&garment), donor.kit[si], f.sex);
    let mut manifest = String::from("{");
    let mut maps = vec![];
    for part in &parts {
        let destname = format!("{garment}_{part}");
        for li in 0..3 {
            let (mut data, virt) = (decoded[li].0.clone(), decoded[li].1);
            rename(&mut data, virt, CARRIER, &destname)?;
            let file = loose_file(&data, virt)?;
            let stem = format!("{destname}{}", LODS[li]);
            let Some(at) = base_offset(&file, &stem) else { return fail("internal: the kit's embedded name") };
            plan += &format!("file {stem}.zdd {}\n", file.len());
            let hdr: String = file[..16].iter().map(|b| format!("{b:02x}")).collect();
            manifest += &format!(
                "{}\n \"{stem}\": {{\"sha256\": \"{}\", \"bytes\": {}, \"header\": \"{hdr}\", \"joaat_at\": {at}}}",
                if manifest.len() > 1 { "," } else { "" },
                to_hex(&sha256(&file)),
                file.len()
            );
            files.push(KitFile { name: format!("{stem}.zdd"), data: file, joaat_at: at });
        }
        maps.push((name64(&format!("{base}_{part}")), destname.clone(), name64(&destname)));
        plan += &format!("map {:016x} {destname} {:016x}\n", maps.last().unwrap().0, maps.last().unwrap().2);
    }
    plan += "end\n";
    manifest += "\n}\n";
    // read every file back
    for kf in &files {
        let b = &kf.data;
        let (v, p) = ((u32::from_le_bytes(b[8..12].try_into().unwrap()) & 0x7fff_fff0) as usize, (u32::from_le_bytes(b[12..16].try_into().unwrap()) & 0x7fff_fff0) as usize);
        if b.len() != 16 + v + p || rsc8_header(v, p)? != b[..16] {
            return fail("kit check: a file header is wrong");
        }
        let lod_two = kf.name.ends_with("+lo.zdd");
        let hi = kf.name.ends_with("+hi.zdd");
        let back = Drawable::new(&b[16..], v, &kf.name)?;
        if back.geos.len() != if !hi && !lod_two { 2 } else { 1 } {
            return fail("kit check: the levels of detail changed");
        }
        for pal in back.palettes()? {
            if back.palette_values(&pal) != t {
                return fail("kit check: a joint table changed");
            }
        }
        for gi in 0..back.geos.len() {
            let g = back.geometry(gi)?;
            if g.nv != pos.len() || g.tris.len() != fr.tri.len() {
                return fail("kit check: a mesh changed size");
            }
            if g.tris != fr.tri {
                return fail("kit check: a triangle changed");
            }
            if g.pos != pos {
                return fail("kit check: a point moved");
            }
            let (w0, j0) = (g.stream(6).unwrap(), g.stream(8).unwrap());
            for i in 0..pos.len() {
                let mut sum: i32 = (0..4).map(|k| i32::from(w0[i * 4 + k])).sum();
                if let Some(w1) = g.stream(7) {
                    sum += (0..4).map(|k| i32::from(w1[i * 4 + k])).sum::<i32>();
                }
                if sum != 255 || j0[i * 4] as usize >= t.len() {
                    return fail("kit check: a weight row is wrong");
                }
            }
        }
    }
    let notes = vec![format!("{} points, {} triangles, {} joints, {} regions", pos.len(), fr.tri.len(), t.len(), f.colours.len())];
    let manifest_sha256 = to_hex(&sha256(manifest.as_bytes()));
    Ok(Kit { name: name.into(), garment, label, files, maps, additem: plan, manifest, manifest_sha256, notes })
}

/// The palette ids of a body (for padding the joint table).
pub fn body_palette(b: &Body) -> Vec<u32> {
    b.palette.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::tests::fixture_level;

    fn carrier() -> Option<Carrier> {
        let lv = |i: usize| fixture_level(CARRIER, i);
        Some(Carrier { levels: [lv(1)?, lv(0)?, lv(2)?] })
    }

    #[test]
    fn lanes_sum_to_255_and_follow_the_table() {
        let f = Fitted {
            pos: vec![[0.0; 3]; 2],
            joint: vec![[10, 20, 30, 0], [99, 0, 0, 0]],
            weight: vec![[0.5, 0.3, 0.2, 0.0], [1.0, 0.0, 0.0, 0.0]],
            ..Fitted::default()
        };
        let t = [10u32, 20, 30];
        let l = lanes(&f, &t, &[0, 1]);
        assert_eq!(l.weights[0].iter().map(|x| u32::from(*x)).sum::<u32>(), 255);
        assert_eq!(l.ids[0][0], 0);
        // a joint missing from the table: weight goes to the pelvis fallback, still 255
        assert_eq!(l.weights[1].iter().map(|x| u32::from(*x)).sum::<u32>(), 255);
    }

    #[test]
    fn additem_gets_one_id_line_before_end() {
        let t = "item x\nlabel L\nend\n";
        assert_eq!(additem_with_id(t, 0xfffb_5002), "item x\nlabel L\nid fffb5002\nend\n");
        assert_eq!(additem_with_id(&additem_with_id(t, 0xfffb_5002), 0xfffb_5003), "item x\nlabel L\nid fffb5003\nend\n", "an id line is replaced, not doubled");
    }

    #[test]
    fn table_pads_and_refuses() {
        let f = Fitted { pos: vec![[0.0; 3]], joint: vec![[5, 0, 0, 0]], weight: vec![[1.0, 0.0, 0.0, 0.0]], ..Fitted::default() };
        let t = table(&f, &[9, 7, 5, 3], 3).unwrap();
        assert_eq!(t, vec![3, 5, 7]);
        let bad = Fitted { pos: vec![[0.0; 3]], joint: vec![[5, 0, 0, 0]], weight: vec![[1.0, 0.0, 0.0, 0.0]], ..Fitted::default() };
        assert!(table(&bad, &[1], 3).is_err(), "not enough joints");
        let many = Fitted { pos: vec![[0.0; 3]], joint: vec![[1, 2, 3, 4]], weight: vec![[0.2; 4]], ..Fitted::default() };
        assert!(table(&many, &[], 1).is_err(), "one joint keeps only a fifth of the weight");
    }

    #[test]
    fn frames_make_unit_normals_and_tangents() {
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let fr = frames(&p, &[0, 1, 2], &uv);
        assert_eq!(fr.ids.len(), 3);
        assert!(fr.n.iter().all(|n| (n[2] - 1.0).abs() < 1e-5));
        assert_eq!(fr.tangent.len(), 3);
    }

    #[test]
    fn nearest_is_exact() {
        let pts: Vec<V3> = (0..300).map(|i| [(i as f32 * 0.7).sin(), (i as f32 * 0.3).cos(), i as f32 * 0.01]).collect();
        let nn = Nearest::new(&pts);
        for q in [[0.1, 0.2, 1.0], [5.0, 5.0, 5.0], [-1.0, 0.0, 0.0]] {
            let brute = (0..pts.len()).min_by(|a, b| dist2(pts[*a], q).partial_cmp(&dist2(pts[*b], q)).unwrap()).unwrap();
            assert_eq!(dist2(pts[nn.find(q)], q), dist2(pts[brute], q));
        }
    }

    /// The whole kit on the real carrier: an OBJ shirt fitted on the real body, built, read back, and the files
    /// parse again as drawables with the garment's mesh in them.
    #[test]
    fn real_carrier_kit_from_a_fitted_shirt() {
        let Some(car) = carrier() else {
            eprintln!("SKIP: no carrier fixture in ~/vw-wt/garment-fixtures (run export.py)");
            return;
        };
        let mut ds = vec![];
        for n in ["hand_mr1_000_nude_cull", "feet_mr1_000_nude_cull", "player_story000_01_head_mr1_cau_000_m"] {
            let Some((dec, virt)) = fixture_level(n, 1) else {
                eprintln!("SKIP: no body fixtures");
                return;
            };
            ds.push(Drawable::new(&dec, virt, n).unwrap());
        }
        let pieces: Vec<crate::body::Piece> = ds.iter().enumerate().map(|(i, d)| crate::body::Piece { d, kind: i as u8 }).collect();
        let body = crate::body::from_pieces(1, &pieces).unwrap();
        let dir = std::env::temp_dir().join(format!("cac-garment-kit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shirt.obj");
        let mut s = String::from("o shirt\n");
        for y in [0.0f32, 0.55] {
            for k in 0..24 {
                let a = k as f32 / 24.0 * std::f32::consts::TAU;
                s += &format!("v {} {} {}\n", a.cos() * 0.24, y, a.sin() * 0.17);
                s += &format!("vt {} {}\n", k as f32 / 24.0, y);
            }
        }
        for k in 0..24 {
            let (a, b) = (k + 1, (k + 1) % 24 + 1);
            s += &format!("f {a}/{a} {b}/{b} {}/{} \nf {a}/{a} {}/{} {}/{}\n", b + 24, b + 24, b + 24, b + 24, a + 24, a + 24);
        }
        std::fs::write(&path, s).unwrap();
        let (sha, size) = crate::pipeline::file_sha256(&path).unwrap();
        let plan = crate::plan::Plan { source: path.to_string_lossy().into(), source_sha256: sha, source_size: size, sex: 1, kind: Kind::Top, parts: vec![0], colours: 2, ..Default::default() };
        let src = crate::source::read(&path, &Job::default()).unwrap();
        let out = crate::pipeline::fit_source(&plan, &src, &body, &Job::default()).unwrap();
        let kit = build(&out.f, &car, &body.palette, "testshirt", "Test shirt", &Job::default()).unwrap();
        assert_eq!(kit.files.len(), 3);
        assert!(kit.garment == "modmee_imp_testshirt_m" && kit.additem.contains("donor 4336a5cf"));
        assert_eq!(kit.maps.len(), 1);
        for f in &kit.files {
            assert_eq!(&f.data[..4], b"RSC8");
            assert!(f.joaat_at >= 16);
        }
        eprintln!("kit ok: {} files, {:?}, {} bytes the biggest", kit.files.len(), kit.notes, kit.files.iter().map(|f| f.data.len()).max().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
