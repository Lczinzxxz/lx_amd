//! Pure LOD0 protagonist head mesh vertex sculpting (jaw, chin, cheeks, nose, lips).
//!
//! Adapted from Modmee Character Editor v0.37.1 (`facemesh.inc`, `sculpt.inc`,
//! GPL-3.0-or-later, <https://github.com/Modmee/modmee-character-editor>).
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.
//!
//! Protagonist LOD0 head vertex blobs are 64 KiB-aligned resource buffers starting with
//! `FM_SIG_L0 = 0x03d6c42600004042`, with quantization `base: [f32; 3]` at `+0x60`,
//! `step: [f32; 3]` at `+0x70`, and quantized 8-byte xyz vertices starting at `+0x80`
//! (slot 0 = model Z 24-bit, slot 1 = model Y 24-bit, slot 2 = model X 16-bit).

use crate::face::{MeshShape, Values, FACE_CTLS};

/// Stream table start signature of the protagonists' LOD0 head meshes.
pub const FM_SIG_L0: u64 = 0x03d6_c426_0000_4042;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeadHeader {
    pub count: usize,
    pub base: [f32; 3],
    pub step: [f32; 3],
    pub normal_off: usize,
}

/// Parses a `0x80`-byte vertex blob header and validates `w0 == 0x4042`.
pub fn parse_header(hdr: &[u8; 0x80]) -> Option<HeadHeader> {
    let w0 = u32::from_le_bytes(hdr[0..4].try_into().ok()?);
    if w0 != 0x4042 {
        return None;
    }
    let base = [
        f32::from_le_bytes(hdr[0x60..0x64].try_into().ok()?),
        f32::from_le_bytes(hdr[0x64..0x68].try_into().ok()?),
        f32::from_le_bytes(hdr[0x68..0x6c].try_into().ok()?),
    ];
    let step = [
        f32::from_le_bytes(hdr[0x70..0x74].try_into().ok()?),
        f32::from_le_bytes(hdr[0x74..0x78].try_into().ok()?),
        f32::from_le_bytes(hdr[0x78..0x7c].try_into().ok()?),
    ];
    if !base.iter().all(|v| v.is_finite()) || !step.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let mut mn = u32::MAX;
    for s in 1..23usize {
        if s * 4 >= 0x5c {
            break;
        }
        let v = u32::from_le_bytes(hdr[s * 4..s * 4 + 4].try_into().ok()?);
        let off = (v >> 8) * 2;
        if v != 0 && off > 0x80 && off < mn {
            mn = off;
        }
    }
    if mn == u32::MAX {
        return None;
    }
    let count = ((mn - 0x80) / 8) as usize;
    if count == 0 || count >= 200_000 {
        return None;
    }
    let v2 = u32::from_le_bytes(hdr[8..12].try_into().ok()?);
    let normal_off = ((v2 >> 8) * 2) as usize;
    Some(HeadHeader { count, base, step, normal_off })
}

#[inline]
pub const fn decode_word(q: u64) -> (u32, u32, u32) {
    let a = ((((q >> 16) & 0xffff) << 8) | (q & 0xff)) as u32;
    let b = ((((q >> 32) & 0xffff) << 8) | ((q >> 8) & 0xff)) as u32;
    let c = (q >> 48) as u32;
    (a, b, c)
}

#[inline]
pub const fn encode_word(a: u32, b: u32, c: u32) -> u64 {
    (((a as u64) >> 8) << 16)
        | ((a as u64) & 0xff)
        | ((((b as u64) >> 8) & 0xffff) << 32)
        | (((b as u64) & 0xff) << 8)
        | (((c as u64) & 0xffff) << 48)
}

/// Decodes one quantized 8-byte vertex word into model `(X, Y, Z)` (face looks toward `-Y`, `+Z` up).
#[inline]
pub fn decode_pos(hdr: &HeadHeader, q: u64) -> [f64; 3] {
    let (a, b, c) = decode_word(q);
    [
        hdr.base[2] as f64 + hdr.step[2] as f64 * c as f64,
        hdr.base[1] as f64 + hdr.step[1] as f64 * b as f64,
        hdr.base[0] as f64 + hdr.step[0] as f64 * a as f64,
    ]
}

/// Encodes model `(X, Y, Z)` back into a quantized 8-byte vertex word.
#[inline]
pub fn encode_pos(hdr: &HeadHeader, x: f64, y: f64, z: f64) -> u64 {
    let quant = |v: f64, base: f32, step: f32, hi: f64| -> u32 {
        let t = ((v - base as f64) / step as f64).round();
        t.clamp(0.0, hi) as u32
    };
    encode_word(
        quant(z, hdr.base[0], hdr.step[0], 16_777_215.0),
        quant(y, hdr.base[1], hdr.step[1], 16_777_215.0),
        quant(x, hdr.base[2], hdr.step[2], 65_535.0),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landmarks {
    pub tip_y: f32,
    pub tip_z: f32,
    pub m_z: f32,
    pub mouth_z: f32,
    pub pog_z: f32,
    pub sub_z: f32,
}

#[inline]
fn ss(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Detects facial landmarks directly from the decoded head mesh positions.
pub fn detect_landmarks(pos: &[[f64; 3]]) -> Option<Landmarks> {
    if pos.len() < 1000 {
        return None;
    }
    let mut tip_idx = 0usize;
    for i in 1..pos.len() {
        if pos[i][1] < pos[tip_idx][1] {
            tip_idx = i;
        }
    }
    let tip_y = pos[tip_idx][1] as f32;
    let tip_z = pos[tip_idx][2] as f32;
    let mut m_z = 1e9f32;
    for p in pos {
        let (x, y, z) = (p[0] as f32, p[1] as f32, p[2] as f32);
        if x.abs() < 0.006 && y < tip_y + 0.035 && z < tip_z && z < m_z {
            m_z = z;
        }
    }
    let l = tip_z - m_z;
    if !(l > 0.05 && l < 0.13) {
        return None;
    }
    Some(Landmarks {
        tip_y,
        tip_z,
        m_z,
        mouth_z: tip_z - 0.43 * l,
        pog_z: tip_z - 0.80 * l,
        sub_z: tip_z - 0.21 * l,
    })
}

/// Protects teeth/gums around the mouth while blending jaw/chin sliders into the sides and underside.
#[inline]
fn jaw_weight(side: f32, depth: f32, height: f32, m: &Landmarks) -> f32 {
    let front = 1.0 - ss(0.050, 0.100, depth);
    let center = 1.0 - ss(0.024, 0.070, side);
    let mouth = 1.0 - ss(0.018, m.mouth_z - m.m_z + 0.010, (height - m.mouth_z).abs());
    1.0 - front * center * mouth
}

/// Accumulates displacement `(dx, dy, dz)` for one vertex `p` under one mesh shape at value `v`.
pub fn add_field(shape: MeshShape, mut v: f32, p: [f32; 3], m: &Landmarks, d: &mut [f32; 3]) {
    if v == 0.0 {
        return;
    }
    let [x, y, z] = p;
    let ax = x.abs();
    let sx = if x < 0.0 { -1.0 } else if x > 0.0 { 1.0 } else { 0.0 };
    let ry = y - m.tip_y;

    if matches!(
        shape,
        MeshShape::JawSize
            | MeshShape::JawWidth
            | MeshShape::JawFwd
            | MeshShape::JawLen
            | MeshShape::ChinSize
            | MeshShape::ChinWidth
            | MeshShape::ChinFwd
            | MeshShape::ChinHeight
    ) {
        v *= jaw_weight(ax, ry, z, m);
    }

    let jy = 1.0 - ss(0.104, 0.144, ry);
    let jz = || ss(m.m_z - 0.03, m.m_z, z) * (1.0 - ss(m.mouth_z - 0.005, m.mouth_z + 0.03, z));
    let chin = || {
        ss(m.m_z - 0.03, m.m_z - 0.005, z)
            * (1.0 - ss(m.pog_z + 0.004, m.mouth_z - 0.007, z))
            * (1.0 - ss(0.022, 0.04, ax))
            * (1.0 - ss(0.06, 0.09, ry))
    };
    let zyg = || {
        ss(m.tip_z - 0.015, m.tip_z, z)
            * (1.0 - ss(m.tip_z + 0.012, m.tip_z + 0.024, z))
            * ss(0.035, 0.055, ax)
            * (1.0 - ss(0.09, 0.12, ry))
    };
    let tip = || {
        let r = (x * x + (z - m.tip_z) * (z - m.tip_z)).sqrt();
        (1.0 - ss(0.006, 0.026, r)) * (1.0 - ss(0.012, 0.03, ry))
    };

    match shape {
        MeshShape::JawWidth => d[0] += sx * v * jz() * jy * ss(0.015, 0.05, ax),
        MeshShape::JawFwd => {
            d[1] += -v * ss(m.m_z - 0.03, m.m_z, z) * (1.0 - ss(m.sub_z - 0.008, m.sub_z + 0.012, z)) * jy;
        }
        MeshShape::JawLen => {
            d[2] += -v * (1.0 - ss(m.m_z + 0.005, m.mouth_z - 0.004, z)) * ss(m.m_z - 0.035, m.m_z - 0.005, z) * jy;
        }
        MeshShape::JawSize => {
            let w = v * jz() * jy;
            d[0] += w * x;
            d[1] += w * (y - (m.tip_y + 0.06));
            d[2] += w * (z - m.mouth_z);
        }
        MeshShape::ChinSize => {
            let w = v * chin();
            d[0] += w * x;
            d[1] += w * (y - (m.tip_y + 0.035));
            d[2] += w * (z - m.pog_z);
        }
        MeshShape::ChinWidth => d[0] += x * v * chin(),
        MeshShape::ChinFwd => d[1] += -v * chin(),
        MeshShape::ChinHeight => d[2] += v * chin(),
        MeshShape::CheekFull => {
            let w = ss(m.mouth_z - 0.02, m.mouth_z, z)
                * (1.0 - ss(m.tip_z + 0.005, m.tip_z + 0.02, z))
                * ss(0.024, 0.04, ax)
                * (1.0 - ss(0.066, 0.08, ax))
                * (1.0 - ss(0.08, 0.11, ry));
            d[0] += sx * 0.75 * 0.02 * v * w;
            d[1] += -0.66 * 0.02 * v * w;
        }
        MeshShape::CheekOut => d[0] += sx * v * zyg(),
        MeshShape::CheekHeight => d[2] += v * zyg(),
        MeshShape::NoseWidth => {
            d[0] += x
                * v
                * ss(m.sub_z - 0.006, m.sub_z, z)
                * (1.0 - ss(m.tip_z + 0.004, m.tip_z + 0.016, z))
                * (1.0 - ss(0.018, 0.03, ax))
                * (1.0 - ss(0.025, 0.045, ry));
        }
        MeshShape::NoseLen => d[1] += -v * tip(),
        MeshShape::NoseTipHeight => d[2] += v * tip(),
        MeshShape::NoseBridge => {
            d[1] += -v
                * ss(m.tip_z + 0.006, m.tip_z + 0.014, z)
                * (1.0 - ss(m.tip_z + 0.026, m.tip_z + 0.034, z))
                * (1.0 - ss(0.006, 0.012, ax))
                * (1.0 - ss(0.025, 0.035, ry));
        }
        MeshShape::LipFull => {
            let w = ss(m.mouth_z - 0.018, m.mouth_z - 0.010, z)
                * (1.0 - ss(m.mouth_z + 0.008, m.mouth_z + 0.016, z))
                * (1.0 - ss(0.018, 0.028, ax))
                * (1.0 - ss(0.015, 0.03, ry));
            let dz = z - m.mouth_z;
            d[1] += -v * 0.012 * w;
            let sz = if dz < 0.0 { -1.0 } else if dz > 0.0 { 1.0 } else { 0.0 };
            d[2] += sz * v * 0.008 * w * ss(0.002, 0.006, dz.abs());
        }
        MeshShape::MouthWidth => {
            d[0] += x
                * v
                * ss(m.mouth_z - 0.02, m.mouth_z - 0.01, z)
                * (1.0 - ss(m.mouth_z + 0.01, m.mouth_z + 0.02, z))
                * (1.0 - ss(0.032, 0.045, ax))
                * (1.0 - ss(0.03, 0.05, ry));
        }
    }
}

/// True if any mesh-sculpt slider in `vals` is non-zero.
pub fn any_mesh_active(vals: &Values) -> bool {
    FACE_CTLS.iter().enumerate().any(|(i, c)| c.mesh.is_some() && vals.0[i] != 0.0)
}

/// Deforms all head vertices according to the active mesh sliders in `vals`, returning quantized 8-byte words.
pub fn deform_vertices(hdr: &HeadHeader, orig_words: &[u64], orig_pos: &[[f64; 3]], lm: &Landmarks, vals: &Values) -> Vec<u64> {
    let active: Vec<(MeshShape, f32)> = FACE_CTLS
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let shape = c.mesh?;
            let v = vals.0[i];
            (v != 0.0).then_some((shape, v))
        })
        .collect();
    if active.is_empty() {
        return orig_words.to_vec();
    }
    let mut out = Vec::with_capacity(orig_pos.len());
    for (i, &p) in orig_pos.iter().enumerate() {
        let pf = [p[0] as f32, p[1] as f32, p[2] as f32];
        let mut d = [0.0f32; 3];
        for &(shape, v) in &active {
            add_field(shape, v, pf, lm, &mut d);
        }
        if d == [0.0; 3] {
            out.push(orig_words[i]);
        } else {
            out.push(encode_pos(hdr, p[0] + d[0] as f64, p[1] + d[1] as f64, p[2] + d[2] as f64));
        }
    }
    out
}

/// Extracts only the 17 mesh slider values for change-detection.
pub fn mesh_signature(vals: &Values) -> Vec<u32> {
    FACE_CTLS
        .iter()
        .enumerate()
        .filter(|(_, c)| c.mesh.is_some())
        .map(|(i, _)| vals.0[i].to_bits())
        .collect()
}

/// What a head's position words hold right now, against the game's own words and the last words we wrote there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// Exactly the game's own words.
    Stock,
    /// Exactly what we last wrote.
    Ours,
    /// Anything else (a freed blob handed to another object, a reloaded head): never written over, the head is
    /// dropped and searched for again (Modmee facemesh.inc fm_holds; a freed blob keeps its header: two crashes 12-10).
    Foreign,
}

/// The whole word block read just before a write or restore. `ours` is the last write (None when we hold none).
pub fn held(now: &[u64], stock: &[u64], ours: Option<&[u64]>) -> Held {
    if now.len() != stock.len() {
        Held::Foreign
    } else if now == stock {
        Held::Stock
    } else if ours.is_some_and(|o| o == now) {
        Held::Ours
    } else {
        Held::Foreign
    }
}

/// The face values in memory belong to one model (`values_model`); they are written onto a head only while that is
/// the model of the ped the head belongs to (Modmee sculpt.inc 494-521: another character's values never land on this
/// head after a switch).
pub fn values_fit(values_model: u64, ped_model: Option<u64>) -> bool {
    values_model != 0 && ped_model == Some(values_model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_words() {
        let stock = [1u64, 2, 3];
        let ours = [1u64, 9, 3];
        assert_eq!(held(&stock, &stock, None), Held::Stock);
        assert_eq!(held(&stock, &stock, Some(&ours)), Held::Stock);
        assert_eq!(held(&ours, &stock, Some(&ours)), Held::Ours);
        assert_eq!(held(&ours, &stock, None), Held::Foreign);
        assert_eq!(held(&[1, 9, 4], &stock, Some(&ours)), Held::Foreign);
        assert_eq!(held(&[1, 2], &stock, None), Held::Foreign, "a shorter block is not this head");
    }

    #[test]
    fn values_belong_to_their_model() {
        assert!(values_fit(0xAA, Some(0xAA)));
        assert!(!values_fit(0xAA, Some(0xBB)), "after a switch the other character's values are not written");
        assert!(!values_fit(0, Some(0)), "nothing loaded");
        assert!(!values_fit(0xAA, None));
    }

    #[test]
    fn word_quantization_round_trip() {
        for &(a, b, c) in &[(0, 0, 0), (0x00ff_ffff, 0x00ff_ffff, 0xffff), (0x123456, 0xabcdef, 0x4321)] {
            let q = encode_word(a, b, c);
            assert_eq!(decode_word(q), (a, b, c));
        }
    }

    #[test]
    fn parse_header_and_deform_nose_and_chin() {
        let mut hdr_bytes = [0u8; 0x80];
        hdr_bytes[0..8].copy_from_slice(&FM_SIG_L0.to_le_bytes());
        // stream 1 offset = 0x80 + 1200 * 8 = 9728 => v = (9728 / 2) << 8 = 4864 << 8
        let s1 = (4864u32) << 8;
        hdr_bytes[4..8].copy_from_slice(&s1.to_le_bytes());
        let base = [0.40f32, -0.15f32, -0.12f32];
        let step = [1e-7f32, 1e-7f32, 1e-5f32];
        for i in 0..3 {
            hdr_bytes[0x60 + i * 4..0x64 + i * 4].copy_from_slice(&base[i].to_le_bytes());
            hdr_bytes[0x70 + i * 4..0x74 + i * 4].copy_from_slice(&step[i].to_le_bytes());
        }
        let hdr = parse_header(&hdr_bytes).unwrap();
        assert_eq!(hdr.count, 1200);

        // Synthetic head point cloud: nose tip at (0, -0.10, 0.58), chin menton at (0, -0.08, 0.50), plus fillers
        let mut pos = vec![[0.05, 0.0, 0.55]; 1200];
        pos[0] = [0.0, -0.10, 0.58]; // nose tip
        pos[1] = [0.0, -0.08, 0.50]; // menton (chin bottom)
        pos[2] = [0.045, -0.05, 0.58]; // cheekbone
        let orig_words: Vec<u64> = pos.iter().map(|p| encode_pos(&hdr, p[0], p[1], p[2])).collect();
        let lm = detect_landmarks(&pos).unwrap();
        assert!((lm.tip_y - (-0.10)).abs() < 1e-5);
        assert!((lm.m_z - 0.50).abs() < 1e-5);

        // Zero values: byte-identical
        let zero = Values::default();
        assert_eq!(deform_vertices(&hdr, &orig_words, &pos, &lm, &zero), orig_words);

        // Raise nose tip height (+5 mm) and push cheekbones out (+8 mm)
        let mut vals = Values::default();
        vals.set(crate::face::find("nose_u").unwrap(), 0.005);
        vals.set(crate::face::find("cheek_o").unwrap(), 0.008);
        let out = deform_vertices(&hdr, &orig_words, &pos, &lm, &vals);
        let p0 = decode_pos(&hdr, out[0]);
        assert!(p0[2] > pos[0][2] + 0.003, "nose tip should move up: {} vs {}", p0[2], pos[0][2]);
        let p2 = decode_pos(&hdr, out[2]);
        assert!(p2[0] > pos[2][0] + 0.001, "cheekbone should move outward: {} vs {}", p2[0], pos[2][0]);
    }

    #[test]
    fn only_a_face_shaped_mesh_has_landmarks() {
        // a flat sheet and a body-sized piece in the same vertex format are no heads
        let sheet: Vec<[f64; 3]> = (0..2000).map(|i| [f64::from(i % 50) * 0.01, 0.0, f64::from(i / 50) * 0.01]).collect();
        assert!(detect_landmarks(&sheet).is_none());
        let body: Vec<[f64; 3]> = (0..2000).map(|i| [0.0, if i == 0 { -0.3 } else { 0.0 }, f64::from(i) * 0.001]).collect();
        assert!(detect_landmarks(&body).is_none());
        assert!(detect_landmarks(&sheet[..900]).is_none(), "too few vertices");
    }
}
