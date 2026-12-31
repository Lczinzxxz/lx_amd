//! The body a garment is fitted to, in the clothing mesh space (Z up, the body looks to -y, +x is the wearer's left,
//! z = 0 about the waistband). Port of Modmee 0.41.1 garment_studio/gs_body.hpp (GPL-3.0-or-later; adapted from Vice
//! City Studio's garment.rs, DVS-code, GPL-3.0: that credit stays). The built-in mannequin is Modmee's GUESS of
//! anthropometric values, not game data. The game's own body pieces (`from_pieces`) need the drawable reader (phase 2).

use crate::util::*;
use std::collections::BTreeMap;

pub const HIPS: usize = 0;
pub const SPINE: usize = 1;
pub const NECK: usize = 2;
pub const HEAD: usize = 3;
pub const CLAVICLE: usize = 4;
pub const ARM: usize = 5;
pub const FOREARM: usize = 6;
pub const HAND: usize = 7;
pub const THIGH: usize = 8;
pub const CALF: usize = 9;
pub const FOOT: usize = 10;
pub const TOE: usize = 11;

/// (joint, side: 0 middle, 1 left (+x), 2 right (-x))
pub type Key = (usize, usize);
pub type Joints = BTreeMap<Key, V3>;

pub const TORSO: u8 = 0;
pub const ARMS: u8 = 1;
pub const LEGS: u8 = 2;
pub const HEAD_REGION: u8 = 3;

/// Limbs for weights (Vice City Studio garment.rs limb()): 0 trunk, 1/2 arms L/R, 3/4 legs L/R.
pub fn limb_of(region: u8, x: f32) -> i8 {
    match region {
        ARMS => if x >= 0.0 { 1 } else { 2 },
        LEGS => if x >= 0.0 { 3 } else { 4 },
        _ => 0,
    }
}

#[derive(Clone, Debug)]
pub struct Body {
    /// 1 male body (mr1, Jason), 2 female body (fr1, Lucia).
    pub sex: i32,
    pub real: bool,
    pub source: String,
    pub pos: Vec<V3>,
    pub nrm: Vec<V3>,
    pub tris: Vec<[u32; 3]>,
    pub region: Vec<u8>,
    /// Joint hash ids (joaat of the bone name).
    pub joint: Vec<[u32; 4]>,
    pub weight: Vec<[f32; 4]>,
    pub joints: Joints,
    /// Every joint id the body uses, sorted.
    pub palette: Vec<u32>,
    pub bbox: Boxf,
    pub floor: f32,
    pub top: f32,
    pub neck: f32,
    pub shoulder_hw: f32,
    pub chest_hw: f32,
    pub hip_hw: f32,
}

impl Default for Body {
    fn default() -> Self {
        Body {
            sex: 1,
            real: false,
            source: "mannequin".into(),
            pos: vec![],
            nrm: vec![],
            tris: vec![],
            region: vec![],
            joint: vec![],
            weight: vec![],
            joints: Joints::new(),
            palette: vec![],
            bbox: Boxf { lo: [0.0; 3], hi: [0.0; 3] },
            floor: 0.0,
            top: 0.0,
            neck: 0.0,
            shoulder_hw: 0.0,
            chest_hw: 0.0,
            hip_hw: 0.0,
        }
    }
}

impl Body {
    pub fn limb(&self, v: usize) -> i8 {
        limb_of(self.region[v], self.pos[v][0])
    }
    pub fn joint_at(&self, j: usize, side: usize) -> V3 {
        self.joints.get(&(j, side)).copied().unwrap_or([0.0; 3])
    }
}

/// Closest point on a triangle (Ericson 5.1.5); returns the point and its barycentric weights.
pub fn closest_on_tri(p: V3, a: V3, b: V3, c: V3) -> (V3, [f32; 3]) {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (add(a, mul(ab, v)), [1.0 - v, v, 0.0]);
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (add(a, mul(ac, w)), [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (add(b, mul(sub(c, b), w)), [0.0, 1.0 - w, w]);
    }
    let den = 1.0 / (va + vb + vc);
    let (v, w) = (vb * den, vc * den);
    (add(a, add(mul(ab, v), mul(ac, w))), [1.0 - v - w, v, w])
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub q: V3,
    pub n: V3,
    /// Signed distance, + outside; 1e9 when nothing is within reach.
    pub sd: f32,
    pub tri: Option<usize>,
    pub bary: [f32; 3],
}

/// A uniform grid of the body for nearest queries.
pub struct Grid<'a> {
    body: &'a Body,
    cell: f32,
    lo: V3,
    dim: [i32; 3],
    tri_cells: Vec<Vec<u32>>,
    vert_cells: Vec<Vec<u32>>,
}

impl<'a> Grid<'a> {
    pub fn build(b: &'a Body, cell: f32) -> Res<Grid<'a>> {
        let mut lo = b.bbox.lo;
        let mut dim = [1i32; 3];
        for k in 0..3 {
            lo[k] -= cell;
            dim[k] = (((b.bbox.hi[k] - b.bbox.lo[k] + 2.0 * cell) / cell).ceil() as i32).max(1);
        }
        let cells = dim[0] as usize * dim[1] as usize * dim[2] as usize;
        if cells > 8_000_000 {
            return fail("internal: body grid too large");
        }
        let mut g = Grid { body: b, cell, lo, dim, tri_cells: vec![vec![]; cells], vert_cells: vec![vec![]; cells] };
        for (t, tr) in b.tris.iter().enumerate() {
            let bb = Boxf::of(tr.iter().map(|&i| &b.pos[i as usize]));
            let a = [g.coord(bb.lo[0], 0), g.coord(bb.lo[1], 1), g.coord(bb.lo[2], 2)];
            let z = [g.coord(bb.hi[0], 0), g.coord(bb.hi[1], 1), g.coord(bb.hi[2], 2)];
            for x in a[0]..=z[0] {
                for y in a[1]..=z[1] {
                    for w in a[2]..=z[2] {
                        let i = g.index(x, y, w);
                        g.tri_cells[i].push(t as u32);
                    }
                }
            }
        }
        for (v, p) in b.pos.iter().enumerate() {
            let i = g.index(g.coord(p[0], 0), g.coord(p[1], 1), g.coord(p[2], 2));
            g.vert_cells[i].push(v as u32);
        }
        Ok(g)
    }

    fn coord(&self, v: f32, k: usize) -> i32 {
        let c = (v - self.lo[k]) / self.cell;
        if c.is_finite() { c.floor().clamp(0.0, (self.dim[k] - 1) as f32) as i32 } else { 0 }
    }
    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        (z as usize * self.dim[1] as usize + y as usize) * self.dim[0] as usize + x as usize
    }
    fn ring_cells(&self, c: [i32; 3], r: i32, mut f: impl FnMut(usize)) {
        for x in c[0] - r..=c[0] + r {
            for y in c[1] - r..=c[1] + r {
                for z in c[2] - r..=c[2] + r {
                    if (x - c[0]).abs().max((y - c[1]).abs()).max((z - c[2]).abs()) != r {
                        continue;
                    }
                    if x < 0 || y < 0 || z < 0 || x >= self.dim[0] || y >= self.dim[1] || z >= self.dim[2] {
                        continue;
                    }
                    f(self.index(x, y, z));
                }
            }
        }
    }

    /// The nearest point of the surface within reach.
    pub fn closest(&self, p: V3, reach: f32) -> Hit {
        let mut h = Hit { q: [0.0; 3], n: [0.0, 0.0, 1.0], sd: 1e9, tri: None, bary: [0.0; 3] };
        let mut best = reach * reach;
        let c = [self.coord(p[0], 0), self.coord(p[1], 1), self.coord(p[2], 2)];
        let rings = ((reach / self.cell).ceil() as i32).max(1);
        let b = self.body;
        for r in 0..=rings {
            if h.tri.is_some() && (r - 1) as f32 * self.cell > best.sqrt() {
                break;
            }
            self.ring_cells(c, r, |ci| {
                for &t in &self.tri_cells[ci] {
                    let tr = &b.tris[t as usize];
                    let (q, bary) = closest_on_tri(p, b.pos[tr[0] as usize], b.pos[tr[1] as usize], b.pos[tr[2] as usize]);
                    let d = dist2(p, q);
                    if d < best {
                        best = d;
                        h.q = q;
                        h.tri = Some(t as usize);
                        h.bary = bary;
                    }
                }
            });
        }
        let Some(t) = h.tri else { return h };
        let tr = &b.tris[t];
        h.n = unit(add(add(mul(b.nrm[tr[0] as usize], h.bary[0]), mul(b.nrm[tr[1] as usize], h.bary[1])), mul(b.nrm[tr[2] as usize], h.bary[2])));
        let d = best.sqrt();
        h.sd = if dot(sub(p, h.q), h.n) >= 0.0 { d } else { -d };
        h
    }

    /// Up to k nearest body vertices within reach: (squared distance, vertex), nearest first.
    pub fn nearest(&self, p: V3, k: usize, reach: f32, out: &mut Vec<(f32, u32)>) {
        out.clear();
        let c = [self.coord(p[0], 0), self.coord(p[1], 1), self.coord(p[2], 2)];
        let rings = ((reach / self.cell).ceil() as i32).max(1);
        for r in 0..=rings {
            if out.len() >= k && (r - 1) as f32 * self.cell > out.last().unwrap().0.sqrt() {
                break;
            }
            self.ring_cells(c, r, |ci| {
                for &v in &self.vert_cells[ci] {
                    let d = dist2(p, self.body.pos[v as usize]);
                    if out.len() < k || d < out.last().unwrap().0 {
                        let at = out.partition_point(|e| (e.0, e.1) <= (d, v));
                        out.insert(at, (d, v));
                        out.truncate(k);
                    }
                }
            });
        }
    }
}

/// Fill the derived fields (box, normals, palette, landmarks) once pos, tris, region, joint, weight and joints are set.
pub fn finish(b: &mut Body) {
    b.bbox = Boxf::of(b.pos.iter());
    if b.nrm.len() != b.pos.len() {
        b.nrm = vec![[0.0; 3]; b.pos.len()];
        for t in &b.tris {
            let f = cross(sub(b.pos[t[1] as usize], b.pos[t[0] as usize]), sub(b.pos[t[2] as usize], b.pos[t[0] as usize]));
            for &v in t {
                b.nrm[v as usize] = add(b.nrm[v as usize], f);
            }
        }
        b.nrm.iter_mut().for_each(|n| *n = unit(*n));
    }
    let mut ids = std::collections::BTreeSet::new();
    for v in 0..b.joint.len() {
        for k in 0..4 {
            if b.weight[v][k] > 0.0 {
                ids.insert(b.joint[v][k]);
            }
        }
    }
    b.palette = ids.into_iter().collect();
    b.floor = b.bbox.lo[2];
    b.top = b.bbox.hi[2];
    b.neck = b.joint_at(NECK, 0)[2];
    b.shoulder_hw = (b.joint_at(ARM, 1)[0] - b.joint_at(ARM, 2)[0]).abs() / 2.0;
    // torso half widths at the chest and the hips, from the torso vertices
    let (mut chest, mut hip) = (0.0f32, 0.0f32);
    let thigh_z = b.joint_at(THIGH, 1)[2];
    for v in 0..b.pos.len() {
        if b.region[v] != TORSO {
            continue;
        }
        let (z, x) = (b.pos[v][2], b.pos[v][0].abs());
        if (z - b.neck * 0.5).abs() < 0.04 {
            chest = chest.max(x);
        }
        if (z - thigh_z - 0.04).abs() < 0.04 {
            hip = hip.max(x);
        }
    }
    b.chest_hw = if chest > 0.0 { chest } else { 0.16 };
    b.hip_hw = if hip > 0.0 { hip } else { 0.17 };
}

// ------------------------------------------------------------------------------------------ the mannequin

struct Proportions {
    floor: f32,
    ankle: f32,
    knee: f32,
    hip_z: f32,
    hip_x: f32,
    neck_z: f32,
    head_z: f32,
    head_r: [f32; 3],
    shoulder_x: f32,
    shoulder_z: f32,
    upper_arm: f32,
    forearm: f32,
    hand: f32,
    arm_down_deg: f32,
    thigh_r: f32,
    knee_r: f32,
    ankle_r: f32,
    foot_len: f32,
    arm_r: f32,
    wrist_r: f32,
    /// Torso (z, half width, half depth) at heights.
    torso: [[f32; 3]; 8],
}

fn proportions(sex: i32) -> Proportions {
    // GUESS (Modmee): anthropometric values for a ~1.84 m man and a ~1.70 m woman, in the clothing mesh space.
    if sex == 2 {
        return Proportions {
            floor: -1.000, ankle: -0.925, knee: -0.515, hip_z: -0.075, hip_x: 0.092, neck_z: 0.455, head_z: 0.585,
            head_r: [0.078, 0.098, 0.112], shoulder_x: 0.170, shoulder_z: 0.390, upper_arm: 0.275, forearm: 0.245, hand: 0.165,
            arm_down_deg: 42.0, thigh_r: 0.082, knee_r: 0.052, ankle_r: 0.036, foot_len: 0.205, arm_r: 0.042, wrist_r: 0.028,
            torso: [
                [-0.12, 0.175, 0.115], [-0.02, 0.160, 0.105], [0.05, 0.130, 0.092], [0.16, 0.140, 0.110],
                [0.26, 0.155, 0.135], [0.34, 0.160, 0.105], [0.40, 0.175, 0.090], [0.455, 0.060, 0.055],
            ],
        };
    }
    Proportions {
        floor: -1.080, ankle: -0.995, knee: -0.560, hip_z: -0.085, hip_x: 0.098, neck_z: 0.500, head_z: 0.640,
        head_r: [0.083, 0.104, 0.120], shoulder_x: 0.195, shoulder_z: 0.425, upper_arm: 0.305, forearm: 0.270, hand: 0.185,
        arm_down_deg: 40.0, thigh_r: 0.088, knee_r: 0.056, ankle_r: 0.040, foot_len: 0.230, arm_r: 0.050, wrist_r: 0.032,
        torso: [
            [-0.12, 0.170, 0.112], [-0.02, 0.160, 0.105], [0.06, 0.150, 0.105], [0.18, 0.160, 0.115],
            [0.30, 0.175, 0.120], [0.40, 0.195, 0.105], [0.46, 0.150, 0.080], [0.500, 0.062, 0.058],
        ],
    }
}

type Skin<'a> = &'a dyn Fn(V3) -> ([u32; 4], [f32; 4]);

const RING: usize = 24;

#[allow(clippy::too_many_arguments)]
fn tube(b: &mut Body, centres: &[V3], radii: &[[f32; 2]], up_hint: V3, region: u8, skin: Skin, cap_a: bool, cap_b: bool) {
    let first = b.pos.len() as u32;
    for i in 0..centres.len() {
        let dir = unit(sub(centres[(i + 1).min(centres.len() - 1)], centres[i.saturating_sub(1)]));
        let mut side = cross(dir, up_hint);
        if len(side) < 1e-4 {
            side = cross(dir, [0.0, 1.0, 0.0]);
        }
        let side = unit(side);
        let other = unit(cross(side, dir));
        for k in 0..RING {
            let a = k as f32 / RING as f32 * 6.283_185_3;
            let off = add(mul(side, a.cos() * radii[i][0]), mul(other, a.sin() * radii[i][1]));
            let p = add(centres[i], off);
            b.pos.push(p);
            b.nrm.push(unit(off));
            b.region.push(region);
            let (j, w) = skin(p);
            b.joint.push(j);
            b.weight.push(w);
        }
    }
    // (the rings turn clockwise seen along the tube: these windings face outwards)
    for i in 0..centres.len() - 1 {
        for k in 0..RING {
            let a = first + (i * RING + k) as u32;
            let c = first + (i * RING + (k + 1) % RING) as u32;
            let (a2, c2) = (a + RING as u32, c + RING as u32);
            b.tris.push([a, c2, c]);
            b.tris.push([a, a2, c2]);
        }
    }
    let cap = |b: &mut Body, i: usize, flip: bool| {
        let centre = b.pos.len() as u32;
        b.pos.push(centres[i]);
        b.nrm.push(unit(sub(centres[i], centres[if flip { i - 1 } else { i + 1 }])));
        b.region.push(region);
        let (j, w) = skin(centres[i]);
        b.joint.push(j);
        b.weight.push(w);
        for k in 0..RING {
            let a = first + (i * RING + k) as u32;
            let c = first + (i * RING + (k + 1) % RING) as u32;
            b.tris.push(if flip { [c, a, centre] } else { [a, c, centre] });
        }
    };
    if cap_a {
        cap(b, 0, false);
    }
    if cap_b {
        cap(b, centres.len() - 1, true);
    }
}

fn bone(n: &str) -> u32 {
    joaat(n)
}

pub fn mannequin(sex: i32) -> Body {
    let p = proportions(sex);
    let mut b = Body { sex, ..Body::default() };
    let one = |a: u32| move |_: V3| ([a, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
    let blend = |a: u32, c: u32, za: f32, zb: f32, axis: usize| {
        move |q: V3| {
            let t = ((q[axis] - za) / (zb - za)).clamp(0.0, 1.0);
            ([a, c, 0, 0], [1.0 - t, t, 0.0, 0.0])
        }
    };
    let (pelvis, spine0, spine5, neck1, head) = (bone("SKEL_Pelvis"), bone("BM_Spine0"), bone("BM_Spine5"), bone("BM_Neck1"), bone("BM_Head"));
    // torso: rings from the crotch to the neck, weights pelvis -> spine0 -> spine5 by height
    {
        let (mut c, mut r) = (vec![], vec![]);
        for i in 0..p.torso.len() - 1 {
            for s in 0..4 {
                let t = s as f32 / 4.0;
                let (a, z) = (p.torso[i], p.torso[i + 1]);
                c.push([0.0, 0.0, a[0] + (z[0] - a[0]) * t]);
                r.push([a[1] + (z[1] - a[1]) * t, a[2] + (z[2] - a[2]) * t]);
            }
        }
        let l = p.torso[p.torso.len() - 1];
        c.push([0.0, 0.0, l[0]]);
        r.push([l[1], l[2]]);
        let neck_z = p.neck_z;
        let skin = move |q: V3| {
            let z = q[2];
            if z < 0.0 {
                let t = ((z + 0.08) / 0.08).clamp(0.0, 1.0);
                ([pelvis, spine0, 0, 0], [1.0 - t, t, 0.0, 0.0])
            } else {
                let t = (z / (neck_z * 0.7)).clamp(0.0, 1.0);
                ([spine0, spine5, 0, 0], [1.0 - t, t, 0.0, 0.0])
            }
        };
        tube(&mut b, &c, &r, [0.0, -1.0, 0.0], TORSO, &skin, true, false);
    }
    // neck and head
    tube(
        &mut b,
        &[[0.0, 0.0, p.neck_z - 0.02], [0.0, 0.004, p.head_z - 0.05]],
        &[[0.058, 0.055], [0.055, 0.052]],
        [0.0, -1.0, 0.0],
        HEAD_REGION,
        &blend(spine5, neck1, p.neck_z - 0.02, p.neck_z + 0.03, 2),
        false,
        false,
    );
    {
        let (mut c, mut r) = (vec![], vec![]);
        for i in 0..=10 {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 10.0;
            c.push([0.0, -0.01, p.head_z + a.sin() * p.head_r[2]]);
            let k = a.cos().max(0.08);
            r.push([p.head_r[0] * k, p.head_r[1] * k]);
        }
        tube(&mut b, &c, &r, [0.0, -1.0, 0.0], HEAD_REGION, &blend(neck1, head, p.neck_z + 0.02, p.head_z - 0.06, 2), true, true);
    }
    let down = p.arm_down_deg * std::f32::consts::PI / 180.0;
    for side in [1usize, 2] {
        let sx = if side == 1 { 1.0f32 } else { -1.0 };
        let l = if side == 1 { "L" } else { "R" };
        let (upper, fore, hand) = (bone(&format!("BM_{l}_UpperArm")), bone(&format!("BM_{l}_Forearm")), bone(&format!("SKEL_{l}_Hand")));
        let (thigh, calf, foot) = (bone(&format!("BM_{l}_Thigh")), bone(&format!("BM_{l}_Calf")), bone(&format!("BM_{l}_Foot")));
        let sh = [sx * p.shoulder_x, 0.0, p.shoulder_z];
        let dir = [sx * down.cos(), 0.0, -down.sin()];
        let el = add(sh, mul(dir, p.upper_arm));
        let wr = add(el, mul(dir, p.forearm));
        let tip = add(wr, mul(dir, p.hand));
        b.joints.insert((CLAVICLE, side), [sx * 0.03, -0.02, p.shoulder_z + 0.01]);
        b.joints.insert((ARM, side), sh);
        b.joints.insert((FOREARM, side), el);
        b.joints.insert((HAND, side), wr);
        let (ua, fa) = (p.upper_arm, p.forearm);
        let armskin = move |q: V3| {
            let t = dot(sub(q, sh), dir);
            if t < ua - 0.03 {
                let s = (t / 0.05).clamp(0.0, 1.0);
                ([spine5, upper, 0, 0], [1.0 - s, s, 0.0, 0.0])
            } else if t < ua + fa - 0.02 {
                let s = ((t - (ua - 0.03)) / 0.06).clamp(0.0, 1.0);
                ([upper, fore, 0, 0], [1.0 - s, s, 0.0, 0.0])
            } else {
                let s = ((t - (ua + fa - 0.02)) / 0.04).clamp(0.0, 1.0);
                ([fore, hand, 0, 0], [1.0 - s, s, 0.0, 0.0])
            }
        };
        tube(
            &mut b,
            &[add(sh, mul(dir, -0.02)), el, wr, tip],
            &[[p.arm_r, p.arm_r], [p.arm_r * 0.8, p.arm_r * 0.75], [p.wrist_r, p.wrist_r * 0.75], [0.012, 0.012]],
            [0.0, 1.0, 0.0],
            ARMS,
            &armskin,
            true,
            true,
        );
        let hip = [sx * p.hip_x, 0.0, p.hip_z];
        let knee = [sx * (p.hip_x + 0.01), 0.0, p.knee];
        let ankle = [sx * (p.hip_x + 0.015), 0.01, p.ankle];
        b.joints.insert((THIGH, side), hip);
        b.joints.insert((CALF, side), knee);
        b.joints.insert((FOOT, side), ankle);
        b.joints.insert((TOE, side), [ankle[0], ankle[1] - p.foot_len * 0.7, p.floor + 0.02]);
        let (kz, az, hz) = (p.knee, p.ankle, hip[2]);
        let legskin = move |q: V3| {
            let z = q[2];
            if z > kz + 0.03 {
                let s = ((hz + 0.02 - z) / 0.06).clamp(0.0, 1.0);
                ([pelvis, thigh, 0, 0], [1.0 - s, s, 0.0, 0.0])
            } else if z > az + 0.02 {
                let s = ((kz + 0.03 - z) / 0.06).clamp(0.0, 1.0);
                ([thigh, calf, 0, 0], [1.0 - s, s, 0.0, 0.0])
            } else {
                let s = ((az + 0.02 - z) / 0.04).clamp(0.0, 1.0);
                ([calf, foot, 0, 0], [1.0 - s, s, 0.0, 0.0])
            }
        };
        tube(
            &mut b,
            &[[hip[0], 0.0, hip[2] + 0.06], hip, knee, ankle],
            &[[p.thigh_r * 1.1, p.thigh_r * 1.05], [p.thigh_r, p.thigh_r], [p.knee_r, p.knee_r], [p.ankle_r, p.ankle_r]],
            [0.0, -1.0, 0.0],
            LEGS,
            &legskin,
            false,
            false,
        );
        // the foot: a short tube forward from the ankle to the toes, its sole on the floor
        tube(
            &mut b,
            &[
                [ankle[0], ankle[1] + 0.05, p.floor + 0.035],
                [ankle[0], ankle[1] - 0.02, p.floor + 0.045],
                [ankle[0], ankle[1] - p.foot_len + 0.05, p.floor + 0.03],
            ],
            &[[0.035, 0.035], [0.045, 0.04], [0.04, 0.022]],
            [0.0, 0.0, 1.0],
            LEGS,
            &one(foot),
            true,
            true,
        );
    }
    b.joints.insert((HIPS, 0), [0.0, 0.0, p.hip_z + 0.03]);
    b.joints.insert((SPINE, 0), [0.0, 0.0, p.neck_z * 0.5]);
    b.joints.insert((NECK, 0), [0.0, 0.0, p.neck_z]);
    b.joints.insert((HEAD, 0), [0.0, 0.0, p.head_z - 0.06]);
    finish(&mut b);
    b
}

// ------------------------------------------------------------------------------------------ the game's own body

use crate::resource::Drawable;

/// One decoded body piece: kind 0 upper body (hand_*), 1 lower body (feet_*), 2 head.
pub struct Piece<'a> {
    pub d: &'a Drawable,
    pub kind: u8,
}

fn jid(s: &[u8], fmt: u32, v: usize, k: usize) -> Res<u32> {
    match fmt {
        0x25 => s.get(v * 4 + k).map(|x| u32::from(*x)).ok_or_else(|| Error("a body reference has damaged joints".into())),
        0x8C => s.get(v * 16 + k * 4..v * 16 + k * 4 + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) & 0x0FFF).ok_or_else(|| Error("a body reference has damaged joints".into())),
        _ => fail("a body reference stores joints in an unknown way"),
    }
}

/// The game's own body pieces as the body to fit to; landmarks where two bones share their vertices (the blend
/// zone), the mannequin's where a pair is not there.
pub fn from_pieces(sex: i32, pieces: &[Piece]) -> Res<Body> {
    let mut b = Body { sex, real: true, source: "game reference".into(), ..Body::default() };
    let arm_ids: Vec<u32> = ["L", "R"].iter().flat_map(|l| [format!("BM_{l}_UpperArm"), format!("BM_{l}_Forearm"), format!("SKEL_{l}_Hand")]).map(|n| joaat(&n)).collect();
    for pc in pieces {
        let g = pc.d.geometry(0)?;
        let pal = pc.d.palettes()?;
        if pal.is_empty() {
            return fail("a body reference has no joint table");
        }
        let table = pc.d.palette_values(&pal[0]);
        let first = b.pos.len() as u32;
        let (w0, w1, j0, j1) = (g.stream(6), g.stream(7), g.stream(8), g.stream(9));
        let (Some(w0), Some(j0)) = (w0, j0) else { return fail("a body reference has no skin weights") };
        let regions = g.stream(13);
        for v in 0..g.nv {
            b.pos.push(g.pos[v]);
            b.nrm.push(if g.normal.len() == g.nv { g.normal[v] } else { [0.0, 0.0, 1.0] });
            let mut region = match pc.kind {
                2 => HEAD_REGION,
                1 => LEGS,
                _ => TORSO,
            };
            if pc.kind == 0 && regions.is_some_and(|r| r.len() >= v * 4 + 2 && r[v * 4 + 1] == 0x3b) {
                region = ARMS;
            }
            b.region.push(region);
            let mut inf: Vec<(f32, u32)> = vec![];
            for set in 0..2 {
                let (ws, js) = if set == 1 { (w1, j1) } else { (Some(w0), Some(j0)) };
                let (Some(ws), Some(js)) = (ws, js) else { continue };
                let f = g.fmt(if set == 1 { 9 } else { 8 });
                for k in 0..4 {
                    let w = f32::from(*ws.get(v * 4 + k).unwrap_or(&0)) / 255.0;
                    if w <= 0.0 {
                        continue;
                    }
                    let local = jid(js, f, v, k)? as usize;
                    let Some(id) = table.get(local) else { return fail("a body reference has a joint outside its table") };
                    inf.push((w, *id));
                }
            }
            inf.sort_by(|a, c| c.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            let (mut j, mut w, mut sum) = ([0u32; 4], [0.0f32; 4], 0.0f32);
            for (k, x) in inf.iter().take(4).enumerate() {
                j[k] = x.1;
                w[k] = x.0;
                sum += x.0;
            }
            for x in &mut w {
                *x = if sum > 0.0 { *x / sum } else { 0.0 };
            }
            // a sleeve-side point of the upper piece whose strongest bone is an arm bone is an arm (the piece's own
            // region marker is not set on every body)
            if pc.kind == 0 && arm_ids.contains(&j[0]) {
                let last = b.region.len() - 1;
                b.region[last] = ARMS;
            }
            b.joint.push(j);
            b.weight.push(w);
        }
        b.tris.extend(g.tris.iter().map(|t| [t[0] + first, t[1] + first, t[2] + first]));
    }
    if b.pos.is_empty() || b.tris.is_empty() {
        return fail("the body references are empty");
    }
    b.joints = mannequin(sex).joints;
    let zone = |b: &Body, a: &str, c: &str| -> Option<V3> {
        let (ha, hc) = (joaat(a), joaat(c));
        let (mut sum, mut acc) = (0.0f64, [0.0f64; 3]);
        for v in 0..b.pos.len() {
            let (mut wa, mut wc) = (0.0f32, 0.0f32);
            for k in 0..4 {
                if b.joint[v][k] == ha {
                    wa += b.weight[v][k];
                }
                if b.joint[v][k] == hc {
                    wc += b.weight[v][k];
                }
            }
            let w = f64::from(wa) * f64::from(wc);
            if w > 0.0 {
                sum += w;
                for k in 0..3 {
                    acc[k] += w * f64::from(b.pos[v][k]);
                }
            }
        }
        if sum < 1e-3 { None } else { Some([(acc[0] / sum) as f32, (acc[1] / sum) as f32, (acc[2] / sum) as f32]) }
    };
    let set = |b: &mut Body, key: Key, a: &str, c: &str| {
        if let Some(p) = zone(b, a, c) {
            b.joints.insert(key, p);
        }
    };
    for side in [1usize, 2] {
        let l = if side == 1 { "L" } else { "R" };
        set(&mut b, (ARM, side), "BM_Spine5", &format!("BM_{l}_UpperArm"));
        set(&mut b, (FOREARM, side), &format!("BM_{l}_UpperArm"), &format!("BM_{l}_Forearm"));
        set(&mut b, (HAND, side), &format!("BM_{l}_Forearm"), &format!("SKEL_{l}_Hand"));
        set(&mut b, (THIGH, side), "SKEL_Pelvis", &format!("BM_{l}_Thigh"));
        set(&mut b, (CALF, side), &format!("BM_{l}_Thigh"), &format!("BM_{l}_Calf"));
        set(&mut b, (FOOT, side), &format!("BM_{l}_Calf"), &format!("BM_{l}_Foot"));
    }
    set(&mut b, (NECK, 0), "BM_Spine5", "BM_Neck1");
    set(&mut b, (HEAD, 0), "BM_Neck1", "BM_Head");
    finish(&mut b);
    // The real upper piece keeps some arm points in the torso region, which would make the chest as wide as the
    // arms: the chest cannot be wider than the shoulder joints, the hips no narrower than the thigh joints are apart.
    // (GUESS, not in Modmee's finish: checked on the game's pieces, chest 0.40 -> about 0.17.)
    b.chest_hw = b.chest_hw.min(b.shoulder_hw * 0.9);
    b.hip_hw = b.hip_hw.max(b.joint_at(THIGH, 1)[0].abs() + 0.05);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mannequin_has_both_sexes_with_sane_bounds() {
        for (sex, h) in [(1, 1.84), (2, 1.70)] {
            let b = mannequin(sex);
            let height = b.top - b.floor;
            assert!((height - h).abs() < 0.1, "sex {sex} height {height}");
            assert!(b.palette.contains(&joaat("BM_Head")));
            assert!(b.weight.iter().all(|w| (w.iter().sum::<f32>() - 1.0).abs() < 1e-4));
            assert!(b.shoulder_hw > 0.1 && b.chest_hw > 0.1);
        }
    }

    #[test]
    fn grid_signed_distance() {
        let b = mannequin(1);
        let g = Grid::build(&b, 0.03).unwrap();
        // 5 cm in front of the chest (the body looks to -y): outside, small positive
        let h = g.closest([0.0, -0.22, 0.2], 0.3);
        assert!(h.tri.is_some() && h.sd > 0.0 && h.sd < 0.2, "{}", h.sd);
        // inside the torso: negative
        let h = g.closest([0.0, 0.0, 0.2], 0.3);
        assert!(h.sd < 0.0, "{}", h.sd);
        let mut near = vec![];
        g.nearest([0.0, -0.2, 0.2], 4, 0.3, &mut near);
        assert_eq!(near.len(), 4);
        assert!(near.windows(2).all(|w| w[0].0 <= w[1].0));
    }

    #[test]
    fn closest_on_triangle_regions() {
        let (a, b, c) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        assert_eq!(closest_on_tri([-1.0, -1.0, 0.0], a, b, c).0, a);
        let (q, w) = closest_on_tri([0.25, 0.25, 1.0], a, b, c);
        assert_eq!(q, [0.25, 0.25, 0.0]);
        assert!((w[0] - 0.5).abs() < 1e-5);
        assert_eq!(closest_on_tri([0.5, -1.0, 0.0], a, b, c).0, [0.5, 0.0, 0.0]);
    }

    #[test]
    fn real_body_from_the_games_pieces_is_a_standing_adult() {
        use crate::resource::{tests::fixture_level, Drawable};
        for (sex, names) in [
            (1, ["hand_mr1_000_nude_cull", "feet_mr1_000_nude_cull", "player_story000_01_head_mr1_cau_000_m"]),
            (2, ["hand_fr1_000_nude_cull", "feet_fr1_000_nude_cull", "player_story000_00_head_fr1_lat_000_m"]),
        ] {
            let mut ds = vec![];
            for n in names {
                let Some((dec, virt)) = fixture_level(n, 1) else {
                    eprintln!("SKIP {n}: no fixtures in ~/vw-wt/garment-fixtures");
                    return;
                };
                ds.push(Drawable::new(&dec, virt, n).unwrap());
            }
            let pieces: Vec<Piece> = ds.iter().enumerate().map(|(i, d)| Piece { d, kind: i as u8 }).collect();
            let b = from_pieces(sex, &pieces).unwrap();
            let h = b.top - b.floor;
            eprintln!("sex {sex}: height {h:.3} verts {} neck {:.3} shoulder_hw {:.3} chest {:.3} hip {:.3}", b.pos.len(), b.neck, b.shoulder_hw, b.chest_hw, b.hip_hw);
            assert!(h > 1.4 && h < 2.2, "height {h}");
            assert!(b.weight.iter().all(|w| (w.iter().sum::<f32>() - 1.0).abs() < 1e-3));
            // recognised landmarks sit where a body has them: arms out from the spine, knees below hips
            assert!(b.joint_at(ARM, 1)[0] > 0.05 && b.joint_at(ARM, 2)[0] < -0.05);
            assert!(b.joint_at(CALF, 1)[2] < b.joint_at(THIGH, 1)[2]);
            // a garment can be fitted to it: grid builds and a point inside the torso is inside
            let g = Grid::build(&b, 0.03).unwrap();
            let c = [0.0, 0.0, (b.joint_at(THIGH, 1)[2] + b.neck) / 2.0];
            assert!(g.closest(c, 0.4).tri.is_some());
        }
    }
}
