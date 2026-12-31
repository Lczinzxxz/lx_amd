//! Save to wardrobe, game-free rules: which of the title's wardrobe slots may take a look, and what a write must read
//! back as. Port of Modmee 0.41.1 `wardrobesave.inc` (KLVS and Z-ROX, GPL-3.0-or-later): the ten slot keys, the free
//! slot rule, the number and title written beside the items, and the read-back after each of the three writes.
//! The live side is `wardrobe_save.rs`; the menu only shows `SlotView`s and never writes.
//!
//! A slot is written only when the player picked it and it is empty. The active and second outfit, a slot that shares
//! its collection with another, and a look already in the wardrobe are refused. Nothing here retries.

/// The ten player-defined outfit keys the wardrobe lists (Modmee `ward::keys`).
pub const KEYS: [u32; 10] = [
    0x563e_915a, 0x6d89_bedc, 0x8802_74e1, 0x9c0b_9d3b, 0x9dc7_a0b3, 0xb8a0_5664, 0xca63_79ea, 0xe251_a9c6, 0xfd37_5f91, 0xfefd_631d,
];
/// What a saved slot's type reads back as once written (Modmee `title`).
pub const TITLE: u32 = 0xcbe6_2f7c;
/// A slot with no collection (Modmee `absent`).
pub const ABSENT: u32 = 0xffff_ffff;
/// Most pieces one wardrobe slot is given (the collection bound, `probe_logic::COLL_MAX_ITEMS`).
pub const MAX_PIECES: usize = 255;

/// A collection handle that names nothing (`REQUEST_OUTFIT_COLLECTION`'s 0xFFFF low half, or Modmee's `absent`).
pub fn handle_absent(h: u32) -> bool {
    h == ABSENT || h & 0xFFFF == 0xFFFF
}

/// (item, variant) pairs in a fixed order, so two reads of the same collection compare equal.
pub fn sorted(mut v: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    v.sort_unstable();
    v
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub handle: u32,
    pub label: u32,
    pub number: u32,
    pub items: Vec<(u32, u32)>,
}

impl Slot {
    pub fn new(handle: u32, label: u32, number: u32, items: Vec<(u32, u32)>) -> Slot {
        Slot { handle, label, number, items: sorted(items) }
    }

    pub fn empty(&self) -> bool {
        self.label == 0 && self.number == 0 && self.items.is_empty()
    }
}

/// What the game holds for one character: its active and second outfit keys and the ten slots, in `KEYS` order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Book {
    pub who: u32,
    pub active: u32,
    pub other: u32,
    pub active_handle: u32,
    pub active_items: Vec<(u32, u32)>,
    pub slots: Vec<Slot>,
}

impl Book {
    /// Slot `i` shares its collection with another slot.
    fn aliased(&self, i: usize) -> bool {
        let h = self.slots[i].handle;
        !handle_absent(h) && self.slots.iter().enumerate().any(|(k, s)| k != i && s.handle == h)
    }

    /// Slot `i` is the active or second outfit, or shares the active collection.
    fn locked(&self, i: usize) -> bool {
        KEYS[i] == self.active || KEYS[i] == self.other
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    /// Empty: the one state a save may pick.
    Free,
    /// Holds an outfit of this many pieces.
    Used(usize),
    /// The outfit being worn, its twin, or a slot sharing a collection: never written.
    Locked,
}

/// What the menu lists for slot `i` (0-based; shown as "Slot i+1").
pub fn views(book: &Book) -> Vec<SlotState> {
    (0..KEYS.len())
        .map(|i| {
            let s = &book.slots[i];
            if book.locked(i) || book.aliased(i) {
                SlotState::Locked
            } else if s.empty() {
                SlotState::Free
            } else {
                SlotState::Used(s.items.len())
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoPieces,
    TooMany,
    BadSlot,
    Locked,
    NotEmpty,
    Duplicate(usize),
}

impl Refusal {
    /// One short sentence for the menu.
    pub fn text(&self) -> String {
        match self {
            Refusal::NoPieces => "No clothes to save.".into(),
            Refusal::TooMany => "Too many pieces for one wardrobe slot.".into(),
            Refusal::BadSlot => "No such wardrobe slot.".into(),
            Refusal::Locked => "That slot is in use by the title. Nothing written.".into(),
            Refusal::NotEmpty => "That slot is not empty. Nothing written.".into(),
            Refusal::Duplicate(i) => format!("Already in the wardrobe, slot {}.", i + 1),
        }
    }
}

/// Where a save goes: the slot picked and the number written beside it (the lowest not used by a saved slot).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Destination {
    pub slot: usize,
    pub number: u32,
}

/// Decides one save of `pairs` into the slot the player picked. Never chooses a slot itself.
pub fn plan(book: &Book, slot: usize, pairs: &[(u32, u32)]) -> Result<Destination, Refusal> {
    if pairs.is_empty() {
        return Err(Refusal::NoPieces);
    }
    if pairs.len() > MAX_PIECES {
        return Err(Refusal::TooMany);
    }
    if slot >= KEYS.len() || book.slots.len() != KEYS.len() {
        return Err(Refusal::BadSlot);
    }
    let want = sorted(pairs.to_vec());
    if let Some(i) = book.slots.iter().position(|s| !s.items.is_empty() && s.items == want) {
        return Err(Refusal::Duplicate(i));
    }
    if book.locked(slot) || book.aliased(slot) {
        return Err(Refusal::Locked);
    }
    if !book.slots[slot].empty() {
        return Err(Refusal::NotEmpty);
    }
    let mut used = vec![false; KEYS.len() + 1];
    for s in &book.slots {
        if s.label == TITLE && (s.number as usize) < used.len() {
            used[s.number as usize] = true;
        }
    }
    let number = used.iter().position(|u| !*u).unwrap_or(used.len()) as u32;
    Ok(Destination { slot, number })
}

/// Nothing but slot `slot` differs between the two reads (Modmee `unchanged`).
pub fn unchanged_but(before: &Book, after: &Book, slot: usize) -> bool {
    before.who == after.who
        && before.active == after.active
        && before.other == after.other
        && before.active_handle == after.active_handle
        && before.active_items == after.active_items
        && before.slots.len() == after.slots.len()
        && before.slots.iter().zip(&after.slots).enumerate().all(|(i, (a, b))| i == slot || a == b)
}

/// The read-back after one write (Modmee `check`): only the picked slot changed, no other slot shares its collection,
/// its collection is the one first seen (`written`, set on the first read-back), and it holds `label`, `number` and
/// exactly `items`. Returns false on any difference; the caller stops and never retries.
pub fn read_back_ok(before: &Book, after: &Book, slot: usize, written: &mut u32, label: u32, number: u32, items: &[(u32, u32)]) -> bool {
    if !unchanged_but(before, after, slot) {
        return false;
    }
    let s = &after.slots[slot];
    if after.slots.iter().enumerate().any(|(i, o)| i != slot && o.handle == s.handle) {
        return false;
    }
    if *written == ABSENT {
        *written = s.handle;
    }
    *written != ABSENT && s.handle == *written && s.label == label && s.number == number && s.items == sorted(items.to_vec())
}

/// After a copy the title refused or did not answer: the book is the one first read, the slot is still empty and
/// nothing was shared into it. Only then was nothing written (Modmee `wardrobesave.inc` 249-263 treats an unproven
/// write as uncertain).
pub fn copy_left_nothing(before: &Book, after: &Book, slot: usize) -> bool {
    before == after && after.slots.get(slot).is_some_and(|s| s.empty()) && !after.aliased(slot)
}

/// The pieces of `items` that are clothes: what `is_body` calls the person's own (body, hair, tattoos, nails) stays
/// out, the wardrobe takes clothes only.
pub fn clothes_only(items: &[u32], is_body: &dyn Fn(u32) -> bool) -> Vec<u32> {
    items.iter().copied().filter(|i| !is_body(*i)).collect()
}

/// A look's pieces as the pairs a wardrobe slot takes: no zero items, no repeats, the default variant where none is
/// set, at most `MAX_PIECES`. `vars` are the looks' (item, variant) overrides.
pub fn clean_pairs(items: &[u32], vars: &[(u32, u32)], default_variant: u32) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &i in items {
        if i == 0 || out.iter().any(|(o, _)| *o == i) {
            continue;
        }
        let v = vars.iter().find(|(o, _)| *o == i).map(|(_, v)| *v).filter(|v| *v != 0).unwrap_or(default_variant);
        out.push((i, v));
    }
    out.truncate(MAX_PIECES);
    out
}

/// Highest item category the wardrobe takes (Modmee `wardrobesave.inc` 167: `p->cat>30` is refused).
pub const MAX_CATEGORY: u32 = 30;

/// What is known of one piece, read by the live side (`wardrobe_save.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// One of Villain Wear's own ids, or a synthetic child of a stock item (twin, eye, skin, colourway, fur, kit).
    pub ours: bool,
    /// In the title's wardrobe catalogue.
    pub in_catalog: bool,
    /// Has a record in the item table of the played body's type (not the other sex's piece).
    pub fits_body: bool,
    /// The item's category, None when unreadable.
    pub category: Option<u32>,
}

/// Why a piece cannot go into a title wardrobe slot (None: it can). Modmee `wardrobesave.inc` 149-176 refuses these;
/// here they are left out of the save.
pub fn drop_reason(f: &Facts) -> Option<&'static str> {
    if f.ours {
        Some("ours")
    } else if !f.in_catalog {
        Some("not_in_catalog")
    } else if !f.fits_body {
        Some("wrong_sex")
    } else if f.category.is_none_or(|c| c > MAX_CATEGORY) {
        Some("category")
    } else {
        None
    }
}

/// `pairs` without the pieces a title wardrobe slot must not hold; the second list is what was left out and why.
pub fn saveable_pairs(pairs: &[(u32, u32)], facts: &dyn Fn(u32) -> Facts) -> (Vec<(u32, u32)>, Vec<(u32, &'static str)>) {
    let mut kept = Vec::new();
    let mut out = Vec::new();
    for &(i, v) in pairs {
        match drop_reason(&facts(i)) {
            None => kept.push((i, v)),
            Some(why) => out.push((i, why)),
        }
    }
    (kept, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DV: u32 = 0x44E2_1C90;

    #[test]
    fn clothes_only_drops_the_body_pieces() {
        assert_eq!(clothes_only(&[1, 2, 3], &|i| i == 2), vec![1, 3]);
        assert!(clothes_only(&[2], &|i| i == 2).is_empty());
    }

    fn slot(h: u32, items: &[(u32, u32)]) -> Slot {
        Slot::new(h, 0, 0, items.to_vec())
    }

    fn book() -> Book {
        let slots = (0..KEYS.len()).map(|_| Slot::new(ABSENT, 0, 0, vec![])).collect();
        Book { who: 1, active: 0x9d26_590d, other: 0x9d26_590d, active_handle: 0x10033, active_items: vec![(1, 2)], slots }
    }

    #[test]
    fn keys_are_the_ten_modmee_keys() {
        assert_eq!(KEYS.len(), 10);
        assert_eq!(KEYS[0], 0x563e915a);
        assert_eq!(KEYS[9], 0xfefd631d);
        assert_eq!(TITLE, 0xcbe62f7c);
    }

    #[test]
    fn handles_absent() {
        assert!(handle_absent(ABSENT));
        assert!(handle_absent(0xFFFF));
        assert!(!handle_absent(0x10033));
    }

    #[test]
    fn empty_book_all_free() {
        assert!(views(&book()).iter().all(|s| *s == SlotState::Free));
    }

    #[test]
    fn picked_free_slot_is_planned_with_number_zero() {
        let d = plan(&book(), 3, &[(10, DV)]).unwrap();
        assert_eq!(d, Destination { slot: 3, number: 0 });
    }

    #[test]
    fn number_skips_used_titles() {
        let mut b = book();
        b.slots[0] = Slot::new(0x100, TITLE, 0, vec![(5, DV)]);
        b.slots[1] = Slot::new(0x101, TITLE, 1, vec![(6, DV)]);
        b.slots[2] = Slot::new(0x102, 0, 2, vec![(7, DV)]); // not a title: number 2 stays free
        assert_eq!(plan(&b, 4, &[(10, DV)]).unwrap().number, 2);
    }

    #[test]
    fn used_slot_is_never_overwritten() {
        let mut b = book();
        b.slots[2] = Slot::new(0x100, TITLE, 0, vec![(5, DV)]);
        assert_eq!(plan(&b, 2, &[(10, DV)]), Err(Refusal::NotEmpty));
        assert_eq!(views(&b)[2], SlotState::Used(1));
    }

    #[test]
    fn slot_with_only_a_label_is_not_empty() {
        let mut b = book();
        b.slots[1] = Slot::new(ABSENT, TITLE, 0, vec![]);
        assert_eq!(plan(&b, 1, &[(10, DV)]), Err(Refusal::NotEmpty));
    }

    #[test]
    fn active_and_second_keys_are_locked() {
        let mut b = book();
        b.active = KEYS[4];
        b.other = KEYS[6];
        assert_eq!(plan(&b, 4, &[(10, DV)]), Err(Refusal::Locked));
        assert_eq!(plan(&b, 6, &[(10, DV)]), Err(Refusal::Locked));
        assert_eq!(views(&b)[4], SlotState::Locked);
        assert!(plan(&b, 5, &[(10, DV)]).is_ok());
    }

    #[test]
    fn shared_collection_is_locked() {
        let mut b = book();
        b.slots[0] = slot(0x200, &[]);
        b.slots[1] = slot(0x200, &[]);
        assert_eq!(plan(&b, 0, &[(10, DV)]), Err(Refusal::Locked));
        assert_eq!(plan(&b, 2, &[(10, DV)]).map(|d| d.slot), Ok(2));
    }

    #[test]
    fn duplicate_look_is_refused_in_any_order() {
        let mut b = book();
        b.slots[5] = Slot::new(0x300, TITLE, 0, vec![(2, DV), (1, DV)]);
        assert_eq!(plan(&b, 0, &[(1, DV), (2, DV)]), Err(Refusal::Duplicate(5)));
    }

    #[test]
    fn bad_input_is_refused() {
        assert_eq!(plan(&book(), 0, &[]), Err(Refusal::NoPieces));
        assert_eq!(plan(&book(), 10, &[(1, DV)]), Err(Refusal::BadSlot));
        let many: Vec<(u32, u32)> = (1..=300).map(|i| (i, DV)).collect();
        assert_eq!(plan(&book(), 0, &many), Err(Refusal::TooMany));
    }

    #[test]
    fn unchanged_but_ignores_only_the_picked_slot() {
        let a = book();
        let mut b = a.clone();
        b.slots[3] = Slot::new(0x400, 0, 0, vec![(1, DV)]);
        assert!(unchanged_but(&a, &b, 3));
        assert!(!unchanged_but(&a, &b, 2));
        let mut c = a.clone();
        c.active_items.push((9, 9));
        assert!(!unchanged_but(&a, &c, 3));
    }

    #[test]
    fn read_back_follows_the_three_writes() {
        let before = book();
        let items = vec![(2, DV), (1, DV)];
        let mut written = ABSENT;
        let mut after = before.clone();
        after.slots[3] = Slot::new(0x500, 0, 0, items.clone());
        assert!(read_back_ok(&before, &after, 3, &mut written, 0, 0, &items));
        assert_eq!(written, 0x500);
        after.slots[3] = Slot::new(0x500, 0, 0, items.clone());
        after.slots[3].number = 2;
        assert!(read_back_ok(&before, &after, 3, &mut written, 0, 2, &items));
        after.slots[3].label = TITLE;
        assert!(read_back_ok(&before, &after, 3, &mut written, TITLE, 2, &items));
        assert!(!read_back_ok(&before, &after, 3, &mut written, TITLE, 1, &items));
    }

    #[test]
    fn read_back_fails_on_other_slot_change_wrong_items_or_moved_handle() {
        let before = book();
        let items = vec![(1, DV)];
        let mut written = ABSENT;
        let mut after = before.clone();
        after.slots[3] = Slot::new(0x500, 0, 0, items.clone());
        after.slots[7] = Slot::new(0x600, 0, 0, vec![(9, DV)]);
        assert!(!read_back_ok(&before, &after, 3, &mut written, 0, 0, &items));
        after.slots[7] = before.slots[7].clone();
        assert!(!read_back_ok(&before, &after, 3, &mut ABSENT.clone(), 0, 0, &[(2, DV)]));
        let mut w = 0x501;
        assert!(!read_back_ok(&before, &after, 3, &mut w, 0, 0, &items));
        let mut w = ABSENT;
        after.slots[3] = Slot::new(ABSENT, 0, 0, items.clone());
        assert!(!read_back_ok(&before, &after, 3, &mut w, 0, 0, &items), "no collection after the write");
        after.slots[3] = Slot::new(0x500, 0, 0, items.clone());
        after.slots[8] = Slot::new(0x500, 0, 0, vec![]);
        assert!(!read_back_ok(&before, &after, 3, &mut ABSENT.clone(), 0, 0, &items), "shares its collection");
    }

    #[test]
    fn clean_pairs_dedupes_defaults_and_caps() {
        let p = clean_pairs(&[0, 5, 6, 5, 7], &[(6, 0x77), (7, 0)], DV);
        assert_eq!(p, vec![(5, DV), (6, 0x77), (7, DV)]);
        let many: Vec<u32> = (1..=400).collect();
        assert_eq!(clean_pairs(&many, &[], DV).len(), MAX_PIECES);
    }

    #[test]
    fn refusal_texts_are_short_sentences() {
        for r in [Refusal::NoPieces, Refusal::TooMany, Refusal::BadSlot, Refusal::Locked, Refusal::NotEmpty, Refusal::Duplicate(2)] {
            let t = r.text();
            assert!(t.ends_with('.') && t.len() < 60, "{t}");
        }
    }

    fn good() -> Facts {
        Facts { ours: false, in_catalog: true, fits_body: true, category: Some(12) }
    }

    #[test]
    fn a_stock_catalogue_piece_of_the_body_is_kept() {
        assert_eq!(drop_reason(&good()), None);
        assert_eq!(drop_reason(&Facts { category: Some(MAX_CATEGORY), ..good() }), None);
    }

    #[test]
    fn each_reason_drops_the_piece() {
        assert_eq!(drop_reason(&Facts { ours: true, ..good() }), Some("ours"));
        assert_eq!(drop_reason(&Facts { in_catalog: false, ..good() }), Some("not_in_catalog"));
        assert_eq!(drop_reason(&Facts { fits_body: false, ..good() }), Some("wrong_sex"));
        assert_eq!(drop_reason(&Facts { category: Some(MAX_CATEGORY + 1), ..good() }), Some("category"));
        assert_eq!(drop_reason(&Facts { category: None, ..good() }), Some("category"), "unreadable = refuse");
    }

    #[test]
    fn saveable_pairs_keeps_order_and_variants_and_names_the_drops() {
        let f = |i: u32| match i {
            2 => Facts { ours: true, ..good() },
            4 => Facts { fits_body: false, ..good() },
            _ => good(),
        };
        let (kept, out) = saveable_pairs(&[(1, 10), (2, 20), (3, 30), (4, 40)], &f);
        assert_eq!(kept, vec![(1, 10), (3, 30)]);
        assert_eq!(out, vec![(2, "ours"), (4, "wrong_sex")]);
    }

    #[test]
    fn a_refused_copy_is_clean_only_when_the_slot_reads_empty_and_the_book_is_unchanged() {
        let b = book();
        assert!(copy_left_nothing(&b, &b, 3));
        let mut after = book();
        after.slots[3] = Slot::new(0x10077, TITLE, 2, vec![(1, 2)]);
        assert!(!copy_left_nothing(&b, &after, 3), "the slot took something");
        let mut moved = book();
        moved.active_handle = 0x10099;
        assert!(!copy_left_nothing(&b, &moved, 3), "the book changed");
        assert!(!copy_left_nothing(&b, &b, 99), "no such slot");
    }
}
