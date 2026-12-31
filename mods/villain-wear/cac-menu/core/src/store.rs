//! Named looks ("slots") in one versioned text file.
//!
//! ```text
//! cac-outfits 3
//! slot<TAB>Beach day
//! model<TAB>cs_vicki
//! height<TAB>171.5
//! size<TAB>1.05
//! slider<TAB>0000002a 0.75
//! face<TAB>eye_s 0.08
//! eye<TAB>2e6cc8
//! haircol<TAB>0 1 200 80 60 0 45 70 85 0
//! colourway<TAB>6df7e091 1a5e6fbf 39 06 00
//! mat<TAB>c69879c5 0 bc4a00
//! 9d40f390 44e21c90
//! ```
//!
//! A `slot` line starts a slot. Inside it `model`, `height`, `size`, `slider`, `face`, `eye`,
//! `haircol`, `colourway` and `mat` lines are optional, and every other line is a piece, `item pack`
//! in hex. Version 1 and 2 files still read. A file of a newer version than `VERSION` is refused,
//! never half-read, so an old build cannot damage slots a newer one wrote. `;` lines are comments.

use crate::appearance::{Appearance, MAX_FACE_SLIDERS, MAX_HAIR_COL, MAX_MAT_OVERRIDES};
use crate::colourway::{Colourway, MAX_ENTRIES as MAX_COLOURWAYS};
use crate::outfit::{Outfit, Piece, MAX_PIECES};

pub const VERSION: u32 = 3;
/// Limits that keep a hostile or broken file from exhausting memory or time inside the game process.
pub const MAX_SLOTS: usize = 1000;
pub const MAX_LINE: usize = 1024;
const MAGIC: &str = "cac-outfits";

#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    /// No `cac-outfits N` first line.
    NotAnOutfitFile,
    /// File version is newer than this build reads.
    UnsupportedVersion(u32),
    /// Malformed line (1-based).
    BadLine(usize),
    /// A slot name used twice.
    DuplicateSlot(String),
    /// A line longer than `MAX_LINE`, more than `MAX_SLOTS` slots, or more pieces or sliders in one
    /// slot than the limits allow (1-based line).
    TooLarge(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotBook {
    slots: Vec<(String, Appearance)>,
}

/// Names are one line without tabs; control characters become spaces, ends are trimmed.
/// Longest name kept: a saved line must stay under `MAX_LINE`, or the next read refuses the book's own save.
pub const MAX_NAME_CHARS: usize = 120;

fn clean(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    s.trim().chars().take(MAX_NAME_CHARS).collect::<String>().trim_end().to_string()
}

fn parse_hex_u32(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
}

fn parse_hex_u8(s: &str) -> Option<u8> {
    (!s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u8::from_str_radix(s, 16).ok())
        .flatten()
}

fn parse_rgb_hex(s: &str) -> Option<[u8; 3]> {
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some([
        u8::from_str_radix(&s[0..2], 16).ok()?,
        u8::from_str_radix(&s[2..4], 16).ok()?,
        u8::from_str_radix(&s[4..6], 16).ok()?,
    ])
}

impl SlotBook {
    pub fn new() -> SlotBook {
        SlotBook::default()
    }

    pub fn entries(&self) -> &[(String, Appearance)] {
        &self.slots
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.slots.iter().map(|(n, _)| n.as_str())
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Appearance> {
        let name = clean(name);
        self.slots.iter().find(|(n, _)| *n == name).map(|(_, a)| a)
    }

    /// Saves under `name`, replacing a slot of that name in place. False when the name is empty.
    /// The model name is cleaned the same way as slot names.
    pub fn set(&mut self, name: &str, mut look: Appearance) -> bool {
        let name = clean(name);
        if name.is_empty()
            || look.outfit.len() > MAX_PIECES
            || look.face_sliders.len() > MAX_FACE_SLIDERS
            || look.hair_col.len() > MAX_HAIR_COL
            || look.colourways.len() > MAX_COLOURWAYS
            || look.mat_overrides.len() > MAX_MAT_OVERRIDES
        {
            return false;
        }
        if self.slots.len() >= MAX_SLOTS && !self.slots.iter().any(|(n, _)| *n == name) {
            return false;
        }
        look.model = look.model.map(|m| clean(&m)).filter(|m| !m.is_empty());
        look.body_size = look.body_size.filter(|s| s.is_finite() && *s > 0.0);
        let mut clean_face: Vec<(String, f32)> = Vec::with_capacity(look.face_sliders.len());
        for (k, v) in look.face_sliders {
            let k = clean(&k);
            if !k.is_empty() && !k.chars().any(char::is_whitespace) && v.is_finite() {
                if let Some(slot) = clean_face.iter_mut().find(|(ek, _)| *ek == k) {
                    slot.1 = v;
                } else {
                    clean_face.push((k, v));
                }
            }
        }
        look.face_sliders = clean_face;
        look.hair_col = look.hair_col.into_iter().map(|h| clean(&h)).filter(|h| !h.is_empty()).collect();
        let mut clean_cw: Vec<(u32, Colourway)> = Vec::with_capacity(look.colourways.len());
        for (item, cw) in look.colourways {
            if cw.palette == 0 {
                continue;
            }
            if let Some(slot) = clean_cw.iter_mut().find(|(i, _)| *i == item) {
                slot.1 = cw;
            } else {
                clean_cw.push((item, cw));
            }
        }
        look.colourways = clean_cw;
        let mut clean_mat: Vec<(u32, u8, [u8; 3])> = Vec::with_capacity(look.mat_overrides.len());
        for (item, part, rgb) in look.mat_overrides {
            if let Some(slot) = clean_mat.iter_mut().find(|(i, p, _)| *i == item && *p == part) {
                slot.2 = rgb;
            } else {
                clean_mat.push((item, part, rgb));
            }
        }
        look.mat_overrides = clean_mat;
        match self.slots.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = look,
            None => self.slots.push((name, look)),
        }
        true
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let name = clean(name);
        let before = self.slots.len();
        self.slots.retain(|(n, _)| *n != name);
        self.slots.len() != before
    }

    /// Renames a slot; false when `from` is missing, `to` is empty or `to` is taken.
    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let (from, to) = (clean(from), clean(to));
        if to.is_empty() || self.slots.iter().any(|(n, _)| *n == to) {
            return false;
        }
        match self.slots.iter_mut().find(|(n, _)| *n == from) {
            Some(slot) => {
                slot.0 = to;
                true
            }
            None => false,
        }
    }

    pub fn serialize(&self) -> String {
        let mut out = format!("{MAGIC} {VERSION}\n");
        for (name, look) in &self.slots {
            out.push_str(&format!("slot\t{name}\n"));
            if let Some(m) = &look.model {
                out.push_str(&format!("model\t{m}\n"));
            }
            if let Some(h) = look.height_cm {
                out.push_str(&format!("height\t{h}\n"));
            }
            for (id, v) in look.sliders() {
                out.push_str(&format!("slider\t{id:08x} {v}\n"));
            }
            out.push_str(&write_extras(look, '\t'));
            for p in look.outfit.pieces() {
                out.push_str(&format!("{:08x} {:08x}\n", p.item, p.pack));
            }
        }
        out
    }

    /// Strict read: the whole book, or the first problem in it.
    pub fn parse(text: &str) -> Result<SlotBook, StoreError> {
        let (book, mut dropped) = SlotBook::parse_salvage(text)?;
        if dropped.is_empty() { Ok(book) } else { Err(dropped.swap_remove(0)) }
    }

    /// Reads every slot that is whole. A malformed or too long line drops only the slot it is in (the rest of that
    /// slot up to the next `slot` line is skipped), a repeated name drops the later slot, and slots past `MAX_SLOTS`
    /// are dropped; each problem is returned in file order. Only a file that is not an outfit file, or one of a newer
    /// version, is refused whole. (12-19: one bad line used to empty the whole book, and the next save wrote the empty
    /// book over every look in it.)
    pub fn parse_salvage(text: &str) -> Result<(SlotBook, Vec<StoreError>), StoreError> {
        // a byte-order mark (a Windows editor's UTF-8) is not part of the magic: read as corrupt, the book was replaced
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines = text.lines().enumerate().map(|(n, l)| (n + 1, l.trim_end_matches('\r')))
            .filter(|(_, l)| !l.trim().is_empty() && !l.starts_with(';'));
        let (_, head) = lines.next().ok_or(StoreError::NotAnOutfitFile)?;
        let version = head
            .strip_prefix(MAGIC)
            .and_then(|r| r.trim().parse::<u32>().ok())
            .ok_or(StoreError::NotAnOutfitFile)?;
        if version > VERSION {
            return Err(StoreError::UnsupportedVersion(version));
        }
        let mut book = SlotBook::new();
        let mut dropped = Vec::new();
        // Name, the look built so far, and its pieces (the outfit is built once at the end).
        let mut current: Option<(String, Appearance, Vec<Piece>)> = None;
        // true while the rest of a broken slot is skipped, up to the next `slot` line
        let mut skipping = false;
        let finish = |book: &mut SlotBook, dropped: &mut Vec<StoreError>, slot: Option<(String, Appearance, Vec<Piece>)>| {
            if let Some((name, mut look, pieces)) = slot {
                if book.slots.iter().any(|(n, _)| *n == name) {
                    dropped.push(StoreError::DuplicateSlot(name));
                    return;
                }
                look.outfit = Outfit::from_pieces(pieces);
                book.slots.push((name, look));
            }
        };
        for (n, line) in lines {
            let slot_name = line.strip_prefix("slot\t");
            if slot_name.is_some() {
                finish(&mut book, &mut dropped, current.take());
                skipping = false;
            }
            if line.len() > MAX_LINE {
                dropped.push(StoreError::TooLarge(n));
                current = None;
                skipping = true;
                continue;
            }
            if let Some(name) = slot_name {
                if book.slots.len() >= MAX_SLOTS {
                    dropped.push(StoreError::TooLarge(n));
                    break;
                }
                let name = clean(name);
                if name.is_empty() {
                    dropped.push(StoreError::BadLine(n));
                    skipping = true;
                    continue;
                }
                current = Some((name, Appearance::new(), Vec::new()));
                continue;
            }
            if skipping {
                continue;
            }
            let Some((_, look, pieces)) = current.as_mut() else {
                dropped.push(StoreError::BadLine(n));
                skipping = true;
                continue;
            };
            if let Err(e) = read_slot_line(version, look, pieces, line, n) {
                dropped.push(e);
                current = None;
                skipping = true;
            }
        }
        finish(&mut book, &mut dropped, current);
        Ok((book, dropped))
    }
}

/// One line inside a slot of a version `version` book: a keyword line or a piece.
fn read_slot_line(version: u32, look: &mut Appearance, pieces: &mut Vec<Piece>, line: &str, n: usize) -> Result<(), StoreError> {
    if version >= 2 {
        if let Some(m) = line.strip_prefix("model\t") {
            let m = clean(m);
            if m.is_empty() || look.model.is_some() {
                return Err(StoreError::BadLine(n));
            }
            look.model = Some(m);
            return Ok(());
        }
        if let Some(h) = line.strip_prefix("height\t") {
            let ok = look.height_cm.is_none() && h.trim().parse::<f32>().is_ok_and(|h| look.set_height(h));
            if !ok {
                return Err(StoreError::BadLine(n));
            }
            return Ok(());
        }
        if let Some(s) = line.strip_prefix("slider\t") {
            let mut it = s.split_whitespace();
            let id = it.next().and_then(|x| u32::from_str_radix(x, 16).ok());
            let value = it.next().and_then(|x| x.parse::<f32>().ok());
            if look.sliders().len() >= crate::appearance::MAX_SLIDERS {
                return Err(StoreError::TooLarge(n));
            }
            match (id, value, it.next()) {
                (Some(id), Some(v), None) if look.slider(id).is_none() && look.set_slider(id, v) => {}
                _ => return Err(StoreError::BadLine(n)),
            }
            return Ok(());
        }
    }
    if version >= 3 {
        match read_extra(look, line) {
            Some(Ok(())) => return Ok(()),
            Some(Err(true)) => return Err(StoreError::TooLarge(n)),
            Some(Err(false)) => return Err(StoreError::BadLine(n)),
            None => {}
        }
    }
    let mut it = line.split_whitespace().map(|x| u32::from_str_radix(x, 16));
    match (it.next(), it.next(), it.next()) {
        (Some(Ok(item)), Some(Ok(pack)), None) => {
            if pieces.len() >= MAX_PIECES {
                return Err(StoreError::TooLarge(n));
            }
            pieces.push(Piece { item, pack });
        }
        _ => return Err(StoreError::BadLine(n)),
    }
    Ok(())
}

/// The lines of a look beyond model, height, sliders and pieces (`size`, `face`, `eye`, `haircol`, `colourway`,
/// `mat`), each key then `sep`. Shared by the Saved Looks file (tab) and the character file (`impex`, space).
pub fn write_extras(look: &Appearance, sep: char) -> String {
    let mut out = String::new();
    if let Some(s) = look.body_size {
        if s.is_finite() && s > 0.0 {
            out.push_str(&format!("size{sep}{s}\n"));
        }
    }
    for (k, v) in &look.face_sliders {
        out.push_str(&format!("face{sep}{k} {v}\n"));
    }
    if let Some([r, g, b]) = look.eye_rgb {
        out.push_str(&format!("eye{sep}{r:02x}{g:02x}{b:02x}\n"));
    }
    for hc in &look.hair_col {
        out.push_str(&format!("haircol{sep}{hc}\n"));
    }
    for (item, cw) in &look.colourways {
        out.push_str(&format!("colourway{sep}{item:08x} {:08x} {:02x} {:02x} {:02x}\n", cw.palette, cw.rows[0], cw.rows[1], cw.rows[2]));
    }
    for (item, part, [r, g, b]) in &look.mat_overrides {
        out.push_str(&format!("mat{sep}{item:08x} {part} {r:02x}{g:02x}{b:02x}\n"));
    }
    out
}

/// Reads one `write_extras` line (`key` + tab + value) into `look`. None: not such a line; Some(Err(true)): over a
/// limit; Some(Err(false)): malformed or repeated.
pub fn read_extra(look: &mut Appearance, line: &str) -> Option<Result<(), bool>> {
            if let Some(s) = line.strip_prefix("size\t") {
                let ok = look.body_size.is_none() && s.trim().parse::<f32>().is_ok_and(|v| look.set_body_size(v));
                if !ok {
                    return Some(Err(false));
                }
                return Some(Ok(()));
            }
            if let Some(f) = line.strip_prefix("face\t") {
                if look.face_sliders.len() >= MAX_FACE_SLIDERS {
                    return Some(Err(true));
                }
                let mut it = f.split_whitespace();
                let key = it.next();
                let value = it.next().and_then(|x| x.parse::<f32>().ok());
                match (key, value, it.next()) {
                    (Some(k), Some(v), None)
                        if v.is_finite()
                            && !k.chars().any(char::is_control)
                            && !look.face_sliders.iter().any(|(ek, _)| ek == k) =>
                    {
                        look.face_sliders.push((k.to_string(), v));
                    }
                    _ => return Some(Err(false)),
                }
                return Some(Ok(()));
            }
            if let Some(e) = line.strip_prefix("eye\t") {
                if look.eye_rgb.is_some() {
                    return Some(Err(false));
                }
                let Some(rgb) = parse_rgb_hex(e.trim()) else {
                    return Some(Err(false));
                };
                look.eye_rgb = Some(rgb);
                return Some(Ok(()));
            }
            if let Some(hc) = line.strip_prefix("haircol\t") {
                if look.hair_col.len() >= MAX_HAIR_COL {
                    return Some(Err(true));
                }
                let hc = clean(hc);
                if hc.is_empty() {
                    return Some(Err(false));
                }
                look.hair_col.push(hc);
                return Some(Ok(()));
            }
            if let Some(c) = line.strip_prefix("colourway\t") {
                if look.colourways.len() >= MAX_COLOURWAYS {
                    return Some(Err(true));
                }
                let mut it = c.split_whitespace();
                let item = it.next().and_then(parse_hex_u32);
                let pal = it.next().and_then(parse_hex_u32);
                let r0 = it.next().and_then(parse_hex_u8);
                let r1 = it.next().and_then(parse_hex_u8);
                let r2 = it.next().and_then(parse_hex_u8);
                match (item, pal, r0, r1, r2, it.next()) {
                    (Some(item), Some(pal), Some(r0), Some(r1), Some(r2), None)
                        if pal != 0 && !look.colourways.iter().any(|(i, _)| *i == item) =>
                    {
                        look.colourways.push((item, Colourway { palette: pal, rows: [r0, r1, r2] }));
                    }
                    _ => return Some(Err(false)),
                }
                return Some(Ok(()));
            }
            if let Some(m) = line.strip_prefix("mat\t") {
                if look.mat_overrides.len() >= MAX_MAT_OVERRIDES {
                    return Some(Err(true));
                }
                let mut it = m.split_whitespace();
                let item = it.next().and_then(parse_hex_u32);
                let part = it.next().and_then(|x| (!x.starts_with('+')).then(|| x.parse::<u8>().ok()).flatten());
                let rgb = it.next().and_then(parse_rgb_hex);
                match (item, part, rgb, it.next()) {
                    (Some(item), Some(part), Some(rgb), None)
                        if !look.mat_overrides.iter().any(|(i, p, _)| *i == item && *p == part) =>
                    {
                        look.mat_overrides.push((item, part, rgb));
                    }
                    _ => return Some(Err(false)),
                }
                return Some(Ok(()));
            }
            None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(items: &[u32]) -> Appearance {
        let mut a = Appearance::new();
        a.outfit = Outfit::from_pieces(items.iter().map(|&i| Piece::new(i)));
        a
    }

    fn full() -> Appearance {
        let mut a = look(&[0x9d40f390, 0xc84d8134]);
        a.outfit = Outfit::from_pieces([Piece::new(1), Piece { item: 5, pack: 0xdead_beef }]);
        a.model = Some("cs_vicki".into());
        assert!(a.set_height(171.5));
        assert!(a.set_slider(0x2a, 0.75));
        assert!(a.set_slider(0x10, -0.1));
        a
    }

    #[test]
    fn a_very_long_name_is_cut_so_the_book_reads_back() {
        let mut b = SlotBook::new();
        let long = "x".repeat(4000);
        assert!(b.set(&long, look(&[0x9d40f390])));
        let back = SlotBook::parse(&b.serialize()).expect("own save parses");
        assert!(back.get(&"x".repeat(MAX_NAME_CHARS)).is_some());
    }

    #[test]
    fn a_book_saved_with_a_byte_order_mark_still_reads() {
        let mut b = SlotBook::new();
        assert!(b.set("Beach", look(&[0x9d40f390])));
        let text = format!("\u{feff}{}", b.serialize());
        let back = SlotBook::parse(&text).expect("BOM book parses");
        assert!(back.get("Beach").is_some());
    }

    #[test]
    fn round_trip_keeps_everything_in_order() {
        let mut b = SlotBook::new();
        b.set("Beach day", full());
        b.set("Empty", Appearance::new());
        b.set("Plain", look(&[7, 8]));
        let text = b.serialize();
        assert!(text.starts_with("cac-outfits 3\n"));
        let back = SlotBook::parse(&text).unwrap();
        assert_eq!(back, b);
        assert_eq!(back.serialize(), text);
        assert_eq!(b.names().collect::<Vec<_>>(), vec!["Beach day", "Empty", "Plain"]);
        assert_eq!(back.get("Beach day").unwrap().sliders(), &[(0x2a, 0.75), (0x10, -0.1)]);
    }

    #[test]
    fn floats_survive_the_text_exactly() {
        let mut a = Appearance::new();
        for (i, v) in [0.1f32, 1.0 / 3.0, -2.5e-7, 123456.79, f32::MIN_POSITIVE].into_iter().enumerate() {
            a.set_slider(i as u32, v);
        }
        a.set_height(167.3);
        let mut b = SlotBook::new();
        b.set("f", a);
        assert_eq!(SlotBook::parse(&b.serialize()).unwrap(), b);
    }

    #[test]
    fn set_replaces_in_place_and_rejects_empty_name() {
        let mut b = SlotBook::new();
        b.set("a", look(&[1]));
        b.set("b", look(&[2]));
        b.set("a", look(&[3]));
        assert_eq!(b.names().collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(b.get("a").unwrap().outfit.pieces(), &[Piece::new(3)]);
        assert!(!b.set("  \t ", look(&[1])));
    }

    #[test]
    fn names_and_models_are_cleaned_so_files_stay_parsable() {
        let mut b = SlotBook::new();
        let mut a = look(&[1]);
        a.model = Some("bad\tmodel\nname".into());
        b.set("bad\tname\nwith lines", a);
        let back = SlotBook::parse(&b.serialize()).unwrap();
        assert_eq!(back, b);
        assert_eq!(back.get("bad name with lines").unwrap().model.as_deref(), Some("bad model name"));
    }

    #[test]
    fn rename_and_remove() {
        let mut b = SlotBook::new();
        b.set("a", look(&[1]));
        b.set("b", look(&[2]));
        assert!(!b.rename("a", "b"));
        assert!(!b.rename("zz", "c"));
        assert!(b.rename("a", "c"));
        assert!(b.remove("b"));
        assert!(!b.remove("b"));
        assert_eq!(b.names().collect::<Vec<_>>(), vec!["c"]);
    }

    #[test]
    fn version_1_files_still_read() {
        let b = SlotBook::parse("cac-outfits 1\nslot\told\n0000000a 0000000b\n").unwrap();
        assert_eq!(b.get("old").unwrap().outfit.pieces(), &[Piece { item: 0xa, pack: 0xb }]);
        assert_eq!(b.get("old").unwrap().model, None);
        // v2 keywords are not special in a v1 file: they are malformed pieces.
        assert_eq!(SlotBook::parse("cac-outfits 1\nslot\tx\nmodel\ty\n"), Err(StoreError::BadLine(3)));
    }

    #[test]
    fn refuses_newer_version_and_garbage() {
        assert_eq!(SlotBook::parse("cac-outfits 4\n"), Err(StoreError::UnsupportedVersion(4)));
        assert_eq!(SlotBook::parse(""), Err(StoreError::NotAnOutfitFile));
        assert_eq!(SlotBook::parse("hello\n"), Err(StoreError::NotAnOutfitFile));
        assert_eq!(SlotBook::parse("cac-outfits 2\n1 2\n"), Err(StoreError::BadLine(2)));
        assert_eq!(SlotBook::parse("cac-outfits 2\nslot\tx\nzz 1\n"), Err(StoreError::BadLine(3)));
        assert_eq!(SlotBook::parse("cac-outfits 2\nslot\tx\n1 2 3\n"), Err(StoreError::BadLine(3)));
        assert_eq!(
            SlotBook::parse("cac-outfits 2\nslot\tx\nslot\tx\n"),
            Err(StoreError::DuplicateSlot("x".into()))
        );
    }

    #[test]
    fn a_bad_line_drops_only_its_own_slot() {
        let text = "cac-outfits 3\nslot\tgood one\n0000000a 0000000b\nslot\tbroken\n0000000c 0000000d\nzz top\n0000000e 0000000f\n\
                    slot\tgood two\nheight\t171\n00000001 00000002\nslot\tgood one\n00000003 00000004\n";
        let (b, dropped) = SlotBook::parse_salvage(text).unwrap();
        assert_eq!(b.names().collect::<Vec<_>>(), vec!["good one", "good two"]);
        assert_eq!(b.get("good one").unwrap().outfit.pieces(), &[Piece { item: 0xa, pack: 0xb }], "the first of two same names stays");
        assert_eq!(b.get("good two").unwrap().height_cm, Some(171.0));
        assert_eq!(dropped, vec![StoreError::BadLine(6), StoreError::DuplicateSlot("good one".into())]);
        // the strict read still names the first problem
        assert_eq!(SlotBook::parse(text), Err(StoreError::BadLine(6)));
        // lines before any slot, an empty name and an over-long line each lose only what they touch
        let long = format!("cac-outfits 3\n1 2\nslot\t \n00000005 00000006\nslot\tlong\n{}\nslot\tok\n00000007 00000008\n", "a".repeat(MAX_LINE + 1));
        let (b, dropped) = SlotBook::parse_salvage(&long).unwrap();
        assert_eq!(b.names().collect::<Vec<_>>(), vec!["ok"]);
        assert_eq!(dropped, vec![StoreError::BadLine(2), StoreError::BadLine(3), StoreError::TooLarge(6)]);
        // newer versions and non-books are still refused whole
        assert_eq!(SlotBook::parse_salvage("cac-outfits 4\nslot\tx\n"), Err(StoreError::UnsupportedVersion(4)));
        assert_eq!(SlotBook::parse_salvage("hello\n"), Err(StoreError::NotAnOutfitFile));
    }

    #[test]
    fn malformed_v2_fields_are_refused() {
        let bad = [
            "height\tabc",
            "height\tNaN",
            "height\tinf",
            "height\t-5",
            "height\t170\nheight\t171",
            "model\t",
            "model\ta\nmodel\tb",
            "slider\t0000002a",
            "slider\t0000002a nan",
            "slider\tzz 1",
            "slider\t0000002a 1 2",
            "slider\t0000002a 1\nslider\t0000002a 2",
        ];
        for body in bad {
            let text = format!("cac-outfits 2\nslot\tx\n{body}\n");
            assert!(matches!(SlotBook::parse(&text), Err(StoreError::BadLine(_))), "{body:?}");
        }
    }

    #[test]
    fn truncated_file_never_yields_a_half_slot_with_bad_data() {
        let mut b = SlotBook::new();
        b.set("a", full());
        let text = b.serialize();
        // Cutting at every byte either parses to a valid book or errors; it never panics.
        for cut in 0..text.len() {
            if text.is_char_boundary(cut) {
                let _ = SlotBook::parse(&text[..cut]);
            }
        }
    }

    #[test]
    fn limits_stop_hostile_slot_files() {
        let long = format!("cac-outfits 2\nslot\t{}\n", "x".repeat(MAX_LINE));
        assert!(matches!(SlotBook::parse(&long), Err(StoreError::TooLarge(2))));
        let mut slots = String::from("cac-outfits 2\n");
        for i in 0..=MAX_SLOTS {
            slots.push_str(&format!("slot\ts{i}\n"));
        }
        assert!(matches!(SlotBook::parse(&slots), Err(StoreError::TooLarge(_))));
        let mut pieces = String::from("cac-outfits 2\nslot\tp\n");
        for i in 0..=MAX_PIECES {
            pieces.push_str(&format!("{i:08x} 00000001\n"));
        }
        assert!(matches!(SlotBook::parse(&pieces), Err(StoreError::TooLarge(_))));
        let mut sliders = String::from("cac-outfits 2\nslot\tp\n");
        for i in 0..=crate::appearance::MAX_SLIDERS {
            sliders.push_str(&format!("slider\t{i:08x} 0.5\n"));
        }
        assert!(matches!(SlotBook::parse(&sliders), Err(StoreError::TooLarge(_))));
        // Exactly at the limits is fine, and saving refuses to exceed them too.
        let mut ok = String::from("cac-outfits 2\nslot\tp\n");
        for i in 0..MAX_PIECES {
            ok.push_str(&format!("{i:08x} 00000001\n"));
        }
        let book = SlotBook::parse(&ok).unwrap();
        assert_eq!(SlotBook::parse(&book.serialize()).unwrap(), book);
        let mut big = Appearance::new();
        big.outfit = Outfit::from_pieces((0..=MAX_PIECES as u32).map(Piece::new));
        assert!(!SlotBook::new().set("x", big));
    }

    #[test]
    fn comments_and_crlf_are_fine() {
        let b = SlotBook::parse("; hi\r\ncac-outfits 2\r\n; c\r\nslot\ta\r\nheight\t170\r\n0000000a 0000000b\r\n").unwrap();
        assert_eq!(b.get("a").unwrap().height_cm, Some(170.0));
        assert_eq!(b.get("a").unwrap().outfit.pieces(), &[Piece { item: 0xa, pack: 0xb }]);
    }

    #[test]
    fn legacy_file_imports_into_a_slot() {
        let mut b = SlotBook::new();
        let mut a = Appearance::new();
        a.outfit = Outfit::from_legacy("; x\n9d40f390 44e21c90\n");
        b.set("Vicky default", a);
        assert_eq!(SlotBook::parse(&b.serialize()).unwrap(), b);
    }

    #[test]
    fn v3_round_trip_keeps_all_extended_fields() {
        let mut a = full();
        assert!(a.set_body_size(1.075));
        a.face_sliders = vec![("eye_s".into(), 0.08), ("head_w".into(), -0.05)];
        a.eye_rgb = Some([0x2e, 0x6c, 0xc8]);
        a.hair_col = vec![
            "0 1 200 80 60 0 45 70 85 0".into(),
            "1 1 30 90 50 1 15 60 70 25".into(),
        ];
        a.colourways = vec![
            (0x6df7_e091, Colourway { palette: 0x1a5e_6fbf, rows: [0x39, 0x06, 0x00] }),
            (0x4084_05aa, Colourway { palette: 0x1a5e_6fbf, rows: [0xe9, 0x00, 0x64] }),
        ];
        a.mat_overrides = vec![
            (0xc698_79c5, 0, [0xbc, 0x4a, 0x00]),
            (0xc698_79c5, 20, [0x11, 0x22, 0x33]),
        ];
        let mut b = SlotBook::new();
        assert!(b.set("Full v3", a.clone()));
        let text = b.serialize();
        assert!(text.starts_with("cac-outfits 3\n"));
        assert!(text.contains("size\t1.075\n"));
        assert!(text.contains("face\teye_s 0.08\n"));
        assert!(text.contains("eye\t2e6cc8\n"));
        assert!(text.contains("haircol\t0 1 200 80 60 0 45 70 85 0\n"));
        assert!(text.contains("colourway\t6df7e091 1a5e6fbf 39 06 00\n"));
        assert!(text.contains("mat\tc69879c5 0 bc4a00\n"));
        let back = SlotBook::parse(&text).unwrap();
        assert_eq!(back, b);
        assert_eq!(back.get("Full v3"), Some(&a));
        assert_eq!(back.entries().len(), 1);
    }

    #[test]
    fn version_2_files_still_read_and_reject_v3_keywords() {
        let v2 = "cac-outfits 2\nslot\told\nmodel\tcs_vicki\nheight\t170.5\nslider\t0000002a 0.5\n0000000a 0000000b\n";
        let b = SlotBook::parse(v2).unwrap();
        let old = b.get("old").unwrap();
        assert_eq!(old.model.as_deref(), Some("cs_vicki"));
        assert_eq!(old.height_cm, Some(170.5));
        assert_eq!(old.sliders(), &[(0x2a, 0.5)]);
        assert_eq!(old.outfit.pieces(), &[Piece { item: 0xa, pack: 0xb }]);
        assert_eq!(old.body_size, None);
        assert!(old.face_sliders.is_empty());
        assert_eq!(old.eye_rgb, None);
        assert!(old.hair_col.is_empty());
        assert!(old.colourways.is_empty());
        assert!(old.mat_overrides.is_empty());
        for line in [
            "size\t1.05",
            "face\teye_s 0.1",
            "eye\t2e6cc8",
            "haircol\t0 1 200 80 60",
            "colourway\t6df7e091 1a5e6fbf 39 06 00",
            "mat\tc69879c5 0 bc4a00",
        ] {
            let text = format!("cac-outfits 2\nslot\tx\n{line}\n");
            assert_eq!(SlotBook::parse(&text), Err(StoreError::BadLine(3)), "{line}");
        }
    }

    #[test]
    fn malformed_v3_fields_and_caps_are_refused() {
        let bad = [
            "size\tabc",
            "size\tNaN",
            "size\tinf",
            "size\t0",
            "size\t-1.0",
            "size\t1.0\nsize\t1.1",
            "face\teye_s",
            "face\teye_s nan",
            "face\teye_s inf",
            "face\teye_s 0.1 0.2",
            "face\teye_s 0.1\nface\teye_s 0.2",
            "eye\t12345",
            "eye\t1234567",
            "eye\tzzzzzz",
            "eye\t+12345",
            "eye\t112233\neye\t445566",
            "haircol\t   ",
            "colourway\t6df7e091 1a5e6fbf 39 06",
            "colourway\t6df7e091 1a5e6fbf 39 06 00 01",
            "colourway\t6df7e091 00000000 39 06 00",
            "colourway\t6df7e091 1a5e6fbf 100 06 00",
            "colourway\t+6df7e091 1a5e6fbf 39 06 00",
            "colourway\t6df7e091 1a5e6fbf 39 06 00\ncolourway\t6df7e091 1a5e6fbf 01 02 03",
            "mat\tc69879c5 0 12345",
            "mat\tc69879c5 256 112233",
            "mat\tc69879c5 +0 112233",
            "mat\tc69879c5 0 112233 extra",
            "mat\tzzzzzzzz 0 112233",
            "mat\tc69879c5 0 112233\nmat\tc69879c5 0 445566",
        ];
        for body in bad {
            let text = format!("cac-outfits 3\nslot\tx\n{body}\n");
            assert!(matches!(SlotBook::parse(&text), Err(StoreError::BadLine(_))), "{body:?}");
        }
        // Caps on parse
        let mut faces = String::from("cac-outfits 3\nslot\tp\n");
        for i in 0..=MAX_FACE_SLIDERS {
            faces.push_str(&format!("face\tk{i} 0.01\n"));
        }
        assert!(matches!(SlotBook::parse(&faces), Err(StoreError::TooLarge(_))));

        let mut hairs = String::from("cac-outfits 3\nslot\tp\n");
        for i in 0..=MAX_HAIR_COL {
            hairs.push_str(&format!("haircol\t{i} 1 0 50 50\n"));
        }
        assert!(matches!(SlotBook::parse(&hairs), Err(StoreError::TooLarge(_))));

        let mut cws = String::from("cac-outfits 3\nslot\tp\n");
        for i in 0..=MAX_COLOURWAYS {
            cws.push_str(&format!("colourway\t{:08x} 1a5e6fbf 00 01 02\n", i + 1));
        }
        assert!(matches!(SlotBook::parse(&cws), Err(StoreError::TooLarge(_))));

        let mut mats = String::from("cac-outfits 3\nslot\tp\n");
        for i in 0..=MAX_MAT_OVERRIDES {
            mats.push_str(&format!("mat\t{:08x} 0 112233\n", i + 1));
        }
        assert!(matches!(SlotBook::parse(&mats), Err(StoreError::TooLarge(_))));

        // Caps on set()
        let mut big = Appearance::new();
        big.face_sliders = (0..=MAX_FACE_SLIDERS).map(|i| (format!("k{i}"), 0.1)).collect();
        assert!(!SlotBook::new().set("x", big));
    }
}
