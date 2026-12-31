//! Custom colours of worn pieces (owner 12-11: "multiple custom colorations ... any part of the item we can recolor
//! consistently", first for the Fur tab's furry items). The pure part: which parts of an item take a colour, the
//! colour model (Modmee's hue / strength / brightness wheel), and the per-piece colour choices that travel with a look.
//!
//! Where colours live (findings/CO-live-recolor.md): an item's swatch slot in data.rpf PSIN (ground colour, slot
//! +0x08) and its swatch-material record (pattern layers L0..L3 at record +0x28 + 4n, decal channels C0..C2 at
//! +0x38 + 4n). Checked 12-11 (findings/CO, "Fur" section): NONE of the 23 furry items in villain-wear-furry.tsv has a
//! PSIN slot, so none has a data-proven colour part; their colours come from their own textures or material
//! constants, found only by a live read (recolor_test). The part table therefore starts empty for them, and an item
//! offers parts only once a row for it is in `villain-wear-recolour-parts.tsv` with `verified = 1` (a live run showed
//! the change on the preview copy, consistently).
//!
//! Colour model: hue 0..359, strength 0..100, brightness 0..100 to RGB (ported from Modmee haircol.inc `hc_rgb`, KLVS
//! and Z-ROX, GPL-3.0-or-later), plus alpha (a layer's strength in the record).
//!
//! Persistence: `tint <item> <part> <rrggbbaa>` lines beside the `item variant` lines of a look or outfit file. The
//! old readers skip them (`Outfit::from_legacy` drops lines that do not parse as two hex numbers).

use std::collections::BTreeMap;

/// How a part's colour is reached in the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    /// The swatch slot's ground colour (slot +0x08).
    Base,
    /// A pattern layer colour of the swatch-material record (record +0x28 + 4n), n 0..3.
    Layer(u8),
    /// A decal channel colour (record +0x38 + 4n), n 0..2.
    Decal(u8),
    /// A material constant found by a live read (shader parameter id of the item's appearance entry).
    Shader(u16),
    /// Zone tint of a zone-mapped item (findings/DD-fur-materials.md): metaped record +0x20 + n (n 0..2: the zone
    /// map's ground, R (orange) and B (blue) areas). The value is a palette index, kept in byte 0 of the RGBA field
    /// (`[index, 0, 0, 0xff]`); the palette itself is not decoded, so the menu offers indices, not a colour wheel.
    Zone(u8),
    /// One colour entry of the item's material override record (data.rpf material map 19, DD): param hash,
    /// component `a`, sub-material `b` (0..7 = the drawable ID map's part, 255 = all parts). Value = RGBA bytes.
    Material { param: u32, a: u8, b: u8 },
}

impl PartKind {
    pub fn token(self) -> String {
        match self {
            PartKind::Base => "base".into(),
            PartKind::Layer(n) => format!("L{n}"),
            PartKind::Decal(n) => format!("C{n}"),
            PartKind::Shader(id) => format!("S{id:x}"),
            PartKind::Zone(n) => format!("Z{n}"),
            PartKind::Material { param, a, b } => format!("M{param:08x}.{a}.{b}"),
        }
    }
    /// Whether the value is a palette index (Zone) rather than a colour.
    pub fn is_palette(self) -> bool {
        matches!(self, PartKind::Zone(_))
    }
    pub fn parse(s: &str) -> Option<PartKind> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("base") {
            return Some(PartKind::Base);
        }
        let (head, rest) = s.split_at(1.min(s.len()));
        match head {
            "L" | "l" => rest.parse::<u8>().ok().filter(|n| *n < 4).map(PartKind::Layer),
            "C" | "c" => rest.parse::<u8>().ok().filter(|n| *n < 3).map(PartKind::Decal),
            "S" | "s" => u16::from_str_radix(rest, 16).ok().map(PartKind::Shader),
            "Z" | "z" => rest.parse::<u8>().ok().filter(|n| *n < 3).map(PartKind::Zone),
            "M" | "m" => {
                let mut it = rest.split('.');
                let (p, a, b) = (it.next()?, it.next()?, it.next()?);
                if it.next().is_some() || p.len() != 8 {
                    return None;
                }
                Some(PartKind::Material { param: u32::from_str_radix(p, 16).ok()?, a: a.parse().ok()?, b: b.parse().ok()? })
            }
            _ => None,
        }
    }
}

/// One recolourable part of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub kind: PartKind,
    /// What the menu calls it ("Fur", "Trim", "Eyes").
    pub label: String,
    /// The game's own colour (RRGGBBAA as bytes R, G, B, A).
    pub default: [u8; 4],
    /// A live run showed the change on the preview copy, consistently. Only verified parts are offered.
    pub verified: bool,
}

/// Most colour parts one item offers.
pub const MAX_PARTS: usize = 8;

/// The part table: item -> parts. Text form (`villain-wear-recolour-parts.tsv`): `item<TAB>part<TAB>label<TAB>
/// default rrggbbaa<TAB>verified 0|1`, `#` comments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartTable {
    rows: BTreeMap<u32, Vec<Part>>,
}

impl PartTable {
    /// Reads the table; returns it and the line numbers that did not parse.
    pub fn parse(text: &str) -> (PartTable, Vec<usize>) {
        let mut t = PartTable::default();
        let mut bad = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim_end();
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            let row = (|| {
                let item = u32::from_str_radix(f.first()?.trim(), 16).ok()?;
                let kind = PartKind::parse(f.get(1)?)?;
                let label = f.get(2)?.trim().to_string();
                let default = parse_rgba(f.get(3)?)?;
                let verified = matches!(f.get(4).map(|s| s.trim()), Some("1"));
                (!label.is_empty()).then_some((item, Part { kind, label, default, verified }))
            })();
            match row {
                Some((item, p)) => {
                    let v = t.rows.entry(item).or_default();
                    if v.len() < MAX_PARTS && !v.iter().any(|q| q.kind == p.kind) {
                        v.push(p);
                    }
                }
                None => bad.push(n + 1),
            }
        }
        (t, bad)
    }

    /// The parts the menu offers for `item`: verified ones only (empty = no colour panel for it).
    pub fn parts(&self, item: u32) -> Vec<Part> {
        self.rows.get(&item).map_or_else(Vec::new, |v| v.iter().filter(|p| p.verified).cloned().collect())
    }

    /// Every listed part, verified or not (for tests and the live discovery run).
    pub fn all_parts(&self, item: u32) -> &[Part] {
        self.rows.get(&item).map_or(&[], |v| v.as_slice())
    }

    pub fn has_parts(&self, item: u32) -> bool {
        self.rows.get(&item).is_some_and(|v| v.iter().any(|p| p.verified))
    }
}

pub fn parse_rgba(s: &str) -> Option<[u8; 4]> {
    let s = s.trim();
    if s.len() != 8 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(v.to_be_bytes())
}

pub fn rgba_hex(c: [u8; 4]) -> String {
    format!("{:08x}", u32::from_be_bytes(c))
}

/// Hue 0..359, strength 0..100, brightness 0..100 and alpha to RGBA bytes (Modmee haircol.inc `hc_rgb`, KLVS and
/// Z-ROX).
pub fn hsv_rgba(h: i32, s: i32, v: i32, a: u8) -> [u8; 4] {
    let s = s.clamp(0, 100) as f32 / 100.0;
    let v = v.clamp(0, 100) as f32 / 100.0;
    let hh = h.rem_euclid(360) as f32 / 60.0;
    let i = hh as usize % 6;
    let f = hh - hh.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let c = [[v, t, p], [q, v, p], [p, v, t], [p, q, v], [t, p, v], [v, p, q]][i];
    let b = |x: f32| (x * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    [b(c[0]), b(c[1]), b(c[2]), a]
}

/// The custom colours of a look: per item, per part, RGBA. Travels with the look (Keep, Undo, Redo, saved looks,
/// Wear) as `tint` lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tints {
    map: BTreeMap<u32, Vec<(PartKind, [u8; 4])>>,
}

impl Tints {
    pub fn new() -> Tints {
        Tints::default()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn get(&self, item: u32) -> &[(PartKind, [u8; 4])] {
        self.map.get(&item).map_or(&[], |v| v.as_slice())
    }
    /// Sets (or, with `None`, clears) one part's colour. Returns whether anything changed.
    pub fn set(&mut self, item: u32, part: PartKind, rgba: Option<[u8; 4]>) -> bool {
        let v = self.map.entry(item).or_default();
        let at = v.iter().position(|(k, _)| *k == part);
        let changed = match (at, rgba) {
            (Some(i), Some(c)) if v[i].1 != c => {
                v[i].1 = c;
                true
            }
            (Some(_), Some(_)) => false,
            (Some(i), None) => {
                v.remove(i);
                true
            }
            (None, Some(c)) if v.len() < MAX_PARTS => {
                v.push((part, c));
                true
            }
            _ => false,
        };
        if v.is_empty() {
            self.map.remove(&item);
        }
        changed
    }
    /// Every colour of an item off (its game colours back).
    pub fn clear_item(&mut self, item: u32) -> bool {
        self.map.remove(&item).is_some()
    }
    /// Only the items of `worn` keep their colours (a piece taken off loses them with it).
    pub fn retain_worn(&mut self, worn: &[u32]) {
        self.map.retain(|i, _| worn.contains(i));
    }
    /// `tint <item> <part> <rrggbbaa>` lines.
    pub fn to_lines(&self) -> String {
        let mut s = String::new();
        for (item, v) in &self.map {
            for (k, c) in v {
                s.push_str(&format!("tint {item:08x} {} {}\n", k.token(), rgba_hex(*c)));
            }
        }
        s
    }
    /// Reads the `tint` lines of a look file (every other line is ignored). Returns the colours and the count of
    /// unreadable `tint` lines.
    pub fn from_lines(text: &str) -> (Tints, usize) {
        let mut t = Tints::new();
        let mut bad = 0;
        for line in text.lines() {
            let mut it = line.split_whitespace();
            if it.next() != Some("tint") {
                continue;
            }
            let r = (|| Some((u32::from_str_radix(it.next()?, 16).ok()?, PartKind::parse(it.next()?)?, parse_rgba(it.next()?)?)))();
            match r {
                Some((i, k, c)) => {
                    t.set(i, k, Some(c));
                }
                None => bad += 1,
            }
        }
        (t, bad)
    }
}

/// The 23 furry items (villain-wear-furry.tsv, 12-11) checked against data.rpf PSIN on 12-11: none has a swatch slot.
pub const FURRY_WITHOUT_SWATCH: [u32; 23] = [
    0x7fe398da, 0x5424b945, 0xae55c064, 0x83350801, 0x6515cecd, 0x408405aa, 0x1a63cd8e, 0xd33c31b3, 0x23a0040f, 0x31e1a092, 0x5275975e, 0x04912531,
    0xf253ef95, 0xc69879c5, 0xed18ae9d, 0x07e75ff4, 0x8c896b7a, 0xa839d1ac, 0x918a3c27, 0x6df7e091, 0xecd49679, 0xb6f2da7a, 0x37d14207,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_tokens() {
        for k in [PartKind::Base, PartKind::Layer(0), PartKind::Layer(3), PartKind::Decal(2), PartKind::Shader(0x9d)] {
            assert_eq!(PartKind::parse(&k.token()), Some(k));
        }
        assert_eq!(PartKind::parse("L4"), None);
        assert_eq!(PartKind::parse("C3"), None);
        assert_eq!(PartKind::parse("x1"), None);
        assert_eq!(PartKind::parse(""), None);
    }

    #[test]
    fn fur_part_tokens() {
        let m = PartKind::Material { param: 0xf574261b, a: 0, b: 5 };
        for k in [PartKind::Zone(0), PartKind::Zone(2), m, PartKind::Material { param: 0x1c85bdf6, a: 2, b: 255 }] {
            assert_eq!(PartKind::parse(&k.token()), Some(k));
        }
        assert_eq!(m.token(), "Mf574261b.0.5");
        assert!(PartKind::Zone(1).is_palette() && !m.is_palette());
        for bad in ["Z3", "Z", "Mf574261b.0", "Mf574261b.0.5.1", "M574261b.0.5", "Mzz74261b.0.5", "Mf574261b.0.256"] {
            assert_eq!(PartKind::parse(bad), None, "{bad}");
        }
        let (t, bad) = PartTable::parse("7fe398da\tZ0\tMain\t390000ff\t0\nf253ef95\tMf574261b.0.0\tPart 0\t5b4326ff\t0\n");
        assert!(bad.is_empty());
        assert_eq!(t.all_parts(0x7fe398da)[0].kind, PartKind::Zone(0));
        assert!(!t.has_parts(0xf253ef95), "candidates stay hidden until verified");
    }

    #[test]
    fn table_offers_verified_parts_only() {
        let text = "# item part label default verified\n\
            bae12188\tbase\tGround\t302e39ff\t1\n\
            bae12188\tL0\tCamo\tc5af8400\t0\n\
            bae12188\tbase\tDuplicate\t000000ff\t1\n\
            f253ef95\tS9d\tFur\tffffffff\t0\n\
            zz\tbase\tBad\t00000000\t1\n\
            12345678\tQ1\tBad\t00000000\t1\n";
        let (t, bad) = PartTable::parse(text);
        assert_eq!(bad, vec![6, 7]);
        let p = t.parts(0xbae12188);
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].kind, p[0].label.as_str(), p[0].default), (PartKind::Base, "Ground", [0x30, 0x2e, 0x39, 0xff]));
        assert_eq!(t.all_parts(0xbae12188).len(), 2, "the duplicate part is dropped");
        assert!(t.has_parts(0xbae12188));
        assert!(!t.has_parts(0xf253ef95), "listed but not verified: no panel");
        assert!(t.parts(0xf253ef95).is_empty());
        // the furry items have no parts in an empty table
        let empty = PartTable::default();
        assert!(FURRY_WITHOUT_SWATCH.iter().all(|i| !empty.has_parts(*i)));
    }

    #[test]
    fn colour_wheel() {
        assert_eq!(hsv_rgba(0, 100, 100, 255), [255, 0, 0, 255]);
        assert_eq!(hsv_rgba(120, 100, 100, 7), [0, 255, 0, 7]);
        assert_eq!(hsv_rgba(240, 100, 50, 255), [0, 0, 128, 255]);
        assert_eq!(hsv_rgba(33, 0, 100, 255), [255, 255, 255, 255]);
        assert_eq!(hsv_rgba(-120, 100, 100, 0), [0, 0, 255, 0]);
        assert_eq!(parse_rgba("ff3fa0ff"), Some([0xff, 0x3f, 0xa0, 0xff]));
        assert_eq!(parse_rgba("ff3fa0"), None);
        assert_eq!(rgba_hex([1, 2, 3, 4]), "01020304");
    }

    #[test]
    fn tints_travel_as_lines_and_old_readers_skip_them() {
        let mut t = Tints::new();
        assert!(t.set(0xf253ef95, PartKind::Shader(0x9d), Some([255, 0, 0, 255])));
        assert!(t.set(0xf253ef95, PartKind::Layer(1), Some([0, 255, 0, 128])));
        assert!(!t.set(0xf253ef95, PartKind::Layer(1), Some([0, 255, 0, 128])), "same colour: no change");
        assert!(t.set(0x5275975e, PartKind::Base, Some([1, 2, 3, 4])));
        let text = format!("; my look\n9d40f390 44e21c90\n{}", t.to_lines());
        let (back, bad) = Tints::from_lines(&text);
        assert_eq!((back, bad), (t.clone(), 0));
        // the outfit reader keeps the pieces and drops the tint lines
        let o = crate::Outfit::from_legacy(&text);
        assert_eq!(o.pieces().len(), 1);
        // clearing and taking pieces off
        assert!(t.set(0x5275975e, PartKind::Base, None));
        assert!(t.get(0x5275975e).is_empty());
        t.retain_worn(&[0x1234]);
        assert!(t.is_empty());
        let (_, bad) = Tints::from_lines("tint zz base 00000000\ntint 1 L9 00000000\ntint 1 base 0\n");
        assert_eq!(bad, 3);
        // at most MAX_PARTS per item
        let mut m = Tints::new();
        for n in 0..12u16 {
            m.set(1, PartKind::Shader(n), Some([0; 4]));
        }
        assert_eq!(m.get(1).len(), MAX_PARTS);
    }
}
