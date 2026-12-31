//! The source's colours gathered into at most eight fabric regions. Port of Modmee 0.41.1 garment_studio/gs_colour.hpp
//! (GPL-3.0-or-later), itself ported from Vice City Studio's garment.rs (refine, colour_of, seen, paint; DVS-code,
//! GPL-3.0): each triangle gets the colour its picture has there, triangles over which the picture changes are split
//! first, and the colours are clustered as the eye tells them apart (Oklab). The game paints a garment by up to eight
//! sub-materials, so a region is one colour: no texture detail is transferred.

use crate::garment::*;
use crate::source::Picture;
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const MAX_REGIONS: usize = 8;
/// Colours nearer than this (squared, Oklab) are the same.
pub const CLOSE: f32 = 0.0056;

/// A colour as the eye sees it (Oklab).
pub fn seen(c: [u8; 3]) -> V3 {
    let l = [from_srgb(c[0]), from_srgb(c[1]), from_srgb(c[2])];
    let q0 = (0.412_221_47 * l[0] + 0.536_332_55 * l[1] + 0.051_445_995 * l[2]).cbrt();
    let q1 = (0.211_903_5 * l[0] + 0.680_699_5 * l[1] + 0.107_396_96 * l[2]).cbrt();
    let q2 = (0.088_302_46 * l[0] + 0.281_718_85 * l[1] + 0.629_978_7 * l[2]).cbrt();
    [
        0.210_454_26 * q0 + 0.793_617_8 * q1 - 0.004_072_047 * q2,
        1.977_998_5 * q0 - 2.428_592_2 * q1 + 0.450_593_7 * q2,
        0.025_904_037 * q0 + 0.782_771_77 * q1 - 0.808_675_77 * q2,
    ]
}

impl Picture {
    /// glTF UV: (0,0) the top left of the image; repeat wrapping.
    pub fn at(&self, u: f32, v: f32) -> [u8; 4] {
        if self.rgba.is_empty() || !u.is_finite() || !v.is_finite() {
            return [0; 4];
        }
        let of = |t: f32, n: usize| -> usize { ((t - t.floor()) * n as f32).max(0.0) as usize };
        let (x, y) = (of(u, self.w).min(self.w - 1), of(v, self.h).min(self.h - 1));
        let i = (y * self.w + x) * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

pub struct Input<'a> {
    pub pictures: &'a [Picture],
    /// Part -> picture.
    pub picture_of_part: Vec<Option<usize>>,
    /// Part -> sRGB material colour.
    pub colour_of_part: Vec<[u8; 3]>,
}

fn picture<'a>(w: &Work, inp: &'a Input, v: u32) -> Option<&'a Picture> {
    let p = inp.picture_of_part.get(w.part[v as usize] as usize).copied().flatten()?;
    if w.any_uv { inp.pictures.get(p) } else { None }
}

const AT7: [[f32; 3]; 7] = [[0.34, 0.33, 0.33], [0.6, 0.2, 0.2], [0.2, 0.6, 0.2], [0.2, 0.2, 0.6], [0.45, 0.45, 0.1], [0.1, 0.45, 0.45], [0.45, 0.1, 0.45]];
const AT7_SPLIT: [[f32; 3]; 7] = [[0.34, 0.33, 0.33], [0.8, 0.1, 0.1], [0.1, 0.8, 0.1], [0.1, 0.1, 0.8], [0.45, 0.45, 0.1], [0.1, 0.45, 0.45], [0.45, 0.1, 0.45]];

fn uv_at(w: &Work, t: &[u32], b: &[f32; 3]) -> (f32, f32) {
    let (mut u, mut v) = (0.0, 0.0);
    for i in 0..3 {
        u += w.uv[t[i] as usize][0] * b[i];
        v += w.uv[t[i] as usize][1] * b[i];
    }
    (u, v)
}

/// The colour of a triangle from its picture at seven places (with alpha: see-through texels lend no colour).
pub fn colour_of(w: &Work, inp: &Input, t: usize) -> [u8; 3] {
    let a = w.idx[t * 3];
    let base = inp.colour_of_part[w.part[a as usize] as usize];
    let Some(pic) = picture(w, inp, a) else { return base };
    let (mut sum, mut alpha) = ([0.0f64; 3], 0.0f64);
    for b in &AT7 {
        let (u, v) = uv_at(w, &w.idx[t * 3..t * 3 + 3], b);
        let c = pic.at(u, v);
        for k in 0..3 {
            sum[k] += f64::from(c[k]) * f64::from(c[3]);
        }
        alpha += f64::from(c[3]);
    }
    if alpha <= 0.0 {
        return base;
    }
    let mut r = [0u8; 3];
    for k in 0..3 {
        r[k] = (sum[k] / alpha * f64::from(base[k]) / 255.0).round().clamp(0.0, 255.0) as u8;
    }
    r
}

type K3 = [i64; 3];

/// Split the triangles over which the picture changes (a colour is a whole triangle's), an edge for both its sides.
pub fn refine(w: &mut Work, inp: &Input, job: &Job, most: usize) -> Res<()> {
    if !w.any_uv {
        return Ok(());
    }
    let least = Boxf::of(w.pos.iter()).most() / 200.0;
    if !(least > 0.0) {
        return Ok(());
    }
    for _pass in 0..3 {
        job.check()?;
        let key = |w: &Work, v: u32| -> K3 {
            let mut k = [0i64; 3];
            for i in 0..3 {
                k[i] = (f64::from(w.pos[v as usize][i]) / f64::from(least) * 50.0).round() as i64;
            }
            k
        };
        let edge = |w: &Work, a: u32, c: u32| {
            let (x, y) = (key(w, a), key(w, c));
            if x < y { (x, y) } else { (y, x) }
        };
        let mut left = if most > w.triangles() { (most - w.triangles()) / 3 } else { 0 };
        let mut split: BTreeSet<(K3, K3)> = BTreeSet::new();
        for t in 0..w.triangles() {
            if left == 0 {
                break;
            }
            let tr = [w.idx[t * 3], w.idx[t * 3 + 1], w.idx[t * 3 + 2]];
            let Some(pic) = picture(w, inp, tr[0]) else { continue };
            let long = |a: usize, c: usize| len(sub(w.pos[tr[a] as usize], w.pos[tr[c] as usize])) > least;
            if !(long(0, 1) || long(1, 2) || long(2, 0)) {
                continue;
            }
            let mut some = [[0.0f32; 3]; 7];
            for (s, b) in AT7_SPLIT.iter().enumerate() {
                let (u, v) = uv_at(w, &tr, b);
                let c = pic.at(u, v);
                some[s] = seen([c[0], c[1], c[2]]);
            }
            if !(1..7).any(|s| dist2(some[s], some[0]) > 0.02) {
                continue;
            }
            left -= 1;
            for e in 0..3 {
                split.insert(edge(w, tr[e], tr[(e + 1) % 3]));
            }
        }
        if split.is_empty() {
            return Ok(());
        }
        let mut made: HashMap<(u32, u32), u32> = HashMap::new();
        let mut idx: Vec<u32> = Vec::with_capacity(w.idx.len() * 2);
        let nt = w.triangles();
        let mut half = |w: &mut Work, a: u32, c: u32| -> u32 {
            let k = (a.min(c), a.max(c));
            if let Some(n) = made.get(&k) {
                return *n;
            }
            let n = w.pos.len() as u32;
            let (pa, pc) = (w.pos[a as usize], w.pos[c as usize]);
            w.pos.push(mid(pa, pc));
            let nn = unit(mid(w.nrm[a as usize], w.nrm[c as usize]));
            w.nrm.push(nn);
            let (ua, uc) = (w.uv[a as usize], w.uv[c as usize]);
            w.uv.push([(ua[0] + uc[0]) / 2.0, (ua[1] + uc[1]) / 2.0]);
            let pt = w.part[a as usize];
            w.part.push(pt);
            if w.skinned {
                let (mut j, mut x, mut used) = ([0u16; 8], [0.0f32; 8], 0usize);
                for s in [a as usize, c as usize] {
                    for i in 0..8 {
                        let wt = w.sw[s][i] / 2.0;
                        if wt <= 0.0 {
                            continue;
                        }
                        let mut at = (0..used).find(|q| j[*q] == w.sj[s][i]);
                        if at.is_none() && used < 8 {
                            j[used] = w.sj[s][i];
                            at = Some(used);
                            used += 1;
                        }
                        if let Some(at) = at {
                            x[at] += wt;
                        }
                    }
                }
                w.sj.push(j);
                w.sw.push(x);
            }
            if !w.limb.is_empty() {
                let l = w.limb[a as usize];
                w.limb.push(l);
            }
            made.insert(k, n);
            n
        };
        for t in 0..nt {
            let tr = [w.idx[t * 3], w.idx[t * 3 + 1], w.idx[t * 3 + 2]];
            let m: [bool; 3] = std::array::from_fn(|e| split.contains(&edge(w, tr[e], tr[(e + 1) % 3])));
            let n = m.iter().filter(|x| **x).count();
            let k = match n {
                1 => if m[0] { 0 } else if m[1] { 1 } else { 2 },
                2 => ((if !m[0] { 0 } else if !m[1] { 1 } else { 2 }) + 1) % 3,
                _ => 0,
            };
            let (a, b2, c) = (tr[k], tr[(k + 1) % 3], tr[(k + 2) % 3]);
            match n {
                0 => idx.extend_from_slice(&[a, b2, c]),
                1 => {
                    let x = half(w, a, b2);
                    idx.extend_from_slice(&[a, x, c, x, b2, c]);
                }
                2 => {
                    let (x, y) = (half(w, a, b2), half(w, b2, c));
                    idx.extend_from_slice(&[x, b2, y, a, x, y, a, y, c]);
                }
                _ => {
                    let (x, y, z) = (half(w, a, b2), half(w, b2, c), half(w, c, a));
                    idx.extend_from_slice(&[a, x, z, x, b2, y, z, y, c, x, y, z]);
                }
            }
        }
        w.idx = idx;
    }
    Ok(())
}

pub fn sample(w: &mut Work, inp: &Input) {
    w.tri_colour = (0..w.triangles()).map(|t| colour_of(w, inp, t)).collect();
}

#[derive(Clone, Debug, Default)]
pub struct Result {
    /// Region -> sRGB, largest area first.
    pub colours: Vec<[u8; 3]>,
    /// Region -> m^2.
    pub area: Vec<f32>,
}

/// Gather the triangles' colours into at most `want` regions, the largest first, and split the vertices by them.
pub fn paint(w: &mut Work, want: usize, job: &Job) -> Res<Result> {
    let want = want.clamp(1, MAX_REGIONS);
    let nt = w.triangles();
    let mut res = Result::default();
    if nt == 0 {
        return Ok(res);
    }
    let mut area = vec![0.0f32; nt];
    let mut lab = vec![[0.0f32; 3]; nt];
    let mut total = 0.0f64;
    for t in 0..nt {
        let p = |k: usize| w.pos[w.idx[t * 3 + k] as usize];
        area[t] = (2.0 * tri_area(p(0), p(1), p(2))).max(1e-9);
        let c = seen(w.tri_colour[t]);
        lab[t] = [c[0] * 0.6, c[1], c[2]]; // light and shade are not colours of the cloth
        total += f64::from(area[t]);
    }
    let wmean = |sel: &dyn Fn(usize) -> bool| -> Option<([f32; 3], f64)> {
        let (mut s, mut m) = (0.0f64, [0.0f64; 3]);
        for t in 0..nt {
            if sel(t) {
                s += f64::from(area[t]);
                for k in 0..3 {
                    m[k] += f64::from(lab[t][k]) * f64::from(area[t]);
                }
            }
        }
        if s > 0.0 { Some(([(m[0] / s) as f32, (m[1] / s) as f32, (m[2] / s) as f32], s)) } else { None }
    };
    let mut centres: Vec<V3> = vec![wmean(&|_| true).map(|x| x.0).unwrap_or([0.0; 3])];
    let _ = total;
    let off = |centres: &[V3], c: V3| centres.iter().map(|x| dist2(*x, c)).fold(f32::MAX, f32::min);
    while centres.len() < want {
        let (mut pick, mut score) = (None, -1.0f32);
        for t in 0..nt {
            let s = off(&centres, lab[t]) * area[t].sqrt();
            if s > score {
                score = s;
                pick = Some(t);
            }
        }
        match pick {
            Some(p) if off(&centres, lab[p]) > CLOSE => centres.push(lab[p]),
            _ => break,
        }
    }
    let nearest = |centres: &[V3], c: V3| -> usize {
        let (mut best, mut d) = (0, f32::MAX);
        for (i, x) in centres.iter().enumerate() {
            let q = dist2(*x, c);
            if q < d {
                d = q;
                best = i;
            }
        }
        best
    };
    let mut of = vec![0usize; nt];
    let mut round = 1;
    loop {
        job.check()?;
        for t in 0..nt {
            of[t] = nearest(&centres, lab[t]);
        }
        for i in 0..centres.len() {
            if let Some((c, _)) = wmean(&|t| of[t] == i) {
                centres[i] = c;
            }
        }
        if round < 16 {
            round += 1;
            continue;
        }
        // two that came to lie beside each other are one
        let mut merged = false;
        'm: for a in 0..centres.len() {
            for b in 0..a {
                if dist2(centres[a], centres[b]) < CLOSE {
                    centres.remove(a);
                    merged = true;
                    break 'm;
                }
            }
        }
        if !merged || round > 64 {
            break;
        }
        round += 1;
    }
    for t in 0..nt {
        of[t] = nearest(&centres, lab[t]);
    }
    // a triangle alone among others of one colour takes theirs
    {
        let mut spot: BTreeMap<K3, u32> = BTreeMap::new();
        let mut at = vec![0u32; w.pos.len()];
        for v in 0..w.pos.len() {
            let mut k = [0i64; 3];
            for i in 0..3 {
                k[i] = (f64::from(w.pos[v][i]) * 5000.0).round() as i64;
            }
            let n = spot.len() as u32;
            at[v] = *spot.entry(k).or_insert(n);
        }
        let mut sides: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for t in 0..nt {
            for e in 0..3 {
                let (a, c) = (at[w.idx[t * 3 + e] as usize], at[w.idx[t * 3 + (e + 1) % 3] as usize]);
                sides.entry((a.min(c), a.max(c))).or_default().push(t);
            }
        }
        for _pass in 0..2 {
            let before = of.clone();
            for t in 0..nt {
                let mut around: Vec<usize> = vec![];
                for e in 0..3 {
                    let (a, c) = (at[w.idx[t * 3 + e] as usize], at[w.idx[t * 3 + (e + 1) % 3] as usize]);
                    if let Some(s) = sides.get(&(a.min(c), a.max(c))) {
                        around.extend(s.iter().filter(|x| **x != t).map(|x| before[*x]));
                    }
                }
                if around.len() >= 2 && around.iter().all(|n| *n == around[0]) {
                    of[t] = around[0];
                }
            }
        }
    }
    // the largest first; the colour of each is the area-weighted mean of its triangles'
    let mut order: Vec<(f64, usize)> = vec![];
    for i in 0..centres.len() {
        let s: f64 = (0..nt).filter(|t| of[*t] == i).map(|t| f64::from(area[t])).sum();
        if s > 0.0 {
            order.push((s, i));
        }
    }
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut number = vec![0usize; centres.len()];
    for (n, (s, ci)) in order.iter().enumerate() {
        number[*ci] = n;
        let mut m = [0.0f64; 3];
        for t in 0..nt {
            if of[t] == *ci {
                for k in 0..3 {
                    m[k] += f64::from(w.tri_colour[t][k]) * f64::from(area[t]);
                }
            }
        }
        res.colours.push([(m[0] / s).round() as u8, (m[1] / s).round() as u8, (m[2] / s).round() as u8]);
        res.area.push((s / 2.0) as f32);
    }
    // split the vertices: one per (vertex, region)
    let mut to: HashMap<(u32, usize), u32> = HashMap::new();
    let mut out = Work { any_uv: w.any_uv, skinned: w.skinned, ..Work::default() };
    for i in 0..w.idx.len() {
        let v = w.idx[i];
        let r = number[of[i / 3]];
        let id = match to.get(&(v, r)) {
            Some(x) => *x,
            None => {
                let n = out.pos.len() as u32;
                to.insert((v, r), n);
                let vu = v as usize;
                out.pos.push(w.pos[vu]);
                out.nrm.push(w.nrm[vu]);
                out.uv.push(if w.uv.is_empty() { [0.0; 2] } else { w.uv[vu] });
                out.part.push(w.part[vu]);
                if w.skinned {
                    out.sj.push(w.sj[vu]);
                    out.sw.push(w.sw[vu]);
                }
                out.limb.push(if w.limb.is_empty() { -1 } else { w.limb[vu] });
                out.region.push(r as u8);
                n
            }
        };
        out.idx.push(id);
    }
    out.tri_colour = std::mem::take(&mut w.tri_colour);
    *w = out;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two quads side by side: left red, right blue, as one work mesh without a picture.
    fn two_colour_work() -> (Work, Input<'static>) {
        let mut w = Work { part: vec![], ..Work::default() };
        let mut tri_colour = vec![];
        for (ox, c) in [(0.0f32, [200u8, 20, 20]), (2.0, [20, 20, 200])] {
            let base = w.pos.len() as u32;
            for p in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
                w.pos.push([ox + p[0], p[1], 0.0]);
                w.nrm.push([0.0, 0.0, 1.0]);
                w.uv.push([0.0, 0.0]);
                w.part.push(0);
            }
            w.idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            tri_colour.extend_from_slice(&[c, c]);
        }
        w.tri_colour = tri_colour;
        (w, Input { pictures: &[], picture_of_part: vec![None], colour_of_part: vec![[128, 128, 128]] })
    }

    #[test]
    fn two_fabrics_make_two_regions() {
        let (mut w, inp) = two_colour_work();
        sample(&mut w, &inp);
        // sample falls back to the part colour without a picture, so put the per-triangle colours back
        let (w2, _) = two_colour_work();
        w.tri_colour = w2.tri_colour;
        let r = paint(&mut w, 8, &Job::default()).unwrap();
        assert_eq!(r.colours.len(), 2);
        assert!(r.colours.contains(&[200, 20, 20]) && r.colours.contains(&[20, 20, 200]));
        assert_eq!(w.region.len(), w.pos.len());
        assert!(w.region.iter().all(|x| *x < 2));
    }

    #[test]
    fn one_region_when_asked() {
        let (mut w, _) = two_colour_work();
        let r = paint(&mut w, 1, &Job::default()).unwrap();
        assert_eq!(r.colours.len(), 1);
        assert!((r.area[0] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn picture_colour_is_sampled_and_alpha_ignored() {
        // 2x1 picture: left white, right transparent black; a triangle on the left sees white times the base
        let pic = Picture { w: 2, h: 1, rgba: vec![255, 255, 255, 255, 0, 0, 0, 0] };
        let w = Work {
            pos: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            nrm: vec![[0.0, 0.0, 1.0]; 3],
            uv: vec![[0.05, 0.5], [0.3, 0.5], [0.05, 0.4]],
            idx: vec![0, 1, 2],
            part: vec![0; 3],
            any_uv: true,
            ..Work::default()
        };
        let pics = [pic];
        let inp = Input { pictures: &pics, picture_of_part: vec![Some(0)], colour_of_part: vec![[100, 150, 200]] };
        assert_eq!(colour_of(&w, &inp, 0), [100, 150, 200]);
    }

    #[test]
    fn oklab_orders_lightness() {
        assert!(seen([255, 255, 255])[0] > seen([128, 128, 128])[0]);
        assert!(seen([0, 0, 0])[0].abs() < 1e-3);
    }
}
