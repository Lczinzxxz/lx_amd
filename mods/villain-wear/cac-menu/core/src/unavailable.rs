//! Items the game does not load by default (owner 12-11, findings/DO-fur-on-lucia.md, findings/DQ-unloaded-packs.md):
//! their metaped records live only in packs.rpf "0DRP" content packs that the game streams on demand, so the fit
//! lookup and INSERT_OUTFIT_COLLECTION_ITEM refuse them on both bodies. `villain-wear-unavailable.tsv` (beside the DLL)
//! lists them: `item<TAB>reason<TAB>owner_model_key`, `#` starts a comment. The menu hides their cards unless "Show unavailable" is on;
//! shown, they carry a "Not loaded in this game" note and are never previewed.

use std::collections::HashMap;

/// The file beside the DLL.
pub const FILE: &str = "villain-wear-unavailable.tsv";

/// The card note of an unavailable item.
pub const NOTE: &str = "Not loaded in this game";

/// item -> reason (the file's second column, may be empty).
pub type Unavailable = HashMap<u32, String>;

/// Parses the file: (table, numbers of the lines that could not be read). An id is 8 hex digits, `0x` allowed.
pub fn parse(text: &str) -> (Unavailable, Vec<usize>) {
    let mut out = Unavailable::new();
    let mut bad = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        // item<TAB>reason[<TAB>owner_model_key ...]: later columns (the pack owner, DQ s8.1) are not the reason
        let mut cols = line.split('\t');
        let id = cols.next().unwrap_or("").trim();
        let id = id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")).unwrap_or(id);
        match u32::from_str_radix(id, 16) {
            Ok(v) if v != 0 && id.len() <= 8 => {
                out.insert(v, cols.next().unwrap_or("").trim().to_string());
            }
            _ => bad.push(n + 1),
        }
    }
    (out, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ids_reasons_and_comments() {
        let (t, bad) = parse("# head\n7fe398da\tpack 2571\tc10b46c5b409c8e8 # tail\n0x5424B945\n\nzz\tx\n00000000\n");
        assert_eq!(t.get(&0x7fe3_98da).map(String::as_str), Some("pack 2571"), "the owner column is not part of the reason");
        assert_eq!(t.get(&0x5424_b945).map(String::as_str), Some(""));
        assert_eq!(t.len(), 2);
        assert_eq!(bad, vec![5, 6]);
    }

    #[test]
    fn the_repo_list_parses_when_present() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../villain-wear-unavailable.tsv");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let (t, bad) = parse(&text);
        assert!(bad.is_empty(), "bad lines {bad:?}");
        assert_eq!(t.len(), 15, "the pack-only fur items of findings/DO-fur-on-lucia.md");
        assert!(t.contains_key(&0x7fe3_98da) && t.contains_key(&0xed18_ae9d));
        assert!(!t.contains_key(&0x918a_3c27), "main-table tail is loaded");
    }
}
