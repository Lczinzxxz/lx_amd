//! The game's tint palettes for the Fur tab's zone colours (findings/DD-fur-materials.md section 12). A zone-mapped
//! item's metaped record names a palette (+0x1c = joaat of the palette's name) and three rows of it (+0x20..+0x22,
//! the tint bytes). `villain-wear-fur-palette.tsv` (built from the user's own files by
//! `tools/furmat/tint_palettes.py --menu`, never shipped) lists every row of the palettes the tab offers:
//! `palette  hash  row  mid  dark  light  family  name  items`, colours as `rrggbb`, `items` = comma-separated item
//! ids whose record uses the row. This module reads it, groups the rows by colour family for the picker, and snaps a
//! free colour from the wheel to the nearest row when the target has no free-RGB route.
//!
//! Optional `@zones  item  b0  b1  b2` lines (hex) give an item's tint bytes in record order (+0x20 = Zone 0 =
//! plain area, +0x21 = Zone 1 = red layer, +0x22 = Zone 2 = blue layer). The `items` column cannot carry that order
//! (it only says which rows an item uses), so without these lines the picker's start for a multi-row item is a guess
//! (findings/EF-furry-colourways.md bug C5).

use std::collections::BTreeMap;

/// Palette used when an item names none (suits and tails use it: DI-sources-refresh section 4).
pub const DEFAULT_PALETTE: &str = "ped_tint_garment_vibrant";

/// Hair tint palette (256 rows) used by the Hair tab's "Any colour" swatch deck.
pub const HAIR_PALETTE: &str = "ped_tint_hair";

/// Row 0xff is `NOT_A_ROW` (modkit proved it renders the raw untinted zone mask on Zone 0 and disables Zone 1/2).
pub const NOT_A_ROW: u8 = 0xff;

/// Colour family display order (neutrals, natural browns, then hues around the rainbow).
pub const FAMILY_ORDER: [&str; 12] = ["black", "grey", "white", "brown", "red", "copper", "golden", "green", "teal", "blue", "purple", "pink"];

/// One row of a palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swatch {
    /// The tint byte (record +0x20..+0x22 value).
    pub row: u8,
    /// Colour at the zone maps' usual shade (green about 115), the colour the picker shows.
    pub mid: [u8; 3],
    pub dark: [u8; 3],
    pub light: [u8; 3],
    pub family: String,
    /// Display name, made unique inside its palette ("Grey", "Grey 2").
    pub label: String,
    /// Hash of the palette this row belongs to (record +0x1c), so a deck mixing palettes can tell rows apart.
    pub palette: u32,
    /// Items whose record uses this row (can be empty).
    pub items: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub name: String,
    /// joaat of the lower-case name = record +0x1c.
    pub hash: u32,
    pub rows: Vec<Swatch>,
}

/// A colour choice for a zone: a free colour, or a palette row (the only form the record route can write).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Free([u8; 4]),
    Row { palette: u32, row: u8, shown: [u8; 3] },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaletteTable {
    palettes: Vec<Palette>,
    /// `@zones` lines: item -> tint bytes (Z0, Z1, Z2) in record order.
    zones: BTreeMap<u32, [u8; 3]>,
}

/// Picker title of a palette: `ped_tint_garment_vibrant` -> "Garment vibrant".
pub fn palette_title(name: &str) -> String {
    let rest = name.strip_prefix("ped_tint_").unwrap_or(name).replace('_', " ");
    let mut c = rest.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn rgb(s: &str) -> Option<[u8; 3]> {
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn srgb_to_lin(u: u8) -> f32 {
    let x = u as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Bjorn Ottosson's OKLab (L in 0..1, a/b roughly -0.4..0.4) for perceptual shade sorting and nearest-row snapping.
pub fn srgb_to_oklab(c: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]));
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_55 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Squared perceptual OKLab distance (`deltaE_ok^2`, monotonic with `deltaE_ok`).
/// OKLab distance under which two deck swatches count as the same colour (`PaletteTable::deck`).
pub const DECK_DEDUP_DELTA: f32 = 0.04;

fn oklab_lab_dist2(x: [f32; 3], y: [f32; 3]) -> f32 {
    let (dl, da, db) = (x[0] - y[0], x[1] - y[1], x[2] - y[2]);
    dl * dl + da * da + db * db
}

pub fn oklab_dist2(a: [u8; 3], b: [u8; 3]) -> f32 {
    oklab_lab_dist2(srgb_to_oklab(a), srgb_to_oklab(b))
}

/// The one deck section's label.
pub const DECK_LABEL: &str = "Colours";
/// OKLab chroma below this reads as a grey (white, greys, black first in the deck).
const DECK_GREY_CHROMA: f32 = 0.03;

/// The deck's order (owner 12-12: "organize the swatches by hue and saturation/brightness"): greys and near-blacks light
/// to dark, then the colours by hue from red through orange, yellow, green, blue and purple to pink (OKLab hue, red at
/// the start) in 12 steps of 30 degrees; within a hue the vivid shades, then the medium, then the muted
/// (`DECK_CHROMA_TIERS`), each light to dark.
pub fn deck_order(c: [u8; 3]) -> (u8, u16, u8, std::cmp::Reverse<u32>) {
    let lab = srgb_to_oklab(c);
    let l = (lab[0].clamp(0.0, 1.0) * 10_000.0).round() as u32;
    let chroma = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    if chroma < DECK_GREY_CHROMA || lab[0] < DECK_BLACK_L {
        return (0, 0, 0, std::cmp::Reverse(l));
    }
    // OKLab red sits near 20 degrees: start the wheel just below it so pinks end the deck
    let hue = (lab[2].atan2(lab[1]).to_degrees() - 10.0).rem_euclid(360.0);
    let tier = DECK_CHROMA_TIERS.iter().position(|t| chroma >= *t).unwrap_or(DECK_CHROMA_TIERS.len()) as u8;
    (1, (hue / 30.0) as u16, tier, std::cmp::Reverse(l))
}

/// OKLab chroma at or above each: vivid, then medium; below the last, muted.
const DECK_CHROMA_TIERS: [f32; 2] = [0.13, 0.07];
/// OKLab lightness below this reads as black whatever its tint (with the greys).
const DECK_BLACK_L: f32 = 0.22;

fn oklab_sort_key(c: [u8; 3]) -> (std::cmp::Reverse<u32>, std::cmp::Reverse<u32>, u16) {
    let lab = srgb_to_oklab(c);
    let l = (lab[0].clamp(0.0, 1.0) * 10_000.0).round() as u32;
    let chroma = ((lab[1] * lab[1] + lab[2] * lab[2]).sqrt() * 10_000.0).round() as u32;
    let hue = (lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0) * 10.0).round() as u16;
    (std::cmp::Reverse(l), std::cmp::Reverse(chroma), hue)
}

impl PaletteTable {
    /// Reads the file; returns the table and the line numbers that did not parse. Palettes keep file order.
    pub fn parse(text: &str) -> (PaletteTable, Vec<usize>) {
        let mut t = PaletteTable::default();
        let mut bad = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.first().map(|x| x.trim()) == Some("@zones") {
                let z = (|| {
                    let item = u32::from_str_radix(f.get(1)?.trim(), 16).ok()?;
                    let b = |k: usize| f.get(k).and_then(|x| u8::from_str_radix(x.trim(), 16).ok());
                    Some((item, [b(2)?, b(3)?, b(4)?]))
                })();
                match z {
                    Some((item, rows)) => {
                        t.zones.insert(item, rows);
                    }
                    None => bad.push(n + 1),
                }
                continue;
            }
            let row = (|| {
                let name = f.first()?.trim();
                let hash = u32::from_str_radix(f.get(1)?.trim(), 16).ok()?;
                let row = u8::from_str_radix(f.get(2)?.trim(), 16).ok()?;
                let items = f.get(8).map_or_else(Vec::new, |s| s.split(',').filter_map(|x| u32::from_str_radix(x.trim(), 16).ok()).collect());
                let s = Swatch {
                    row,
                    mid: rgb(f.get(3)?.trim())?,
                    dark: rgb(f.get(4)?.trim())?,
                    light: rgb(f.get(5)?.trim())?,
                    family: f.get(6)?.trim().to_string(),
                    label: f.get(7)?.trim().to_string(),
                    items,
                    palette: hash,
                };
                (!name.is_empty() && !s.family.is_empty() && !s.label.is_empty()).then(|| (name.to_string(), hash, s))
            })();
            let Some((name, hash, s)) = row else {
                bad.push(n + 1);
                continue;
            };
            if s.row == NOT_A_ROW {
                continue;
            }
            let at = match t.palettes.iter().position(|p| p.hash == hash) {
                Some(i) => i,
                None => {
                    t.palettes.push(Palette { name, hash, rows: Vec::new() });
                    t.palettes.len() - 1
                }
            };
            let p = &mut t.palettes[at];
            if !p.rows.iter().any(|r| r.row == s.row) {
                p.rows.push(s);
            }
        }
        for p in &mut t.palettes {
            let mut seen: BTreeMap<String, u32> = BTreeMap::new();
            for r in &mut p.rows {
                let c = seen.entry(r.label.clone()).or_insert(0);
                *c += 1;
                if *c > 1 {
                    r.label = format!("{} {}", r.label, c);
                }
            }
        }
        (t, bad)
    }

    pub fn is_empty(&self) -> bool {
        self.palettes.is_empty()
    }

    pub fn palettes(&self) -> &[Palette] {
        &self.palettes
    }

    pub fn by_hash(&self, hash: u32) -> Option<&Palette> {
        self.palettes.iter().find(|p| p.hash == hash)
    }

    /// Exact swatch for `(palette, row)` in this table (None for `NOT_A_ROW` or unknown palette/row).
    pub fn row(&self, palette: u32, row: u8) -> Option<&Swatch> {
        if row == NOT_A_ROW {
            return None;
        }
        self.by_hash(palette)?.rows.iter().find(|r| r.row == row)
    }

    pub fn by_name(&self, name: &str) -> Option<&Palette> {
        self.palettes.iter().find(|p| p.name == name)
    }

    /// The game's hair tint palette (`ped_tint_hair`), when loaded.
    pub fn hair_palette(&self) -> Option<&Palette> {
        self.by_name(HAIR_PALETTE)
    }

    /// The palette that explicitly lists `item` in one of its rows (no fallback to `DEFAULT_PALETTE`).
    /// Baked items (`+0x1c = 0xfcef23e3`) are absent from all tint palettes, so this returns None for them.
    pub fn palette_owned_by_item(&self, item: u32) -> Option<&Palette> {
        self.palettes.iter().find(|p| p.rows.iter().any(|r| r.items.contains(&item)))
    }

    /// An item's tint bytes (Z0, Z1, Z2) in record order, when the file has an `@zones` line for it.
    pub fn item_zones(&self, item: u32) -> Option<[u8; 3]> {
        self.zones.get(&item).copied()
    }

    /// Every palette except `ped_tint_hair` (the garment and generic palettes), in file order.
    pub fn garment_palettes(&self) -> impl Iterator<Item = &Palette> {
        self.palettes.iter().filter(|p| p.name != HAIR_PALETTE)
    }

    /// The swatch deck both colour pickers (Hair "Any colour" and the Fur zone picker) show (owner 12-11): first one
    /// section per garment palette (file order, titled by `palette_title`, its rows in that palette's own
    /// family-then-shade order from `groups`), then `ped_tint_hair` by colour family in `FAMILY_ORDER`.
    /// Section labels are unique (palette titles are capitalised, family names are lower case).
    ///
    /// Duplicates are left out (owner 12-11: 1530 swatches, many the same colour, "distracting"): walking the deck in
    /// that order, a swatch whose colour lies within `DECK_DEDUP_DELTA` (OKLab distance) of one already shown is
    /// dropped, so the first palette that has a colour keeps it. With the real file this leaves about 230 swatches.
    /// Display only: the Fur picker still maps a pick to the item's own palette row (`App::pick_zone_swatch`).
    fn sort_by_deck_order(all: &mut [&Swatch]) {
        all.sort_by_cached_key(|s| deck_order(s.mid));
    }

    pub fn deck(&self) -> Vec<(String, Vec<&Swatch>)> {
        let mut out: Vec<(String, Vec<&Swatch>)> = Vec::new();
        let mut shown: Vec<[f32; 3]> = Vec::new();
        let max2 = DECK_DEDUP_DELTA * DECK_DEDUP_DELTA;
        let mut all: Vec<&Swatch> = Vec::new();
        for p in self.garment_palettes() {
            for (_, rows) in self.groups(p) {
                for s in rows {
                    let lab = srgb_to_oklab(s.mid);
                    if shown.iter().all(|c| oklab_lab_dist2(*c, lab) >= max2) {
                        shown.push(lab);
                        all.push(s);
                    }
                }
            }
        }
        if let Some(hp) = self.hair_palette() {
            for (_, rows) in self.groups(hp) {
                for s in rows {
                    let lab = srgb_to_oklab(s.mid);
                    if shown.iter().all(|c| oklab_lab_dist2(*c, lab) >= max2) {
                        shown.push(lab);
                        all.push(s);
                    }
                }
            }
        }
        Self::sort_by_deck_order(&mut all);
        if !all.is_empty() {
            out.push((DECK_LABEL.to_string(), all));
        }
        out
    }

    /// The Hair tab's deck: only the title's hair colours (`ped_tint_hair`, the rows the salon's hair colours are
    /// drawn from), near duplicates dropped, in rainbow order; no garment palettes (owner 12-17).
    pub fn hair_deck(&self) -> Vec<(String, Vec<&Swatch>)> {
        let max2 = DECK_DEDUP_DELTA * DECK_DEDUP_DELTA;
        let mut shown: Vec<[f32; 3]> = Vec::new();
        let mut all: Vec<&Swatch> = Vec::new();
        if let Some(hp) = self.hair_palette() {
            for (_, rows) in self.groups(hp) {
                for s in rows {
                    let lab = srgb_to_oklab(s.mid);
                    if shown.iter().all(|c| oklab_lab_dist2(*c, lab) >= max2) {
                        shown.push(lab);
                        all.push(s);
                    }
                }
            }
        }
        Self::sort_by_deck_order(&mut all);
        if all.is_empty() {
            return Vec::new();
        }
        vec![(DECK_LABEL.to_string(), all)]
    }

    /// Resolves `(palette, row)` to its kept swatch in `deck`: exact match when kept, or the nearest kept deck swatch
    /// in OKLab (`oklab_dist2`) when deduped out by `DECK_DEDUP_DELTA`.
    pub fn deck_swatch_in<'a>(&self, deck: &[(String, Vec<&'a Swatch>)], palette: u32, row: u8) -> Option<&'a Swatch> {
        if row == NOT_A_ROW {
            return None;
        }
        for (_, swatches) in deck {
            if let Some(s) = swatches.iter().find(|s| s.palette == palette && s.row == row) {
                return Some(*s);
            }
        }
        let src_lab = srgb_to_oklab(self.row(palette, row)?.mid);
        deck.iter()
            .flat_map(|(_, swatches)| swatches.iter().copied())
            .min_by(|a, b| {
                oklab_lab_dist2(srgb_to_oklab(a.mid), src_lab)
                    .total_cmp(&oklab_lab_dist2(srgb_to_oklab(b.mid), src_lab))
                    .then_with(|| a.palette.cmp(&b.palette))
                    .then_with(|| a.row.cmp(&b.row))
            })
    }

    /// Resolves `(palette, row)` to its canonical kept swatch in `self.deck()`.
    pub fn deck_swatch_for(&self, palette: u32, row: u8) -> Option<&Swatch> {
        let deck = self.deck();
        self.deck_swatch_in(&deck, palette, row)
    }

    /// The palette an item's record uses, as far as the listed rows show; else the default palette.
    pub fn palette_for_item(&self, item: u32) -> Option<&Palette> {
        self.palette_owned_by_item(item).or_else(|| self.by_name(DEFAULT_PALETTE))
    }

    /// The picker's organisation: the palette's rows grouped by colour family (`FAMILY_ORDER`, unknown families
    /// last), each group light to dark by OKLab lightness L with chroma and hue tiebreak so adjacent swatches
    /// blend cleanly like a paint deck. Row 0xff (`NOT_A_ROW`) and empty groups are left out.
    pub fn groups<'a>(&self, p: &'a Palette) -> Vec<(String, Vec<&'a Swatch>)> {
        let rank = |f: &str| FAMILY_ORDER.iter().position(|x| *x == f).unwrap_or(FAMILY_ORDER.len());
        let mut by: BTreeMap<(usize, String), Vec<&Swatch>> = BTreeMap::new();
        for r in &p.rows {
            if r.row == NOT_A_ROW {
                continue;
            }
            by.entry((rank(&r.family), r.family.clone())).or_default().push(r);
        }
        by.into_iter()
            .map(|((_, f), mut v)| {
                v.sort_by_cached_key(|s| (oklab_sort_key(s.mid), s.row));
                (f, v)
            })
            .collect()
    }

    /// The row of `p` whose mid colour is perceptually nearest to `c` in OKLab (`deltaE_ok`, ties: lower row).
    /// Never returns `NOT_A_ROW` (0xff).
    pub fn nearest<'a>(&self, p: &'a Palette, c: [u8; 3]) -> Option<&'a Swatch> {
        let target = srgb_to_oklab(c);
        p.rows.iter().filter(|r| r.row != NOT_A_ROW).min_by(|a, b| {
            let d = |m: [u8; 3]| {
                let x = srgb_to_oklab(m);
                let (dl, da, db) = (x[0] - target[0], x[1] - target[1], x[2] - target[2]);
                dl * dl + da * da + db * db
            };
            d(a.mid).total_cmp(&d(b.mid)).then_with(|| a.row.cmp(&b.row))
        })
    }

    /// What a wheel colour becomes for a target: itself when the target takes free RGB, else the nearest row of
    /// `palette` (None when the palette is unknown or empty).
    pub fn resolve(&self, palette: u32, c: [u8; 4], free_rgb: bool) -> Option<Pick> {
        if free_rgb {
            return Some(Pick::Free(c));
        }
        let p = self.by_hash(palette)?;
        let r = self.nearest(p, [c[0], c[1], c[2]])?;
        Some(Pick::Row { palette, row: r.row, shown: r.mid })
    }
}

/// The value a Zone part stores for a palette row (`PartKind::Zone`: index in byte 0).
pub fn zone_value(row: u8) -> [u8; 4] {
    [row, 0, 0, 0xff]
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# comment\n\
        ped_tint_garment_vibrant\t1a5e6fbf\t00\t141414\t0b0b0b\t575757\tblack\tBlack\t7fe398da\n\
        ped_tint_garment_vibrant\t1a5e6fbf\t01\t3b3b3b\t161616\t747474\tgrey\tGrey\t\n\
        ped_tint_garment_vibrant\t1a5e6fbf\t02\t626262\t262626\t909090\tgrey\tGrey\t\n\
        ped_tint_garment_vibrant\t1a5e6fbf\t06\td7d7d7\t535353\te3e3e3\twhite\tWhite\t7fe398da,408405aa\n\
        ped_tint_garment_vibrant\t1a5e6fbf\t0a\tda9e9e\t553c3c\te2bdbd\tred\tLight Red\t\n\
        ped_tint_generic_clean\ta7c8d8e0\t00\t101010\t000000\t303030\tblack\tBlack\t6515cecd\n\
        broken line\n\
        ped_tint_generic_clean\ta7c8d8e0\tzz\t101010\t000000\t303030\tblack\tBlack\t\n";

    #[test]
    fn parses_and_groups() {
        let (t, bad) = PaletteTable::parse(TEXT);
        assert_eq!(bad, vec![8, 9]);
        assert_eq!(t.palettes().len(), 2);
        let p = t.by_name("ped_tint_garment_vibrant").unwrap();
        assert_eq!((p.hash, p.rows.len()), (0x1a5e6fbf, 5));
        let g = t.groups(p);
        let fams: Vec<&str> = g.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(fams, ["black", "grey", "white", "red"]);
        let greys: Vec<&str> = g[1].1.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(greys, ["Grey 2", "Grey"], "light to dark, duplicate names numbered");
    }

    #[test]
    fn item_palette_and_snap() {
        let (t, _) = PaletteTable::parse(TEXT);
        assert_eq!(t.palette_for_item(0x6515cecd).unwrap().name, "ped_tint_generic_clean");
        assert_eq!(t.palette_for_item(0x7fe398da).unwrap().name, "ped_tint_garment_vibrant");
        assert_eq!(t.palette_for_item(0xdeadbeef).unwrap().name, DEFAULT_PALETTE, "no listed row: the default palette");
        let p = t.by_hash(0x1a5e6fbf).unwrap();
        assert_eq!(t.nearest(p, [250, 160, 160]).unwrap().row, 0x0a);
        assert_eq!(t.nearest(p, [0, 0, 0]).unwrap().row, 0);
        assert_eq!(t.resolve(0x1a5e6fbf, [250, 250, 250, 255], false), Some(Pick::Row { palette: 0x1a5e6fbf, row: 6, shown: [0xd7, 0xd7, 0xd7] }));
        assert_eq!(t.resolve(0x1a5e6fbf, [1, 2, 3, 255], true), Some(Pick::Free([1, 2, 3, 255])));
        assert_eq!(t.resolve(0x12345678, [1, 2, 3, 255], false), None);
        assert_eq!(zone_value(0x39), [0x39, 0, 0, 0xff]);
    }

    #[test]
    fn family_order_natural_to_rainbow_hair_palette_and_strips_ff() {
        let sample = "\
ped_tint_hair\t1e64f584\t00\tf9f9f9\t9fa0a0\tffffff\twhite\tWhite\t\n\
ped_tint_hair\t1e64f584\t08\t4b3222\t20140d\t7c5842\tbrown\tBrown\t\n\
ped_tint_hair\t1e64f584\t10\td03030\t501010\te87070\tred\tRed\t\n\
ped_tint_hair\t1e64f584\t20\t202020\t101010\t404040\tblack\tBlack\t\n\
ped_tint_hair\t1e64f584\tff\t2b1d14\t100a06\t402e20\tbrown\tForbidden\t\n";
        let (t, bad) = PaletteTable::parse(sample);
        assert!(bad.is_empty(), "row 0xff is filtered cleanly, not a parse error");
        let hp = t.hair_palette().expect("ped_tint_hair loaded");
        assert_eq!(hp.hash, 0x1e64f584);
        assert_eq!(hp.rows.len(), 4, "row 0xff stripped");
        assert!(!hp.rows.iter().any(|r| r.row == NOT_A_ROW));
        let groups = t.groups(hp);
        let fams: Vec<&str> = groups.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(fams, ["black", "white", "brown", "red"]);
        // palette_owned_by_item returns None when item is not listed (baked items)
        assert!(t.palette_owned_by_item(0xf253ef95).is_none());
    }

    #[test]
    fn deck_is_one_rainbow_section() {
        let text = format!("{TEXT}\
ped_tint_hair\t1e64f584\t00\tf9f9f9\t9fa0a0\tffffff\twhite\tWhite\t\n\
ped_tint_hair\t1e64f584\t08\t4b3222\t20140d\t7c5842\tbrown\tBrown\t\n\
ped_tint_hair\t1e64f584\t20\t202020\t101010\t404040\tblack\tBlack\t\n");
        let (t, _) = PaletteTable::parse(&text);
        let deck = t.deck();
        // owner 12-12: no categories, one section
        assert_eq!(deck.len(), 1);
        assert_eq!(deck[0].0, DECK_LABEL);
        let keys: Vec<_> = deck[0].1.iter().map(|s| deck_order(s.mid)).collect();
        assert!(keys.windows(2).all(|w| w[0] <= w[1]), "sorted by deck_order");
        // greys (white first, black last among them) before any colour
        let first_colour = keys.iter().position(|k| k.0 == 1).unwrap_or(keys.len());
        assert!(keys[..first_colour].iter().all(|k| k.0 == 0) && keys[first_colour..].iter().all(|k| k.0 == 1));
        assert_eq!(palette_title("ped_tint_garment_desaturated"), "Garment desaturated");
    }

    #[test]
    fn deck_order_runs_red_to_pink() {
        let order = |c| deck_order(c);
        assert!(order([0xff, 0xff, 0xff]) < order([0x10, 0x10, 0x10]));
        assert!(order([0x10, 0x10, 0x10]) < order([0xd0, 0x20, 0x20]));
        let hue = |c| order(c).1;
        assert!(hue([0xd0, 0x20, 0x20]) < hue([0xe0, 0x90, 0x20]));
        assert!(hue([0xe0, 0x90, 0x20]) < hue([0xe0, 0xe0, 0x30]));
        assert!(hue([0xe0, 0xe0, 0x30]) < hue([0x30, 0xb0, 0x40]));
        assert!(hue([0x30, 0xb0, 0x40]) < hue([0x30, 0x50, 0xe0]));
        assert!(hue([0x30, 0x50, 0xe0]) < hue([0xe0, 0x40, 0xb0]));
    }

    #[test]
    fn zones_lines_give_record_order() {
        let text = format!("{TEXT}@zones\t408405aa\t39\t06\t00\n@zones\tzz\t00\t00\t00\n");
        let (t, bad) = PaletteTable::parse(&text);
        assert_eq!(bad, vec![8, 9, 11], "a bad @zones line is reported");
        assert_eq!(t.item_zones(0x408405aa), Some([0x39, 0x06, 0x00]));
        assert_eq!(t.item_zones(0x7fe398da), None);
        assert_eq!(t.palettes().len(), 2, "@zones lines are not palettes");
    }

    /// The menu file built from the owner's own data (local, absent on other machines): every offered palette has
    /// 255 selectable rows (row 0xff stripped) and both the default garment palette and ped_tint_hair are there.
    #[test]
    fn real_file_if_present() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../villain-wear-fur-palette.tsv");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let (t, bad) = PaletteTable::parse(&text);
        assert!(bad.is_empty(), "{bad:?}");
        assert!(t.palettes().len() >= 6, "expected 5 garment/fur palettes + ped_tint_hair, got {}", t.palettes().len());
        assert!(t.palettes().iter().all(|p| p.rows.len() == 255 && !p.rows.iter().any(|r| r.row == NOT_A_ROW)));
        assert_eq!(t.by_name(DEFAULT_PALETTE).map(|p| p.hash), Some(0x1a5e6fbf));
        assert_eq!(t.hair_palette().map(|p| p.hash), Some(0x1e64f584));
        let deck = t.deck();
        assert_eq!(t.garment_palettes().count(), t.palettes().len() - 1);
        // one section in rainbow order (owner 12-12)
        assert_eq!(deck.len(), 1);
        let keys: Vec<_> = deck[0].1.iter().map(|s| deck_order(s.mid)).collect();
        assert!(keys.windows(2).all(|w| w[0] <= w[1]), "rainbow order");
        assert!(deck.iter().all(|(_, v)| !v.is_empty()));
        // no two shown swatches the same colour (owner 12-11), and the deck is far smaller than the 1530 rows
        let all: Vec<&Swatch> = deck.iter().flat_map(|(_, v)| v.iter().copied()).collect();
        let max2 = DECK_DEDUP_DELTA * DECK_DEDUP_DELTA;
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| oklab_dist2(a.mid, b.mid) >= max2), "near-duplicate of {:02x}", a.row);
        }
        assert!(all.len() < 400, "deck still has {} swatches", all.len());
        // every row across every palette resolves to a kept deck swatch within DECK_DEDUP_DELTA
        for p in t.palettes() {
            for r in &p.rows {
                let kept = t.deck_swatch_in(&deck, p.hash, r.row).expect("every palette row maps to a kept deck swatch");
                assert!(all.iter().any(|s| s.palette == kept.palette && s.row == kept.row));
                assert!(oklab_dist2(kept.mid, r.mid) < max2, "mapped {:08x}:{:02x} too far from {:08x}:{:02x}", p.hash, r.row, kept.palette, kept.row);
            }
        }
    }

    #[test]
    fn deck_drops_duplicate_colours_keeping_the_first_palette() {
        let text = "ped_tint_garment_vibrant\t1a5e6fbf\t00\tff0000\t800000\tff8080\tred\tRed\t\n\
                    ped_tint_garment_clean\t0b0f5d5a\t00\tff0101\t800000\tff8080\tred\tRed\t\n\
                    ped_tint_garment_clean\t0b0f5d5a\t01\t0000ff\t000080\t8080ff\tblue\tBlue\t\n\
                    ped_tint_hair\t1e64f584\t00\tfe0000\t800000\tff8080\tred\tRed\t\n";
        let (t, _) = PaletteTable::parse(text);
        let deck = t.deck();
        let shown: Vec<(u32, u8)> = deck.iter().flat_map(|(_, v)| v.iter().map(|s| (s.palette, s.row))).collect();
        assert_eq!(shown, vec![(0x1a5e6fbf, 0), (0x0b0f5d5a, 1)], "near-same reds kept once, in the first palette");
        // deduped rows resolve canonically to the kept red swatch
        let kept_clean = t.deck_swatch_for(0x0b0f5d5a, 0).expect("deduped clean red resolves");
        assert_eq!((kept_clean.palette, kept_clean.row), (0x1a5e6fbf, 0));
        let kept_hair = t.deck_swatch_for(0x1e64f584, 0).expect("deduped hair red resolves");
        assert_eq!((kept_hair.palette, kept_hair.row), (0x1a5e6fbf, 0));
        let kept_blue = t.deck_swatch_for(0x0b0f5d5a, 1).expect("kept blue resolves to itself");
        assert_eq!((kept_blue.palette, kept_blue.row), (0x0b0f5d5a, 1));
        assert!(t.deck_swatch_for(0x1a5e6fbf, NOT_A_ROW).is_none());
    }
}
