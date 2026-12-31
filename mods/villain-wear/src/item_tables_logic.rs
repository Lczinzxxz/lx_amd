//! NPC kits as items, the pure part (game side: item_tables.rs). Method after ExtendedShops (b8a3078
//! `item_tables.cpp`, GPL-3.0): the game's item tables are sorted arrays of fixed-size entries keyed by the item key
//! in their first 4 bytes. An NPC kit has no entry, so the game's item and inventory code refuses it. Each one gets a
//! copy of a real item's entry (its template: same category and body), with every u32 equal to the template's key
//! changed to the kit's.

use std::collections::HashMap;

use cac_core::Gender;

/// One item table: where the object holding it is, an instruction that reads that pointer (checks the build), and
/// the array's place in the object.
#[derive(Clone, Copy, Debug)]
pub struct Table {
    pub name: &'static str,
    pub global_rva: usize,
    pub check_rva: usize,
    pub check: [u8; 7],
    pub ptr_off: usize,
    pub count_off: usize,
    pub stride: usize,
}

const CHECK_A: [u8; 7] = [0x48, 0x8B, 0x0D, 0x28, 0x76, 0xCE, 0x07];
const CHECK_B: [u8; 7] = [0x48, 0x8B, 0x0D, 0x3F, 0x6E, 0xB1, 0x08];

/// Object A (`[0xABB9AA8]`): items and item extras. Object B (`[0xABB75A0]`): item definitions (lookup 0xB1ED80,
/// used by the item database and inventory natives and the dressing code) and item UI data.
pub const TABLES: [Table; 4] = [
    Table { name: "A items", global_rva: 0x0ABB_9AA8, check_rva: 0x02ED_2479, check: CHECK_A, ptr_off: 0x18, count_off: 0x20, stride: 64 },
    Table { name: "A item extras", global_rva: 0x0ABB_9AA8, check_rva: 0x02ED_2479, check: CHECK_A, ptr_off: 0x30, count_off: 0x38, stride: 40 },
    Table { name: "B item definitions", global_rva: 0x0ABB_75A0, check_rva: 0x020A_075A, check: CHECK_B, ptr_off: 0x58, count_off: 0x60, stride: 0x68 },
    Table { name: "B item UI data", global_rva: 0x0ABB_75A0, check_rva: 0x020A_075A, check: CHECK_B, ptr_off: 0x110, count_off: 0x118, stride: 0x30 },
];
/// The item definitions: the table the lookup hook watches and templates must be in.
pub const DEFS: usize = 2;
/// Below this many definitions the game has not filled the table yet.
pub const DEFS_FILLED: u16 = 1000;
/// The definitions count must stay the same this long before the tables are extended without an NPC kit asked for.
pub const STEADY_MS: u64 = 500;

/// The item definitions lookup (database, key) -> entry + 8 or null, and its first bytes.
pub const RVA_DEF_LOOKUP: usize = 0x00B1_ED80;
pub const DEF_LOOKUP_PROLOGUE: [u8; 11] = [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD6, 0x48, 0x89, 0xCF];

fn key_at(arr: &[u8], stride: usize, i: usize) -> u32 {
    let o = i * stride;
    u32::from_le_bytes([arr[o], arr[o + 1], arr[o + 2], arr[o + 3]])
}

/// Index of `key` in a sorted table.
pub fn find(arr: &[u8], stride: usize, key: u32) -> Option<usize> {
    let n = arr.len() / stride;
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        match key_at(arr, stride, mid).cmp(&key) {
            std::cmp::Ordering::Equal => return Some(mid),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

/// Strictly ascending keys (the layout this was written for).
pub fn sorted(arr: &[u8], stride: usize) -> bool {
    let n = arr.len() / stride;
    (1..n).all(|i| key_at(arr, stride, i - 1) < key_at(arr, stride, i))
}

/// Categories whose NPC kits get an item entry: styles (ExtendedShops makes only these items), never clothes.
pub const STYLE_CATEGORIES: [&str; 17] = [
    "Hairstyles", "Hair Color", "Facial Hair", "Facial Hair & Brow Color", "Brows", "Eyebrows", "Lashes", "Lipstick",
    "Eyeliner", "Eyeshadow", "Blush", "Makeup", "Fingernails", "Nails", "Toenails", "Tattoos", "Piercings & Earrings",
];

pub fn style_category(cat: &str) -> bool {
    STYLE_CATEGORIES.contains(&cat)
}

/// A kit without an item entry and the real item whose entry it copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub key: u32,
    pub tmpl: u32,
}

/// For each wanted kit (key, category, body) not in the definitions: the first candidate of its category and body
/// (an `Any` kit takes either body, an `Any` candidate fits both) that is. Sorted by key, one per key.
pub fn pick_templates(wanted: &[(u32, String, Gender)], candidates: &[(u32, String, Gender)], in_defs: &dyn Fn(u32) -> bool) -> Vec<Pair> {
    let mut by_group: HashMap<(&str, u8), u32> = HashMap::new();
    let code = |g: Gender| match g {
        Gender::Male => 0u8,
        Gender::Female => 1,
        Gender::Any => 2,
    };
    for (id, cat, g) in candidates {
        if in_defs(*id) {
            by_group.entry((cat.as_str(), code(*g))).or_insert(*id);
        }
    }
    let mut out: Vec<Pair> = wanted
        .iter()
        .filter(|(k, _, _)| !in_defs(*k))
        .filter_map(|(k, cat, g)| {
            let tries: &[u8] = match g {
                Gender::Male => &[0, 2],
                Gender::Female => &[1, 2],
                Gender::Any => &[2, 1, 0],
            };
            tries.iter().find_map(|c| by_group.get(&(cat.as_str(), *c))).map(|t| Pair { key: *k, tmpl: *t })
        })
        .collect();
    out.sort_unstable_by_key(|p| p.key);
    out.dedup_by_key(|p| p.key);
    out
}

/// The table with a copy of each template's entry for every pair missing here (keys changed, still sorted; None when
/// nothing is missing), how many were added, and how many pairs were skipped because their template is not here.
pub fn extended(arr: &[u8], stride: usize, pairs: &[Pair]) -> (Option<Vec<u8>>, usize, usize) {
    let mut add: Vec<(u32, usize)> = Vec::new();
    let mut no_template = 0;
    for p in pairs {
        if find(arr, stride, p.key).is_some() {
            continue;
        }
        match find(arr, stride, p.tmpl) {
            Some(t) => add.push((p.key, t)),
            None => no_template += 1,
        }
    }
    if add.is_empty() {
        return (None, 0, no_template);
    }
    add.sort_unstable_by_key(|a| a.0);
    let n = arr.len() / stride;
    let mut out = Vec::with_capacity((n + add.len()) * stride);
    let (mut i, mut j) = (0, 0);
    while i < n || j < add.len() {
        if j < add.len() && (i >= n || add[j].0 < key_at(arr, stride, i)) {
            let (key, t) = add[j];
            let tmpl = key_at(arr, stride, t);
            let start = out.len();
            out.extend_from_slice(&arr[t * stride..(t + 1) * stride]);
            for b in (0..stride - 3).step_by(4) {
                let at = start + b;
                if out[at..at + 4] == tmpl.to_le_bytes() {
                    out[at..at + 4].copy_from_slice(&key.to_le_bytes());
                }
            }
            j += 1;
        } else {
            out.extend_from_slice(&arr[i * stride..(i + 1) * stride]);
            i += 1;
        }
    }
    let added = add.len();
    (Some(out), added, no_template)
}

/// Whether the definitions count has held long enough: (last count, since) updated with `now`; true once steady.
pub fn steady(last: &mut (u16, u64), count: u16, now: u64) -> bool {
    if count != last.0 {
        *last = (count, now);
        return false;
    }
    count > DEFS_FILLED && now.saturating_sub(last.1) >= STEADY_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(keys: &[u32], stride: usize) -> Vec<u8> {
        let mut v = Vec::new();
        for k in keys {
            let mut e = vec![0u8; stride];
            e[..4].copy_from_slice(&k.to_le_bytes());
            // the key again inside the entry, and a marker
            e[8..12].copy_from_slice(&k.to_le_bytes());
            e[13] = (*k & 0xff) as u8;
            v.extend(e);
        }
        v
    }

    #[test]
    fn copies_go_in_key_order_with_the_template_key_changed_everywhere() {
        let arr = table(&[10, 30, 50], 16);
        let (out, added, none) = extended(&arr, 16, &[Pair { key: 40, tmpl: 10 }, Pair { key: 5, tmpl: 50 }, Pair { key: 60, tmpl: 99 }]);
        let out = out.unwrap();
        assert_eq!((added, none), (2, 1));
        assert!(sorted(&out, 16));
        let keys: Vec<u32> = (0..out.len() / 16).map(|i| key_at(&out, 16, i)).collect();
        assert_eq!(keys, vec![5, 10, 30, 40, 50]);
        let e = find(&out, 16, 40).unwrap() * 16;
        assert_eq!(u32::from_le_bytes(out[e + 8..e + 12].try_into().unwrap()), 40, "inner template key changed");
        assert_eq!(out[e + 13], 10, "the rest is the template's");
    }

    #[test]
    fn a_table_that_has_them_all_is_left_alone() {
        let arr = table(&[10, 40], 16);
        let (out, added, _) = extended(&arr, 16, &[Pair { key: 40, tmpl: 10 }]);
        assert!(out.is_none());
        assert_eq!(added, 0);
    }

    #[test]
    fn templates_match_category_and_body_and_must_have_an_entry() {
        let s = |x: &str| x.to_string();
        let wanted = vec![(100, s("Brows"), Gender::Female), (101, s("Brows"), Gender::Male), (102, s("Hair"), Gender::Any), (103, s("Tattoos"), Gender::Male), (7, s("Brows"), Gender::Female)];
        let cands = vec![(1, s("Brows"), Gender::Female), (2, s("Brows"), Gender::Female), (3, s("Brows"), Gender::Any), (4, s("Hair"), Gender::Male), (5, s("Tattoos"), Gender::Male)];
        let in_defs = |k: u32| matches!(k, 2 | 3 | 4 | 7);
        let p = pick_templates(&wanted, &cands, &in_defs);
        assert_eq!(p, vec![Pair { key: 100, tmpl: 2 }, Pair { key: 101, tmpl: 3 }, Pair { key: 102, tmpl: 4 }]);
    }

    #[test]
    fn steady_waits_for_a_filled_unchanged_count() {
        let mut last = (0, 0);
        assert!(!steady(&mut last, 500, 0));
        assert!(!steady(&mut last, 500, 1000), "not filled");
        assert!(!steady(&mut last, 2000, 1000));
        assert!(!steady(&mut last, 2000, 1400));
        assert!(steady(&mut last, 2000, 1500));
        assert!(!steady(&mut last, 2001, 1600), "changed again");
    }
}
