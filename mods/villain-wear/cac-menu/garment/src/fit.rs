//! Fitting a garment to the lead's body. Port of Modmee 0.41.1 garment_studio/gs_fit.hpp (GPL-3.0-or-later; adapted
//! from Vice City Studio's garment.rs, DVS-code, GPL-3.0: that credit stays).
//!  1. Pose: bones of the source are told by their names and every vertex goes with them to where the body has that
//!     joint. Garments without usable bones are laid over the region of their kind by their boxes, in the file's
//!     units or resized; long sleeves held out to the side are lowered onto the arm angle of the body.
//!  2. The player's own adjustments: size, width, depth, length, position and turn, about the garment's middle.
//!  3. Clearance: points inside or too near the body are pushed out along its surface normal, the push spread over
//!     the garment's surface so it keeps its shape. Hats and glasses move as one piece.
//!  4. Weights: each point follows the joints of the nearest body points of the same limb (a sleeve never follows
//!     the hip beside it), smoothed over the garment; hats and glasses follow the head only.

use crate::body::*;
use crate::garment::*;
use crate::source::Source;
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// ------------------------------------------------------------------------------------------ bones by their names

/// The body joint a source bone name stands for (None: a helper or finger bone nothing follows).
pub fn joint(full: &str) -> Option<Key> {
    let name = full.rsplit([':', '|']).next().unwrap_or(full);
    let mut ws: Vec<String> = vec![String::new()];
    let mut low = false;
    for c in name.chars() {
        let alpha = c.is_ascii_alphabetic();
        let upper = c.is_ascii_uppercase();
        if !alpha || (upper && low) {
            ws.push(String::new());
        }
        if alpha {
            ws.last_mut().unwrap().push(c.to_ascii_lowercase());
        }
        low = c.is_ascii_lowercase();
    }
    let mut side = 0usize;
    const SKIP: [&str; 12] = ["skel", "bip", "bone", "def", "mixamorig", "cc", "base", "j", "c", "org", "jnt", "joint"];
    let mut kept: Vec<&str> = vec![];
    let mut end_word = false;
    for w in &ws {
        if w == "l" || w == "left" {
            side = 1;
            continue;
        }
        if w == "r" || w == "right" {
            side = 2;
            continue;
        }
        if w.is_empty() || SKIP.contains(&w.as_str()) {
            continue;
        }
        end_word |= w == "ik" || w == "end" || w == "nub";
        kept.push(w);
    }
    let all: String = kept.concat();
    if side == 0 {
        if all.starts_with("left") {
            side = 1;
        } else if all.starts_with("right") {
            side = 2;
        }
    }
    let has = |l: &[&str]| l.iter().any(|w| all.contains(w));
    if end_word
        || has(&[
            "twist", "corrective", "helper", "cloth", "dress", "skirt", "pole", "target", "prop", "roll", "thumb", "index", "middle", "ring", "pinky", "little",
            "finger", "eye", "jaw", "breast", "hair", "acromion", "scapula",
        ])
    {
        return None;
    }
    let found = if has(&["forearm", "lowerarm", "lowarm", "elbow"]) {
        FOREARM
    } else if has(&["shoulder", "clavicle", "collar"]) {
        CLAVICLE
    } else if has(&["arm"]) && !has(&["armature"]) {
        ARM
    } else if has(&["hand", "wrist"]) {
        HAND
    } else if has(&["thigh", "upleg", "upperleg"]) || (side > 0 && has(&["hip"])) {
        THIGH
    } else if has(&["calf", "shin", "knee", "leg"]) {
        CALF
    } else if has(&["foot", "ankle"]) {
        FOOT
    } else if has(&["toe", "ball"]) {
        TOE
    } else if has(&["pelvis", "hips", "hip"]) {
        HIPS
    } else if has(&["spine", "chest", "torso", "abdomen", "waist"]) {
        SPINE
    } else if has(&["neck"]) {
        NECK
    } else if has(&["head"]) {
        HEAD
    } else {
        return None;
    };
    let paired = matches!(found, CLAVICLE | ARM | FOREARM | HAND | THIGH | CALF | FOOT | TOE);
    if paired != (side > 0) {
        return None;
    }
    Some((found, side))
}

// ------------------------------------------------------------------------------------------ how each bone's part goes onto the body

#[derive(Clone, Copy, Debug)]
pub struct Way {
    pub trunk: bool,
    // limb
    pub from: V3,
    pub to: V3,
    pub along: V3,
    pub lng: f32,
    pub wide: f32,
    pub turn: M3,
    // trunk: start and end of the middle line, own width and depth
    pub tf: (V3, V3),
    pub tt: (V3, V3),
    pub deep: f32,
}

impl Default for Way {
    fn default() -> Self {
        Way { trunk: false, from: [0.0; 3], to: [0.0; 3], along: [0.0, 0.0, 1.0], lng: 1.0, wide: 1.0, turn: STRAIGHT, tf: ([0.0; 3], [0.0; 3]), tt: ([0.0; 3], [0.0; 3]), deep: 1.0 }
    }
}

impl Way {
    pub fn place(&self, v: V3) -> V3 {
        if !self.trunk {
            let d = sub(v, self.from);
            let a = dot(d, self.along);
            let side = sub(d, mul(self.along, a));
            let t = turned(&self.turn, add(mul(side, self.wide), mul(self.along, a * self.lng)));
            return add(self.to, t);
        }
        let h = self.tf.1[2] - self.tf.0[2];
        let t = if h != 0.0 { (v[2] - self.tf.0[2]) / h } else { 0.0 };
        let tc = t.clamp(-0.3, 1.2);
        let on = |l: &(V3, V3), k: usize| l.0[k] + (l.1[k] - l.0[k]) * tc;
        [
            on(&self.tt, 0) + (v[0] - on(&self.tf, 0)) * self.wide,
            on(&self.tt, 1) + (v[1] - on(&self.tf, 1)) * self.deep,
            self.tt.0[2] + (self.tt.1[2] - self.tt.0[2]) * t,
        ]
    }
    pub fn direct(&self, n: V3) -> V3 {
        if self.trunk { n } else { turned(&self.turn, n) }
    }
}

pub type Ways = BTreeMap<Key, Way>;

fn trunk_of(j: &Joints) -> Option<(V3, V3)> {
    let get = |a: usize, s: usize| j.get(&(a, s)).copied();
    let pair = |a: usize| Some(mid(get(a, 1)?, get(a, 2)?));
    let start = pair(THIGH).or_else(|| get(HIPS, 0))?;
    let end = get(NECK, 0).or_else(|| pair(ARM)).or_else(|| get(HEAD, 0))?;
    Some((start, end))
}

pub fn ways(from: &Joints, to: &Joints) -> Option<Ways> {
    let (a, b) = (trunk_of(from)?, trunk_of(to)?);
    let (la, lb) = (a.1[2] - a.0[2], b.1[2] - b.0[2]);
    if la.abs() < 1e-6 {
        return None;
    }
    let get = |j: &Joints, x: usize, s: usize| j.get(&(x, s)).copied();
    let (mut s0, mut s1) = (f64::from(la.abs()), f64::from(lb));
    for (p, q) in [(ARM, FOREARM), (FOREARM, HAND), (THIGH, CALF), (CALF, FOOT)] {
        for s in [1, 2] {
            if let (Some(fp), Some(fq), Some(tp), Some(tq)) = (get(from, p, s), get(from, q, s), get(to, p, s), get(to, q, s)) {
                s0 += f64::from(len(sub(fq, fp)));
                s1 += f64::from(len(sub(tq, tp)));
            }
        }
    }
    let whole = (s1 / s0) as f32;
    let mut wide = whole;
    if let (Some(fl), Some(fr), Some(tl), Some(tr)) = (get(from, ARM, 1), get(from, ARM, 2), get(to, ARM, 1), get(to, ARM, 2)) {
        if len(sub(fl, fr)) > 1e-6 {
            wide = (len(sub(tl, tr)) / len(sub(fl, fr))).clamp(whole * 0.85, whole * 1.15);
        }
    }
    let still = |at: V3, there: V3| Way { from: at, to: there, along: [0.0, 0.0, 1.0], lng: whole, wide: whole, ..Way::default() };
    let mut out = Ways::new();
    let middle = Way { trunk: true, tf: a, tt: b, wide, deep: whole, ..Way::default() };
    out.insert((HIPS, 0), middle);
    out.insert((SPINE, 0), middle);
    for j in [NECK, HEAD] {
        if let (Some(x), Some(y)) = (get(from, j, 0), get(to, j, 0)) {
            out.insert((j, 0), still(x, y));
        }
    }
    for s in [1usize, 2] {
        if let (Some(x), Some(y)) = (get(from, ARM, s), get(to, ARM, s)) {
            out.insert((CLAVICLE, s), still(x, y));
        }
        for (p, q, last) in [(ARM, FOREARM, false), (FOREARM, HAND, true), (THIGH, CALF, false), (CALF, FOOT, false), (FOOT, TOE, true)] {
            let (Some(xp), Some(yp), Some(xq), Some(yq)) = (get(from, p, s), get(to, p, s), get(from, q, s), get(to, q, s)) else { continue };
            let (d, e) = (sub(xq, xp), sub(yq, yp));
            if len(d) < 1e-6 {
                continue;
            }
            let way = |f: V3, t: V3, l: f32| Way { from: f, to: t, along: unit(d), lng: l, wide: whole, turn: turn_to(d, e), ..Way::default() };
            out.insert((p, s), way(xp, yp, len(e) / len(d)));
            if last {
                out.insert((q, s), way(xq, yq, whole));
            }
        }
        if !out.contains_key(&(FOOT, s)) {
            if let (Some(fx), Some(fy)) = (get(from, FOOT, s), get(to, FOOT, s)) {
                out.insert((FOOT, s), still(fx, fy));
            }
        }
    }
    Some(out)
}

pub fn way_for(ways: &Ways, mut j: Key) -> &Way {
    for _ in 0..8 {
        if let Some(w) = ways.get(&j) {
            return w;
        }
        j = match j.0 {
            HAND => (FOREARM, j.1),
            FOREARM => (ARM, j.1),
            ARM => (CLAVICLE, j.1),
            TOE => (FOOT, j.1),
            FOOT => (CALF, j.1),
            CALF => (THIGH, j.1),
            _ => (SPINE, 0),
        };
    }
    &ways[&(SPINE, 0)]
}

fn limb_of_joint(j: Key) -> usize {
    match j.0 {
        ARM | FOREARM | HAND => j.1,
        THIGH | CALF | FOOT | TOE => 2 + j.1,
        _ => 0,
    }
}

// ------------------------------------------------------------------------------------------ the plan's adjustments

/// The player's multipliers, metres and degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjust {
    pub size: f32,
    pub width: f32,
    pub depth: f32,
    pub length: f32,
    /// Metres: +x the wearer's left, -y forward, +z up.
    pub offset: V3,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

impl Default for Adjust {
    fn default() -> Self {
        Adjust { size: 1.0, width: 1.0, depth: 1.0, length: 1.0, offset: [0.0; 3], yaw: 0.0, pitch: 0.0, roll: 0.0 }
    }
}

impl Adjust {
    pub fn identity(&self) -> bool {
        *self == Adjust::default()
    }
}

pub fn adjust(pos: &mut [V3], nrm: &mut [V3], a: &Adjust) {
    if a.identity() || pos.is_empty() {
        return;
    }
    let c = Boxf::of(pos.iter()).centre();
    let s = [a.size * a.width, a.size * a.depth, a.size * a.length];
    let r = rot_euler(a.yaw, a.pitch, a.roll);
    for v in 0..pos.len() {
        let d = sub(pos[v], c);
        pos[v] = add(add(c, turned(&r, [d[0] * s[0], d[1] * s[1], d[2] * s[2]])), a.offset);
        if v < nrm.len() {
            nrm[v] = unit(turned(&r, [nrm[v][0] / s[0].max(1e-3), nrm[v][1] / s[1].max(1e-3), nrm[v][2] / s[2].max(1e-3)]));
        }
    }
}

// ------------------------------------------------------------------------------------------ automatic placement

#[derive(Clone, Debug, Default)]
pub struct Placement {
    pub posed: bool,
    pub notes: Vec<String>,
}

/// glTF axes (y up, facing +z) -> the clothing mesh space (z up, facing -y).
pub fn to_clothing(v: V3) -> V3 {
    [v[0], -v[2], v[1]]
}

pub fn pose(w: &mut Work, s: &Source, body: &Body) -> Placement {
    let mut r = Placement::default();
    if !w.skinned || s.bones.is_empty() {
        return r;
    }
    let own: Vec<Option<Key>> = s.bones.iter().map(|b| joint(&b.name)).collect();
    let mut from = Joints::new();
    for (b, o) in own.iter().enumerate() {
        if let Some(k) = o {
            from.entry(*k).or_insert_with(|| to_clothing(s.bones[b].at));
        }
    }
    let Some(ways_) = ways(&from, &body.joints) else {
        r.notes.push("bones not recognised: fitted by size instead".into());
        return r;
    };
    let mut known: Vec<Key> = vec![(SPINE, 0); s.bones.len()];
    for b in 0..s.bones.len() {
        let mut i = Some(b);
        let mut guard = 0;
        while let Some(x) = i {
            if guard > s.bones.len() {
                break;
            }
            if let Some(k) = own[x] {
                known[b] = k;
                break;
            }
            i = s.bones[x].parent;
            guard += 1;
        }
    }
    w.limb = vec![-1; w.pos.len()];
    for v in 0..w.pos.len() {
        let sum: f32 = w.sw[v].iter().sum();
        if sum <= 0.0 {
            let m = way_for(&ways_, (SPINE, 0));
            w.pos[v] = m.place(w.pos[v]);
            w.nrm[v] = m.direct(w.nrm[v]);
            continue;
        }
        let (mut q, mut d) = ([0.0f32; 3], [0.0f32; 3]);
        let mut votes = [0.0f32; 5];
        for k in 0..8 {
            let wt = w.sw[v][k];
            if wt <= 0.0 || w.sj[v][k] as usize >= known.len() {
                continue;
            }
            let j = known[w.sj[v][k] as usize];
            let m = way_for(&ways_, j);
            q = add(q, mul(m.place(w.pos[v]), wt / sum));
            d = add(d, mul(m.direct(w.nrm[v]), wt / sum));
            votes[limb_of_joint(j)] += wt;
        }
        w.pos[v] = q;
        w.nrm[v] = unit(d);
        let mut best = 0;
        for i in 1..5 {
            if votes[i] > votes[best] {
                best = i;
            }
        }
        w.limb[v] = best as i8;
    }
    r.posed = true;
    r.notes.push(format!("fitted by its bones ({} joints recognised)", from.len()));
    r
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anchor {
    Top,
    Bottom,
    Centre,
}

/// The body's region for a kind: the box the garment should take, the side it hangs from, the extent compared for
/// units (0 width, 1 depth, 2 height).
pub struct Target {
    pub bbox: Boxf,
    pub anchor: Anchor,
    pub axis: usize,
}

pub fn target(k: Kind, b: &Body) -> Target {
    let j = |a: usize, s: usize| b.joint_at(a, s);
    let (neck, hip, knee, ankle) = (j(NECK, 0)[2], j(THIGH, 1)[2], j(CALF, 1)[2], j(FOOT, 1)[2]);
    let head_top = b.top;
    let head_w = 0.17 * if b.sex == 2 { 0.93 } else { 1.0 };
    let bx = |lo: V3, hi: V3| Boxf::of([lo, hi].iter());
    let mut t = Target { bbox: bx([0.0; 3], [0.0; 3]), anchor: Anchor::Top, axis: 2 };
    match k {
        Kind::Top | Kind::Vest => t.bbox = bx([-b.chest_hw - 0.04, -0.15, hip - 0.02], [b.chest_hw + 0.04, 0.15, neck + 0.04]),
        Kind::Full => t.bbox = bx([-b.chest_hw - 0.06, -0.16, knee - 0.05], [b.chest_hw + 0.06, 0.16, neck + 0.04]),
        Kind::Bottom => t.bbox = bx([-b.hip_hw - 0.04, -0.14, ankle], [b.hip_hw + 0.04, 0.14, hip + 0.12]),
        Kind::Shoes => {
            t.bbox = bx([j(FOOT, 2)[0] - 0.06, -0.20, b.floor], [j(FOOT, 1)[0] + 0.06, 0.09, ankle + 0.06]);
            t.anchor = Anchor::Bottom;
            t.axis = 1;
        }
        Kind::Hat => {
            t.bbox = bx([-head_w * 0.62, -0.14, head_top - 0.12], [head_w * 0.62, 0.12, head_top + 0.03]);
            t.anchor = Anchor::Bottom;
            t.axis = 0;
        }
        Kind::Glasses => {
            t.bbox = bx([-head_w * 0.55, -0.13, j(HEAD, 0)[2] + 0.045], [head_w * 0.55, -0.06, j(HEAD, 0)[2] + 0.095]);
            t.anchor = Anchor::Centre;
            t.axis = 0;
        }
        Kind::Bag => {
            t.bbox = bx([-0.17, 0.10, j(SPINE, 0)[2] - 0.22], [0.17, 0.32, neck - 0.02]);
            t.anchor = Anchor::Centre;
        }
    }
    t
}

pub fn by_box(w: &mut Work, kind: Kind, body: &Body) -> Res<Placement> {
    let mut r = Placement::default();
    if w.pos.is_empty() {
        return Ok(r);
    }
    let t = target(kind, body);
    let g = Boxf::of(w.pos.iter());
    let (have, want) = (g.size()[t.axis], t.bbox.size()[t.axis]);
    if !(have > 1e-9) {
        return fail("the chosen meshes are flat or empty");
    }
    let same = want / have;
    let mut k = same;
    let mut unit_found = false;
    for u in [1.0f32, 0.01, 0.0254, 0.1, 0.001] {
        if same / u >= 0.55 && same / u < 1.8 {
            k = u;
            unit_found = true;
            break;
        }
    }
    r.notes.push(if unit_found {
        match k {
            x if x == 1.0 => "size kept (metres)".to_string(),
            x if x == 0.01 => "size kept (centimetres)".to_string(),
            x if x == 0.0254 => "size kept (inches)".to_string(),
            _ => "size kept (file units)".to_string(),
        }
    } else {
        format!("resized to the body ({:.0}%)", same * 100.0)
    });
    let (a, b) = (g.centre(), t.bbox.centre());
    let (mut from, mut to) = (g.hi[2], t.bbox.hi[2]);
    if t.anchor == Anchor::Bottom {
        from = g.lo[2];
        to = t.bbox.lo[2];
    } else if t.anchor == Anchor::Centre {
        from = a[2];
        to = b[2];
    }
    for p in &mut w.pos {
        *p = [b[0] + (p[0] - a[0]) * k, b[1] + (p[1] - a[1]) * k, to + (p[2] - from) * k];
    }
    // shoes: one shoe -> a mirrored pair; a pair -> spread to the feet
    if kind == Kind::Shoes {
        let s = Boxf::of(w.pos.iter());
        let mut xs: Vec<f32> = w.pos.iter().map(|p| p[0]).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let cx = s.centre()[0];
        let mut gap = 0.0f32;
        for i in 1..xs.len() {
            if xs[i - 1] < cx && xs[i] > cx {
                gap = gap.max(xs[i] - xs[i - 1]);
            }
        }
        let (lx, rx) = (body.joint_at(FOOT, 1)[0], body.joint_at(FOOT, 2)[0]);
        if gap < 0.02 && s.size()[0] < 0.7 * s.size()[1] {
            let (n, nt) = (w.pos.len(), w.idx.len());
            for v in 0..n {
                w.pos[v][0] = lx + (w.pos[v][0] - cx);
                let mut m = w.pos[v];
                m[0] = rx - (w.pos[v][0] - lx);
                w.pos.push(m);
                let mut nm = w.nrm[v];
                nm[0] = -nm[0];
                w.nrm.push(nm);
                if !w.uv.is_empty() {
                    let u = w.uv[v];
                    w.uv.push(u);
                }
                let pt = w.part[v];
                w.part.push(pt);
                if w.skinned {
                    let (sj, sw) = (w.sj[v], w.sw[v]);
                    w.sj.push(sj);
                    w.sw.push(sw);
                }
                if !w.limb.is_empty() {
                    let l = w.limb[v];
                    w.limb.push(l);
                }
            }
            let mut i = 0;
            while i + 2 < nt {
                let (a, b, c) = (w.idx[i] + n as u32, w.idx[i + 1] + n as u32, w.idx[i + 2] + n as u32);
                w.idx.extend_from_slice(&[a, c, b]);
                i += 3;
            }
            for i in 0..nt / 3 {
                if i < w.tri_colour.len() {
                    let c = w.tri_colour[i];
                    w.tri_colour.push(c);
                }
            }
            r.notes.push("one shoe: mirrored into a pair".into());
        } else if gap >= 0.02 {
            let (mut lc, mut rc, mut ln, mut rn) = (0.0f32, 0.0f32, 0, 0);
            for p in &w.pos {
                if p[0] > cx {
                    lc += p[0];
                    ln += 1;
                } else {
                    rc += p[0];
                    rn += 1;
                }
            }
            lc /= ln.max(1) as f32;
            rc /= rn.max(1) as f32;
            for p in &mut w.pos {
                p[0] += if p[0] > cx { lx - lc } else { rx - rc };
            }
        }
    }
    // tops: long sleeves held out (a T pose) are lowered onto the body's arm angle
    if matches!(kind, Kind::Top | Kind::Full | Kind::Vest) && body.joints.contains_key(&(ARM, 1)) {
        for side in [1usize, 2] {
            let sx = if side == 1 { 1.0f32 } else { -1.0 };
            let (sh, el) = (body.joint_at(ARM, side), body.joint_at(FOREARM, side));
            let target_down = (sh[2] - el[2]).atan2((el[0] - sh[0]).abs());
            let pivot_x = sx * (body.chest_hw + 0.02);
            let (mut cx2, mut cz, mut n) = (0.0f64, 0.0f64, 0);
            for p in &w.pos {
                if p[0] * sx > pivot_x.abs() + 0.10 && p[2] > sh[2] - 0.25 {
                    cx2 += f64::from(p[0] * sx);
                    cz += f64::from(p[2]);
                    n += 1;
                }
            }
            if n < 8 {
                continue;
            }
            cx2 /= f64::from(n);
            cz /= f64::from(n);
            let have_down = (sh[2] - cz as f32).atan2(cx2 as f32 - pivot_x.abs());
            let turn = target_down - have_down;
            if turn < 0.17 {
                continue; // within 10 degrees: leave it
            }
            let pivot = [pivot_x, 0.0, sh[2]];
            for v in 0..w.pos.len() {
                let out = (w.pos[v][0] * sx - pivot_x.abs()) / 0.08;
                if out <= 0.0 {
                    continue;
                }
                let a = turn * out.clamp(0.0, 1.0);
                let (dx, dz) = ((w.pos[v][0] - pivot[0]) * sx, w.pos[v][2] - pivot[2]);
                let (sn, c) = a.sin_cos();
                w.pos[v][0] = pivot[0] + sx * (dx * c + dz * sn);
                w.pos[v][2] = pivot[2] + (-dx * sn + dz * c);
                let (nx, nz) = (w.nrm[v][0] * sx, w.nrm[v][2]);
                w.nrm[v][0] = sx * (nx * c + nz * sn);
                w.nrm[v][2] = -nx * sn + nz * c;
            }
            r.notes.push(format!("{} sleeve lowered by {:.0} degrees", if side == 1 { "left" } else { "right" }, turn * 57.2958));
        }
    }
    Ok(r)
}

/// Limbs for weights when no bones told them: by the kind and where the point lies on the body.
pub fn limbs_by_place(w: &mut Work, kind: Kind, body: &Body) {
    w.limb = vec![-1; w.pos.len()];
    let hip = body.joint_at(THIGH, 1)[2];
    for v in 0..w.pos.len() {
        let p = w.pos[v];
        let side = if p[0] >= 0.0 { 1i8 } else { 2 };
        w.limb[v] = match kind {
            Kind::Top | Kind::Vest => if p[0].abs() > body.chest_hw.max(body.shoulder_hw * 0.9) + 0.03 && p[2] > hip { side } else { 0 },
            Kind::Full => if p[2] > hip { if p[0].abs() > body.chest_hw + 0.05 { side } else { 0 } } else { -1 },
            Kind::Bottom => if p[2] < hip - 0.06 { 2 + side } else { 0 },
            Kind::Shoes => 2 + side,
            Kind::Bag => 0,
            _ => -1,
        };
    }
}

// ------------------------------------------------------------------------------------------ clearance

#[derive(Clone, Copy, Debug)]
pub struct Clearance {
    pub pushed: usize,
    pub inside_after: usize,
    pub max_push: f32,
    pub min_gap: f32,
}

pub fn push_out(w: &mut Work, grid: &Grid, kind: Kind, job: &Job, clear: f32, gap: f32) -> Res<Clearance> {
    let mut c = Clearance { pushed: 0, inside_after: 0, max_push: 0.0, min_gap: 1e9 };
    let nw = w.nweld as usize;
    let mut p = vec![[0.0f32; 3]; nw];
    for v in 0..w.pos.len() {
        p[w.weld[v] as usize] = w.pos[v];
    }
    let start = p.clone();
    if kind.rigid() {
        // one piece: move it up (a hat) or forward (glasses) until nothing is inside
        let dir = if kind == Kind::Hat { [0.0, 0.0, 1.0] } else { [0.0, -1.0, 0.0] };
        let mut most = 0.0f32;
        for _round in 0..8 {
            let mut need = 0.0f32;
            for q in &p {
                let h = grid.closest(*q, 0.08);
                if h.tri.is_some() && h.sd < clear {
                    need = need.max((gap - h.sd) / dot(h.n, dir).abs().max(0.25));
                }
            }
            if need <= 0.0 {
                break;
            }
            need = need.min(0.05);
            for q in &mut p {
                *q = add(*q, mul(dir, need));
            }
            most += need;
        }
        c.max_push = most;
    } else {
        let mut nb: Vec<Vec<u32>> = vec![vec![]; nw];
        for (a, b) in welded_edges(w) {
            nb[a as usize].push(b);
            nb[b as usize].push(a);
        }
        for _round in 0..8 {
            job.check()?;
            let mut d = vec![[0.0f32; 3]; nw];
            let mut fixed = vec![false; nw];
            let mut bad = 0;
            for i in 0..nw {
                let h = grid.closest(p[i], 0.15);
                if h.tri.is_none() || h.sd >= clear {
                    continue;
                }
                // a point deep inside (more than 12 cm) is a wrong placement, not a clearance problem
                if h.sd < -0.12 {
                    continue;
                }
                d[i] = mul(h.n, gap - h.sd);
                fixed[i] = true;
                bad += 1;
            }
            if bad == 0 {
                break;
            }
            c.pushed = c.pushed.max(bad);
            // spread the push to the neighbours (Jacobi), keeping the pushed points' own moves
            for _ in 0..10 {
                let mut nd = d.clone();
                for i in 0..nw {
                    if fixed[i] || nb[i].is_empty() {
                        continue;
                    }
                    let mut s = [0.0f32; 3];
                    for &q in &nb[i] {
                        s = add(s, d[q as usize]);
                    }
                    nd[i] = mul(s, 0.92 / nb[i].len() as f32);
                }
                d = nd;
            }
            for i in 0..nw {
                p[i] = add(p[i], d[i]);
            }
        }
    }
    for i in 0..nw {
        c.max_push = c.max_push.max(len(sub(p[i], start[i])));
        let h = grid.closest(p[i], 0.1);
        if h.tri.is_some() {
            c.min_gap = c.min_gap.min(h.sd);
            c.inside_after += usize::from(h.sd < 0.0);
        }
    }
    for v in 0..w.pos.len() {
        w.pos[v] = p[w.weld[v] as usize];
    }
    Ok(c)
}

// ------------------------------------------------------------------------------------------ weights

#[derive(Clone, Debug, Default)]
pub struct Skin {
    /// Per vertex, joint ids.
    pub joint: Vec<[u32; 4]>,
    /// Sum 1.
    pub weight: Vec<[f32; 4]>,
}

/// The joint with the most weight on the back of the crown (autokit.skinning for hats and glasses).
pub fn head_joint(b: &Body) -> u32 {
    let mut mass: BTreeMap<u32, f64> = BTreeMap::new();
    for v in 0..b.pos.len() {
        if b.region[v] == HEAD_REGION && b.pos[v][2] > b.top - 0.075 && b.pos[v][1] > 0.0 {
            for k in 0..4 {
                *mass.entry(b.joint[v][k]).or_insert(0.0) += f64::from(b.weight[v][k]);
            }
        }
    }
    let (mut best, mut most) = (joaat("BM_Head"), 0.0f64);
    for (j, m) in mass {
        if m > most && j != 0 {
            most = m;
            best = j;
        }
    }
    best
}

fn top4(mut f: Vec<(u32, f32)>) -> ([u32; 4], [f32; 4]) {
    f.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    f.truncate(4);
    let t: f32 = f.iter().map(|x| x.1).sum();
    let (mut j, mut w) = ([0u32; 4], [0.0f32; 4]);
    for (k, x) in f.iter().enumerate() {
        j[k] = x.0;
        w[k] = if t > 0.0 { x.1 / t } else { 0.0 };
    }
    (j, w)
}

pub fn weigh(w: &Work, body: &Body, grid: &Grid, kind: Kind, job: &Job) -> Res<Skin> {
    let mut s = Skin { joint: vec![[0; 4]; w.pos.len()], weight: vec![[0.0; 4]; w.pos.len()] };
    if kind.rigid() {
        let h = head_joint(body);
        for v in 0..w.pos.len() {
            s.joint[v] = [h, 0, 0, 0];
            s.weight[v] = [1.0, 0.0, 0.0, 0.0];
        }
        return Ok(s);
    }
    let nw = w.nweld as usize;
    // per welded point: a sparse map joint -> weight
    let mut field: Vec<Vec<(u32, f32)>> = vec![vec![]; nw];
    let (mut pp, mut nn, mut ll) = (vec![[0.0f32; 3]; nw], vec![[0.0f32; 3]; nw], vec![-1i32; nw]);
    for v in 0..w.pos.len() {
        let i = w.weld[v] as usize;
        pp[i] = w.pos[v];
        nn[i] = add(nn[i], w.nrm[v]);
        if v < w.limb.len() && w.limb[v] >= 0 {
            ll[i] = i32::from(w.limb[v]);
        }
    }
    let mut found: Vec<(f32, u32)> = vec![];
    for i in 0..nw {
        if i & 1023 == 0 {
            job.check()?;
        }
        let n = unit(nn[i]);
        grid.nearest(pp[i], 16, 0.35, &mut found);
        if found.is_empty() {
            grid.nearest(pp[i], 16, 1.5, &mut found);
        }
        let mut best: Vec<(f32, u32)> = vec![];
        for &(d2, bv) in &found {
            let mut cost = d2 + 0.0004 * (1.0 - dot(n, body.nrm[bv as usize]));
            let bl = i32::from(body.limb(bv as usize));
            if ll[i] >= 0 && ll[i] != bl {
                cost += if ll[i] == 0 || bl == 0 { 0.0025 } else { 0.25 };
            }
            best.push((cost, bv));
        }
        best.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        best.truncate(4);
        let mut sum: BTreeMap<u32, f32> = BTreeMap::new();
        for &(cost, bv) in &best {
            for k in 0..4 {
                let wt = body.weight[bv as usize][k];
                if wt > 0.0 {
                    *sum.entry(body.joint[bv as usize][k]).or_insert(0.0) += wt / (cost + 1e-5);
                }
            }
        }
        let total: f64 = sum.values().map(|x| f64::from(*x)).sum();
        if total > 0.0 {
            field[i] = sum.into_iter().map(|(j, x)| (j, (f64::from(x) / total) as f32)).collect();
        }
    }
    // smooth twice over the garment (a seam never gets a step), within one limb
    {
        let mut nb: Vec<Vec<u32>> = vec![vec![]; nw];
        for (a, b) in welded_edges(w) {
            let (la, lb) = (ll[a as usize], ll[b as usize]);
            if la == lb || la < 0 || lb < 0 {
                nb[a as usize].push(b);
                nb[b as usize].push(a);
            }
        }
        for _pass in 0..2 {
            let mut next = field.clone();
            for i in 0..nw {
                if nb[i].is_empty() {
                    continue;
                }
                let mut m: BTreeMap<u32, f32> = BTreeMap::new();
                for &(j, x) in &field[i] {
                    *m.entry(j).or_insert(0.0) += 0.5 * x;
                }
                for &q in &nb[i] {
                    for &(j, x) in &field[q as usize] {
                        *m.entry(j).or_insert(0.0) += 0.5 * x / nb[i].len() as f32;
                    }
                }
                next[i] = m.into_iter().collect();
            }
            field = next;
        }
    }
    for v in 0..w.pos.len() {
        let f = field[w.weld[v] as usize].clone();
        if f.is_empty() {
            s.joint[v] = [joaat("SKEL_Pelvis"), 0, 0, 0];
            s.weight[v] = [1.0, 0.0, 0.0, 0.0];
        } else {
            let (j, wt) = top4(f);
            s.joint[v] = j;
            s.weight[v] = wt;
        }
    }
    Ok(s)
}

// ------------------------------------------------------------------------------------------ lighter, when too many triangles

/// Merge points within a grid cell (same region, same welded side), drop the triangles that collapse.
pub fn lighten(w: &mut Work, skin: &mut Skin, most: usize, job: &Job) -> Res<()> {
    if w.triangles() <= most {
        return Ok(());
    }
    let b = Boxf::of(w.pos.iter());
    if !(b.most() > 1e-6) || !b.most().is_finite() {
        return fail("the garment is flat or empty");
    }
    let (mut lo, mut hi) = (b.most() / 2000.0, b.most() / 10.0);
    let mut best_map: Vec<u32> = vec![];
    let mut best_count = 0usize;
    for _ in 0..18 {
        job.check()?;
        let cell = (lo + hi) / 2.0;
        let mut key: HashMap<u64, u32> = HashMap::new();
        let mut map = vec![0u32; w.pos.len()];
        for v in 0..w.pos.len() {
            let mut k = u64::from(if w.region.is_empty() { 0 } else { w.region[v] }) + 1_469_598_103_934_665_603;
            for a in 0..3 {
                k = (k ^ ((w.pos[v][a] - b.lo[a]) / cell).floor() as i64 as u64).wrapping_mul(1_099_511_628_211);
            }
            let n = key.len() as u32;
            map[v] = *key.entry(k).or_insert(n);
        }
        let count = w.idx.chunks_exact(3).filter(|t| {
            let (a, c, d) = (map[t[0] as usize], map[t[1] as usize], map[t[2] as usize]);
            a != c && c != d && a != d
        }).count();
        if count <= most {
            best_map = map;
            best_count = count;
            hi = cell;
        } else {
            lo = cell;
        }
    }
    if best_map.is_empty() || best_count == 0 {
        return fail("the garment cannot be made light enough: choose fewer meshes");
    }
    let n = 1 + *best_map.iter().max().unwrap() as usize;
    let mut o = Work { any_uv: w.any_uv, skinned: false, ..Work::default() };
    o.pos = vec![[0.0; 3]; n];
    o.nrm = vec![[0.0; 3]; n];
    o.uv = vec![[0.0; 2]; n];
    o.part = vec![0; n];
    o.limb = vec![-1; n];
    o.region = vec![0; n];
    let mut count = vec![0u32; n];
    let mut wmap: Vec<BTreeMap<u32, f32>> = vec![BTreeMap::new(); n];
    for v in 0..w.pos.len() {
        let m = best_map[v] as usize;
        o.pos[m] = add(o.pos[m], w.pos[v]);
        o.nrm[m] = add(o.nrm[m], w.nrm[v]);
        if count[m] == 0 {
            o.uv[m] = if w.uv.is_empty() { [0.0; 2] } else { w.uv[v] };
            o.part[m] = w.part[v];
            o.limb[m] = if v < w.limb.len() { w.limb[v] } else { -1 };
            o.region[m] = if w.region.is_empty() { 0 } else { w.region[v] };
        }
        count[m] += 1;
        for k in 0..4 {
            if skin.weight[v][k] > 0.0 {
                *wmap[m].entry(skin.joint[v][k]).or_insert(0.0) += skin.weight[v][k];
            }
        }
    }
    let mut s2 = Skin { joint: vec![[0; 4]; n], weight: vec![[0.0; 4]; n] };
    for m in 0..n {
        if count[m] > 0 {
            o.pos[m] = mul(o.pos[m], 1.0 / count[m] as f32);
        }
        o.nrm[m] = unit(o.nrm[m]);
        let (j, wt) = top4(wmap[m].iter().map(|(a, b)| (*a, *b)).collect());
        s2.joint[m] = j;
        s2.weight[m] = wt;
    }
    let mut seen: BTreeSet<[u32; 3]> = BTreeSet::new();
    for (ti, t) in w.idx.chunks_exact(3).enumerate() {
        let (a, c, d) = (best_map[t[0] as usize], best_map[t[1] as usize], best_map[t[2] as usize]);
        if a == c || c == d || a == d {
            continue;
        }
        let mut key = [a, c, d];
        let at = (0..3).min_by_key(|i| key[*i]).unwrap();
        key.rotate_left(at);
        if !seen.insert(key) {
            continue;
        }
        o.idx.extend_from_slice(&[a, c, d]);
        o.tri_colour.push(w.tri_colour.get(ti).copied().unwrap_or([160, 160, 160]));
    }
    // drop the points no triangle uses
    let mut keep = vec![u32::MAX; n];
    let mut c = Work { any_uv: o.any_uv, ..Work::default() };
    let mut s3 = Skin::default();
    for &i in &o.idx {
        let iu = i as usize;
        if keep[iu] == u32::MAX {
            keep[iu] = c.pos.len() as u32;
            c.pos.push(o.pos[iu]);
            c.nrm.push(o.nrm[iu]);
            c.uv.push(o.uv[iu]);
            c.part.push(o.part[iu]);
            c.limb.push(o.limb[iu]);
            c.region.push(o.region[iu]);
            s3.joint.push(s2.joint[iu]);
            s3.weight.push(s2.weight[iu]);
        }
        c.idx.push(keep[iu]);
    }
    c.tri_colour = o.tri_colour;
    *w = c;
    *skin = s3;
    weld(w);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_names_are_read() {
        assert_eq!(joint("mixamorig:LeftForeArm"), Some((FOREARM, 1)));
        assert_eq!(joint("mixamorig:RightUpLeg"), Some((THIGH, 2)));
        assert_eq!(joint("J_Bip_L_UpperArm"), Some((ARM, 1)));
        assert_eq!(joint("Hips"), Some((HIPS, 0)));
        assert_eq!(joint("Head"), Some((HEAD, 0)));
        assert_eq!(joint("spine_02"), Some((SPINE, 0)));
        assert_eq!(joint("LeftHandThumb1"), None);
        assert_eq!(joint("L_Foot_end"), None);
        assert_eq!(joint("Armature"), None);
        assert_eq!(joint("Arm"), None); // a limb bone needs a side
    }

    #[test]
    fn identity_ways_leave_points_alone() {
        let b = mannequin(2);
        let w = ways(&b.joints, &b.joints).unwrap();
        let p = [0.05, -0.1, 0.2];
        for (_, way) in &w {
            let q = way.place(p);
            if way.trunk {
                assert!(len(sub(q, p)) < 1e-4);
            }
        }
        let arm = way_for(&w, (ARM, 1));
        let on = b.joint_at(ARM, 1);
        assert!(len(sub(arm.place(on), on)) < 1e-4);
    }

    #[test]
    fn adjust_scales_about_the_middle() {
        let mut pos = vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let mut nrm = vec![[0.0, 0.0, 1.0]; 2];
        adjust(&mut pos, &mut nrm, &Adjust { size: 2.0, ..Adjust::default() });
        assert_eq!(pos[1], [2.0, 0.0, 0.0]);
        adjust(&mut pos, &mut nrm, &Adjust { offset: [0.0, 0.0, 1.0], ..Adjust::default() });
        assert!((pos[0][2] - 1.0).abs() < 1e-6);
    }

    /// A tube-shaped "torso garment" too small for the body is placed, pushed out, weighted and lightened.
    fn sleeve_garment(body: &Body) -> Work {
        let mut w = Work { any_uv: false, ..Work::default() };
        let ring = 48;
        let rows = 30;
        for r in 0..rows {
            let z = -0.10 + 0.5 * r as f32 / (rows - 1) as f32;
            for k in 0..ring {
                let a = k as f32 / ring as f32 * std::f32::consts::TAU;
                w.pos.push([a.cos() * body.chest_hw * 0.9, a.sin() * 0.09, z]);
                w.nrm.push([a.cos(), a.sin(), 0.0]);
                w.part.push(0);
            }
        }
        for r in 0..rows - 1 {
            for k in 0..ring {
                let (a, c) = ((r * ring + k) as u32, (r * ring + (k + 1) % ring) as u32);
                w.idx.extend_from_slice(&[a, c, c + ring as u32, a, c + ring as u32, a + ring as u32]);
            }
        }
        w.tri_colour = vec![[100, 100, 100]; w.triangles()];
        weld(&mut w);
        w
    }

    #[test]
    fn push_out_weigh_and_lighten() {
        let body = mannequin(1);
        let grid = Grid::build(&body, 0.03).unwrap();
        let job = Job::default();
        let mut w = sleeve_garment(&body);
        limbs_by_place(&mut w, Kind::Top, &body);
        let before = w.pos.clone();
        let c = push_out(&mut w, &grid, Kind::Top, &job, 0.0035, 0.0055).unwrap();
        assert!(c.pushed > 0, "the tight tube should need pushing");
        assert!(w.pos != before);
        let mut skin = weigh(&w, &body, &grid, Kind::Top, &job).unwrap();
        for v in 0..w.pos.len() {
            let s: f32 = skin.weight[v].iter().sum();
            assert!((s - 1.0).abs() < 1e-3, "weights sum {s}");
        }
        let nt = w.triangles();
        lighten(&mut w, &mut skin, nt / 2, &job).unwrap();
        assert!(w.triangles() <= nt / 2 && w.triangles() > 0);
        assert_eq!(skin.joint.len(), w.pos.len());
        assert!(w.idx.iter().all(|i| (*i as usize) < w.pos.len()));
    }

    #[test]
    fn rigid_kinds_follow_the_head_only() {
        let body = mannequin(2);
        let grid = Grid::build(&body, 0.03).unwrap();
        let mut w = Work { pos: vec![[0.0, 0.0, 0.7]], nrm: vec![[0.0, 0.0, 1.0]], part: vec![0], ..Work::default() };
        weld(&mut w);
        let s = weigh(&w, &body, &grid, Kind::Hat, &Job::default()).unwrap();
        assert_eq!(s.weight[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(s.joint[0][0], head_joint(&body));
    }

    #[test]
    fn by_box_sizes_a_hat_in_centimetres_and_mirrors_one_shoe() {
        let body = mannequin(1);
        // a hat 20 "units" wide in centimetres
        let mut w = Work {
            pos: vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [0.0, 10.0, 12.0]],
            nrm: vec![[0.0, 0.0, 1.0]; 3],
            idx: vec![0, 1, 2],
            part: vec![0; 3],
            ..Work::default()
        };
        let r = by_box(&mut w, Kind::Hat, &body).unwrap();
        assert!(r.notes[0].contains("centimetres") || r.notes[0].contains("resized"), "{:?}", r.notes);
        let b = Boxf::of(w.pos.iter());
        assert!((b.lo[2] - (body.top - 0.12)).abs() < 1e-4);
        // one shoe
        let mut s = Work {
            pos: vec![[0.0, -0.1, 0.0], [0.08, -0.1, 0.0], [0.04, 0.1, 0.05]],
            nrm: vec![[0.0, 0.0, 1.0]; 3],
            idx: vec![0, 1, 2],
            part: vec![0; 3],
            ..Work::default()
        };
        let r = by_box(&mut s, Kind::Shoes, &body).unwrap();
        assert_eq!(s.pos.len(), 6, "{:?}", r.notes);
        assert_eq!(s.triangles(), 2);
    }

    #[test]
    fn flat_garment_is_refused() {
        let body = mannequin(1);
        let mut w = Work { pos: vec![[0.0; 3]; 3], nrm: vec![[0.0, 0.0, 1.0]; 3], part: vec![0; 3], idx: vec![0, 1, 2], ..Work::default() };
        assert!(by_box(&mut w, Kind::Top, &body).is_err());
    }
}
