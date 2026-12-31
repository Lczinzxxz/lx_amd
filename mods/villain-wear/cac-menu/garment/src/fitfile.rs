//! A fitted garment on disk (fit.mgf). The same file feeds the preview and the kit, so the preview shows the geometry
//! and colours that are equipped. Little endian, CRC-32 at the end, every count bounded. Port of Modmee 0.41.1
//! garment_studio/gs_fitfile.hpp (GPL-3.0-or-later).

use crate::fit::Adjust;
use crate::garment::{Kind, KINDS};
use crate::util::*;

pub const MGF_VERSION: u32 = 1;
pub const MGF_MAX_VERTICES: usize = 65535;
pub const MGF_MAX_TRIANGLES: usize = 65535;
pub const MGF_MAX_BODY: usize = 200_000;

#[derive(Clone, Debug)]
pub struct Fitted {
    pub sex: i32,
    pub kind: Kind,
    pub posed: bool,
    pub real_body: bool,
    pub pos: Vec<V3>,
    pub nrm: Vec<V3>,
    pub uv: Vec<V2>,
    pub region: Vec<u8>,
    pub weld: Vec<u32>,
    pub joint: Vec<[u32; 4]>,
    pub weight: Vec<[f32; 4]>,
    pub idx: Vec<u32>,
    /// Per region, from the source.
    pub auto_colours: Vec<[u8; 3]>,
    /// Per region, with the player's choices.
    pub colours: Vec<[u8; 3]>,
    pub region_area: Vec<f32>,
    /// The adjustments in these positions.
    pub adjust: Adjust,
    /// The garment's middle before the adjustments.
    pub centre: V3,
    /// A light copy of the body for the preview.
    pub body_pos: Vec<V3>,
    pub body_idx: Vec<u32>,
}

impl Default for Fitted {
    fn default() -> Self {
        Fitted {
            sex: 2,
            kind: Kind::Top,
            posed: false,
            real_body: false,
            pos: vec![],
            nrm: vec![],
            uv: vec![],
            region: vec![],
            weld: vec![],
            joint: vec![],
            weight: vec![],
            idx: vec![],
            auto_colours: vec![],
            colours: vec![],
            region_area: vec![],
            adjust: Adjust::default(),
            centre: [0.0; 3],
            body_pos: vec![],
            body_idx: vec![],
        }
    }
}

impl Fitted {
    pub fn triangles(&self) -> usize {
        self.idx.len() / 3
    }
}

/// Standard CRC-32 (zlib), as Modmee's crc32.
pub fn crc32(d: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in d {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adjust_floats(a: &Adjust, centre: V3) -> [f32; 13] {
    [a.size, a.width, a.depth, a.length, a.offset[0], a.offset[1], a.offset[2], a.yaw, a.pitch, a.roll, centre[0], centre[1], centre[2]]
}

pub fn mgf_write(f: &Fitted) -> Res<Vec<u8>> {
    let n = f.pos.len();
    if n > MGF_MAX_VERTICES || f.triangles() > MGF_MAX_TRIANGLES || f.colours.len() > 8 || f.body_pos.len() > MGF_MAX_BODY {
        return fail("internal: fitted garment too large");
    }
    if [f.nrm.len(), f.uv.len(), f.region.len(), f.weld.len(), f.joint.len(), f.weight.len()].iter().any(|l| *l != n) || f.auto_colours.len() != f.colours.len() {
        return fail("internal: fitted garment is inconsistent");
    }
    let mut d: Vec<u8> = b"MGF1".to_vec();
    let u = |d: &mut Vec<u8>, v: u32| d.extend_from_slice(&v.to_le_bytes());
    let fl = |d: &mut Vec<u8>, v: f32| d.extend_from_slice(&v.to_le_bytes());
    u(&mut d, MGF_VERSION);
    u(&mut d, f.sex as u32);
    u(&mut d, f.kind as u32);
    u(&mut d, u32::from(f.posed) | u32::from(f.real_body) << 1);
    u(&mut d, n as u32);
    u(&mut d, f.triangles() as u32);
    u(&mut d, f.colours.len() as u32);
    u(&mut d, f.body_pos.len() as u32);
    u(&mut d, (f.body_idx.len() / 3) as u32);
    for v in adjust_floats(&f.adjust, f.centre) {
        fl(&mut d, v);
    }
    for v in 0..n {
        for k in 0..3 {
            fl(&mut d, f.pos[v][k]);
        }
        for k in 0..3 {
            fl(&mut d, f.nrm[v][k]);
        }
        fl(&mut d, f.uv[v][0]);
        fl(&mut d, f.uv[v][1]);
        d.push(f.region[v]);
        u(&mut d, f.weld[v]);
        for k in 0..4 {
            u(&mut d, f.joint[v][k]);
        }
        for k in 0..4 {
            fl(&mut d, f.weight[v][k]);
        }
    }
    for &i in &f.idx {
        u(&mut d, i);
    }
    for r in 0..f.colours.len() {
        d.extend_from_slice(&f.auto_colours[r]);
        d.extend_from_slice(&f.colours[r]);
        fl(&mut d, f.region_area.get(r).copied().unwrap_or(0.0));
    }
    for p in &f.body_pos {
        for k in 0..3 {
            fl(&mut d, p[k]);
        }
    }
    for &i in &f.body_idx {
        u(&mut d, i);
    }
    let c = crc32(&d);
    u(&mut d, c);
    Ok(d)
}

pub fn mgf_read(d: &[u8]) -> Res<Fitted> {
    let damaged = || Error("the fitted garment file is damaged".into());
    if d.len() < 20 || &d[..4] != b"MGF1" || u32::from_le_bytes([d[4], d[5], d[6], d[7]]) != MGF_VERSION {
        return fail("the fitted garment file is not one of this version");
    }
    let tail = d.len() - 4;
    if crc32(&d[..tail]) != u32::from_le_bytes([d[tail], d[tail + 1], d[tail + 2], d[tail + 3]]) {
        return Err(damaged());
    }
    let mut at = 8usize;
    let u32r = |at: &mut usize| -> Res<u32> {
        let s = d.get(*at..*at + 4).ok_or_else(damaged)?;
        *at += 4;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let f32r = |at: &mut usize| -> Res<f32> {
        let s = d.get(*at..*at + 4).ok_or_else(damaged)?;
        *at += 4;
        let v = f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        if v.is_finite() { Ok(v) } else { Err(damaged()) }
    };
    let mut f = Fitted { sex: u32r(&mut at)? as i32, ..Fitted::default() };
    let (kind, flags, nv, nt, nr, nbv, nbt) = (u32r(&mut at)?, u32r(&mut at)?, u32r(&mut at)? as usize, u32r(&mut at)? as usize, u32r(&mut at)? as usize, u32r(&mut at)? as usize, u32r(&mut at)? as usize);
    if (f.sex != 1 && f.sex != 2) || kind as usize >= KINDS.len() || nv > MGF_MAX_VERTICES || nt > MGF_MAX_TRIANGLES || nr > 8 || nr == 0 || nbv > MGF_MAX_BODY || nbt > 2 * MGF_MAX_BODY {
        return Err(damaged());
    }
    f.kind = KINDS[kind as usize];
    f.posed = flags & 1 != 0;
    f.real_body = flags & 2 != 0;
    let mut a = [0.0f32; 13];
    for x in &mut a {
        *x = f32r(&mut at)?;
    }
    f.adjust = Adjust { size: a[0], width: a[1], depth: a[2], length: a[3], offset: [a[4], a[5], a[6]], yaw: a[7], pitch: a[8], roll: a[9] };
    f.centre = [a[10], a[11], a[12]];
    let need = nv * (24 + 8 + 1 + 4 + 16 + 16) + nt * 12 + nr * 10 + nbv * 12 + nbt * 12 + 4;
    if d.len() - at != need {
        return fail("the fitted garment file is damaged (size)");
    }
    for _ in 0..nv {
        let mut p = [0.0; 3];
        let mut n = [0.0; 3];
        for x in &mut p {
            *x = f32r(&mut at)?;
        }
        for x in &mut n {
            *x = f32r(&mut at)?;
        }
        f.pos.push(p);
        f.nrm.push(n);
        f.uv.push([f32r(&mut at)?, f32r(&mut at)?]);
        let r = d[at];
        at += 1;
        if r as usize >= nr {
            return fail("the fitted garment file is damaged (region)");
        }
        f.region.push(r);
        f.weld.push(u32r(&mut at)?);
        let mut j = [0u32; 4];
        let mut w = [0.0f32; 4];
        for x in &mut j {
            *x = u32r(&mut at)?;
        }
        for x in &mut w {
            *x = f32r(&mut at)?;
        }
        f.joint.push(j);
        f.weight.push(w);
    }
    for _ in 0..nt * 3 {
        let i = u32r(&mut at)?;
        if i as usize >= nv {
            return fail("the fitted garment file is damaged (triangle)");
        }
        f.idx.push(i);
    }
    for _ in 0..nr {
        f.auto_colours.push([d[at], d[at + 1], d[at + 2]]);
        f.colours.push([d[at + 3], d[at + 4], d[at + 5]]);
        at += 6;
        f.region_area.push(f32r(&mut at)?);
    }
    for _ in 0..nbv {
        f.body_pos.push([f32r(&mut at)?, f32r(&mut at)?, f32r(&mut at)?]);
    }
    for _ in 0..nbt * 3 {
        let i = u32r(&mut at)?;
        if i as usize >= nbv {
            return fail("the fitted garment file is damaged (body)");
        }
        f.body_idx.push(i);
    }
    Ok(f)
}

/// The preview while a slider moves: the last exact fit with the new adjustments applied in place of the old.
/// Approximate (the clearance push of the old fit stays); the exact fit follows from the background fit.
pub fn readjust(pos: &mut [V3], centre: V3, from: &Adjust, to: &Adjust) {
    let s0 = [from.size * from.width, from.size * from.depth, from.size * from.length];
    let s1 = [to.size * to.width, to.size * to.depth, to.size * to.length];
    let (r0, r1) = (rot_euler(from.yaw, from.pitch, from.roll), rot_euler(to.yaw, to.pitch, to.roll));
    for p in pos.iter_mut() {
        let d = sub(sub(*p, from.offset), centre);
        // transpose of r0
        let mut d = [dot([r0[0][0], r0[1][0], r0[2][0]], d), dot([r0[0][1], r0[1][1], r0[2][1]], d), dot([r0[0][2], r0[1][2], r0[2][2]], d)];
        for k in 0..3 {
            d[k] = d[k] / s0[k].max(1e-3) * s1[k];
        }
        *p = add(add(centre, turned(&r1, d)), to.offset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Fitted {
        Fitted {
            sex: 1,
            kind: Kind::Bottom,
            posed: true,
            pos: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            nrm: vec![[0.0, 0.0, 1.0]; 3],
            uv: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            region: vec![0, 1, 1],
            weld: vec![0, 1, 2],
            joint: vec![[7, 0, 0, 0]; 3],
            weight: vec![[1.0, 0.0, 0.0, 0.0]; 3],
            idx: vec![0, 1, 2],
            auto_colours: vec![[1, 2, 3], [4, 5, 6]],
            colours: vec![[7, 8, 9], [4, 5, 6]],
            region_area: vec![0.5, 0.25],
            adjust: Adjust { size: 1.2, ..Adjust::default() },
            centre: [0.1, 0.2, 0.3],
            body_pos: vec![[0.0; 3], [1.0, 1.0, 1.0], [0.0, 1.0, 0.0]],
            body_idx: vec![0, 1, 2],
            ..Fitted::default()
        }
    }

    #[test]
    fn crc_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn write_read_round_trip_and_damage() {
        let f = sample();
        let d = mgf_write(&f).unwrap();
        let g = mgf_read(&d).unwrap();
        assert_eq!((g.sex, g.kind, g.posed, g.real_body), (1, Kind::Bottom, true, false));
        assert_eq!((g.pos.clone(), g.idx.clone(), g.joint.clone()), (f.pos.clone(), f.idx.clone(), f.joint.clone()));
        assert_eq!(g.colours, f.colours);
        assert_eq!(g.adjust, f.adjust);
        assert_eq!(g.body_idx, f.body_idx);
        let mut bad = d.clone();
        bad[40] ^= 1;
        assert!(mgf_read(&bad).is_err());
        assert!(mgf_read(&d[..d.len() - 5]).is_err());
        assert!(mgf_read(b"MGF1").is_err());
        // an index past the vertices with a valid CRC is refused
        let mut g2 = sample();
        g2.idx = vec![0, 1, 9];
        assert!(mgf_read(&mgf_write(&g2).unwrap()).is_err());
    }

    #[test]
    fn readjust_moves_to_the_new_adjustments() {
        let centre = [0.0; 3];
        let from = Adjust::default();
        let to = Adjust { size: 2.0, offset: [0.0, 0.0, 1.0], ..Adjust::default() };
        let mut p = vec![[1.0, 0.0, 0.0]];
        readjust(&mut p, centre, &from, &to);
        assert!((p[0][0] - 2.0).abs() < 1e-5 && (p[0][2] - 1.0).abs() < 1e-5);
        readjust(&mut p, centre, &to, &from);
        assert!((p[0][0] - 1.0).abs() < 1e-5 && p[0][2].abs() < 1e-5);
    }
}
