//! The title's own split between a person's body pieces (head, skin, hair, tattoos, piercings, nails, eyes) and clothing.
//! Port of the rule of Modmee 0.41.1 `creator.inc` g_pg_cls / g_pg_place / pg_cls (KLVS and Z-ROX, GPL-3.0-or-later;
//! Villain Wear is GPL-3.0-or-later, see NOTICE.md): a piece seen in the title's appearance copy
//! (`_COPY_APPEARANCE_OF_PED_TO_OUTFIT_COLLECTION`) is the body's own, a piece the ped wears beyond that is clothing.
//! Learnt per piece and per place (the worn slot); a place is the body's only when every piece seen there was.
//! The runtime side is `body_split`; this module only decides. Std only.

use std::collections::HashMap;

/// Pieces remembered at most.
pub const PIECE_CAP: usize = 8192;
/// Places remembered at most.
pub const PLACE_CAP: usize = 256;
/// Pieces seen in a place before the place speaks for a piece nothing else knows.
pub const PLACE_MIN: u16 = 3;
/// Worn pieces, and of them pieces in the appearance copy, a read needs before it teaches anything.
pub const LEARN_MIN: usize = 3;
/// File beside the config.
pub const FILE: &str = "villain-wear-body-split.txt";

/// Pieces that are the body whatever has been learnt: both leads' own body lists and the story/baked head and body
/// tables. Modmee `creator.inc` pg_cls answers 2 (the body's own) for these first, "incomplete appearance reads can
/// make an identity part look like clothing".
pub fn forced_body(item: u32) -> bool {
    cac_core::outfits::LUCIA_BODY.contains(&item) || crate::appearance_logic::JASON_BODY.contains(&item) || crate::story_body_logic::is_anatomy(item)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Clothing,
    Body,
}

#[derive(Clone, Debug, Default)]
pub struct Split {
    pieces: HashMap<u32, Class>,
    /// place -> (pieces seen as body, pieces seen as clothing)
    places: HashMap<u32, (u16, u16)>,
    dirty: bool,
}

impl Split {
    /// One ped's copies: `appearance` the appearance copy's items, `worn` everything the ped wears (outfit copy).
    /// `slot_of` is the place of a piece. Body wins over clothing; the appearance items are body even when the outfit
    /// copy lacks them. Returns the number of pieces that changed class.
    pub fn learn(&mut self, appearance: &[u32], worn: &[u32], slot_of: &dyn Fn(u32) -> Option<u32>) -> usize {
        if appearance.is_empty() {
            // no appearance, no split: everything would read as clothing
            return 0;
        }
        // Modmee pg_learn (creator.inc 4954-4965): a whole read only, at least 3 worn pieces and 3 of them in the
        // appearance copy; a partial copy would teach body pieces as clothing
        if worn.len() < LEARN_MIN || worn.iter().filter(|i| appearance.contains(i)).count() < LEARN_MIN {
            return 0;
        }
        let mut changed = 0;
        for &i in appearance {
            changed += usize::from(self.put(i, Class::Body, slot_of(i)));
        }
        for &i in worn {
            if !appearance.contains(&i) {
                changed += usize::from(self.put(i, Class::Clothing, slot_of(i)));
            }
        }
        self.dirty |= changed > 0;
        changed
    }

    fn put(&mut self, item: u32, class: Class, slot: Option<u32>) -> bool {
        if item == 0 {
            return false;
        }
        match self.pieces.get(&item) {
            Some(&Class::Body) => return false,
            Some(&c) if c == class => return false,
            Some(_) => {}
            None if self.pieces.len() >= PIECE_CAP => return false,
            None => {}
        }
        let fresh = !self.pieces.contains_key(&item);
        self.pieces.insert(item, class);
        if let Some(s) = slot {
            if self.places.contains_key(&s) || self.places.len() < PLACE_CAP {
                let e = self.places.entry(s).or_insert((0, 0));
                match class {
                    Class::Body => {
                        e.0 = e.0.saturating_add(1);
                        if !fresh {
                            e.1 = e.1.saturating_sub(1);
                        }
                    }
                    Class::Clothing => e.1 = e.1.saturating_add(1),
                }
            }
        }
        true
    }

    /// The learnt class of a piece: its own, else its place's when that place held only body pieces.
    pub fn class(&self, item: u32, slot: Option<u32>) -> Option<Class> {
        if let Some(&c) = self.pieces.get(&item) {
            return Some(c);
        }
        let &(b, c) = self.places.get(&slot?)?;
        (c == 0 && b >= PLACE_MIN).then_some(Class::Body)
    }

    pub fn is_body(&self, item: u32, slot: Option<u32>) -> bool {
        self.class(item, slot) == Some(Class::Body)
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// True once after a change (for the writer).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// `P<TAB>item<TAB>b|c` and `S<TAB>slot<TAB>body<TAB>clothing` lines, sorted.
    pub fn to_text(&self) -> String {
        let mut out = String::from("# villain-wear body split: pieces the title copies as the body's own (b) or clothing (c)\n");
        let mut p: Vec<_> = self.pieces.iter().collect();
        p.sort_by_key(|(i, _)| **i);
        for (i, c) in p {
            out.push_str(&format!("P\t{i:08x}\t{}\n", if *c == Class::Body { 'b' } else { 'c' }));
        }
        let mut s: Vec<_> = self.places.iter().collect();
        s.sort_by_key(|(i, _)| **i);
        for (i, (b, c)) in s {
            out.push_str(&format!("S\t{i:08x}\t{b}\t{c}\n"));
        }
        out
    }

    /// Bad lines are skipped; the caps hold.
    pub fn from_text(text: &str) -> Split {
        let mut s = Split::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["P", i, c] if s.pieces.len() < PIECE_CAP => {
                    if let (Ok(i), Some(c)) = (u32::from_str_radix(i, 16), match *c { "b" => Some(Class::Body), "c" => Some(Class::Clothing), _ => None }) {
                        s.pieces.insert(i, c);
                    }
                }
                ["S", i, b, c] if s.places.len() < PLACE_CAP => {
                    if let (Ok(i), Ok(b), Ok(c)) = (u32::from_str_radix(i, 16), b.parse::<u16>(), c.parse::<u16>()) {
                        s.places.insert(i, (b, c));
                    }
                }
                _ => {}
            }
        }
        s
    }
}

/// A look's signature (order-free), to learn once per look change.
pub fn signature(items: &[u32]) -> u64 {
    items.iter().fold(items.len() as u64, |h, &i| h.wrapping_add(u64::from(i).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(i: u32) -> Option<u32> {
        Some(0x100 + i / 10)
    }

    #[test]
    fn appearance_is_body_rest_clothing() {
        let mut s = Split::default();
        assert_eq!(s.learn(&[1, 2, 3], &[1, 2, 3, 30, 31], &slot), 5);
        assert!(s.is_body(1, None) && s.is_body(2, None));
        assert_eq!(s.class(30, None), Some(Class::Clothing));
        assert_eq!(s.class(99, None), None);
    }

    #[test]
    fn body_wins_and_empty_appearance_learns_nothing() {
        let mut s = Split::default();
        s.learn(&[1, 2, 3], &[1, 2, 3, 5, 6], &slot);
        assert_eq!(s.learn(&[], &[5, 6, 7], &slot), 0);
        assert!(s.class(7, None).is_none());
        s.learn(&[1, 2, 6], &[1, 2, 6, 5, 3], &slot);
        assert!(s.is_body(6, None));
        // a later clothing sighting does not undo body
        s.learn(&[1, 2, 3], &[1, 2, 3, 6], &slot);
        assert!(s.is_body(6, None));
    }

    #[test]
    fn place_speaks_only_when_all_body() {
        let mut s = Split::default();
        s.learn(&[10, 11, 12], &[10, 11, 12], &slot);
        assert!(s.is_body(15, slot(15)), "place of three body pieces");
        s.learn(&[1, 2, 3], &[1, 2, 3, 13], &slot);
        assert!(!s.is_body(15, slot(15)), "a clothing piece in the place silences it");
        assert!(!s.is_body(15, None));
    }

    #[test]
    fn promotion_moves_place_count() {
        let mut s = Split::default();
        s.learn(&[1, 2, 3], &[1, 2, 3, 10], &slot);
        s.learn(&[10, 11, 12], &[10, 11, 12], &slot);
        assert!(s.is_body(14, slot(14)));
    }

    #[test]
    fn text_round_trip_and_caps() {
        let mut s = Split::default();
        s.learn(&[1, 2, 3], &[1, 2, 3, 40], &slot);
        let t = s.to_text();
        let r = Split::from_text(&format!("{t}garbage\nP\tzz\tb\n"));
        assert_eq!(r.len(), 4);
        assert!(r.is_body(2, None));
        assert_eq!(r.to_text(), t);
        let mut big = Split::default();
        let many: Vec<u32> = (1..=(PIECE_CAP as u32 + 50)).collect();
        big.learn(&many, &many, &|_| None);
        assert_eq!(big.len(), PIECE_CAP);
    }

    #[test]
    fn signature_ignores_order() {
        assert_eq!(signature(&[1, 2, 3]), signature(&[3, 1, 2]));
        assert_ne!(signature(&[1, 2, 3]), signature(&[1, 2, 4]));
    }

    #[test]
    fn partial_reads_teach_nothing() {
        let mut s = Split::default();
        assert_eq!(s.learn(&[1, 2, 3], &[1, 2], &slot), 0, "under 3 worn pieces");
        assert_eq!(s.learn(&[1, 2], &[1, 2, 30, 31], &slot), 0, "under 3 worn pieces in the appearance");
        assert_eq!(s.learn(&[1, 2, 9], &[1, 2, 30, 31], &slot), 0, "only 2 of the worn pieces in the appearance");
        assert!(s.is_empty());
        assert_eq!(s.learn(&[1, 2, 3], &[1, 2, 3], &slot), 3, "3 of 3 is enough");
    }

    #[test]
    fn forced_body_covers_both_leads_and_the_head_and_body_tables() {
        assert!(forced_body(cac_core::outfits::LUCIA_BODY[0]));
        assert!(forced_body(crate::appearance_logic::JASON_BODY[0]));
        assert!(forced_body(0x9b09_8d4e), "Lucia's own eyes");
        assert!(forced_body(0x144e_6ee3), "Lucia's head");
        assert!(!forced_body(0x1234_5678));
    }
}
