//! Clothes Fit (cm), Garment-Coupled Jiggle, and Standing Hip-Lift pure logic.
//!
//! Adapted from:
//! - Modmee Character Editor v0.37.1 (`fit.inc`, `jiggle.inc`, GPL-3.0-or-later,
//!   <https://github.com/Modmee/modmee-character-editor>)
//! - Kerosene v0.13.0 (`src/bodyshape.cpp`, MIT, <https://github.com/ACDevkit/Kerosene>)
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.

use std::sync::{Mutex, MutexGuard};

use crate::face::{pose_base, Q, V3};
use crate::jiggle::to_local;

#[derive(Clone, Copy, Debug)]
pub struct FitCtl {
    pub key: &'static str,
    pub label: &'static str,
    pub lo: f32,
}

pub const FIT_LO: f32 = -6.0;
pub const FIT_HI: f32 = 10.0;
/// Groups from `AXIAL_START` onward stretch along the bone's own axis rather than radially outward.
pub const AXIAL_START: usize = 6;

pub const FIT_CTLS: [FitCtl; 8] = [
    FitCtl { key: "chest", label: "Clothes at the chest", lo: -6.0 },
    FitCtl { key: "waist", label: "Clothes at the waist", lo: -6.0 },
    FitCtl { key: "hips", label: "Clothes at the hips", lo: -6.0 },
    FitCtl { key: "legs", label: "Clothes at the legs", lo: -6.0 },
    FitCtl { key: "shoulders", label: "Clothes at the shoulders and neck", lo: -6.0 },
    FitCtl { key: "bust", label: "Bust of the clothes", lo: -6.0 },
    FitCtl { key: "shoulderw", label: "Shoulder width (each side)", lo: 0.0 },
    FitCtl { key: "arms", label: "Arm length", lo: 0.0 },
];

pub const N: usize = FIT_CTLS.len();

/// Garment ring (`gm_*`) and axial build bones: `(bone_name, group_index)`.
pub const FIT_BONES: &[(&str, usize)] = &[
    // Bust (5)
    ("gm_bra_c_spine4_c", 5),
    ("gm_bra_l_breast01_c", 5), ("gm_bra_l_breast02_c", 5), ("gm_bra_l_breast02_i", 5), ("gm_bra_l_breast02_o", 5),
    ("gm_bra_l_breast03_c", 5), ("gm_bra_l_breast03_i", 5), ("gm_bra_l_breast03_o", 5),
    ("gm_bra_l_breast04_c", 5), ("gm_bra_l_breast04_i", 5), ("gm_bra_l_strap01_c", 5),
    ("gm_bra_r_breast01_c", 5), ("gm_bra_r_breast02_c", 5), ("gm_bra_r_breast02_i", 5), ("gm_bra_r_breast02_o", 5),
    ("gm_bra_r_breast03_c", 5), ("gm_bra_r_breast03_i", 5), ("gm_bra_r_breast03_o", 5),
    ("gm_bra_r_breast04_c", 5), ("gm_bra_r_breast04_i", 5), ("gm_bra_r_strap01_c", 5),
    // Hips / pelvis lower (2)
    ("gm_l01_c_pelvis_cb", 2), ("gm_l01_c_pelvis_cf", 2), ("gm_l01_c_pelvis_cm", 2),
    ("gm_l01_c_pelvis_l", 2), ("gm_l01_c_pelvis_lb", 2), ("gm_l01_c_pelvis_lf", 2),
    ("gm_l01_c_pelvis_r", 2), ("gm_l01_c_pelvis_rb", 2), ("gm_l01_c_pelvis_rf", 2),
    ("gm_l01_l_thighbutt_cb", 2), ("gm_l01_r_thighbutt_cb", 2),
    // Waist lower (1)
    ("gm_l01_c_spine0_cb", 1), ("gm_l01_c_spine0_cf", 1), ("gm_l01_c_spine0_l", 1), ("gm_l01_c_spine0_lb", 1),
    ("gm_l01_c_spine0_lf", 1), ("gm_l01_c_spine0_r", 1), ("gm_l01_c_spine0_rb", 1), ("gm_l01_c_spine0_rf", 1),
    ("gm_l01_c_spine1_cb", 1), ("gm_l01_c_spine1_cf", 1), ("gm_l01_c_spine1_l", 1), ("gm_l01_c_spine1_lb", 1),
    ("gm_l01_c_spine1_lf", 1), ("gm_l01_c_spine1_r", 1), ("gm_l01_c_spine1_rb", 1), ("gm_l01_c_spine1_rf", 1),
    // Legs lower (3)
    ("gm_l01_l_knee_cb", 3), ("gm_l01_l_knee_cf", 3), ("gm_l01_l_knee_i", 3), ("gm_l01_l_knee_o", 3),
    ("gm_l01_l_thigh01_cb", 3), ("gm_l01_l_thigh01_cf", 3), ("gm_l01_l_thigh01_i", 3), ("gm_l01_l_thigh01_o", 3),
    ("gm_l01_l_thigh02_cb", 3), ("gm_l01_l_thigh02_cf", 3), ("gm_l01_l_thigh02_i", 3), ("gm_l01_l_thigh02_o", 3),
    ("gm_l01_r_knee_cb", 3), ("gm_l01_r_knee_cf", 3), ("gm_l01_r_knee_i", 3), ("gm_l01_r_knee_o", 3),
    ("gm_l01_r_thigh01_cb", 3), ("gm_l01_r_thigh01_cf", 3), ("gm_l01_r_thigh01_i", 3), ("gm_l01_r_thigh01_o", 3),
    ("gm_l01_r_thigh02_cb", 3), ("gm_l01_r_thigh02_cf", 3), ("gm_l01_r_thigh02_i", 3), ("gm_l01_r_thigh02_o", 3),
    // Shoulders & neck upper (4)
    ("gm_u01_c_neck1_cb", 4), ("gm_u01_c_neck1_cf", 4), ("gm_u01_c_neck1_lb", 4), ("gm_u01_c_neck1_lf", 4),
    ("gm_u01_c_neck1_rb", 4), ("gm_u01_c_neck1_rf", 4), ("gm_u01_c_trap", 4),
    ("gm_u01_l_delt_b", 4), ("gm_u01_l_delt_f", 4), ("gm_u01_l_delt_o", 4), ("gm_u01_l_trap", 4),
    ("gm_u01_r_delt_b", 4), ("gm_u01_r_delt_f", 4), ("gm_u01_r_delt_o", 4), ("gm_u01_r_trap", 4),
    // Hips upper (2)
    ("gm_u01_c_pelvis_cb", 2), ("gm_u01_c_pelvis_cf", 2), ("gm_u01_c_pelvis_l", 2), ("gm_u01_c_pelvis_lb", 2),
    ("gm_u01_c_pelvis_lf", 2), ("gm_u01_c_pelvis_r", 2), ("gm_u01_c_pelvis_rb", 2), ("gm_u01_c_pelvis_rf", 2),
    // Waist upper (1)
    ("gm_u01_c_spine0_cb", 1), ("gm_u01_c_spine0_cf", 1), ("gm_u01_c_spine0_l", 1), ("gm_u01_c_spine0_lb", 1),
    ("gm_u01_c_spine0_lf", 1), ("gm_u01_c_spine0_r", 1), ("gm_u01_c_spine0_rb", 1), ("gm_u01_c_spine0_rf", 1),
    ("gm_u01_c_spine1_cb", 1), ("gm_u01_c_spine1_cf", 1), ("gm_u01_c_spine1_l", 1), ("gm_u01_c_spine1_lb", 1),
    ("gm_u01_c_spine1_lf", 1), ("gm_u01_c_spine1_r", 1), ("gm_u01_c_spine1_rb", 1), ("gm_u01_c_spine1_rf", 1),
    // Chest upper (0)
    ("gm_u01_c_spine3_cb", 0), ("gm_u01_c_spine3_cf", 0), ("gm_u01_c_spine3_l", 0), ("gm_u01_c_spine3_lb", 0),
    ("gm_u01_c_spine3_lf", 0), ("gm_u01_c_spine3_r", 0), ("gm_u01_c_spine3_rb", 0), ("gm_u01_c_spine3_rf", 0),
    ("gm_u01_c_spine4_cb", 0), ("gm_u01_c_spine4_cf", 0), ("gm_u01_c_spine4_lb", 0), ("gm_u01_c_spine4_lf", 0),
    ("gm_u01_c_spine4_rb", 0), ("gm_u01_c_spine4_rf", 0),
    ("gm_u01_c_spine5_cb", 0), ("gm_u01_c_spine5_cf", 0), ("gm_u01_c_spine5_lb", 0), ("gm_u01_c_spine5_lf", 0),
    ("gm_u01_c_spine5_rb", 0), ("gm_u01_c_spine5_rf", 0),
    ("gm_u01_l_armpit", 0), ("gm_u01_r_armpit", 0),
    // Legs upper (3)
    ("gm_u01_c_thigh01_cb", 3), ("gm_u01_c_thigh01_cf", 3),
    ("gm_u01_l_thigh01_cb", 3), ("gm_u01_l_thigh01_cf", 3), ("gm_u01_l_thigh01_o", 3),
    ("gm_u01_r_thigh01_cb", 3), ("gm_u01_r_thigh01_cf", 3), ("gm_u01_r_thigh01_o", 3),
    // Axial build (6 = shoulder width, 7 = arm length)
    ("skel_l_upperarm", 6), ("skel_r_upperarm", 6),
    ("skel_l_forearm", 7), ("skel_r_forearm", 7),
    ("skel_l_hand", 7), ("skel_r_hand", 7),
];

/// Maps an overlying garment bone to the jiggle spring index `(spring_idx, weight)`:
/// 0 = left breast, 1 = right breast, 2 = left butt, 3 = right butt.
pub fn follow_spring(name: &str) -> Option<(usize, f32)> {
    if name.contains("gm_bra_l_") {
        return Some((0, 1.0));
    }
    if name.contains("gm_bra_r_") {
        return Some((1, 1.0));
    }
    if name.contains("thighbutt") {
        return Some((if name.contains("_l_thighbutt") { 2 } else { 3 }, 1.0));
    }
    if name.contains("spine4_lf") || name.contains("spine5_lf") {
        return Some((0, 0.6));
    }
    if name.contains("spine4_rf") || name.contains("spine5_rf") {
        return Some((1, 0.6));
    }
    if name.contains("pelvis_lb") || name.contains("gm_u01_l_thigh01_cb") || name.contains("gm_l01_l_thigh01_cb") {
        return Some((2, 0.6));
    }
    if name.contains("pelvis_rb") || name.contains("gm_u01_r_thigh01_cb") || name.contains("gm_l01_r_thigh01_cb") {
        return Some((3, 0.6));
    }
    None
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FitEnt {
    pub bone: i32,
    pub parent: i32,
    pub slot: usize,
    pub pslot: usize,
    pub grp: usize,
    /// Coupled jiggle spring index (0..=3), or `None`.
    pub fol: Option<(usize, f32)>,
    pub base: [f32; 3],
    pub last: [f32; 3],
    pub seen: bool,
}

/// Applies one pose pass of clothes fit (cm -> metres) + coupled breast/butt jiggle swing to a
/// garment ring or axial bone slot `d`.
pub fn pose_fit_bone(
    e: &mut FitEnt,
    d: &mut [f32; 12],
    parent_obj: Option<&[f32; 12]>,
    off_m: f32,
    jg_out: &[[f32; 3]; 4],
) -> bool {
    if !pose_base(e.seen, &d[4..7], &e.last, &mut e.base) {
        return false;
    }
    if e.grp >= AXIAL_START {
        let al = (e.base[0] * e.base[0] + e.base[1] * e.base[1] + e.base[2] * e.base[2]).sqrt();
        if !al.is_finite() || al < 0.01 {
            return false;
        }
        let ao = off_m.max(0.0) * if e.grp == AXIAL_START + 1 { 0.5 } else { 1.0 };
        let k = 1.0 + ao / al;
        let nt = [e.base[0] * k, e.base[1] * k, e.base[2] * k];
        if !(nt[0] + nt[1] + nt[2]).is_finite() {
            return false;
        }
        d[4..7].copy_from_slice(&nt);
        e.last = nt;
        e.seen = true;
        return true;
    }

    let mut jl = [0.0f32; 3];
    if let (Some((fol, fw)), Some(p)) = (e.fol, parent_obj) {
        let wo = [jg_out[fol][0] * fw, jg_out[fol][1] * fw, jg_out[fol][2] * fw];
        let loc = to_local(wo, p);
        if (loc[0] + loc[1] + loc[2]).is_finite() {
            jl = loc;
        }
    }

    let len = (e.base[1] * e.base[1] + e.base[2] * e.base[2]).sqrt();
    if !len.is_finite() {
        return false;
    }
    let mut o = if len < 0.01 { 0.0 } else { off_m };
    if o < -len * 0.8 {
        o = -len * 0.8;
    }
    let ul = if len < 0.01 { 1.0 } else { len };
    let nt = [
        e.base[0] + jl[0],
        e.base[1] + (e.base[1] / ul) * o + jl[1],
        e.base[2] + (e.base[2] / ul) * o + jl[2],
    ];
    if !(nt[0] + nt[1] + nt[2]).is_finite() {
        return false;
    }
    d[4..7].copy_from_slice(&nt);
    e.last = nt;
    e.seen = true;
    true
}

// ----------------------------------------------------------------------------------------------- Standing Hip-Lift

/// The rig's ankle over the ground, sole and all (Modmee 0.41.1 jiggle.inc `HL_ANKLE`).
pub const HIP_ANKLE_M: f32 = 0.09;

/// A small body's measured correction on top of `standing_hip_lift_m` (owner 12-20: "very tiny and floating"): each
/// pass, the lower foot bone's height over the ground against where a planted ankle sits at this size
/// (`HIP_ANKLE_M * size`) moves the hips by a bounded share of the difference. The model lift alone came out about
/// 0.16 m short at 0.5 in game (12-20 run: the hips' offset is in the skeleton's own space, which the size scales).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FeetTrim {
    /// Added to the model lift, metres in the skeleton's own space.
    pub trim_m: f32,
    size: f32,
}

/// Feet this close to their planted height are left as they are (a stride's own wobble).
pub const TRIM_DEADBAND_M: f32 = 0.01;
/// At most this much change per pass.
pub const TRIM_STEP_M: f32 = 0.02;
/// The share of the measured difference taken per pass, divided by the size (never below `TRIM_SIZE_MIN`): below 1 per
/// pass whether the size scales the offset or not, so it settles without swinging past.
const TRIM_GAIN: f32 = 0.4;
const TRIM_SIZE_MIN: f32 = 0.4;
/// A foot further above (a jump, a fall, a step under it) or below (the ground probe found another surface) is no
/// measurement of the stance: the trim holds.
const TRUST_ABOVE_M: f32 = 0.8;
const TRUST_BELOW_M: f32 = 0.25;

impl FeetTrim {
    /// One pass. `size`: the size shown; `model_m`: what `standing_hip_lift_m` gives; `over_ground`: the lower foot
    /// bone's height over the ground (None: not measured, the trim holds). Returns the trim to add to `model_m`.
    /// Own size and bigger: none (the model lift alone, unchanged). Bounded: the hips never above their own height,
    /// never lower than the legs' whole share in the skeleton's space (and a quarter more).
    pub fn step(&mut self, size: f32, model_m: f32, hip_to_ankle_m: f32, over_ground: Option<f32>) -> f32 {
        if !size.is_finite() || size >= 0.999 || size <= 0.0 || !model_m.is_finite() || !hip_to_ankle_m.is_finite() || hip_to_ankle_m <= 0.2 {
            *self = FeetTrim::default();
            return 0.0;
        }
        if (size - self.size).abs() > 0.005 {
            *self = FeetTrim { trim_m: 0.0, size };
        }
        let Some(h) = over_ground.filter(|h| h.is_finite()) else { return self.trim_m };
        let err = h - HIP_ANKLE_M * size;
        if err > TRUST_ABOVE_M || err < -TRUST_BELOW_M || err.abs() < TRIM_DEADBAND_M {
            return self.trim_m;
        }
        let step = (-TRIM_GAIN * err / size.max(TRIM_SIZE_MIN)).clamp(-TRIM_STEP_M, TRIM_STEP_M);
        let lowest = -(1.0 - size) * (hip_to_ankle_m + HIP_ANKLE_M) / size.max(TRIM_SIZE_MIN) * 1.25;
        self.trim_m = (model_m + self.trim_m + step).clamp(lowest, 0.0) - model_m;
        self.trim_m
    }
}

/// A body's size against the character's own (`None`: not known, then a taller body is left as the title poses it). The
/// title poses for the own size, so every lift goes by this share and not by the size itself.
pub fn share_of_own(size: f32, own: Option<f32>) -> f32 {
    let own = own.filter(|o| o.is_finite() && *o > 0.5).unwrap_or(size.max(1.0));
    let share = size / own;
    if share.is_finite() { share } else { 1.0 }
}

/// How far the hips of a body smaller than the character's own come down, metres in the skeleton's space (0 or below).
/// - `share`: the size against the own size (`share_of_own`).
/// - `hip_to_ankle_m`: standing hip-to-ankle vertical distance in skeleton space (~0.90..1.05 m).
/// - `seated`: true while in/on a vehicle (seat carries the body -> 0).
///
/// The title holds the hips at the body's own height whatever its size (Modmee jiggle.inc, measured 12-08), so a
/// smaller body's feet hang above the ground: the hips come down by the share the shorter legs no longer reach, the
/// ankle's share included. A taller body is raised by `raise_target_m`.
pub fn standing_hip_lift_m(share: f32, hip_to_ankle_m: f32, seated: bool) -> f32 {
    if seated || !share.is_finite() || !hip_to_ankle_m.is_finite() || hip_to_ankle_m <= 0.2 || share >= 0.999 {
        return 0.0;
    }
    let off = share.max(0.0) - 1.0;
    off * (hip_to_ankle_m + HIP_ANKLE_M * (1.0 + off))
}

/// A bone in the skeleton's space: rotation (x, y, z, w) and place.
pub type Bone = (Q, V3);

fn minus(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn qmul(a: Q, b: Q) -> Q {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}
fn conj(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}
/// The shortest turn that takes direction `a` to direction `b`.
fn arc(a: V3, b: V3) -> Q {
    let q = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0], dot(a, b) + len(a) * len(b)];
    let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if n > 1e-9 { q.map(|v| v / n) } else { [0.0, 0.0, 0.0, 1.0] }
}

/// How far a body taller than the character's own is raised, metres in the skeleton's space (Modmee 0.41.1 jiggle.inc
/// `hl_pose_frame`): the title holds the hips at the own height, so it stands on bent knees. `off`: the share it is taller
/// by; `legs`: each leg's thigh, calf and foot as the title posed them. Only a standing body is raised, and never
/// further than both legs reach. Also how much it stands (0 seated or lying, 1 standing).
pub fn raise_target_m(off: f32, legs: &[[Bone; 3]; 2], seated: bool) -> Option<(f32, f32)> {
    let hip = legs[0][0].1[2].min(legs[1][0].1[2]) - legs[0][2].1[2].min(legs[1][2].1[2]);
    let (mut room, mut longest) = (f32::MAX, 0.0f32);
    for [t, c, f] in legs {
        let reach = (len(minus(c.1, t.1)) + len(minus(f.1, c.1))) * 0.995;
        let d = minus(f.1, t.1);
        let up = reach * reach - d[0] * d[0] - d[1] * d[1];
        room = room.min(if up > 0.0 { up.sqrt() + d[2] } else { 0.0 });
        longest = longest.max(reach);
    }
    if !(off > 0.0 && longest > 0.05 && hip.is_finite() && room.is_finite()) {
        return None;
    }
    let up = if seated { 0.0 } else { ((hip * (1.0 + off) / longest - 0.62) / 0.14).clamp(0.0, 1.0) };
    let want = off * (hip + HIP_ANKLE_M * (1.0 + off)) * up * up * (3.0 - 2.0 * up);
    Some((want.min(room).clamp(0.0, 0.45), up))
}

/// The raise of this pass: a stretched leg's reach jumps within a stride, so it follows its target over a tenth of a
/// second; a body first seen standing starts at it (`prev` None).
pub fn raise_step_m(target: f32, prev: Option<f32>, up: f32, dt_s: f32) -> f32 {
    match prev {
        None if up >= 0.999 => target,
        p => {
            let p = p.unwrap_or(0.0);
            p + (target - p) * (1.0 - (-dt_s.clamp(0.0, 0.5) / 0.1).exp())
        }
    }
}

/// Bends a raised leg back so its foot stands where it stood (two-bone reach, Modmee / Kerosene). `leg`: thigh, calf and
/// foot after the raise; `thigh_local`: the thigh's own rotation; `foot`: the foot before the raise. The three bones' own
/// rotations, or None when the leg cannot be worked out.
pub fn plant_leg(leg: &[Bone; 3], thigh_local: Q, foot: &Bone) -> Option<[Q; 3]> {
    let [(qt, t), (qc, k), (_, e)] = *leg;
    let (a, b, to) = (minus(k, t), minus(e, k), minus(foot.1, t));
    let (l1, l2, dist) = (len(a), len(b), len(to));
    if !(l1 > 1e-3 && l2 > 1e-3 && dist > 1e-3) {
        return None;
    }
    let dir = to.map(|v| v / dist);
    let dist = dist.min((l1 + l2) * 0.998);
    // the knee stays on the side it is on; a dead straight leg bends by the shin's own lean
    let off_line = |v: V3| {
        let along = dot(v, dir);
        [v[0] - dir[0] * along, v[1] - dir[1] * along, v[2] - dir[2] * along]
    };
    let mut pole = off_line(a);
    if len(pole) < 1e-4 {
        pole = off_line(b).map(|v| -v);
    }
    let pl = len(pole);
    if !(pl > 1e-5) {
        return None;
    }
    let x = (l1 * l1 - l2 * l2 + dist * dist) / (2.0 * dist);
    let y = (l1 * l1 - x * x).max(0.0).sqrt();
    let knee: V3 = std::array::from_fn(|i| dir[i] * x + pole[i] / pl * y);
    let shin: V3 = std::array::from_fn(|i| dir[i] * dist - knee[i]);
    let r1 = arc(a, knee);
    let r2 = arc(crate::face::qrot(r1, b), shin);
    let (nt, nc) = (qmul(r1, qt), qmul(r2, qmul(r1, qc)));
    let parent = qmul(qt, conj(thigh_local));
    let out = [qmul(conj(parent), nt), qmul(conj(nt), nc), qmul(conj(nc), foot.0)];
    out.iter().flatten().all(|v| v.is_finite()).then_some(out)
}

// ----------------------------------------------------------------------------------------------- values, file, shared

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Values(pub [f32; N]);

impl Values {
    pub fn any(&self) -> bool {
        self.0.iter().any(|&v| v != 0.0)
    }

    pub fn set(&mut self, i: usize, v: f32) -> bool {
        let Some(c) = FIT_CTLS.get(i) else { return false };
        if !v.is_finite() {
            return false;
        }
        let cl = v.clamp(c.lo, FIT_HI);
        let changed = self.0[i] != cl;
        self.0[i] = cl;
        changed
    }

    pub fn metres(&self, i: usize) -> f32 {
        self.0.get(i).copied().unwrap_or(0.0) * 0.01
    }
}

pub fn find(key: &str) -> Option<usize> {
    FIT_CTLS.iter().position(|c| c.key == key)
}

pub fn file_name(model: u64) -> String {
    format!("villain-wear-fit-{model:016x}.txt")
}

pub fn to_text(v: &Values) -> String {
    let mut s = String::from("# Villain Wear clothes fit (cm) (Modmee v0.37.1, GPL-3.0)\n");
    for (i, c) in FIT_CTLS.iter().enumerate() {
        if v.0[i] != 0.0 {
            s.push_str(&format!("fit {} {:.2}\n", c.key, v.0[i]));
        }
    }
    s
}

pub fn from_text(text: &str) -> (Values, usize) {
    let mut v = Values::default();
    let mut bad = 0;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 3 && parts[0] == "fit" {
            if let (Some(i), Ok(val)) = (find(parts[1]), parts[2].parse::<f32>()) {
                if v.set(i, val) || val == 0.0 {
                    continue;
                }
            }
        }
        bad += 1;
    }
    (v, bad)
}

#[derive(Clone, Debug, Default)]
pub struct FitShared {
    pub enabled: bool,
    pub values: Values,
    pub hip_lift_enabled: bool,
    pub rev: u64,
}

static FIT: Mutex<FitShared> = Mutex::new(FitShared {
    enabled: false,
    values: Values([0.0; N]),
    hip_lift_enabled: true,
    rev: 0,
});

pub fn lock() -> MutexGuard<'static, FitShared> {
    FIT.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_spring_maps_bra_and_butt_garment_bones() {
        assert_eq!(follow_spring("gm_bra_l_breast02_c"), Some((0, 1.0)));
        assert_eq!(follow_spring("gm_bra_r_breast03_o"), Some((1, 1.0)));
        assert_eq!(follow_spring("gm_l01_l_thighbutt_cb"), Some((2, 1.0)));
        assert_eq!(follow_spring("gm_l01_r_thighbutt_cb"), Some((3, 1.0)));
        assert_eq!(follow_spring("gm_u01_c_spine4_lf"), Some((0, 0.6)));
        assert_eq!(follow_spring("gm_l01_c_pelvis_rb"), Some((3, 0.6)));
        assert_eq!(follow_spring("gm_l01_l_knee_cf"), None);
    }

    #[test]
    fn pose_fit_bone_radial_clamp_axial_and_coupled_jiggle() {
        let mut e = FitEnt { grp: 0, fol: Some((0, 1.0)), ..FitEnt::default() };
        let mut d = [0.0f32; 12];
        d[4..7].copy_from_slice(&[0.0, 0.05, 0.0]);
        let mut p = [0.0f32; 12];
        p[3] = 1.0; // identity quat
        p[8..11].copy_from_slice(&[1.0, 1.0, 1.0]);
        let jg = [[0.0, 0.0, 0.01], [0.0; 3], [0.0; 3], [0.0; 3]];
        // Outward +2 cm along Y plus +1 cm Z jiggle coupling
        assert!(pose_fit_bone(&mut e, &mut d, Some(&p), 0.02, &jg));
        assert!((d[5] - 0.07).abs() < 1e-6);
        assert!((d[6] - 0.01).abs() < 1e-6);

        // Inward clamp: -0.10 m on a 0.05 m radius clamps at -0.8 * 0.05 = -0.04 -> 0.01 m
        assert!(pose_fit_bone(&mut e, &mut d, None, -0.10, &[[0.0; 3]; 4]));
        assert!((d[5] - 0.01).abs() < 1e-6);

        // Axial arm length (grp 7 splits 0.5 between forearm and hand)
        let mut arm = FitEnt { grp: 7, ..FitEnt::default() };
        let mut da = [0.0f32; 12];
        da[4..7].copy_from_slice(&[0.20, 0.0, 0.0]);
        assert!(pose_fit_bone(&mut arm, &mut da, None, 0.04, &[[0.0; 3]; 4]));
        assert!((da[4] - 0.22).abs() < 1e-6);
    }

    #[test]
    fn standing_hip_lift_scales_and_clamps() {
        assert_eq!(standing_hip_lift_m(1.0, 0.95, false), 0.0);
        assert_eq!(standing_hip_lift_m(1.2, 0.95, false), 0.0, "taller: raise_target_m");
        assert_eq!(standing_hip_lift_m(0.5, 0.95, true), 0.0, "seated: the seat carries the body");
        // smaller: the hips come down to where the shorter legs reach the ground, ankle share included, no slack limit
        assert!((standing_hip_lift_m(0.9, 0.95, false) - -0.1 * (0.95 + HIP_ANKLE_M * 0.9)).abs() < 1e-6);
        assert!((standing_hip_lift_m(0.5, 0.96, false) - -0.5 * (0.96 + HIP_ANKLE_M * 0.5)).abs() < 1e-6);
        assert!(standing_hip_lift_m(0.5, 0.96, false) < -0.25, "past the slack");
    }

    #[test]
    fn a_size_is_judged_against_the_characters_own() {
        // Jason's own size is 1.027: at it nothing moves, 1.035 is 0.8 % taller and 1.0 is smaller
        assert_eq!(share_of_own(1.027, Some(1.027)), 1.0);
        assert!((share_of_own(1.035, Some(1.027)) - 1.0078).abs() < 1e-4);
        assert!(share_of_own(1.0, Some(1.027)) < 0.999);
        assert_eq!(share_of_own(1.1, None), 1.0, "own size not known: a taller body is left alone");
        assert_eq!(share_of_own(0.8, None), 0.8);
    }

    const NO_TURN: Q = [0.0, 0.0, 0.0, 1.0];

    /// A leg from its own rotations: hips at `root_z`, thigh and shin 0.5 m down their own bone.
    fn leg(root_z: f32, own: [Q; 3]) -> [Bone; 3] {
        let down = [0.0, 0.0, -0.5];
        let add = |a: V3, b: V3| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        let t = (own[0], [0.1, 0.0, root_z]);
        let c = (qmul(t.0, own[1]), add(t.1, crate::face::qrot(t.0, down)));
        let f = (qmul(c.0, own[2]), add(c.1, crate::face::qrot(c.0, down)));
        [t, c, f]
    }

    #[test]
    fn a_raised_body_keeps_its_feet_on_the_ground() {
        let turn = |a: f32| [(a / 2.0).sin(), 0.0, 0.0, (a / 2.0).cos()];
        let own = [turn(0.4), turn(-0.8), turn(0.4)];
        let was = leg(1.0, own);
        let (lift, up) = raise_target_m(0.05, &[was, was], false).unwrap();
        assert!(up == 1.0 && lift > 0.02, "{lift} {up}");
        let new = plant_leg(&leg(1.0 + lift, own), own[0], &was[2]).unwrap();
        let now = leg(1.0 + lift, new);
        assert!(len(minus(now[2].1, was[2].1)) < 1e-3, "foot moved: {:?} {:?}", now[2].1, was[2].1);
        assert!(dot3q(now[2].0, was[2].0) > 0.9999, "the foot keeps its turn");
        assert!((now[1].1[1] - was[1].1[1]).abs() > 1e-3 && now[1].1[1] * was[1].1[1] > 0.0, "straighter, on the same side");
        // straight legs reach no further, a seat carries the body, and a crouch is no stance
        let straight = leg(1.0, [NO_TURN; 3]);
        assert_eq!(raise_target_m(0.05, &[straight, straight], false).unwrap().0, 0.0);
        assert_eq!(raise_target_m(0.05, &[was, was], true).unwrap().0, 0.0);
        let crouch = leg(1.0, [turn(1.2), turn(-2.4), turn(1.2)]);
        assert_eq!(raise_target_m(0.05, &[crouch, crouch], false).unwrap().0, 0.0);
    }

    fn dot3q(a: Q, b: Q) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>().abs()
    }

    #[test]
    fn a_raise_follows_its_target_without_a_jump() {
        assert_eq!(raise_step_m(0.05, None, 1.0, 0.016), 0.05);
        assert!(raise_step_m(0.05, None, 0.5, 0.016) < 0.01);
        let next = raise_step_m(0.05, Some(0.02), 1.0, 0.016);
        assert!(next > 0.02 && next < 0.03);
    }

    /// The feet over the ground after a lift: the body floats by its legs' share, and the lift moves the feet by `k` per
    /// metre (k = size: the size scales the skeleton's space; k = 1: it does not).
    fn feet(size: f32, k: f32, lift: f32) -> f32 {
        HIP_ANKLE_M * size + (1.0 - size) * (0.96 + HIP_ANKLE_M) + k * lift
    }

    #[test]
    fn feet_trim_plants_small_bodies_whatever_the_space_and_never_swings_past() {
        for size in [0.5f32, 0.65, 0.8] {
            for k in [size, 1.0] {
                let model = standing_hip_lift_m(size, 0.96, false);
                let mut t = FeetTrim::default();
                let mut over = feet(size, k, model);
                let mut last_err = over - HIP_ANKLE_M * size;
                for pass in 0..400 {
                    let trim = t.step(size, model, 0.96, Some(over));
                    over = feet(size, k, model + trim);
                    let err = over - HIP_ANKLE_M * size;
                    assert!(err.abs() <= last_err.abs() + 1e-4, "size {size} k {k} pass {pass}: {last_err} then {err}");
                    assert!(model + trim <= 0.0, "never above her own height");
                    last_err = err;
                }
                assert!(last_err.abs() < TRIM_DEADBAND_M + 0.005, "size {size} k {k}: {last_err}");
            }
        }
    }

    #[test]
    fn feet_trim_holds_without_a_trustworthy_measurement_and_is_off_at_own_size() {
        let model = standing_hip_lift_m(0.5, 0.96, false);
        let mut t = FeetTrim::default();
        let first = t.step(0.5, model, 0.96, Some(0.3));
        assert!((-TRIM_STEP_M..0.0).contains(&first));
        // not measured, mid-air, a surface far below, within the deadband: held, no guess
        for over in [None, Some(f32::NAN), Some(0.5 * HIP_ANKLE_M + 0.9), Some(0.5 * HIP_ANKLE_M - 0.3), Some(0.5 * HIP_ANKLE_M + 0.005)] {
            assert_eq!(t.step(0.5, model, 0.96, over), first, "{over:?}");
        }
        // another size: starts over
        assert_eq!(t.step(0.6, standing_hip_lift_m(0.6, 0.96, false), 0.96, None), 0.0);
        // own size and taller: none, whatever is measured
        for size in [1.0f32, 0.9995, 1.2] {
            assert_eq!(t.step(size, standing_hip_lift_m(size, 0.96, false), 0.96, Some(0.4)), 0.0);
        }
        // bounded: a measurement that keeps saying "floating" never takes the hips below the legs' share
        let mut t = FeetTrim::default();
        let lowest = -(1.0 - 0.5) * (0.96 + HIP_ANKLE_M) / 0.5 * 1.25;
        for _ in 0..1_000 {
            let trim = t.step(0.5, model, 0.96, Some(0.6));
            assert!(model + trim >= lowest - 1e-5);
        }
    }

    #[test]
    fn file_round_trip() {
        let mut v = Values::default();
        v.set(find("chest").unwrap(), 3.5);
        v.set(find("arms").unwrap(), 2.0);
        let txt = to_text(&v);
        let (back, bad) = from_text(&txt);
        assert_eq!(bad, 0);
        assert_eq!(back, v);
    }
}
