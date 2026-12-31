//! Garment kinds and the working mesh shared by colours, fitting and weights. Port of Modmee 0.41.1
//! garment_studio/gs_garment.hpp (GPL-3.0-or-later). The donor catalogue records are phase 2.

use crate::util::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Top = 0,
    Full,
    Bottom,
    Shoes,
    Hat,
    Glasses,
    Bag,
    Vest,
}

pub const KINDS: [Kind; 8] = [Kind::Top, Kind::Full, Kind::Bottom, Kind::Shoes, Kind::Hat, Kind::Glasses, Kind::Bag, Kind::Vest];

impl Kind {
    pub fn key(self) -> &'static str {
        ["top", "full", "bottom", "shoes", "hat", "glasses", "bag", "vest"][self as usize]
    }
    pub fn label(self) -> &'static str {
        ["Top", "Dress or full body", "Bottoms", "Shoes", "Hat", "Glasses", "Bag", "Open vest"][self as usize]
    }
    pub fn from_key(s: &str) -> Option<Kind> {
        KINDS.iter().copied().find(|k| k.key() == s)
    }
    /// Hats and glasses move as one piece.
    pub fn rigid(self) -> bool {
        matches!(self, Kind::Hat | Kind::Glasses)
    }
}

/// The catalogue records the AutoFit converter adds imports as (autokit.py DONORS): one base state each (the open
/// vest has four). Hash of the donor piece, drawable stem tail per body. Hashes cross-checked with VW's wear catalogue.
#[derive(Clone, Copy, Debug)]
pub struct Donor {
    pub host: &'static str,
    /// Donor catalogue hash: men, women.
    pub kit: [&'static str; 2],
    /// Drawable stem tail: men, women.
    pub suffix: [&'static str; 2],
    /// 1: _full; 4: c_full, c_alt_00, o_full, o_alt_00.
    pub parts: usize,
}

pub fn donor_of(k: Kind) -> Donor {
    match k {
        Kind::Glasses => Donor { host: "specssquare", kit: ["4dc56ee4", "0b54bd31"], suffix: ["005_regular_ws00", "001_regular_ws00"], parts: 1 },
        Kind::Hat => Donor { host: "hatbucket", kit: ["0f101adb", "e0015283"], suffix: ["000_regular_ws00", "000_regular_ws00"], parts: 1 },
        Kind::Shoes => Donor { host: "shoesflipflops", kit: ["8b7838ce", "158174ae"], suffix: ["006_low_fh", "007_low_fh"], parts: 1 },
        Kind::Bottom => Donor { host: "shortsjeans", kit: ["76cfa829", "e2955ec1"], suffix: ["000_slim_lw_mid", "018_slim_hw_high"], parts: 1 },
        Kind::Bag => Donor { host: "backpacktank", kit: ["23a7d962", "a31df94a"], suffix: ["000_regular_ws00", "000_regular_ws00"], parts: 1 },
        Kind::Vest => Donor { host: "gilethivis", kit: ["d8e81250", "a788022a"], suffix: ["000_regular", "000_regular"], parts: 4 },
        _ => Donor { host: "tanktopcasual", kit: ["4336a5cf", "28948af1"], suffix: ["001_regular_un", "023_disheveled_un"], parts: 1 },
    }
}

pub fn sex_tag(sex: i32) -> &'static str {
    if sex == 2 { "fr1" } else { "mr1" }
}
pub fn lead_name(sex: i32) -> &'static str {
    if sex == 2 { "Lucia" } else { "Jason" }
}

#[derive(Clone, Debug, Default)]
pub struct Work {
    pub pos: Vec<V3>,
    pub nrm: Vec<V3>,
    pub uv: Vec<V2>,
    pub idx: Vec<u32>,
    /// Source part per vertex.
    pub part: Vec<u16>,
    /// Source skin per vertex (bones of the source).
    pub sj: Vec<[u16; 8]>,
    pub sw: Vec<[f32; 8]>,
    /// Per triangle, sRGB.
    pub tri_colour: Vec<[u8; 3]>,
    /// Per vertex: -1 unknown, 0 trunk, 1/2 arms, 3/4 legs.
    pub limb: Vec<i8>,
    /// Per vertex after painting (0..7).
    pub region: Vec<u8>,
    /// Welded id per vertex.
    pub weld: Vec<u32>,
    pub nweld: u32,
    pub any_uv: bool,
    pub skinned: bool,
}

impl Work {
    pub fn triangles(&self) -> usize {
        self.idx.len() / 3
    }
}

/// Welded ids by position (a key of about a tenth of a millimetre).
pub fn weld(w: &mut Work) {
    let mut at: HashMap<u64, u32> = HashMap::with_capacity(w.pos.len() * 2);
    w.weld = vec![0; w.pos.len()];
    w.nweld = 0;
    for v in 0..w.pos.len() {
        let mut key: u64 = 1_469_598_103_934_665_603;
        for k in 0..3 {
            let q = (f64::from(w.pos[v][k]) * 10000.0).round() as i64;
            key = (key ^ q as u64).wrapping_mul(1_099_511_628_211);
        }
        let n = w.nweld;
        let id = *at.entry(key).or_insert_with(|| n);
        if id == n {
            w.nweld += 1;
        }
        w.weld[v] = id;
    }
}

/// Unique edges between welded ids.
pub fn welded_edges(w: &Work) -> Vec<(u32, u32)> {
    let mut e = Vec::with_capacity(w.idx.len());
    for t in w.idx.chunks_exact(3) {
        for k in 0..3 {
            let (mut a, mut b) = (w.weld[t[k] as usize], w.weld[t[(k + 1) % 3] as usize]);
            if a == b {
                continue;
            }
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            e.push((a, b));
        }
    }
    e.sort_unstable();
    e.dedup();
    e
}

pub fn tri_area(a: V3, b: V3, c: V3) -> f32 {
    0.5 * len(cross(sub(b, a), sub(c, a)))
}

/// Smooth normals over welded vertices.
pub fn normals(w: &mut Work) {
    let mut acc = vec![[0.0f32; 3]; w.nweld as usize];
    for t in w.idx.chunks_exact(3) {
        let f = cross(sub(w.pos[t[1] as usize], w.pos[t[0] as usize]), sub(w.pos[t[2] as usize], w.pos[t[0] as usize]));
        for &i in t {
            let a = &mut acc[w.weld[i as usize] as usize];
            *a = add(*a, f);
        }
    }
    w.nrm = (0..w.pos.len()).map(|v| unit(acc[w.weld[v] as usize])).collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weld_joins_coincident_vertices_and_normals_agree() {
        let mut w = Work {
            pos: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.00001]],
            idx: vec![0, 1, 2, 3, 2, 1],
            ..Work::default()
        };
        weld(&mut w);
        assert_eq!(w.nweld, 3);
        assert_eq!(w.weld[0], w.weld[3]);
        assert_eq!(welded_edges(&w).len(), 3);
        normals(&mut w);
        assert_eq!(w.nrm[0], w.nrm[3]);
    }

    #[test]
    fn kind_keys_round_trip() {
        for k in KINDS {
            assert_eq!(Kind::from_key(k.key()), Some(k));
        }
        assert!(Kind::from_key("cape").is_none());
    }
}
