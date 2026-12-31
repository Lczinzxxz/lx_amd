//! Base-item grouping hints, loaded from `catalog-basemesh.tsv` (made by `tools/gen_basemesh.py`). The browser shows
//! one card per base item and its colours and patterns as variations; this table says which catalog items share a base
//! when the item name alone does not tell. Plain tab-separated text, `#` starts a comment line:
//!
//! `item(8 hex)  base(key)  evidence(mesh|name|split)  kind(solid|pattern|empty)`
//!
//! The table never changes an item: every variation keeps its exact catalog item id, nothing merges ids. It only
//! moves items between cards:
//! - no file, or no row for an item: the item groups by name (category, name, body), as before;
//! - `name`: the name grouping is confirmed; the item stays in its name group;
//! - `mesh`: the item shares a base mesh with other items, possibly of other names; its name group may join the base;
//! - `split`: the item leaves its name group for its base group.
//!
//! `kind` says whether the item's variation is a solid colour or a pattern (it overrides guessing from the label).
//! Unknown evidence or kind words are skipped and counted (a newer generator must not switch grouping off); a bad
//! item hash, a missing field, an over-long line or too many rows is an error, like the catalog parser.

use crate::fasthash::FastMap;

use crate::catalog::{ParseError, MAX_ITEMS, MAX_LINE};

/// Longest base key kept (longer keys are an error: the key is an identifier, not text).
pub const MAX_BASE_KEY: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// The same base mesh: may merge items across names.
    Mesh,
    /// The name grouping, confirmed: no change.
    Name,
    /// Not like the rest of its name group: moved to its base group.
    Split,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariantKind {
    Solid,
    Pattern,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseRow {
    pub base: String,
    pub evidence: Evidence,
    /// `None` when the file leaves it empty: the label decides.
    pub kind: Option<VariantKind>,
}

#[derive(Clone, Debug, Default)]
pub struct BaseTable {
    rows: FastMap<u32, BaseRow>,
    skipped: usize,
    duplicates: usize,
}

impl BaseTable {
    pub fn new() -> BaseTable {
        BaseTable::default()
    }

    pub fn from_tsv(text: &str) -> Result<BaseTable, ParseError> {
        let mut t = BaseTable::new();
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut rows = 0usize;
        t.rows.reserve(text.bytes().filter(|&b| b == b'\n').count().min(MAX_ITEMS));
        for (n, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.len() > MAX_LINE {
                return Err(ParseError { line: n + 1, what: "line too long" });
            }
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            rows += 1;
            if rows > MAX_ITEMS {
                return Err(ParseError { line: n + 1, what: "too many items" });
            }
            let mut fields = line.splitn(5, '\t');
            let (Some(f0), Some(f1), Some(f2)) = (fields.next(), fields.next(), fields.next()) else {
                return Err(ParseError { line: n + 1, what: "fewer than 3 fields" });
            };
            let f3 = fields.next();
            let hex = f0.trim();
            let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X")).unwrap_or(hex);
            if hex.is_empty() || hex.len() > 8 {
                return Err(ParseError { line: n + 1, what: "bad item hash" });
            }
            let id = u32::from_str_radix(hex, 16).map_err(|_| ParseError { line: n + 1, what: "bad item hash" })?;
            let base = f1.trim();
            if base.is_empty() || base.len() > MAX_BASE_KEY || base.chars().any(|c| c.is_control()) {
                return Err(ParseError { line: n + 1, what: "bad base key" });
            }
            let evidence = match f2.trim() {
                "mesh" => Evidence::Mesh,
                "name" => Evidence::Name,
                "split" => Evidence::Split,
                _ => {
                    t.skipped += 1;
                    continue;
                }
            };
            let kind = match f3.map(|k| k.trim()).unwrap_or("") {
                "" => None,
                "solid" => Some(VariantKind::Solid),
                "pattern" => Some(VariantKind::Pattern),
                _ => {
                    t.skipped += 1;
                    continue;
                }
            };
            match t.rows.entry(id) {
                // first row wins, like the catalog
                std::collections::hash_map::Entry::Occupied(_) => t.duplicates += 1,
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(BaseRow { base: base.to_string(), evidence, kind });
                }
            }
        }
        Ok(t)
    }

    pub fn get(&self, id: u32) -> Option<&BaseRow> {
        self.rows.get(&id)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Rows with an evidence or kind word this parser does not know (ignored).
    pub fn skipped(&self) -> usize {
        self.skipped
    }

    /// Rows whose item id was already given (the first row is kept).
    pub fn duplicates(&self) -> usize {
        self.duplicates
    }

    /// Rows per evidence: (mesh, name, split).
    pub fn evidence_counts(&self) -> (usize, usize, usize) {
        let mut c = (0, 0, 0);
        for r in self.rows.values() {
            match r.evidence {
                Evidence::Mesh => c.0 += 1,
                Evidence::Name => c.1 += 1,
                Evidence::Split => c.2 += 1,
            }
        }
        c
    }
}

/// A Menyoo numbered name ("Bob Hairstyle #01"): each number is its own piece in the source, so such items are never
/// merged by the base table (their rows are ignored).
pub fn is_numbered_name(name: &str) -> bool {
    let t = name.trim_end();
    match t.rfind('#') {
        Some(i) => {
            let digits = &t[i + 1..];
            !digits.is_empty() && digits.len() <= 4 && digits.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rows_and_comments() {
        let t = BaseTable::from_tsv("# made by gen_basemesh\n0000000a\tjacket_a\tmesh\tsolid\n0xB\tjacket_a\tsplit\tpattern\nc\ttee\tname\t\n").unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t.get(0xa).unwrap(), &BaseRow { base: "jacket_a".into(), evidence: Evidence::Mesh, kind: Some(VariantKind::Solid) });
        assert_eq!(t.get(0xb).unwrap().kind, Some(VariantKind::Pattern));
        assert_eq!(t.get(0xc).unwrap().kind, None);
        assert_eq!(t.evidence_counts(), (1, 1, 1));
    }

    #[test]
    fn three_fields_are_enough_and_unknown_words_are_skipped() {
        let t = BaseTable::from_tsv("1\tb\tmesh\n2\tb\tguess\tsolid\n3\tb\tmesh\tstriped\n1\tc\tsplit\t\n").unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t.skipped(), 2);
        assert_eq!(t.duplicates(), 1);
        assert_eq!(t.get(1).unwrap().base, "b");
    }

    #[test]
    fn bad_rows_name_the_line() {
        assert_eq!(BaseTable::from_tsv("zz\tb\tmesh\n").unwrap_err(), ParseError { line: 1, what: "bad item hash" });
        assert_eq!(BaseTable::from_tsv("123456789\tb\tmesh\n").unwrap_err().what, "bad item hash");
        assert_eq!(BaseTable::from_tsv("\n1\tb\n").unwrap_err(), ParseError { line: 2, what: "fewer than 3 fields" });
        assert_eq!(BaseTable::from_tsv("1\t\tmesh\n").unwrap_err().what, "bad base key");
        let long = format!("1\t{}\tmesh\n", "k".repeat(MAX_BASE_KEY + 1));
        assert_eq!(BaseTable::from_tsv(&long).unwrap_err().what, "bad base key");
    }

    #[test]
    fn limits_stop_hostile_files() {
        let long = format!("1\tb\tmesh\t{}\n", "x".repeat(MAX_LINE));
        assert_eq!(BaseTable::from_tsv(&long).unwrap_err().what, "line too long");
        let tabs = "\t".repeat(10_000_000);
        assert_eq!(BaseTable::from_tsv(&tabs).unwrap_err().what, "line too long");
        let mut many = String::new();
        for i in 0..=MAX_ITEMS {
            many.push_str(&format!("{i:x}\tb\tmesh\n"));
        }
        assert_eq!(BaseTable::from_tsv(&many).unwrap_err().what, "too many items");
        assert!(BaseTable::from_tsv("\u{feff}# only a comment\n\n").unwrap().is_empty());
    }

    #[test]
    fn numbered_names() {
        assert!(is_numbered_name("Bob Hairstyle #01"));
        assert!(is_numbered_name("Tattoo #7 "));
        assert!(!is_numbered_name("Bob Hairstyle"));
        assert!(!is_numbered_name("#"));
        assert!(!is_numbered_name("Hashtag #one"));
    }
}
