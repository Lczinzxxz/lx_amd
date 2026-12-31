//! Vector maths, errors and the cancel/progress job. Port of Modmee 0.41.1 garment_studio/gs_util.hpp (GPL-3.0-or-later).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub type V3 = [f32; 3];
pub type V2 = [f32; 2];

/// Error text is shown to the player as is: short sentence, no jargon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

pub type Res<T> = Result<T, Error>;

pub fn fail<T>(m: impl Into<String>) -> Res<T> {
    Err(Error(m.into()))
}

/// Cancel flag shared with the UI; the heavy loops call `check`.
#[derive(Clone, Default)]
pub struct Job {
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Job {
    pub fn check(&self) -> Res<()> {
        match &self.cancel {
            Some(c) if c.load(Ordering::Relaxed) => fail("cancelled"),
            _ => Ok(()),
        }
    }
}

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
/// Unit vector, or zero when too short (as Modmee unit()).
pub fn unit(a: V3) -> V3 {
    let l = len(a);
    if l > 1e-12 {
        mul(a, 1.0 / l)
    } else {
        [0.0; 3]
    }
}
pub fn dist2(a: V3, b: V3) -> f32 {
    let d = sub(a, b);
    dot(d, d)
}
pub fn mid(a: V3, b: V3) -> V3 {
    mul(add(a, b), 0.5)
}
pub fn finite(a: V3) -> bool {
    a.iter().all(|x| x.is_finite())
}

#[derive(Clone, Copy, Debug)]
pub struct Boxf {
    pub lo: V3,
    pub hi: V3,
}

impl Boxf {
    pub fn of<'a>(it: impl IntoIterator<Item = &'a V3>) -> Boxf {
        let mut b = Boxf { lo: [f32::MAX; 3], hi: [-f32::MAX; 3] };
        for p in it {
            for k in 0..3 {
                b.lo[k] = b.lo[k].min(p[k]);
                b.hi[k] = b.hi[k].max(p[k]);
            }
        }
        b
    }
    pub fn size(&self) -> V3 {
        sub(self.hi, self.lo)
    }
    pub fn centre(&self) -> V3 {
        mid(self.lo, self.hi)
    }
    pub fn most(&self) -> f32 {
        let s = self.size();
        s[0].max(s[1]).max(s[2])
    }
}

/// 4x4 in glTF's column-major order: `m[col*4+row]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4(pub [f32; 16]);

impl Default for Mat4 {
    fn default() -> Self {
        let mut m = [0.0; 16];
        for i in 0..4 {
            m[i * 5] = 1.0;
        }
        Mat4(m)
    }
}

impl Mat4 {
    pub fn at(&self, row: usize, col: usize) -> f32 {
        self.0[col * 4 + row]
    }
    pub fn mul(&self, o: &Mat4) -> Mat4 {
        let mut r = [0.0f32; 16];
        for c in 0..4 {
            for row in 0..4 {
                let mut s = 0.0;
                for k in 0..4 {
                    s += self.at(row, k) * o.at(k, c);
                }
                r[c * 4 + row] = s;
            }
        }
        Mat4(r)
    }
    /// Translation, rotation (unit quaternion x y z w), scale: T * R * S.
    pub fn trs(t: V3, q: [f32; 4], s: V3) -> Mat4 {
        let [x, y, z, w] = q;
        let r = [
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
        ];
        let mut m = [0.0f32; 16];
        for c in 0..3 {
            for row in 0..3 {
                m[c * 4 + row] = r[row][c] * s[c];
            }
        }
        m[12] = t[0];
        m[13] = t[1];
        m[14] = t[2];
        m[15] = 1.0;
        Mat4(m)
    }
    pub fn point(&self, p: V3) -> V3 {
        let m = &self.0;
        [
            m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
            m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
            m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
        ]
    }
    pub fn dir(&self, d: V3) -> V3 {
        let m = &self.0;
        [
            m[0] * d[0] + m[4] * d[1] + m[8] * d[2],
            m[1] * d[0] + m[5] * d[1] + m[9] * d[2],
            m[2] * d[0] + m[6] * d[1] + m[10] * d[2],
        ]
    }
    /// Normal through the inverse transpose of the upper 3x3 (cofactor form, so a mirror stays right).
    pub fn normal(&self, n: V3) -> V3 {
        let c0 = [self.at(0, 0), self.at(1, 0), self.at(2, 0)];
        let c1 = [self.at(0, 1), self.at(1, 1), self.at(2, 1)];
        let c2 = [self.at(0, 2), self.at(1, 2), self.at(2, 2)];
        let (a, b, c) = (cross(c1, c2), cross(c2, c0), cross(c0, c1));
        unit([dot(a, n), dot(b, n), dot(c, n)])
    }
}

/// 3x3 rotation, rows.
pub type M3 = [V3; 3];
pub const STRAIGHT: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
pub fn turned(r: &M3, v: V3) -> V3 {
    [dot(r[0], v), dot(r[1], v), dot(r[2], v)]
}

/// Rotation about a unit axis (Rodrigues).
pub fn axis_angle(axis: V3, a: f32) -> M3 {
    let [x, y, z] = unit(axis);
    let (s, c) = a.sin_cos();
    let t = 1.0 - c;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ]
}

/// The rotation taking direction a to b the shortest way (Rodrigues).
pub fn turn_to(a: V3, b: V3) -> M3 {
    let (a, b) = (unit(a), unit(b));
    let v = cross(a, b);
    let c = dot(a, b);
    if c < -0.9999 {
        // half a turn about an axis across a
        let axis = if a[0].abs() < 0.9 { unit(cross(a, [1.0, 0.0, 0.0])) } else { unit(cross(a, [0.0, 1.0, 0.0])) };
        let mut r = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = 2.0 * axis[i] * axis[j] - if i == j { 1.0 } else { 0.0 };
            }
        }
        return r;
    }
    let k = 1.0 / (1.0 + c);
    let x = [[0.0, -v[2], v[1]], [v[2], 0.0, -v[0]], [-v[1], v[0], 0.0]];
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let s: f32 = (0..3).map(|q| x[i][q] * x[q][j]).sum();
            r[i][j] = if i == j { 1.0 } else { 0.0 } + x[i][j] + k * s;
        }
    }
    r
}

/// Clothing space: x side, y depth (front -y), z up. Yaw about z, pitch about x, roll about y (degrees).
pub fn rot_euler(yaw: f32, pitch: f32, roll: f32) -> M3 {
    let (a, b, c) = (yaw.to_radians(), pitch.to_radians(), roll.to_radians());
    let z = [[a.cos(), -a.sin(), 0.0], [a.sin(), a.cos(), 0.0], [0.0, 0.0, 1.0]];
    let x = [[1.0, 0.0, 0.0], [0.0, b.cos(), -b.sin()], [0.0, b.sin(), b.cos()]];
    let y = [[c.cos(), 0.0, c.sin()], [0.0, 1.0, 0.0], [-c.sin(), 0.0, c.cos()]];
    mat3_mul(&z, &mat3_mul(&x, &y))
}

pub fn mat3_mul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

/// The game's string hash of the lower-case name (Jenkins one-at-a-time); same as cac-body-pure.
pub use cac_body_pure::face::joaat;

pub fn rgb_hex(v: u32) -> String {
    format!("{:06x}", v & 0xFF_FFFF)
}

/// A label made safe for one line of text: control characters and `|` dropped, cut to `max` characters.
pub fn label_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control() && *c != '|').take(max).collect::<String>().trim().to_string()
}

pub fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

pub fn to_srgb(v: f32) -> u8 {
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8
}

pub fn from_srgb(c: u8) -> f32 {
    let s = f32::from(c) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// MurmurHash3 x64 128 (seed 0), low 64 bits of h1 + h2, of the lower-case name (the game's 64-bit name hash;
/// port of Modmee gs_util name64, tools name64.py).
pub fn name64(name: &str) -> u64 {
    let s = name.to_ascii_lowercase();
    let s = s.as_bytes();
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let fmix = |mut k: u64| {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    };
    let word = |at: usize, n: usize| (0..n).fold(0u64, |v, i| v | u64::from(s[at + i]) << (8 * i));
    let (mut h1, mut h2) = (0u64, 0u64);
    let blocks = s.len() / 16;
    for i in 0..blocks {
        let (k1, k2) = (word(i * 16, 8), word(i * 16 + 8, 8));
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let (tail, left) = (blocks * 16, s.len() - blocks * 16);
    if left > 8 {
        h2 ^= word(tail + 8, left - 8).wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    }
    if left > 0 {
        h1 ^= word(tail, left.min(8)).wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    }
    h1 ^= s.len() as u64;
    h2 ^= s.len() as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    fmix(h1).wrapping_add(fmix(h2))
}

#[cfg(test)]
mod name_tests {
    use super::*;
    #[test]
    fn name64_matches_vw_copy_table() {
        // from data/villain-wear-furcopies/copies.tsv (original_murmur of the +hi row)
        assert_eq!(format!("{:016x}", name64("masksnovelty_mr1_059_hc_un_full+hi")), "66f7765b242fa3b8");
        assert_eq!(format!("{:016x}", name64("MasksNovelty_mr1_059_hc_un_full+HI")), "66f7765b242fa3b8");
    }
}
