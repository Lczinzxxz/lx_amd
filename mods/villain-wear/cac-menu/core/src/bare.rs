//! Pieces that show nudity when worn without anything under them (`villain-wear-bare.tsv`, made from the card pictures;
//! owner 12-17): a cropped or open top that leaves the nipples bare does not count as covering the chest, a bottom
//! that leaves the genitals or buttocks bare does not count as covering the hips. The modesty guard puts underwear
//! under them at once and Random never picks them. Without NSFWear only (the callers check).
//!
//! Lines: `item<TAB>body<TAB>variation<TAB>region`, `#` starts a comment; region is `chest` or `hips`. The body and
//! variation columns are kept for the record: a piece listed for either body or any variation counts everywhere.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The shipped list.
pub const TEXT: &str = include_str!("../../../data/villain-wear-bare.tsv");

/// Bare areas of a piece: (chest, hips).
pub type Bare = HashMap<u32, (bool, bool)>;

/// Parses the list; unreadable lines are skipped.
pub fn parse(text: &str) -> Bare {
    let mut out = Bare::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut cols = line.split('\t');
        let id = cols.next().unwrap_or("").trim();
        let Ok(item) = u32::from_str_radix(id.strip_prefix("0x").unwrap_or(id), 16) else { continue };
        let region = cols.nth(2).unwrap_or("").trim();
        let e = out.entry(item).or_default();
        match region {
            "chest" => e.0 = true,
            "hips" => e.1 = true,
            _ => {}
        }
    }
    out.retain(|_, (c, h)| *c || *h);
    out
}

fn list() -> &'static Bare {
    static LIST: OnceLock<Bare> = OnceLock::new();
    LIST.get_or_init(|| parse(TEXT))
}

/// The areas `item` leaves bare: (chest, hips).
pub fn of(item: u32) -> (bool, bool) {
    list().get(&item).copied().unwrap_or_default()
}

/// Whether `item` shows nudity anywhere.
pub fn shows_nudity(item: u32) -> bool {
    list().contains_key(&item)
}

/// How many pieces are listed.
pub fn count() -> usize {
    list().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_merge_per_item_and_junk_is_skipped() {
        let b = parse("# c\n012de0b7\tf\t*\tchest\n012de0b7\tm\t2\thips\n0x0a22230c\tf\t0\thips\nzz\tf\t0\tchest\n0b0b0b0b\tf\t0\telbow\n");
        assert_eq!(b.get(&0x012d_e0b7), Some(&(true, true)));
        assert_eq!(b.get(&0x0a22_230c), Some(&(false, true)));
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn the_shipped_list_parses() {
        let lines = TEXT.lines().filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty()).count();
        assert!(count() <= lines);
    }
}
