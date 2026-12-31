//! Painted strand colour maps, the pure part: one colour per strand group and segment of a colour set.
//!
//! Ported from Modmee Character Editor 0.31.16 `haircol.inc` / `haircol_game.inc` (KLVS and Z-ROX,
//! GPL-3.0-or-later; credit "KLVS and Z-ROX"): `HcMapColours`, `HcPick`, `hc_strand`, `hc_palette` (mapped part),
//! `hc_paint`, `hc_ramp_image(exact)`, and the isolation check of `hc_check_snapshot`. Reimplemented in Rust from what
//! that code does; nothing here touches the game.
//!
//! A set's four ramps are four strand groups (Modmee: "All hair or a strand group, then Full length, Roots, Upper,
//! Lower or Tips. The effect depends on which groups the hairstyle uses"). A map holds the 16 root-to-tip colours of
//! each group as the game draws them; the four anchors are colours 0, 5, 10 and 15 (Roots, Upper, Lower, Tips).
//! Painting an anchor re-mixes only the colours next to it, so the other groups and the other end of the strand keep
//! their own (even non-linear) colours. `strand_zones_logic` uses the group side (one zone per group); the Hair tab
//! panel can use both once its file format carries a map (cac-menu findings/EM-fur-strand-zones.md, open item).

use cac_body_pure::haircol as hc;

/// The rendered colours of a set: `[group][root .. tip]`, packed like the game's (`hc::pack`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapColours {
    pub px: [[u32; 16]; 4],
}

impl Default for MapColours {
    fn default() -> Self {
        MapColours { px: [[0; 16]; 4] }
    }
}

/// What a paint touches: group 0 = all groups, 1..=4 one group (ramp group-1); part 0 = full length,
/// 1..=4 Roots / Upper / Lower / Tips (anchor colour 5 * (part-1)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pick {
    pub group: u8,
    pub part: u8,
}

pub const PART_LABELS: [&str; 5] = ["Full length", "Roots", "Upper", "Lower", "Tips"];
pub const GROUP_LABELS: [&str; 5] = ["All hair", "Group 1", "Group 2", "Group 3", "Group 4"];

/// Modmee `hc_strand`: a group's streak lift (groups 1 and 3 lighter, 2 darker, 0 as picked), `streak` 0..100.
pub fn strand(x: f32, group: usize, streak: i32) -> f32 {
    const LIFT: [f32; 4] = [0.0, 0.55, -0.45, 0.25];
    let a = LIFT[group.min(3)] * (streak.clamp(0, 100) as f32 / 100.0);
    (if a >= 0.0 { x + (1.0 - x) * a * 0.6 } else { x * (1.0 + a) }).clamp(0.0, 1.0)
}

pub fn unpack(p: u32) -> [f32; 3] {
    [0, 1, 2].map(|ch| ((p >> (8 * ch)) & 255) as f32 / 255.0)
}

/// Modmee `hc_palette` for a colour without a map: its four ramps baked.
pub fn palette_of(c: &hc::HairCol) -> MapColours {
    let st = hc::stops(c);
    let mut out = MapColours::default();
    for r in 0..4 {
        out.px[r] = hc::bake_ramp(&st[r]).0;
    }
    out
}

/// Modmee `hc_palette` for a map: tips and streaks on top of the painted colours (none: the map as it is).
pub fn palette_of_map(map: &MapColours, tip: Option<[f32; 3]>, streak: i32) -> MapColours {
    if tip.is_none() && streak == 0 {
        return *map;
    }
    let mut out = *map;
    for r in 0..4 {
        for j in 0..16 {
            let mut rgb = unpack(map.px[r][j]);
            let w = if tip.is_some() { j as f32 / 15.0 } else { 0.0 };
            let t = tip.unwrap_or(rgb);
            for ch in 0..3 {
                rgb[ch] = strand(rgb[ch] + w * (t[ch] - rgb[ch]), r, streak);
            }
            out.px[r][j] = hc::pack(rgb);
        }
    }
    out
}

/// Modmee `hc_paint` on a map: `rgb` onto the picked groups and segment. Full length fills the row; an anchor is
/// set and only the colours within 4 of it re-mixed from the row's four anchors (the game's mixing, `hc::bake_ramp`).
/// `Pick::default()` (all hair, full length) fills every row.
pub fn paint(map: &mut MapColours, pick: Pick, rgb: [f32; 3]) -> bool {
    if pick.group > 4 || pick.part > 4 {
        return false;
    }
    let packed = hc::pack(rgb);
    for r in 0..4 {
        if pick.group != 0 && pick.group as usize != r + 1 {
            continue;
        }
        let row = &mut map.px[r];
        if pick.part == 0 {
            *row = [packed; 16];
            continue;
        }
        let i = pick.part as usize - 1;
        let mut st = [[0f32; 3]; 4];
        for (a, s) in st.iter_mut().enumerate() {
            *s = unpack(row[5 * a]);
        }
        st[i] = rgb;
        let (baked, _) = hc::bake_ramp(&st);
        let lo = (5 * i).saturating_sub(4);
        let hi = (5 * i + 4).min(15);
        row[lo..=hi].copy_from_slice(&baked[lo..=hi]);
        row[5 * i] = packed;
    }
    true
}

/// Modmee `hc_ramp_image(exact)`: a ramp node of ours that holds exactly these 16 colours (the anchors as its stops,
/// the average as the game's: mean in linear light, gamma 2.4). Same layout as `hc::ramp_node_image`.
pub fn ramp_node_image_exact(name: u32, px: &[u32; 16], curve: &[u8; hc::CURVE_LEN]) -> ([u8; hc::RAMP_NODE], u32) {
    let mut stops = [[0f32; 3]; 4];
    for (a, s) in stops.iter_mut().enumerate() {
        *s = unpack(px[5 * a]);
    }
    let (mut img, _) = hc::ramp_node_image(name, &stops, curve);
    let mut sum = [0f32; 3];
    for p in px {
        let c = unpack(*p);
        for ch in 0..3 {
            sum[ch] += c[ch].powf(2.4);
        }
    }
    let avg = hc::pack(sum.map(|s| (s / 16.0).powf(1.0 / 2.4)));
    let rec = hc::RAMP_REC;
    for (j, p) in px.iter().enumerate() {
        let at = rec + hc::R_PX + j * 4;
        img[at..at + 4].copy_from_slice(&p.to_le_bytes());
    }
    img[rec + hc::R_AVG..rec + hc::R_AVG + 4].copy_from_slice(&avg.to_le_bytes());
    (img, avg)
}

/// Modmee `hc_check_snapshot`, the pure half: on a copy of a live map, paints each group's each anchor and counts
/// the edits that changed only that anchor's neighbourhood. Returns (distinct rows, isolated edits of 16).
pub fn isolation_check(base: &MapColours) -> (usize, usize) {
    let mut distinct = 0;
    let mut passed = 0;
    let magenta = hc::rgb(300, 100, 100);
    for r in 0..4 {
        distinct += (0..r).all(|k| base.px[r] != base.px[k]) as usize;
        for i in 0..4 {
            let mut t = *base;
            paint(&mut t, Pick { group: r as u8 + 1, part: i as u8 + 1 }, magenta);
            let mut ok = t.px[r][i * 5] == hc::pack(magenta);
            for k in 0..4 {
                for j in 0..16 {
                    if k != r || (j as i32 - (i * 5) as i32).abs() >= 5 {
                        ok &= base.px[k][j] == t.px[k][j];
                    }
                }
            }
            passed += ok as usize;
        }
    }
    (distinct, passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wolf_like() -> MapColours {
        let mut m = MapColours::default();
        let rows = [[0.75, 0.08, 0.07], [0.9, 0.22, 0.35], [0.07, 0.07, 0.07], [0.3, 0.3, 0.3]];
        for (r, c) in rows.iter().enumerate() {
            let tip = [c[0] * 0.5, c[1] * 0.5, c[2] * 0.5];
            m.px[r] = hc::bake_ramp(&[*c, *c, tip, tip]).0;
        }
        m
    }

    #[test]
    fn strand_lift() {
        assert_eq!(strand(0.5, 0, 100), 0.5);
        assert!((strand(0.5, 1, 100) - (0.5 + 0.5 * 0.55 * 0.6)).abs() < 1e-6);
        assert!((strand(0.5, 2, 100) - 0.5 * 0.55).abs() < 1e-6);
        assert_eq!(strand(0.5, 3, 0), 0.5);
        assert_eq!(strand(1.0, 1, 100), 1.0);
    }

    #[test]
    fn paint_is_isolated() {
        let base = wolf_like();
        assert_eq!(isolation_check(&base), (4, 16));
        let mut m = base;
        paint(&mut m, Pick { group: 2, part: 0 }, [1.0, 1.0, 1.0]);
        assert_eq!(m.px[1], [hc::pack([1.0; 3]); 16]);
        assert_eq!((m.px[0], m.px[2], m.px[3]), (base.px[0], base.px[2], base.px[3]));
        let mut all = base;
        paint(&mut all, Pick::default(), [0.0, 0.0, 1.0]);
        assert!(all.px.iter().all(|r| *r == [hc::pack([0.0, 0.0, 1.0]); 16]));
        assert!(!paint(&mut all, Pick { group: 5, part: 0 }, [0.0; 3]));
    }

    #[test]
    fn map_palette_and_plain() {
        let c = hc::HairCol { on: true, ..hc::HairCol::default() };
        let p = palette_of(&c);
        assert_eq!(palette_of_map(&p, None, 0), p);
        let tipped = palette_of_map(&p, Some([1.0, 1.0, 1.0]), 0);
        assert_eq!(tipped.px[0][0], p.px[0][0]);
        assert_eq!(tipped.px[0][15], hc::pack([1.0; 3]));
        let streaked = palette_of_map(&p, None, 100);
        assert_eq!(streaked.px[0], p.px[0]);
        assert_ne!(streaked.px[1], p.px[1]);
    }

    #[test]
    fn exact_image_holds_the_colours() {
        let m = wolf_like();
        let curve = [3u8; hc::CURVE_LEN];
        let (img, avg) = ramp_node_image_exact(0x1234_5678, &m.px[1], &curve);
        let rec = hc::RAMP_REC;
        for j in 0..16 {
            let at = rec + hc::R_PX + j * 4;
            assert_eq!(u32::from_le_bytes(img[at..at + 4].try_into().unwrap()), m.px[1][j]);
        }
        assert_eq!(u32::from_le_bytes(img[rec + hc::R_AVG..rec + hc::R_AVG + 4].try_into().unwrap()), avg);
        assert_eq!(u32::from_le_bytes(img[0..4].try_into().unwrap()), 0x1234_5678);
        // a ramp the game's way gives the same node as the exact one of its own colours (within rounding)
        let st = [[0.2, 0.4, 0.6]; 4];
        let (plain, pavg) = hc::ramp_node_image(7, &st, &curve);
        let (exact, eavg) = ramp_node_image_exact(7, &hc::bake_ramp(&st).0, &curve);
        assert_eq!(plain[rec + hc::R_PX..rec + hc::R_PX + 64], exact[rec + hc::R_PX..rec + hc::R_PX + 64]);
        let d = |a: u32, b: u32| (0..3).all(|ch| (((a >> (8 * ch)) & 255) as i32 - ((b >> (8 * ch)) & 255) as i32).abs() <= 1);
        assert!(d(pavg, eavg));
    }
}
