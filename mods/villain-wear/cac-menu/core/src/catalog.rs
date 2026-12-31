//! The catalog of wearable items, loaded from a plain tab-separated text so the core needs no
//! JSON library. One item per line, `#` starts a comment:
//!
//! `item(hex)  gender(M|F|U)  category  name  variant(optional)  sources(optional, comma list)`
//!
//! `sources` is provenance: which catalog an item came from (`kerosene`, `menyoo`). An id found in
//! several sources keeps the first source's text and gains the other sources' tags.
//!
//! `tools/gen_catalog.py` makes this text from Menyoo's names.json (and, later, Kerosene's catalog).
//! The catalog is one source of options, not the boundary of the creator: other sources add items
//! through `Catalog::from_tsv` + `Catalog::merge`.

use std::collections::HashSet;

use crate::fasthash::{FastMap, FastSet};

use crate::basemesh::BaseTable;
use crate::styles::StyleTable;

/// Limits that keep a hostile or broken file from exhausting memory or time inside the game process.
pub const MAX_ITEMS: usize = 200_000;
pub const MAX_LINE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gender {
    Male,
    Female,
    Any,
}

impl Gender {
    fn parse(s: &str) -> Option<Gender> {
        match s {
            "M" => Some(Gender::Male),
            "F" => Some(Gender::Female),
            "U" => Some(Gender::Any),
            _ => None,
        }
    }

    /// Whether an item of this gender can be shown for a body of `body` (`Any` fits both ways).
    pub fn fits(self, body: Gender) -> bool {
        self == Gender::Any || body == Gender::Any || self == body
    }
}

/// Where an item's identifier was seen, as a set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sources(u8);

impl Sources {
    pub const NONE: Sources = Sources(0);
    pub const KEROSENE: Sources = Sources(1);
    pub const MENYOO: Sources = Sources(2);
    /// Pieces worn by the game's people that no shop sells (catalog-people.tsv, `crate::people`).
    pub const PEOPLE: Sources = Sources(4);
    /// Unlocked makeup/nails/grillz kits from ExtendedShops v1.1.2 (GPL-3.0).
    pub const EXTENDEDSHOPS: Sources = Sources(8);
    pub const MODMEE: Sources = Sources(16);

    pub fn has(self, other: Sources) -> bool {
        self.0 & other.0 == other.0 && other.0 != 0
    }

    pub fn union(self, other: Sources) -> Sources {
        Sources(self.0 | other.0)
    }

    pub(crate) fn parse_list(list: &str) -> Option<Sources> {
        Self::parse(list)
    }

    fn parse(list: &str) -> Option<Sources> {
        let mut s = Sources::NONE;
        for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            s = s.union(match name {
                "kerosene" => Sources::KEROSENE,
                "menyoo" => Sources::MENYOO,
                "people" => Sources::PEOPLE,
                "extendedshops" | "extendedshops-1.1.2" | "extendedshops-gpl-b8a3078" => Sources::EXTENDEDSHOPS,
                "modmee" => Sources::MODMEE,
                "wear" => Sources::KEROSENE,
                _ => return None,
            });
        }
        Some(s)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: u32,
    pub gender: Gender,
    pub category: String,
    pub name: String,
    /// Colour or variant label; every colour is its own item id in the game.
    pub variant: Option<String>,
    pub sources: Sources,
}

impl Item {
    /// `name (variant)`, or `Item 0000ABCD` when unnamed.
    pub fn display(&self) -> String {
        let base = if self.name.is_empty() { format!("Item {:08X}", self.id) } else { self.name.clone() };
        match &self.variant {
            Some(v) if !v.is_empty() => format!("{base} ({v})"),
            _ => base,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub what: &'static str,
}

#[derive(Default, Debug)]
pub struct Catalog {
    items: Vec<Item>,
    by_id: FastMap<u32, usize>,
    /// Ids that appeared more than once inside one loaded text (a data problem, unlike a merge).
    duplicates: Vec<u32>,
    /// Base-item grouping hints (`catalog-basemesh.tsv`); empty = group by name. Never changes an item or its id.
    bases: BaseTable,
    /// Wear styles per item (`villain-wear-styles.tsv`, findings/CS-wear-styles.md); empty = no style row.
    styles: StyleTable,
    /// Tattoo item -> the game's tattoo place (metaped +0x18, catalog-tattoo-zones.tsv `grp=`); names: `crate::tattoo_places`.
    tattoo_places: FastMap<u32, u32>,
    /// Tattoos whose drawing on the body is known, and the pairs of them (smaller id first) that lie over each other.
    tattoo_drawn: FastSet<u32>,
    tattoo_covers: FastSet<(u32, u32)>,
}

impl Catalog {
    pub fn new() -> Catalog {
        Catalog::default()
    }

    pub fn from_tsv(text: &str) -> Result<Catalog, ParseError> {
        fn is_bracelet_name(n: &str) -> bool {
            let n = n.to_ascii_lowercase();
            ["bracelet", "bangle", "bead", "cuff", "charm"].iter().any(|w| n.contains(w)) && !n.contains("watch")
        }
        let mut c = Catalog::new();
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // one slot per line (a few more than the rows): the item list and the id table are sized once
        let lines = text.bytes().filter(|&b| b == b'\n').count().min(MAX_ITEMS);
        c.items.reserve(lines);
        c.by_id.reserve(lines);
        for (n, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.len() > MAX_LINE {
                return Err(ParseError { line: n + 1, what: "line too long" });
            }
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            if c.items.len() >= MAX_ITEMS {
                return Err(ParseError { line: n + 1, what: "too many items" });
            }
            // the first six fields (the rest of the line is ignored)
            let mut fields = line.split('\t');
            let mut f: [Option<&str>; 6] = [None; 6];
            for slot in &mut f {
                *slot = fields.next();
            }
            let [Some(f0), Some(f1), Some(f2), Some(f3), f4, f5] = f else {
                return Err(ParseError { line: n + 1, what: "fewer than 4 fields" });
            };
            let id = u32::from_str_radix(f0.trim_start_matches("0x").trim_start_matches("0X"), 16)
                .map_err(|_| ParseError { line: n + 1, what: "bad item hash" })?;
            let gender = Gender::parse(f1).ok_or(ParseError { line: n + 1, what: "bad gender" })?;
            let sources = match f5 {
                Some(list) => Sources::parse(list).ok_or(ParseError { line: n + 1, what: "bad source" })?,
                None => Sources::NONE,
            };
            let (name, variant) = design_first(&game_markup_cow(f3), &game_markup_cow(f4.unwrap_or("")));
            // men's "Bras & Bikini Tops" are base-layer tops (owner 12-10 run 12: Jason's "Eris Elite Long Sleeve Top"
            // sat there, so T-shirt previews never replaced it): filed with the T-shirts
            let category = if f2 == "Bras & Bikini Tops" && gender == Gender::Male {
                "T-Shirts & Tops".to_string()
            } else if f2 == "Watches" && is_bracelet_name(&name) {
                // owner 12-12: "A lot of the watches are actually bracelets" (bead, bangle and bracelet sets filed
                // under the game's watch slot)
                "Bracelets".to_string()
            } else {
                f2.to_string()
            };
            let item = Item { id, gender, category, name, variant, sources };
            if !c.add(item) {
                c.duplicates.push(id);
            }
        }
        Ok(c)
    }

    /// Adds an item. An id already present keeps its text (first source wins) and gains the new
    /// item's sources; returns false then.
    pub fn add(&mut self, item: Item) -> bool {
        if let Some(&i) = self.by_id.get(&item.id) {
            self.items[i].sources = self.items[i].sources.union(item.sources);
            // one source saying "unisex" and the other naming a body: the named body wins (run 12: Beachy Waves was U in
            // kerosene, F in menyoo, and showed on Jason)
            if self.items[i].gender == Gender::Any && item.gender != Gender::Any {
                self.items[i].gender = item.gender;
                if item.gender == Gender::Male && self.items[i].category == "Bras & Bikini Tops" {
                    self.items[i].category = "T-Shirts & Tops".to_string();
                }
            }
            return false;
        }
        self.by_id.insert(item.id, self.items.len());
        self.items.push(item);
        true
    }

    /// Makes the listed items unisex (owner 12-11: the fur items show for both bodies); returns how many were changed.
    pub fn set_unisex(&mut self, ids: &[u32]) -> usize {
        let mut n = 0;
        for id in ids {
            if let Some(&i) = self.by_id.get(id) {
                if self.items[i].gender != Gender::Any {
                    self.items[i].gender = Gender::Any;
                    n += 1;
                }
            }
        }
        n
    }

    /// Moves an item to another category (e.g. add-on items, `crate::addon::add_to_catalog`); false when the id is not here.
    pub fn set_category(&mut self, id: u32, category: &str) -> bool {
        match self.by_id.get(&id) {
            Some(&i) => {
                self.items[i].category = category.to_string();
                true
            }
            None => false,
        }
    }

    /// Adds every item of `other` whose id is not yet here (ids already here gain its sources);
    /// returns how many were added.
    pub fn merge(&mut self, other: Catalog) -> usize {
        // into an empty catalog every item is new and the other's list and id table are already right: take them over
        if self.items.is_empty() {
            self.items = other.items;
            self.by_id = other.by_id;
            return self.items.len();
        }
        let mut added = 0;
        for item in other.items {
            if self.add(item) {
                added += 1;
            }
        }
        added
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Attaches the base-item grouping hints (replacing any earlier table). Items and ids are unchanged.
    pub fn set_bases(&mut self, bases: BaseTable) {
        self.bases = bases;
    }

    /// Attaches the wear styles (replacing any earlier table). Items and ids are unchanged.
    pub fn set_styles(&mut self, styles: StyleTable) {
        self.styles = styles;
    }

    /// The wear styles; empty when no `villain-wear-styles.tsv` was loaded.
    pub fn styles(&self) -> &StyleTable {
        &self.styles
    }

    /// The base-item grouping hints; empty when no `catalog-basemesh.tsv` was loaded.
    /// Body areas of tattoos from catalog-tattoo-zones.tsv (tools/gen_tattoo_zones.py, findings/BZ section 6: rows
    /// `item zone conf evidence`). A "Tattoos" item with a known area gets the category "<Area> Tattoos" ("Left Arm
    /// Tattoos"); unknown or unlisted ones stay "Tattoos". Returns how many items were placed.
    pub fn set_tattoo_zones(&mut self, text: &str) -> usize {
        let mut n = 0;
        for line in text.lines() {
            let mut f = line.split('\t');
            let (Some(id), Some(zone)) = (f.next(), f.next()) else { continue };
            if id.starts_with('#') {
                continue;
            }
            let Ok(id) = u32::from_str_radix(id.trim(), 16) else { continue };
            // the place (Modmee ui1.inc: one place holds one tattoo; its name groups the cards), wherever the area is known
            let grp = line.split_whitespace().find_map(|w| w.strip_prefix("grp=")).and_then(|h| u32::from_str_radix(h, 16).ok());
            if let Some(grp) = grp {
                if self.by_id.contains_key(&id) {
                    self.tattoo_places.insert(id, grp);
                }
            }
            let Some(label) = tattoo_zone_label(zone.trim()).or_else(|| grp.and_then(tattoo_place_zone_label)) else { continue };
            if let Some(&i) = self.by_id.get(&id) {
                if self.items[i].category == "Tattoos" {
                    self.items[i].category = format!("{label} Tattoos");
                    n += 1;
                }
            }
        }
        n
    }

    /// Which tattoo drawings lie over each other, from catalog-tattoo-covers.tsv: `item TAB the others`, each pair once;
    /// an item listed alone lies over none. Returns how many items have a known drawing.
    pub fn set_tattoo_covers(&mut self, text: &str) -> usize {
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let mut ids = line.split_whitespace().filter_map(|h| u32::from_str_radix(h, 16).ok());
            let Some(item) = ids.next() else { continue };
            self.tattoo_drawn.insert(item);
            self.tattoo_covers.extend(ids.map(|other| (item.min(other), item.max(other))));
        }
        self.tattoo_drawn.len()
    }

    /// Whether putting tattoo `new` on takes `worn` off: their drawings lie over each other, or share a place when the
    /// drawing of either is not known.
    pub fn tattoo_covers(&self, new: u32, worn: u32) -> bool {
        if new == worn {
            return false;
        }
        if self.tattoo_drawn.contains(&new) && self.tattoo_drawn.contains(&worn) {
            return self.tattoo_covers.contains(&(new.min(worn), new.max(worn)));
        }
        self.tattoo_place(new).is_some_and(|p| self.tattoo_place(worn) == Some(p))
    }

    /// The game's tattoo place of a tattoo item (from `set_tattoo_zones`), `None` when not known.
    pub fn tattoo_place(&self, id: u32) -> Option<u32> {
        self.tattoo_places.get(&id).copied()
    }

    /// The owner's own names (`item TAB category TAB name`, `#` comments): the item takes that name, and the category
    /// when one is given, over the catalogs' (a numbered Menyoo "Mask #102" becomes "Furry Mask"). Returns how many.
    pub fn set_owner_names(&mut self, text: &str) -> usize {
        let mut n = 0;
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut f = line.split('\t');
            let (Some(id), Some(cat), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
            let (Ok(id), name) = (u32::from_str_radix(id.trim(), 16), name.trim()) else { continue };
            if name.is_empty() {
                continue;
            }
            if let Some(&i) = self.by_id.get(&id) {
                self.items[i].name = name.to_string();
                if !cat.trim().is_empty() {
                    self.items[i].category = cat.trim().to_string();
                }
                n += 1;
            } else if !cat.trim().is_empty() && id != 0 && !crate::people::is_child_item(id) && !crate::addon::is_addon_category(cat.trim()) && self.items.len() < MAX_ITEMS {
                // an item the owner found in the game that no catalog lists (the furry list, 12-11): added with the
                // category given (never a child's piece, never an add-on category)
                self.add(Item { id, gender: Gender::Any, category: cat.trim().chars().take(80).collect(), name: name.chars().take(80).collect(), variant: None, sources: Sources::NONE });
                n += 1;
            }
        }
        n
    }

    pub fn bases(&self) -> &BaseTable {
        &self.bases
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Every item id, in catalog order.
    pub fn iter_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.items.iter().map(|i| i.id)
    }

    /// Ids repeated inside one loaded text.
    pub fn duplicates(&self) -> &[u32] {
        &self.duplicates
    }

    /// Items with no name (shown as `Item 0000ABCD`).
    pub fn unnamed_count(&self) -> usize {
        self.items.iter().filter(|i| i.name.is_empty()).count()
    }

    /// Items seen in a given source.
    pub fn count_from(&self, source: Sources) -> usize {
        self.items.iter().filter(|i| i.sources.has(source)).count()
    }

    pub fn get(&self, id: u32) -> Option<&Item> {
        self.by_id.get(&id).map(|&i| &self.items[i])
    }

    /// Category names in first-seen order, each once.
    pub fn categories(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for i in &self.items {
            if seen.insert(i.category.as_str()) {
                out.push(i.category.as_str());
            }
        }
        out
    }

    /// Every item in catalog order.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Items filtered by category (None = all), body gender (None = all) and a case-insensitive
    /// query that must appear in the display name; every whitespace-separated word must match.
    pub fn search<'a>(&'a self, category: Option<&str>, body: Option<Gender>, query: &str) -> Vec<&'a Item> {
        use std::fmt::Write;
        if query.split_whitespace().next().is_none() {
            return self
                .items
                .iter()
                .filter(|i| category.is_none_or(|c| i.category == c))
                .filter(|i| body.is_none_or(|b| i.gender.fits(b)))
                .collect();
        }
        let mut buf = String::new();
        let format_display = |i: &Item, out: &mut String| {
            out.clear();
            if i.name.is_empty() {
                let _ = write!(out, "Item {:08X}", i.id);
            } else {
                out.push_str(&i.name);
            }
            if let Some(v) = i.variant.as_deref().filter(|v| !v.is_empty()) {
                out.push_str(" (");
                out.push_str(v);
                out.push(')');
            }
        };
        if query.is_ascii() {
            let words: Vec<&str> = query.split_whitespace().collect();
            let simple_delim = words.iter().all(|w| !w.contains('(') && !w.contains(')'));
            return self
                .items
                .iter()
                .filter(|i| category.is_none_or(|c| i.category == c))
                .filter(|i| body.is_none_or(|b| i.gender.fits(b)))
                .filter(|i| {
                    let var = i.variant.as_deref().filter(|v| !v.is_empty());
                    if !i.name.is_empty() && simple_delim && i.name.is_ascii() && var.is_none_or(str::is_ascii) {
                        return words.iter().all(|w| contains_ascii_ci(&i.name, w) || var.is_some_and(|v| contains_ascii_ci(v, w)));
                    }
                    format_display(i, &mut buf);
                    if buf.is_ascii() {
                        words.iter().all(|w| contains_ascii_ci(&buf, w))
                    } else {
                        let low = buf.to_lowercase();
                        words.iter().all(|w| contains_ascii_ci(&low, w))
                    }
                })
                .collect();
        }
        let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
        self.items
            .iter()
            .filter(|i| category.is_none_or(|c| i.category == c))
            .filter(|i| body.is_none_or(|b| i.gender.fits(b)))
            .filter(|i| {
                format_display(i, &mut buf);
                let low = buf.to_lowercase();
                words.iter().all(|w| low.contains(w.as_str()))
            })
            .collect()
    }
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return true;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Name and variation of a row. The tattoo rows name the style ("Outline", "Shaded", "Colored") and put the design
/// ("Alligator") where the variation goes: the design is the garment, the style its variation (owner 2026-12-10).
fn design_first(name: &str, variant: &str) -> (String, Option<String>) {
    const STYLES: [&str; 4] = ["outline", "shaded", "colored", "coloured"];
    let v = variant.trim();
    if !v.is_empty() && STYLES.contains(&name.trim().to_ascii_lowercase().as_str()) {
        return (v.to_string(), Some(name.trim().to_string()));
    }
    (name.to_string(), (!variant.is_empty()).then(|| variant.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_catalog_parses() {
        let c = Catalog::from_tsv(include_str!("../../../data/catalog-wear.tsv")).expect("catalog-wear.tsv parses");
        assert!(c.len() > 13_000);
        // each body has its own copy of a piercing: Lucia's helix hoops do not fit Jason
        for (id, g) in [(0x3f90_0803, Gender::Female), (0xcb61_5d5f, Gender::Female), (0xf10f_3f43, Gender::Female), (0x01c2_6b79, Gender::Male)] {
            assert_eq!(c.get(id).unwrap().gender, g, "{id:08x}");
        }
    }

    const SAMPLE: &str = "# sample\n\
        89a8d826\tF\thair\tAfro Hairstyle\n\
        050c999f\tF\thair\tBob Hairstyle #01\n\
        0xc04c0dec\tU\ttshirts\t247 Big Chug T-Shirt\tBright Green\n\
        \n\
        1111aaaa\tM\tshoes\tBoots\n";

    #[test]
    fn loads_and_looks_up() {
        let c = Catalog::from_tsv(SAMPLE).unwrap();
        assert_eq!(c.len(), 4);
        assert_eq!(c.get(0x89a8d826).unwrap().name, "Afro Hairstyle");
        assert_eq!(c.get(0xc04c0dec).unwrap().display(), "247 Big Chug T-Shirt (Bright Green)");
        assert!(c.get(0xdead).is_none());
    }

    #[test]
    fn categories_in_first_seen_order() {
        let c = Catalog::from_tsv(SAMPLE).unwrap();
        assert_eq!(c.categories(), vec!["hair", "tshirts", "shoes"]);
    }

    #[test]
    fn search_filters() {
        let c = Catalog::from_tsv(SAMPLE).unwrap();
        assert_eq!(c.search(Some("hair"), None, "").len(), 2);
        assert_eq!(c.search(None, None, "bob 01").len(), 1);
        assert_eq!(c.search(None, None, "BRIGHT green").len(), 1);
        // Female body: male-only boots hidden, unisex shirt kept.
        let f = c.search(None, Some(Gender::Female), "");
        assert_eq!(f.len(), 3);
        assert!(f.iter().all(|i| i.id != 0x1111aaaa));
    }

    #[test]
    fn first_source_wins_on_merge() {
        let mut a = Catalog::from_tsv("0000000a\tU\tx\tfirst\n").unwrap();
        let b = Catalog::from_tsv("0000000a\tU\tx\tsecond\n0000000b\tU\tx\tnew\n").unwrap();
        assert_eq!(a.merge(b), 1);
        assert_eq!(a.get(0xa).unwrap().name, "first");
        assert_eq!(a.len(), 2);
    }

    #[test]
    fn a_named_body_beats_unisex_on_merge() {
        let mut a = Catalog::from_tsv("0000000a\tU\tHairstyles\tBeachy Waves\t\tkerosene\n").unwrap();
        a.merge(Catalog::from_tsv("0000000a\tF\tHairstyles\tHairstyle #117\t\tmenyoo\n").unwrap());
        let i = a.get(0xa).unwrap();
        assert_eq!((i.gender, i.name.as_str()), (Gender::Female, "Beachy Waves"));
        let mut b = Catalog::from_tsv("0000000b\tF\tx\tn\n").unwrap();
        b.merge(Catalog::from_tsv("0000000b\tM\tx\tn\n").unwrap());
        assert_eq!(b.get(0xb).unwrap().gender, Gender::Female, "a named body is never replaced");
    }

    #[test]
    fn sources_are_kept_and_combined_on_merge() {
        let mut a = Catalog::from_tsv("0000000a\tU\tx\tfirst\t\tkerosene\n0000000c\tU\tx\tonly k\t\tkerosene\n").unwrap();
        let b = Catalog::from_tsv("0000000a\tU\tx\tsecond\t\tmenyoo\n0000000b\tU\tx\tnew\t\tmenyoo\n").unwrap();
        a.merge(b);
        let both = a.get(0xa).unwrap();
        assert_eq!(both.name, "first");
        assert!(both.sources.has(Sources::KEROSENE) && both.sources.has(Sources::MENYOO));
        assert!(!a.get(0xc).unwrap().sources.has(Sources::MENYOO));
        assert_eq!(a.count_from(Sources::MENYOO), 2);
        assert_eq!(a.count_from(Sources::KEROSENE), 2);
        assert_eq!(Catalog::from_tsv("1\tU\tc\tn\t\tnowhere\n").unwrap_err().what, "bad source");
    }

    #[test]
    fn duplicates_inside_one_text_are_reported() {
        let c = Catalog::from_tsv("1\tU\tc\tn\n2\tU\tc\tn\n1\tU\tc\tm\n").unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c.duplicates(), &[1]);
        assert_eq!(c.get(1).unwrap().name, "n");
    }

    #[test]
    fn a_byte_order_mark_and_upper_case_prefix_are_accepted() {
        let c = Catalog::from_tsv("\u{feff}# generated\n0XABCD\tU\tx\tn\n").unwrap();
        assert_eq!(c.get(0xabcd).unwrap().name, "n");
    }

    #[test]
    fn limits_stop_hostile_files() {
        let long = format!("1\tU\tc\t{}\n", "x".repeat(MAX_LINE));
        assert_eq!(Catalog::from_tsv(&long).unwrap_err().what, "line too long");
        let tabs = "\t".repeat(10_000_000);
        assert_eq!(Catalog::from_tsv(&tabs).unwrap_err().what, "line too long");
        let mut many = String::new();
        for i in 0..=MAX_ITEMS {
            many.push_str(&format!("{i:x}\tU\tc\tn\n"));
        }
        assert_eq!(Catalog::from_tsv(&many).unwrap_err().what, "too many items");
    }

    #[test]
    fn many_distinct_categories_are_not_quadratic() {
        let mut text = String::new();
        for i in 0..100_000u32 {
            text.push_str(&format!("{i:x}\tU\tcat{i}\tn\n"));
        }
        let start = std::time::Instant::now();
        let c = Catalog::from_tsv(&text).unwrap();
        assert_eq!(c.categories().len(), 100_000);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn unnamed_item_display() {
        let c = Catalog::from_tsv("0000abcd\tU\tx\t\n").unwrap();
        assert_eq!(c.get(0xabcd).unwrap().display(), "Item 0000ABCD");
        assert_eq!(c.unnamed_count(), 1);
    }

    #[test]
    fn tattoo_style_is_the_variation_of_its_design() {
        let c = Catalog::from_tsv("964e87c0\tU\tTattoos\tColored\tAlligator\tkerosene\n00000002\tU\tTattoos\tOutline\t\tkerosene\n").unwrap();
        let a = c.get(0x964e87c0).unwrap();
        assert_eq!((a.name.as_str(), a.variant.as_deref()), ("Alligator", Some("Colored")));
        let b = c.get(2).unwrap();
        assert_eq!((b.name.as_str(), b.variant.as_deref()), ("Outline", None), "no design named: kept");
    }

    #[test]
    fn a_tattoo_takes_off_the_ones_it_covers() {
        let mut c = Catalog::from_tsv("00000001\tU\tTattoos\tA\n00000002\tU\tTattoos\tB\n00000003\tU\tTattoos\tC\n00000004\tU\tTattoos\tD\n").unwrap();
        c.set_tattoo_zones("00000001\ttorso\tgroup\tgrp=00000009\n00000002\ttorso\tgroup\tgrp=00000009\n00000003\ttorso\tgroup\tgrp=00000008\n00000004\ttorso\tgroup\tgrp=00000009\n");
        assert_eq!(c.set_tattoo_covers("# c\n00000001\t00000003\n00000002\n00000003\n"), 3);
        assert!(c.tattoo_covers(1, 3) && c.tattoo_covers(3, 1), "over each other, in two places");
        assert!(!c.tattoo_covers(1, 2), "beside each other in one place");
        assert!(c.tattoo_covers(1, 4) && !c.tattoo_covers(3, 4), "a drawing not known: its place decides");
        assert!(!c.tattoo_covers(1, 1));
    }

    #[test]
    fn tattoo_places_come_from_the_zone_rows() {
        let mut c = Catalog::from_tsv("0274b368\tU\tTattoos\tRose\n014e455e\tU\tTattoos\tSkull\n014e455f\tU\tTattoos\tMystery\n00000003\tU\tHats & Caps\tCap\n").unwrap();
        let zones = "# comment grp=deadbeef\n0274b368\ttorso\tgroup\tgrp=69dabb8b no-placement-block\n014e455e\tunknown\tnone\tgrp=4f5cffdc blocks=2\n014e455f\tunknown\tnone\tgrp=00000001\n99999999\ttorso\tgroup\tgrp=69dabb8b\n";
        assert_eq!(c.set_tattoo_zones(zones), 2);
        assert_eq!(c.tattoo_place(0x0274b368), Some(0x69dabb8b));
        assert_eq!(c.tattoo_place(0x014e455e), Some(0x4f5cffdc), "an unknown area still has its place");
        assert_eq!(c.get(0x014e455e).unwrap().category, "Right Arm Tattoos");
        assert_eq!(c.get(0x014e455f).unwrap().category, "Tattoos");
        assert_eq!(c.tattoo_place(0x99999999), None, "not in the catalog");
        assert_eq!(c.tattoo_place(3), None);
    }

    #[test]
    fn owner_names_add_unlisted_items_only_with_a_category() {
        let mut c = Catalog::from_tsv("0000000a\tU\tMasks\tMask #102\n").unwrap();
        let child = crate::minor_facts::CHILD_ITEMS[0];
        let text = format!("# c\n0000000a\t\tCat mascot head\n0000000b\tGloves\tNovelty gloves\n0000000c\t\tNo category\n{child:08x}\tGloves\tchild\n");
        assert_eq!(c.set_owner_names(&text), 2);
        assert_eq!((c.get(0xa).unwrap().name.as_str(), c.get(0xa).unwrap().category.as_str()), ("Cat mascot head", "Masks"));
        let g = c.get(0xb).unwrap();
        assert_eq!((g.name.as_str(), g.category.as_str(), g.gender), ("Novelty gloves", "Gloves", Gender::Any));
        assert!(c.get(0xc).is_none() && c.get(child).is_none());
    }

    #[test]
    fn people_is_a_source() {
        let c = Catalog::from_tsv("0000000a\tU\tx\tn\t\tpeople\n").unwrap();
        assert!(c.get(0xa).unwrap().sources.has(Sources::PEOPLE));
        assert_eq!(c.count_from(Sources::PEOPLE), 1);
    }

    #[test]
    fn parse_errors_name_the_line() {
        assert_eq!(Catalog::from_tsv("a\tb\n").unwrap_err(), ParseError { line: 1, what: "fewer than 4 fields" });
        assert_eq!(Catalog::from_tsv("zz\tU\tc\tn\n").unwrap_err().what, "bad item hash");
        assert_eq!(Catalog::from_tsv("\n1\tQ\tc\tn\n").unwrap_err(), ParseError { line: 2, what: "bad gender" });
    }
}

/// Categories that share one place on the body. Tails replace other tails, while Animal Suits stay on so
/// whole-suit presets (Fox/Cat) can wear their suit + belt-attachment tail together.
pub const TAILS: &str = "Tails";
pub const ANIMAL_SUITS: &str = "Animal Suits";
pub fn shared_place(cat: &str) -> &str {
    cat
}

/// The shown name of a tattoo zone of catalog-tattoo-zones.tsv; `None` for unknown or unlisted zones.
pub fn tattoo_zone_label(zone: &str) -> Option<&'static str> {
    Some(match zone {
        "left_arm" => "Left Arm",
        "right_arm" => "Right Arm",
        "torso" => "Torso",
        "back" => "Back",
        "left_leg" => "Left Leg",
        "right_leg" => "Right Leg",
        "back_left_leg" => "Back of Left Leg",
        "back_right_leg" => "Back of Right Leg",
        "neck" => "Neck",
        "head_or_neck" => "Face", // owner 12-12: was "Head & Neck"
        _ => return None,
    })
}

/// Fallback body-area label from `tattoo_places::PLACES` source word when `catalog-tattoo-zones.tsv` has `unknown`.
pub fn tattoo_place_zone_label(place: u32) -> Option<&'static str> {
    let src = crate::tattoo_places::PLACES.binary_search_by_key(&place, |p| p.0).ok().map(|i| crate::tattoo_places::PLACES[i].2)?;
    let has = |w: &str| src.contains(w);
    if has("neck") {
        Some("Neck")
    } else if has("face") || has("head") || has("ear") || has("cheekbone") || has("forehead") || has("brow") || has("temple") {
        Some("Face")
    } else if has("back") || has("butt") {
        Some("Back")
    } else if has("arm") || has("wrist") || has("hand") || has("shoulder") || has("elbow") || has("fingers") || has("thumb") {
        if has("rt") { Some("Right Arm") } else if has("lt") { Some("Left Arm") } else { None }
    } else if has("leg") || has("ankle") || has("knee") || has("feet") {
        match (has("lt"), has("rt"), has("bck")) {
            (true, _, true) => Some("Back of Left Leg"),
            (true, _, false) => Some("Left Leg"),
            (_, true, true) => Some("Back of Right Leg"),
            (_, true, false) => Some("Right Leg"),
            _ => None,
        }
    } else if has("chest") || has("stomach") || has("torso") || has("ribs") || has("collar") || has("hip") || has("body") {
        Some("Torso")
    } else {
        None
    }
}

/// The game's text markup left in some catalog names (owner 12-10 run 12: "90~case_lower~s~case_end~ Beachy Waves"):
/// `~case_lower~X~case_end~` becomes `x`, `~case_upper~X~case_end~` becomes `X` upper-cased; any other `~tag~` is dropped.
pub fn game_markup(s: &str) -> String {
    game_markup_cow(s).into_owned()
}

/// `game_markup`, borrowing the text when it holds no markup (nearly every name).
fn game_markup_cow(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('~') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut mode: Option<bool> = None; // Some(true) upper, Some(false) lower
    let mut rest = s;
    while let Some(i) = rest.find('~') {
        let (head, tail) = rest.split_at(i);
        out.push_str(&match mode {
            Some(true) => head.to_uppercase(),
            Some(false) => head.to_lowercase(),
            None => head.to_string(),
        });
        let tail = &tail[1..];
        match tail.find('~') {
            Some(j) => {
                match &tail[..j] {
                    "case_lower" => mode = Some(false),
                    "case_upper" => mode = Some(true),
                    "case_end" => mode = None,
                    _ => {}
                }
                rest = &tail[j + 1..];
            }
            None => {
                out.push('~');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
mod markup_tests {
    #[test]
    fn game_markup_cases() {
        assert_eq!(super::game_markup("90~case_lower~S~case_end~ Beachy Waves"), "90s Beachy Waves");
        assert_eq!(super::game_markup("Lilac-Brown 90~case_lower~s~case_end~ Preppy"), "Lilac-Brown 90s Preppy");
        assert_eq!(super::game_markup("No markup"), "No markup");
        assert_eq!(super::game_markup("a ~bold~b"), "a b");
    }
}
