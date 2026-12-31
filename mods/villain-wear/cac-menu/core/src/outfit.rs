//! What a character wears: a list of pieces, each the game's `(component, variant)` pair. The pair
//! is the game's own look-database pair (as the Vicky mod reads at COMMIT and saves in
//! vicky-outfit.txt); its second half is `DEFAULT_PACK` 0x44E21C90 in every saved piece seen so
//! far, which matches Kerosene's `pack` field. Treated as `(item, pack)` here; not proven for all items.

use std::collections::HashSet;

use crate::catalog::Catalog;

/// The variant half of a piece when nothing else is chosen.
pub const DEFAULT_PACK: u32 = 0x44E2_1C90;

/// Most pieces one saved look may hold (the game's own list is about 45 long); the file parsers refuse more.
pub const MAX_PIECES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Piece {
    pub item: u32,
    pub pack: u32,
}

impl Piece {
    pub fn new(item: u32) -> Piece {
        Piece { item, pack: DEFAULT_PACK }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outfit {
    pieces: Vec<Piece>,
}

/// What it takes to turn one outfit into another.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub remove: Vec<Piece>,
    pub add: Vec<Piece>,
}

impl Outfit {
    pub fn new() -> Outfit {
        Outfit::default()
    }

    pub fn from_pieces(pieces: impl IntoIterator<Item = Piece>) -> Outfit {
        let mut o = Outfit::new();
        let mut seen = HashSet::new();
        for p in pieces {
            if seen.insert(p) {
                o.pieces.push(p);
            }
        }
        o
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn contains_item(&self, item: u32) -> bool {
        self.pieces.iter().any(|p| p.item == item)
    }

    /// Puts a piece on. Pieces of the same catalog category are taken off first (the game adds a
    /// piece next to what is there, so hair, hats and colours would otherwise pile up). An item the
    /// catalog does not know only replaces the same item. Returns the pieces that were replaced.
    pub fn put_on(&mut self, catalog: &Catalog, piece: Piece) -> Vec<Piece> {
        // categories sharing one place (tails and suits with a tail) replace one another (`catalog::shared_place`)
        let category = catalog.get(piece.item).map(|i| crate::catalog::shared_place(&i.category)).filter(|c| !c.is_empty());
        let mut removed = Vec::new();
        self.pieces.retain(|p| {
            let same = p.item == piece.item
                || category.is_some_and(|c| catalog.get(p.item).is_some_and(|i| crate::catalog::shared_place(&i.category) == c));
            if same {
                removed.push(*p);
            }
            !same
        });
        self.pieces.push(piece);
        removed
    }

    /// Takes a piece off by item; true when something was removed.
    pub fn take_off(&mut self, item: u32) -> bool {
        let before = self.pieces.len();
        self.pieces.retain(|p| p.item != item);
        self.pieces.len() != before
    }

    /// Changes needed to go from `self` (what is worn) to `target`: pieces not in the target come off,
    /// pieces the target has and `self` lacks go on; the rest stays untouched.
    pub fn diff_to(&self, target: &Outfit) -> Diff {
        Diff {
            remove: self.pieces.iter().filter(|p| !target.pieces.contains(p)).copied().collect(),
            add: target.pieces.iter().filter(|p| !self.pieces.contains(p)).copied().collect(),
        }
    }

    /// Reads the Vicky mod's `vicky-outfit.txt`: `;` comments, then `component variant` hex pairs.
    /// Stops at `MAX_PIECES` pieces.
    pub fn from_legacy(text: &str) -> Outfit {
        Outfit::from_pieces(text.lines().filter(|l| !l.trim_start().starts_with(';')).filter_map(|l| {
            let mut it = l.split_whitespace().map(|x| u32::from_str_radix(x, 16));
            Some(Piece { item: it.next()?.ok()?, pack: it.next()?.ok()? })
        }).take(MAX_PIECES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> Catalog {
        Catalog::from_tsv("1\tU\thair\tA\n2\tU\thair\tB\n3\tU\tshoes\tC\n4\tU\tshoes\tD\n").unwrap()
    }

    #[test]
    fn put_on_replaces_same_category() {
        let c = cat();
        let mut o = Outfit::new();
        assert!(o.put_on(&c, Piece::new(1)).is_empty());
        o.put_on(&c, Piece::new(3));
        let gone = o.put_on(&c, Piece::new(2));
        assert_eq!(gone, vec![Piece::new(1)]);
        assert_eq!(o.pieces(), &[Piece::new(3), Piece::new(2)]);
    }

    #[test]
    fn empty_category_is_not_a_category() {
        let c = Catalog::from_tsv("1\tU\t\ta\n2\tU\t\tb\n").unwrap();
        let mut o = Outfit::new();
        o.put_on(&c, Piece::new(1));
        assert!(o.put_on(&c, Piece::new(2)).is_empty());
        assert_eq!(o.len(), 2);
    }

    #[test]
    fn unknown_item_only_replaces_itself() {
        let c = cat();
        let mut o = Outfit::from_pieces([Piece::new(1), Piece::new(0x99)]);
        let gone = o.put_on(&c, Piece::new(0x98));
        assert!(gone.is_empty());
        assert_eq!(o.len(), 3);
        let gone = o.put_on(&c, Piece { item: 0x99, pack: 7 });
        assert_eq!(gone, vec![Piece::new(0x99)]);
        assert_eq!(o.len(), 3);
    }

    #[test]
    fn take_off_and_from_pieces_dedup() {
        let mut o = Outfit::from_pieces([Piece::new(1), Piece::new(1), Piece::new(2)]);
        assert_eq!(o.len(), 2);
        assert!(o.take_off(1));
        assert!(!o.take_off(1));
        assert!(o.contains_item(2));
    }

    #[test]
    fn diff_leaves_shared_pieces_alone() {
        let worn = Outfit::from_pieces([Piece::new(1), Piece::new(3)]);
        let target = Outfit::from_pieces([Piece::new(3), Piece::new(2)]);
        let d = worn.diff_to(&target);
        assert_eq!(d.remove, vec![Piece::new(1)]);
        assert_eq!(d.add, vec![Piece::new(2)]);
        assert_eq!(worn.diff_to(&worn), Diff::default());
    }

    #[test]
    fn reads_legacy_file() {
        let o = Outfit::from_legacy("; saved\n9d40f390 44e21c90\nc84d8134 00000007\nbad line\n\n");
        assert_eq!(o.pieces(), &[Piece { item: 0x9d40f390, pack: DEFAULT_PACK }, Piece { item: 0xc84d8134, pack: 7 }]);
    }

    #[test]
    fn a_tail_replaces_a_tail_without_stripping_animal_suit() {
        let c = Catalog::from_tsv("918a3c27\tU\tTails\tTail 6\n7fe398da\tU\tTails\tTail 7\n6df7e091\tU\tAnimal Suits\tSuit 6\n00000001\tU\tShoes\tShoes\n").unwrap();
        let mut o = Outfit::from_pieces([Piece::new(1), Piece::new(0x918a3c27)]);
        assert_eq!(o.put_on(&c, Piece::new(0x7fe398da)), vec![Piece::new(0x918a3c27)], "one tail at a time");
        assert!(o.put_on(&c, Piece::new(0x6df7e091)).is_empty(), "animal suit keeps belt-attachment tail");
        assert_eq!(o.put_on(&c, Piece::new(0x918a3c27)), vec![Piece::new(0x7fe398da)], "new tail replaces old tail only");
        assert!(o.contains_item(0x6df7e091));
        assert!(o.contains_item(1));
    }
}