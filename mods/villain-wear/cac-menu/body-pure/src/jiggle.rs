//! Breast and butt bounce, the pure part: the controls, the spring constants and one spring step per pose pass.
//!
//! Ported from Modmee jiggle.inc (KLVS, Z-ROX), GPL-3.0-or-later (Modmee Character Editor v0.30.1). Credit "KLVS and
//! Z-ROX". Each time the game poses the skeleton (the pose hook, dll `face_sculpt.rs`), the bone's place given by the
//! animation is the spring's target; the bone lags behind it and swings back. The offset goes on top of the game's own
//! value, so animation and body sliders keep working. 0 = the game's own motion. Preview copy only in our DLL.
//! Game side (binding the four bones on the pose hook): PENDING, findings/CZ-modmee-port.md.

#[derive(Clone, Copy, Debug)]
pub struct JgCtl {
    pub key: &'static str,
    pub label: &'static str,
    pub lo: f32,
    pub hi: f32,
    pub def: f32,
}

/// Modmee JG_CTLS.
pub const JG_CTLS: [JgCtl; 4] = [
    JgCtl { key: "breast", label: "Breast bounce", lo: 0.0, hi: 2.0, def: 0.0 },
    JgCtl { key: "butt", label: "Butt bounce", lo: 0.0, hi: 2.0, def: 0.0 },
    JgCtl { key: "soft", label: "Bounce softness", lo: 0.0, hi: 1.0, def: 0.5 },
    JgCtl { key: "settle", label: "Bounce settling", lo: 0.0, hi: 1.0, def: 0.5 },
];

/// The bones on springs: [group][side] (group 0 breast, 1 butt).
pub const BONES: [[&str; 2]; 2] = [["sec_l_full_breast", "sec_r_full_breast"], ["bm_l_butt", "bm_r_butt"]];
/// Metres a bone may leave its place.
pub const MAX_OFF: f32 = 0.05;
/// A spring further than this from its target starts again from rest there (a teleport, a new pose).
pub const RESET_DIST: f32 = 0.3;
/// A pass more than this after the last starts from rest (pause, loading); less than `SAME_FRAME_S` is the same frame.
pub const FRESH_S: f64 = 0.25;
pub const SAME_FRAME_S: f64 = 0.002;
/// Integration steps per second, and the longest time one pass integrates.
pub const STEPS_PER_S: f64 = 240.0;
pub const MAX_DT: f64 = 1.0 / 30.0;

/// Spring stiffness k and damping c from softness and settling (Modmee jg_bind): 6 Hz (soft 0) to 2.5 Hz (soft 1),
/// damping ratio 0.45 (settle 0: stops at once) to 0.08 (settle 1: swings on).
pub fn spring(soft: f32, settle: f32) -> (f32, f32) {
    let hz = 6.0 - 3.5 * soft.clamp(0.0, 1.0);
    let zeta = 0.45 - 0.37 * settle.clamp(0.0, 1.0);
    let w = std::f32::consts::TAU * hz;
    (w * w, 2.0 * zeta * w)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub x: [f32; 3],
    pub v: [f32; 3],
    pub init: bool,
}

/// One pose pass: `target` = where the animation puts the bone (object space), `dt` seconds since the last pass,
/// `amt` the bounce amount. Returns the offset (object space) to add to the bone, at most `MAX_OFF` long; None when
/// the result is not finite (the spring starts again next pass).
pub fn step(sp: &mut Spring, target: [f32; 3], dt: f64, k: f32, c: f32, amt: f32) -> Option<[f32; 3]> {
    let fresh = dt <= 0.0 || dt > FRESH_S;
    let again = !fresh && dt < SAME_FRAME_S;
    let dt = if again { 0.0 } else { dt.min(MAX_DT) };
    let d2: f32 = (0..3).map(|a| (sp.x[a] - target[a]).powi(2)).sum();
    if fresh || !sp.init || d2 > RESET_DIST * RESET_DIST {
        sp.x = target;
        sp.v = [0.0; 3];
        sp.init = true;
    }
    let steps = if again { 0 } else { ((dt * STEPS_PER_S).ceil() as usize).max(1) };
    let h = if steps > 0 { (dt / steps as f64) as f32 } else { 0.0 };
    for _ in 0..steps {
        for a in 0..3 {
            sp.v[a] += (-k * (sp.x[a] - target[a]) - c * sp.v[a]) * h;
            sp.x[a] += sp.v[a] * h;
        }
    }
    let mut off = [0.0f32; 3];
    for a in 0..3 {
        off[a] = (sp.x[a] - target[a]) * amt;
    }
    let len = (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt();
    if !len.is_finite() {
        sp.init = false;
        return None;
    }
    if len > MAX_OFF {
        for o in &mut off {
            *o *= MAX_OFF / len;
        }
    }
    Some(off)
}

/// Where a bone with local translation `bt` sits in object space under a parent whose object-space slot is `p`
/// (quaternion floats 0..3, translation 4..6, scale 8..10; Modmee jg_pose).
pub fn object_target(bt: [f32; 3], p: &[f32; 12]) -> [f32; 3] {
    let sv = [bt[0] * p[8], bt[1] * p[9], bt[2] * p[10]];
    let r = crate::face::qrot([p[0], p[1], p[2], p[3]], sv);
    [p[4] + r[0], p[5] + r[1], p[6] + r[2]]
}

/// An object-space offset turned into the bone's local translation change under parent slot `p`.
pub fn to_local(off: [f32; 3], p: &[f32; 12]) -> [f32; 3] {
    let lo = crate::face::qrot([-p[0], -p[1], -p[2], p[3]], off);
    std::array::from_fn(|a| if p[8 + a].abs() > 1e-3 { lo[a] / p[8 + a] } else { 0.0 })
}

/// One spring bone of a binding: its pose slots, group, the game's value as last seen and the spring.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JEnt {
    pub slot: usize,
    pub pslot: usize,
    pub grp: usize,
    pub side: usize,
    pub base: [f32; 3],
    pub last: [f32; 3],
    pub seen: bool,
    pub spring: Spring,
}

/// One pose pass of one spring bone returning the object-space swing offset (for garment coupling)
/// when it wrote into `d`.
pub fn pose_bone_out(e: &mut JEnt, d: &mut [f32; 12], p: &[f32; 12], dt: f64, k: f32, c: f32, amt: f32) -> Option<[f32; 3]> {
    if !crate::face::pose_base(e.seen, &d[4..7], &e.last, &mut e.base) {
        return None;
    }
    let pt = object_target(e.base, p);
    if !(pt[0] + pt[1] + pt[2]).is_finite() {
        return None;
    }
    let off = step(&mut e.spring, pt, dt, k, c, amt)?;
    let lo = to_local(off, p);
    let nt = [e.base[0] + lo[0], e.base[1] + lo[1], e.base[2] + lo[2]];
    if !(nt[0] + nt[1] + nt[2]).is_finite() {
        return None;
    }
    d[4..7].copy_from_slice(&nt);
    e.last = nt;
    e.seen = true;
    Some(off)
}

/// One pose pass of one spring bone: `d` its local slot, `p` its parent's object-space slot. Writes the new local
/// translation into `d` and returns true when it wrote.
pub fn pose_bone(e: &mut JEnt, d: &mut [f32; 12], p: &[f32; 12], dt: f64, k: f32, c: f32, amt: f32) -> bool {
    pose_bone_out(e, d, p, dt, k, c, amt).is_some()
}

// ------------------------------------------------------------------------------------------ values, file, shared

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Values(pub [f32; 4]);

impl Default for Values {
    fn default() -> Values {
        Values([JG_CTLS[0].def, JG_CTLS[1].def, JG_CTLS[2].def, JG_CTLS[3].def])
    }
}

impl Values {
    /// Any bounce at all (breast or butt above 0).
    pub fn any(&self) -> bool {
        self.0[0] > 0.0 || self.0[1] > 0.0
    }
    pub fn set(&mut self, i: usize, v: f32) -> bool {
        let Some(c) = JG_CTLS.get(i) else { return false };
        if !v.is_finite() {
            return false;
        }
        let v = v.clamp(c.lo, c.hi);
        let changed = self.0[i] != v;
        self.0[i] = v;
        changed
    }
}

pub fn file_name(model: u64) -> String {
    format!("villain-wear-jiggle-{model:016x}.txt")
}

/// `jiggle <key> <value>` lines (Modmee's character-file line).
pub fn to_text(v: &Values) -> String {
    let mut s = String::from("# Villain Wear bounce (method: Modmee, KLVS and Z-ROX)\n");
    for (i, c) in JG_CTLS.iter().enumerate() {
        s.push_str(&format!("jiggle {} {:.3}\n", c.key, v.0[i]));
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
        let p: Vec<&str> = line.split_whitespace().collect();
        let ok = match p.as_slice() {
            ["jiggle", k, x] => match (JG_CTLS.iter().position(|c| c.key == *k), x.parse::<f32>()) {
                (Some(i), Ok(x)) if x.is_finite() => {
                    v.set(i, x);
                    true
                }
                _ => false,
            },
            _ => false,
        };
        bad += usize::from(!ok);
    }
    (v, bad)
}

/// Parses `jiggle = on|off` (default on).
pub fn parse_config(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("jiggle") {
                on = matches!(v.trim().to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
            }
        }
    }
    on
}

pub struct JiggleShared {
    pub enabled: bool,
    pub ready: bool,
    pub values: Values,
    pub rev: u64,
    pub loaded_rev: u64,
}

static JIGGLE: std::sync::Mutex<JiggleShared> = std::sync::Mutex::new(JiggleShared { enabled: false, ready: false, values: Values([0.0, 0.0, 0.5, 0.5]), rev: 0, loaded_rev: 0 });

pub fn lock() -> std::sync::MutexGuard<'static, JiggleShared> {
    JIGGLE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn ui_set(i: usize, v: f32) -> bool {
    let mut g = lock();
    if !g.enabled {
        return false;
    }
    let ok = g.values.set(i, v);
    if ok {
        g.rev += 1;
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_space_round_trip() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        // parent turned 90 degrees about z, at (1, 2, 3), scale 2
        let mut p = [0.0f32; 12];
        p[..4].copy_from_slice(&[0.0, 0.0, h, h]);
        p[4..7].copy_from_slice(&[1.0, 2.0, 3.0]);
        p[8..11].copy_from_slice(&[2.0, 2.0, 2.0]);
        let t = object_target([0.1, 0.0, 0.0], &p);
        assert!((t[0] - 1.0).abs() < 1e-5 && (t[1] - 2.2).abs() < 1e-5 && (t[2] - 3.0).abs() < 1e-5, "{t:?}");
        let lo = to_local([0.0, 0.2, 0.0], &p);
        assert!((lo[0] - 0.1).abs() < 1e-5 && lo[1].abs() < 1e-5, "{lo:?}");
        // a bone pass: first pass at rest writes the game's own value back, a sudden parent move makes it lag
        let mut e = JEnt::default();
        let mut d = [0.0f32; 12];
        d[4..7].copy_from_slice(&[0.1, 0.0, 0.0]);
        let (k, c) = spring(0.5, 0.5);
        assert!(pose_bone(&mut e, &mut d, &p, 0.0, k, c, 1.0));
        assert!((d[4] - 0.1).abs() < 1e-6);
        p[6] += 0.05;
        assert!(pose_bone(&mut e, &mut d, &p, 1.0 / 60.0, k, c, 1.0));
        assert!(d[4] != 0.1 || d[5] != 0.0 || d[6] != 0.0, "lags behind the parent");
    }

    #[test]
    fn pose_bone_per_axis_base_and_finite_first() {
        // Modmee 0.31.4 jg_pose: one axis written anew keeps the others' base; a non-finite slot changes nothing
        let mut p = [0.0f32; 12];
        p[3] = 1.0;
        p[8..11].copy_from_slice(&[1.0, 1.0, 1.0]);
        let (k, c) = spring(0.5, 0.5);
        let mut e = JEnt::default();
        let mut d = [0.0f32; 12];
        d[4..7].copy_from_slice(&[0.1, 0.2, 0.3]);
        assert!(pose_bone(&mut e, &mut d, &p, 0.0, k, c, 1.0));
        assert_eq!(e.base, [0.1, 0.2, 0.3]);
        let mut d2 = d;
        d2[5] = 0.9; // the animation moved y only; x and z still hold what we wrote
        assert!(pose_bone(&mut e, &mut d2, &p, 0.0, k, c, 1.0));
        assert_eq!(e.base, [0.1, 0.9, 0.3]);
        let keep = e;
        let mut bad = d2;
        bad[4] = f32::NAN;
        assert!(!pose_bone(&mut e, &mut bad, &p, 0.0, k, c, 1.0));
        assert_eq!(e, keep, "a non-finite slot leaves the base and the spring alone");
    }

    #[test]
    fn values_file_and_config() {
        let mut v = Values::default();
        assert!(!v.any());
        assert!(v.set(0, 5.0));
        assert_eq!(v.0[0], 2.0, "clamped");
        assert!(v.any());
        let (back, bad) = from_text(&to_text(&v));
        assert_eq!((back, bad), (v, 0));
        let (_, bad) = from_text("jiggle nose 1\njiggle breast x\nface eye_s 0.1\n");
        assert_eq!(bad, 3);
        assert!(parse_config("jiggle = on") && !parse_config("jiggle = off") && parse_config(""));
        assert_eq!(file_name(1), "villain-wear-jiggle-0000000000000001.txt");
        lock().enabled = false;
        assert!(!ui_set(0, 1.0));
    }

    #[test]
    fn spring_constants() {
        let (k, c) = spring(0.0, 0.0);
        let w = std::f32::consts::TAU * 6.0;
        assert!((k - w * w).abs() < 1e-2 && (c - 0.9 * w).abs() < 1e-3);
        let (k1, c1) = spring(1.0, 1.0);
        assert!(k1 < k && c1 < c);
        assert_eq!(spring(5.0, -1.0), spring(1.0, 0.0), "clamped");
    }

    #[test]
    fn lags_then_settles_and_is_bounded() {
        let (k, c) = spring(0.5, 0.5);
        let mut sp = Spring::default();
        assert_eq!(step(&mut sp, [0.0; 3], 0.0, k, c, 1.0), Some([0.0; 3]), "first pass: at rest on the target");
        // the body moves up 5 cm in one frame: the bone lags (negative offset), bounded
        let off = step(&mut sp, [0.0, 0.0, 0.05], 1.0 / 60.0, k, c, 1.0).unwrap();
        assert!(off[2] < 0.0 && off[2] > -MAX_OFF - 1e-6, "{off:?}");
        // it settles back onto the target
        let mut last = off;
        for _ in 0..600 {
            last = step(&mut sp, [0.0, 0.0, 0.05], 1.0 / 60.0, k, c, 1.0).unwrap();
        }
        assert!(last[2].abs() < 1e-4, "{last:?}");
        // amount 2 doubles the swing but never past MAX_OFF
        let mut a = Spring::default();
        step(&mut a, [0.0; 3], 0.0, k, c, 2.0);
        let big = step(&mut a, [0.0, 0.0, 0.25], 1.0 / 60.0, k, c, 2.0).unwrap();
        assert!((big[2].abs() - MAX_OFF).abs() < 1e-5, "{big:?}");
    }

    #[test]
    fn pauses_teleports_and_same_frame_passes() {
        let (k, c) = spring(0.5, 0.5);
        let mut sp = Spring::default();
        step(&mut sp, [0.0; 3], 0.0, k, c, 1.0);
        step(&mut sp, [0.0, 0.0, 0.05], 1.0 / 60.0, k, c, 1.0);
        let before = sp;
        // a second pass in the same frame: no time passes, the same offset
        let o1 = step(&mut sp, [0.0, 0.0, 0.05], 0.001, k, c, 1.0).unwrap();
        assert_eq!(sp.x, before.x);
        assert!(o1[2] < 0.0);
        // after a pause: from rest
        assert_eq!(step(&mut sp, [0.0, 0.0, 0.05], 1.0, k, c, 1.0), Some([0.0; 3]));
        // a teleport: from rest at the new place
        assert_eq!(step(&mut sp, [10.0, 0.0, 0.0], 1.0 / 60.0, k, c, 1.0), Some([0.0; 3]));
        // a non-finite target: None, and the spring starts again
        assert_eq!(step(&mut sp, [f32::NAN, 0.0, 0.0], 1.0 / 60.0, k, c, 1.0), None);
        assert!(!sp.init);
    }
}
