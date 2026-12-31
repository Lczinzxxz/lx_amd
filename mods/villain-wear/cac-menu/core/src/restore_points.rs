//! Restore points: a small ring of automatic snapshots of the lead's whole look (taken before risky changes) and a few
//! hold-save slots, kept in one slot book per lead (`villain-wear-restore-<lead>.txt`, written by the DLL). Pure
//! logic, host-tested. Ported idea: Kerosene's failsafe restore (MIT, Copyright 2026 ACDevkit and the Kerosene
//! contributors, v0.14.0-alpha): the last good look is kept before a change and put back on demand.

use crate::store::SlotBook;
use crate::Appearance;

/// Automatic restore points kept; the oldest goes when a new one is added.
pub const RING_MAX: usize = 6;
/// Hold-save slots kept; once full the oldest is overwritten.
pub const HOLD_SLOTS: usize = 3;
/// How long the hold-save key stays down before it saves.
pub const HOLD_MS: u64 = 1000;
pub const AUTO_PREFIX: &str = "auto-";
pub const HOLD_PREFIX: &str = "hold-";
/// The first good point of a lead: pinned, never trimmed from the ring (Modmee orig.inc keeps the original look until
/// a verified Restore replaces it; Kerosene's ring alone let it fall off after `RING_MAX` newer points).
pub const PIN_NAME: &str = "original";
/// Stock story-lead head pieces (1.0.2.1, `story_body_logic` Lucia / Jason `Place::Head`); the baked people heads
/// (`people_facts::HEADS`) count too.
const LEAD_HEADS: [u32; 2] = [0x144e_6ee3, 0x1ffa_54dc];
/// Fewest pieces of a whole look (the head slot plus 4 worn pieces, `fitness::has_valid_anatomy`).
const MIN_PIECES: usize = 4;

fn seq(name: &str, prefix: &str) -> Option<u64> {
    name.strip_prefix(prefix)?.parse().ok()
}

fn names<'a>(book: &'a SlotBook, prefix: &str) -> Vec<(&'a str, u64)> {
    book.names().filter_map(|n| seq(n, prefix).map(|s| (n, s))).collect()
}

/// A look worth keeping: a head piece and at least `MIN_PIECES` worn (a headless or bodiless capture is never a restore
/// point: Kerosene failsafe.cpp, Modmee orig.inc).
pub fn is_good(look: &Appearance) -> bool {
    look.outfit.len() >= MIN_PIECES
        && look.outfit.pieces().iter().any(|p| LEAD_HEADS.contains(&p.item) || cac_people_head(p.item))
}

fn cac_people_head(item: u32) -> bool {
    crate::people_facts::HEADS.binary_search(&item).is_ok()
}

/// The pinned first good point.
pub fn original(book: &SlotBook) -> Option<&Appearance> {
    book.get(PIN_NAME).filter(|a| is_good(a))
}

/// Pins the first good point: the oldest good automatic point a book already holds (books from before the pin), else
/// `look`. Nothing when a pin is there.
fn pin_first(book: &mut SlotBook, look: &Appearance) -> bool {
    if original(book).is_some() {
        return false;
    }
    let mut autos: Vec<(String, u64)> = names(book, AUTO_PREFIX).into_iter().map(|(n, s)| (n.to_owned(), s)).collect();
    autos.sort_by_key(|&(_, s)| s);
    let first = autos.iter().find_map(|(n, _)| book.get(n).filter(|a| is_good(a)).cloned()).unwrap_or_else(|| look.clone());
    book.remove(PIN_NAME);
    book.set(PIN_NAME, first)
}

/// Adds `look` as the newest automatic restore point and trims the ring. False (nothing changed) when the look is
/// not good or equals the newest point (a first pin alone still counts as a change).
pub fn push_auto(book: &mut SlotBook, look: &Appearance) -> bool {
    if !is_good(look) {
        return false;
    }
    let pinned = pin_first(book, look);
    if newest(book, false).is_some_and(|n| n == look) {
        return pinned;
    }
    let next = names(book, AUTO_PREFIX).iter().map(|&(_, s)| s).max().map_or(1, |m| m + 1);
    if !book.set(&format!("{AUTO_PREFIX}{next}"), look.clone()) {
        return false;
    }
    let mut autos: Vec<(String, u64)> = names(book, AUTO_PREFIX).into_iter().map(|(n, s)| (n.to_owned(), s)).collect();
    autos.sort_by_key(|&(_, s)| s);
    while autos.len() > RING_MAX {
        let (old, _) = autos.remove(0);
        book.remove(&old);
    }
    true
}

/// Saves `look` into a hold slot: the first free one, else the oldest one's. Returns the slot name.
pub fn hold_save(book: &mut SlotBook, look: &Appearance) -> Option<String> {
    if !is_good(look) {
        return None;
    }
    let held = names(book, HOLD_PREFIX);
    let name = match (1..=HOLD_SLOTS as u64).find(|i| !held.iter().any(|&(_, s)| s == *i)) {
        Some(i) => format!("{HOLD_PREFIX}{i}"),
        // book order is save order (`set` of an existing name keeps its place, so drop it first)
        None => book.names().find(|n| seq(n, HOLD_PREFIX).is_some()).map(str::to_owned)?,
    };
    book.remove(&name);
    book.set(&name, look.clone()).then_some(name)
}

/// The newest automatic restore point (`hold` false) or the newest hold-save (`hold` true).
pub fn newest(book: &SlotBook, hold: bool) -> Option<&Appearance> {
    let prefix = if hold { HOLD_PREFIX } else { AUTO_PREFIX };
    if hold {
        // the last hold slot in book order was saved last
        return book.entries().iter().rev().find(|(n, _)| seq(n, prefix).is_some()).map(|(_, a)| a).filter(|a| is_good(a));
    }
    let best = names(book, prefix).into_iter().max_by_key(|&(_, s)| s)?.0;
    book.get(best).filter(|a| is_good(a))
}

/// A held key: fires once, `HOLD_MS` after it went down; fires again only after a release.
#[derive(Default)]
pub struct HoldTimer {
    since: Option<u64>,
    fired: bool,
}

impl HoldTimer {
    pub const fn new() -> HoldTimer {
        HoldTimer { since: None, fired: false }
    }

    pub fn step(&mut self, now: u64, down: bool) -> bool {
        if !down {
            *self = HoldTimer::default();
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if !self.fired && now.saturating_sub(since) >= HOLD_MS {
            self.fired = true;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Outfit, Piece};

    /// A whole look: a lead head, 3 other pieces and `item` (so every `item` is a different look).
    fn look(item: u32) -> Appearance {
        let mut a = Appearance::new();
        a.outfit = Outfit::from_pieces([LEAD_HEADS[0], 0x7000_0001, 0x7000_0002, 0x7000_0003, item].map(|item| Piece { item, pack: crate::DEFAULT_PACK }));
        a
    }

    #[test]
    fn ring_keeps_newest_and_trims() {
        let mut b = SlotBook::new();
        for i in 1..=(RING_MAX as u32 + 3) {
            assert!(push_auto(&mut b, &look(i)));
        }
        assert_eq!(names(&b, AUTO_PREFIX).len(), RING_MAX);
        assert_eq!(newest(&b, false), Some(&look(RING_MAX as u32 + 3)));
        assert!(b.get("auto-1").is_none() && b.get("auto-3").is_none() && b.get("auto-4").is_some());
    }

    #[test]
    fn the_first_good_point_is_pinned_and_never_trimmed() {
        let mut b = SlotBook::new();
        for i in 1..=(RING_MAX as u32 * 3) {
            push_auto(&mut b, &look(i));
        }
        assert_eq!(original(&b), Some(&look(1)));
        assert_eq!(names(&b, AUTO_PREFIX).len(), RING_MAX);
        // a headless or too small look is not good, so it never becomes the pin
        let mut c = SlotBook::new();
        let mut headless = look(9);
        headless.outfit = Outfit::from_pieces([Piece { item: 1, pack: crate::DEFAULT_PACK }]);
        assert!(!push_auto(&mut c, &headless));
        assert!(original(&c).is_none());
    }

    #[test]
    fn a_book_from_before_the_pin_pins_its_oldest_good_point() {
        let mut b = SlotBook::new();
        b.set("auto-4", look(4));
        b.set("auto-5", look(5));
        assert!(push_auto(&mut b, &look(6)));
        assert_eq!(original(&b), Some(&look(4)));
    }

    #[test]
    fn empty_and_repeated_looks_are_not_kept() {
        let mut b = SlotBook::new();
        assert!(!push_auto(&mut b, &Appearance::new()));
        assert!(push_auto(&mut b, &look(1)));
        assert!(!push_auto(&mut b, &look(1)));
        assert!(push_auto(&mut b, &look(2)));
        assert!(push_auto(&mut b, &look(1)));
        assert_eq!(b.len(), 4); // 3 points and the pin
    }

    #[test]
    fn numbering_continues_after_trim() {
        let mut b = SlotBook::new();
        for i in 1..=8 {
            push_auto(&mut b, &look(i));
        }
        push_auto(&mut b, &look(99));
        assert!(b.get("auto-9").is_some());
        assert_eq!(newest(&b, false), Some(&look(99)));
    }

    #[test]
    fn hold_slots_fill_then_overwrite_the_oldest() {
        let mut b = SlotBook::new();
        assert_eq!(hold_save(&mut b, &look(1)).as_deref(), Some("hold-1"));
        assert_eq!(hold_save(&mut b, &look(2)).as_deref(), Some("hold-2"));
        assert_eq!(hold_save(&mut b, &look(3)).as_deref(), Some("hold-3"));
        assert_eq!(hold_save(&mut b, &look(4)).as_deref(), Some("hold-1"));
        assert_eq!(newest(&b, true), Some(&look(4)));
        assert_eq!(hold_save(&mut b, &look(5)).as_deref(), Some("hold-2"));
        assert_eq!(newest(&b, true), Some(&look(5)));
        assert_eq!(b.get("hold-3"), Some(&look(3)));
        assert!(hold_save(&mut b, &Appearance::new()).is_none());
    }

    #[test]
    fn kinds_do_not_mix_and_survive_a_file_round_trip() {
        let mut b = SlotBook::new();
        push_auto(&mut b, &look(1));
        hold_save(&mut b, &look(2));
        let (back, dropped) = SlotBook::parse_salvage(&b.serialize()).unwrap();
        assert!(dropped.is_empty());
        assert_eq!(newest(&back, false).map(|a| a.outfit.len()), Some(5));
        assert_eq!(original(&back), Some(&look(1)));
        assert_eq!(newest(&back, false), Some(&look(1)));
        assert_eq!(newest(&back, true), Some(&look(2)));
        assert!(newest(&SlotBook::new(), false).is_none());
    }

    #[test]
    fn hold_timer_fires_once_per_press() {
        let mut t = HoldTimer::default();
        assert!(!t.step(0, true));
        assert!(!t.step(HOLD_MS - 1, true));
        assert!(t.step(HOLD_MS, true));
        assert!(!t.step(HOLD_MS * 3, true));
        assert!(!t.step(HOLD_MS * 3 + 1, false));
        assert!(!t.step(HOLD_MS * 4, true));
        assert!(t.step(HOLD_MS * 5, true));
    }
}
