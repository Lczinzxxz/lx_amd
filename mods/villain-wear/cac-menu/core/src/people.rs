//! Ported from Modmee people_pieces.inc, people_adult.inc, people_tags.inc, wear_ui.inc (wd_extra_build) and plugin.cpp
//! (people_load, src_adult) v0.30.1 (KLVS, Z-ROX), GPL-3.0-or-later.
//!
//! The game's people, as two local text files made by `tools/gen_people.py` from Modmee's data tables:
//! - `catalog-people.tsv`: pieces worn by the game's adults that no shop sells, named after their owner ("Artim's
//!   hair"); rows `item owner_key pack gender category name [kind_by]`. They join the catalog with source `people`.
//! - `catalog-people-models.tsv`: the "Any person" list (named people and the unnamed people of events and jobs); rows
//!   `key model label sex age skin adult named`.
//!
//! ADULTS ONLY, by known child signifiers (owner policy 12-11: "if there is a known child signifier just use that and
//! assume anyone without it to be an adult"), checked here again on every read (the files are never trusted): a piece is
//! taken only when its owner has no child signifier and the piece is no child's piece, head, body, or bare body
//! layer; a person is listed only when their key is not on `CHILD_MODELS` and their name has no child word, whatever the file's
//! `adult` and height columns say. Height is never a gate (the owner changes heights). `adult_by_look` is the same
//! check on a person read in the game (with what they wear).

use std::collections::HashMap;

use crate::catalog::{Catalog, Gender, Item, ParseError, Sources, MAX_ITEMS, MAX_LINE};
use crate::models::{Kind, ModelCatalog};
#[cfg(test)]
use crate::models::LUCIA_KEY;
use crate::minor_facts::{CHILD_ITEMS, CHILD_MODELS};
use crate::people_facts::{BARE_LAYERS, BODY_EXTRA, BODY_LOWER, BODY_UPPER, HEADS};

pub const PIECES_FILE: &str = "catalog-people.tsv";
pub const PEOPLE_FILE: &str = "catalog-people-models.tsv";
/// The model list's category of the people of the list.
pub const ANY_PERSON: &str = "Any person";
/// The category of people's pieces whose kind the offline pass could not tell.
pub const OTHER_PIECES: &str = "People's Pieces";
/// The worn-slot categories of "People's Pieces" found in the game (`item TAB category`, `#` comments), written by
/// villain-wear's slot sweep beside the DLL (owner 12-12: a piece shows under the body slot it is worn in).
pub const SLOTS_FILE: &str = "people-slots.tsv";
/// Longest shown name or category taken from the files.
pub const MAX_TEXT: usize = 80;

/// The game's model key of a model name: the low 64 bits of MurmurHash3_x64_128 (seed 0) of the lower-case name
/// (as tools/gen_models.py; checked against the keys known from the game).
pub fn model_key(name: &str) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let fmix = |mut k: u64| {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    };
    let data = name.to_ascii_lowercase().into_bytes();
    let (mut h1, mut h2) = (0u64, 0u64);
    let blocks = data.len() / 16;
    for i in 0..blocks {
        let k1 = u64::from_le_bytes(data[i * 16..i * 16 + 8].try_into().unwrap());
        let k2 = u64::from_le_bytes(data[i * 16 + 8..i * 16 + 16].try_into().unwrap());
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let tail = &data[blocks * 16..];
    let (mut k1, mut k2) = (0u64, 0u64);
    for (i, b) in tail.iter().enumerate() {
        if i < 8 {
            k1 ^= u64::from(*b) << (i * 8);
        } else {
            k2 ^= u64::from(*b) << ((i - 8) * 8);
        }
    }
    if tail.len() > 8 {
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    }
    if !tail.is_empty() {
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    }
    let n = data.len() as u64;
    h1 ^= n;
    h2 ^= n;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1.wrapping_add(h2)
}

pub fn is_child_model(key: u64) -> bool {
    CHILD_MODELS.binary_search(&key).is_ok()
}

/// Owner policy 12-11: anyone without a known child signifier is an adult. A model key counts as adult when it is
/// known (not 0) and not on the child list; the name rule (`child_name`) and the child pieces are checked where the
/// name and the worn pieces are known (`child_signifier`). Height is never a gate (the owner changes heights).
pub fn is_adult_model(key: u64) -> bool {
    key != 0 && !is_child_model(key)
}

/// Words of a model name the game uses for children (owner 12-11): one whole word of the name (split on `_` and
/// digits), so "kidnap" / "kidnp" (kidnap mission roles), "sugarbaby" and "promotergirl" are not matched.
pub const CHILD_WORDS: [&str; 12] = ["kid", "kids", "toddler", "baby", "babies", "child", "children", "infant", "teen", "teens", "teenager", "cousin"];

/// The model name carries a child word (`CHILD_WORDS`).
pub fn child_name(name: &str) -> bool {
    name.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphabetic()).any(|w| CHILD_WORDS.contains(&w))
}

/// The first known child signifier of a person, or None (= an adult): the child model list (Modmee people_adult.inc
/// CHILD_MODELS, from the game's head part names; includes the Tomas family the owner named), a child word in the
/// model name, or a worn child piece (Z-ROX CHILD_ITEMS).
pub fn child_signifier(model: u64, name: &str, worn: &[u32]) -> Option<&'static str> {
    if is_child_model(model) {
        return Some("the game's data names this person a child");
    }
    if child_name(name) {
        return Some("the model's name names a child");
    }
    if worn.iter().any(|i| is_child_item(*i)) {
        return Some("wears something from a child's wardrobe");
    }
    None
}

pub fn is_child_item(id: u32) -> bool {
    CHILD_ITEMS.binary_search(&id).is_ok()
}

/// A head, a body piece, or a bare body layer: never offered as a wardrobe piece.
pub fn is_head_or_body(id: u32) -> bool {
    [&HEADS[..], &BODY_UPPER[..], &BODY_LOWER[..], &BODY_EXTRA[..], &BARE_LAYERS[..]].iter().any(|t| t.binary_search(&id).is_ok())
}

/// The gate on a person read in the game (Modmee src_adult, under the owner's 12-11 policy): refused only for a known
/// child signifier (`child_signifier`) or an unknown model; no head list, no height (Modmee's stature floor is dropped).
pub fn adult_by_look(model: u64, name: &str, worn: &[u32]) -> Result<(), &'static str> {
    if model == 0 {
        return Err("the person could not be identified");
    }
    match child_signifier(model, name, worn) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

/// Whose a person's piece is, and the variant the person wears it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub model: u64,
    pub pack: u32,
}

/// Rows of `catalog-people.tsv` left out, by reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Owner not on the adult list, or on the child list.
    pub not_adult: usize,
    /// A child's piece, head, body, or bare body layer.
    pub body_or_child: usize,
    /// Already in the catalog (the shops' own name wins).
    pub in_catalog: usize,
    /// An add-on category, or empty.
    pub bad_category: usize,
}

/// The people's pieces read: whose each is.
#[derive(Debug, Default)]
pub struct PeoplePieces {
    owners: HashMap<u32, Owner>,
    pub skipped: Skipped,
    /// "People's Pieces" rows (kind unknown offline) left out for want of a worn-slot category: item and gender, for
    /// the in-game slot sweep (villain-wear people_slots, `SLOTS_FILE`). Adults' pieces only, none in the catalog.
    pub unsorted: Vec<(u32, Gender)>,
    /// "People's Pieces" rows added under the category `SLOTS_FILE` gives them.
    pub slotted: usize,
}

impl PeoplePieces {
    pub fn owner(&self, id: u32) -> Option<Owner> {
        self.owners.get(&id).copied()
    }

    pub fn len(&self) -> usize {
        self.owners.len()
    }

    pub fn is_empty(&self) -> bool {
        self.owners.is_empty()
    }
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect::<String>().trim().to_string()
}

fn hex32(s: &str) -> Option<u32> {
    let s = s.trim();
    (s.len() <= 8).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

fn hex64(s: &str) -> Option<u64> {
    let s = s.trim();
    (s.len() <= 16).then(|| u64::from_str_radix(s, 16).ok()).flatten()
}

/// Reads `catalog-people.tsv` into `catalog` (source `people`). A malformed row refuses the whole file (nothing is
/// added then); a row that fails the adults-only rule or is the catalog's own is left out and counted.
pub fn load_pieces(text: &str, catalog: &mut Catalog) -> Result<PeoplePieces, ParseError> {
    load_pieces_slotted(text, &HashMap::new(), catalog)
}

/// Reads `SLOTS_FILE` text: item (hex) TAB category. Bad lines, empty or add-on categories are left out; the last row of
/// an item wins.
pub fn parse_slots(text: &str) -> HashMap<u32, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let t = line.trim_end_matches('\r');
        if t.starts_with('#') || out.len() >= MAX_ITEMS {
            continue;
        }
        let mut f = t.split('\t');
        let (Some(id), Some(cat)) = (f.next().and_then(hex32), f.next().map(clean)) else { continue };
        if id != 0 && !cat.is_empty() && cat != OTHER_PIECES && !crate::addon::is_addon_category(&cat) {
            out.insert(id, cat);
        }
    }
    out
}

/// `load_pieces`, with "People's Pieces" rows that `slots` (`parse_slots`) knows added under their worn-slot category;
/// the others stay left out (owner 12-12: no "People's Pieces" category) and are listed in `unsorted`.
pub fn load_pieces_slotted(text: &str, slots: &HashMap<u32, String>, catalog: &mut Catalog) -> Result<PeoplePieces, ParseError> {
    let mut rows = Vec::new();
    for (n, raw) in text.strip_prefix('\u{feff}').unwrap_or(text).lines().enumerate() {
        let line = n + 1;
        let err = |what: &'static str| ParseError { line, what };
        if raw.len() > MAX_LINE {
            return Err(err("line too long"));
        }
        let t = raw.trim_end_matches('\r');
        if t.trim().is_empty() || t.starts_with('#') {
            continue;
        }
        if rows.len() >= MAX_ITEMS {
            return Err(err("too many items"));
        }
        let f: Vec<&str> = t.split('\t').collect();
        if f.len() < 6 {
            return Err(err("expected item, owner, pack, gender, category, name"));
        }
        let id = hex32(f[0]).ok_or(err("bad item hash"))?;
        let model = hex64(f[1]).ok_or(err("bad owner key"))?;
        let pack = hex32(f[2]).ok_or(err("bad pack"))?;
        let gender = match f[3].trim() {
            "F" => Gender::Female,
            "M" => Gender::Male,
            "U" => Gender::Any,
            _ => return Err(err("bad gender")),
        };
        rows.push((id, model, pack, gender, clean(f[4]), clean(f[5])));
    }
    let mut out = PeoplePieces::default();
    for (id, model, pack, gender, mut category, name) in rows {
        let other = category == OTHER_PIECES;
        if other {
            if let Some(c) = slots.get(&id) {
                category = c.clone();
            }
        }
        if !is_adult_model(model) {
            out.skipped.not_adult += 1;
        } else if id == 0 || is_child_item(id) || is_head_or_body(id) {
            out.skipped.body_or_child += 1;
        // owner 12-12: no "People's Pieces" category; pieces whose kind is unknown are left out
        } else if category.is_empty() || category == OTHER_PIECES || crate::addon::is_addon_category(&category) {
            out.skipped.bad_category += 1;
            if category == OTHER_PIECES && catalog.get(id).is_none() {
                out.unsorted.push((id, gender));
            }
        } else if catalog.get(id).is_some() || out.owners.contains_key(&id) {
            out.skipped.in_catalog += 1;
        } else {
            catalog.add(Item { id, gender, category, name, variant: None, sources: Sources::PEOPLE });
            out.owners.insert(id, Owner { model, pack });
            out.slotted += usize::from(other);
        }
    }
    out.unsorted.sort_unstable_by_key(|u| u.0);
    out.unsorted.dedup_by_key(|u| u.0);
    Ok(out)
}

/// One person of the "Any person" list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub key: u64,
    pub model: String,
    pub label: String,
    /// `Some(true)` a woman, `Some(false)` a man, `None` not known.
    pub female: Option<bool>,
    /// 1 young adult, 2 middle-aged, 3 older, 0 not known (Modmee people_tags).
    pub age: u8,
    /// Skin type of the head part 1..6 (cau lat afr asi mea sas), 0 not known.
    pub skin: u8,
    /// A named story person (cs_...), else an unnamed person of an event or a job.
    pub named: bool,
}

/// The "Any person" list: adults only.
#[derive(Debug, Default)]
pub struct PeopleList {
    people: Vec<Person>,
    /// People who need the in-game head check (`adult_by_look`) before they can be listed.
    pub waiting: usize,
    /// Rows refused: a child model, or a repeated key.
    pub refused: usize,
}

impl PeopleList {
    /// Everyone of the file without a known child signifier (child model list, child word in the name); the file's
    /// `adult` and height columns are only information (owner 12-11: height is never a gate).
    pub fn from_tsv(text: &str) -> Result<PeopleList, ParseError> {
        let mut l = PeopleList::default();
        let mut seen = std::collections::HashSet::new();
        for (n, raw) in text.strip_prefix('\u{feff}').unwrap_or(text).lines().enumerate() {
            let line = n + 1;
            let err = |what: &'static str| ParseError { line, what };
            if raw.len() > MAX_LINE {
                return Err(err("line too long"));
            }
            let t = raw.trim_end_matches('\r');
            if t.trim().is_empty() || t.starts_with('#') {
                continue;
            }
            if l.people.len() + l.waiting + l.refused >= MAX_ITEMS {
                return Err(err("too many people"));
            }
            let f: Vec<&str> = t.split('\t').collect();
            if f.len() < 7 {
                return Err(err("expected key, model, label, sex, age, skin, adult"));
            }
            let key = hex64(f[0]).ok_or(err("bad key"))?;
            let model = f[1].trim().to_ascii_lowercase();
            if model.is_empty() || model.len() > 64 || !model.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(err("bad model name"));
            }
            let female = match f[3].trim() {
                "F" => Some(true),
                "M" => Some(false),
                "U" => None,
                _ => return Err(err("bad sex")),
            };
            let age: u8 = f[4].trim().parse().ok().filter(|a| *a <= 3).ok_or(err("bad age"))?;
            let skin: u8 = f[5].trim().parse().ok().filter(|s| *s <= 6).ok_or(err("bad skin"))?;
            if !is_adult_model(key) || child_name(&model) || !seen.insert(key) {
                l.refused += 1;
                continue;
            }
            let label = clean(f[2]);
            let label = if label.is_empty() { model.clone() } else { label };
            let named = f.get(7).map_or(model.starts_with("cs_"), |w| w.trim() == "named");
            l.people.push(Person { key, model, label, female, age, skin, named });
        }
        Ok(l)
    }

    pub fn len(&self) -> usize {
        self.people.len()
    }

    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Person> {
        self.people.iter()
    }

    pub fn get(&self, key: u64) -> Option<&Person> {
        self.people.iter().find(|p| p.key == key)
    }

    /// Files every listed person under `ANY_PERSON` in the model catalog with their label (added when missing).
    /// Returns how many were added.
    pub fn apply(&self, models: &mut ModelCatalog) -> usize {
        self.people.iter().filter(|p| models.file_person(p.key, &p.model, &p.label, ANY_PERSON, Kind::Ped)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADULT: u64 = 0x0067_870d_2444_5e05; // cs_royce
    const ADULT2: u64 = 0x3e0f_b176_76e5_6192; // the owner of "Artim's hair"

    #[test]
    fn model_keys_match_the_game() {
        assert_eq!(model_key("cs_vicki"), 0x6307_3d1e_e4a0_783a);
        assert_eq!(model_key("CS_Royce"), ADULT);
        assert_eq!(model_key("cs_artim"), ADULT2);
        // longer than one 16-byte block, and every tail length
        let Ok(text) = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../catalog-models.tsv")) else { return };
        let mut n = 0;
        for l in text.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = l.split('\t').collect();
            // (Kerosene's animal rows "name||" are keyed by its own list, not by the name)
            let name = f[1];
            if !name.is_empty() && !name.contains('|') {
                assert_eq!(model_key(name), u64::from_str_radix(f[0].trim_start_matches("0x"), 16).unwrap(), "{name}");
                n += 1;
            }
        }
        assert!(n > 2000, "{n}");
    }

    #[test]
    fn tables_are_sorted() {
        for t in [&HEADS[..], &BODY_UPPER[..], &BODY_LOWER[..], &BODY_EXTRA[..], &BARE_LAYERS[..]] {
            assert!(t.windows(2).all(|w| w[0] < w[1]));
        }
        assert!(is_adult_model(ADULT) && is_adult_model(ADULT2) && is_adult_model(LUCIA_KEY) && is_adult_model(0x1234));
        assert!(!is_adult_model(CHILD_MODELS[0]) && is_child_model(CHILD_MODELS[0]) && !is_adult_model(0));
    }

    #[test]
    fn people_pieces_join_under_their_worn_slot_only() {
        let mut c = Catalog::new();
        let text = format!(
            "0000a001\t{ADULT:016x}\t44e21c90\tF\tPeople's Pieces\tA's piece 1\tnone\n\
             0000a002\t{ADULT:016x}\t44e21c90\tM\tPeople's Pieces\tA's piece 2\tnone\n\
             0000a002\t{ADULT:016x}\t44e21c90\tM\tPeople's Pieces\tA's piece 2\tnone\n\
             0000a003\t{ADULT:016x}\t44e21c90\tF\tPeople's Pieces\tA's piece 3\tnone\n"
        );
        let slots = parse_slots("# c\n0000a001\tShoes\nzz\tShoes\n0000a003\tPeople's Pieces\n0000a002\t\n");
        assert_eq!(slots.len(), 1);
        let p = load_pieces_slotted(&text, &slots, &mut c).unwrap();
        assert_eq!((p.len(), p.slotted), (1, 1));
        assert_eq!(c.get(0xa001).unwrap().category, "Shoes");
        assert_eq!(p.unsorted, vec![(0xa002, Gender::Male), (0xa003, Gender::Female)]);
        assert!(c.get(0xa002).is_none() && !c.categories().contains(&OTHER_PIECES));
    }

    #[test]
    fn pieces_join_the_catalog_adults_only() {
        let mut c = Catalog::from_tsv("0000000b\tU\tHats & Caps\tCap\n").unwrap();
        let text = format!(
            "# header\n\
             ac0cf1b6\t{ADULT2:016x}\t44e21c90\tM\tHairstyles\tArtim's hair\tpage\n\
             5a5dabec\t{ADULT2:016x}\tf9c6ddd4\tM\tNecklaces & Chains\tArtim's necklace\tplace\n\
             00000001\t{:016x}\t44e21c90\tF\tHairstyles\tA child's hair\tpage\n\
             00000002\t1111111111111111\t44e21c90\tF\tHairstyles\tNot listed\tpage\n\
             {:08x}\t{ADULT:016x}\t44e21c90\tF\tShoes\tChild item\n\
             {:08x}\t{ADULT:016x}\t44e21c90\tF\tShoes\tA head\n\
             0000000b\t{ADULT:016x}\t44e21c90\tU\tHats & Caps\tShop cap\n\
             00000003\t{ADULT:016x}\t44e21c90\tF\t\tempty\n",
            CHILD_MODELS[0], CHILD_ITEMS[0], HEADS[0]
        );
        let p = load_pieces(&text, &mut c).unwrap();
        assert_eq!(p.len(), 3, "an owner off the adult list with no child signifier is an adult (owner 12-11)");
        assert_eq!(p.skipped, Skipped { not_adult: 1, body_or_child: 2, in_catalog: 1, bad_category: 1 });
        let hair = c.get(0xac0cf1b6).unwrap();
        assert_eq!((hair.name.as_str(), hair.category.as_str(), hair.gender), ("Artim's hair", "Hairstyles", Gender::Male));
        assert!(hair.sources.has(Sources::PEOPLE));
        assert_eq!(p.owner(0x5a5dabec), Some(Owner { model: ADULT2, pack: 0xf9c6ddd4 }));
        assert_eq!(c.get(0xb).unwrap().name, "Cap", "the shops' name wins");
        assert!(c.get(1).is_none() && c.get(2).is_some() && c.get(CHILD_ITEMS[0]).is_none() && c.get(HEADS[0]).is_none());
    }

    #[test]
    fn a_broken_pieces_file_adds_nothing() {
        let mut c = Catalog::new();
        let text = format!("ac0cf1b6\t{ADULT2:016x}\t44e21c90\tM\tHairstyles\tok\nzz\t{ADULT2:016x}\t44e21c90\tM\tHairstyles\tbad\n");
        assert_eq!(load_pieces(&text, &mut c).unwrap_err(), ParseError { line: 2, what: "bad item hash" });
        assert!(c.is_empty());
        assert_eq!(load_pieces("1\t2\t3\tQ\tc\tn\n", &mut c).unwrap_err().what, "bad gender");
        assert_eq!(load_pieces(&"x".repeat(MAX_LINE + 1), &mut c).unwrap_err().what, "line too long");
        assert_eq!(load_pieces("1\t2\n", &mut c).unwrap_err().what, "expected item, owner, pack, gender, category, name");
    }

    #[test]
    fn people_list_adults_only() {
        let text = format!(
            "# h\n\
             {ADULT:016x}\tcs_royce\tRoyce\tM\t2\t1\tlisted\tnamed\n\
             {:016x}\tcs_kid\tKid\tM\t1\t1\tlisted\tnamed\n\
             2222222222222222\tie_abc_f_00\tUnnamed ie-abc woman 00\tF\t0\t0\tlisted\tunnamed\n\
             {ADULT:016x}\tcs_royce\tRoyce again\tM\t2\t1\tlisted\tnamed\n\
             {ADULT2:016x}\tcs_artim\t\tM\t2\t1\tlisted\tnamed\n",
            CHILD_MODELS[0]
        );
        let l = PeopleList::from_tsv(&text).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!((l.waiting, l.refused), (0, 2), "anyone without a signifier is listed; the child and the repeat are refused");
        assert_eq!(l.get(ADULT).unwrap().label, "Royce");
        assert_eq!(l.get(ADULT2).unwrap().label, "cs_artim", "an empty label shows the model name");
        assert!(l.get(CHILD_MODELS[0]).is_none());
        assert_eq!(PeopleList::from_tsv("1\tcs a\tx\tM\t1\t1\tlisted\n").unwrap_err().what, "bad model name");
        assert_eq!(PeopleList::from_tsv("1\tcs_a\tx\tM\t7\t1\tlisted\n").unwrap_err().what, "bad age");
    }

    #[test]
    fn known_child_signifiers_refuse_everyone_else_is_an_adult() {
        // the owner's list (12-11): each refused by key and by name
        let kids: [(u64, &str); 7] = [
            (0x0c35_475b_a077_197d, "cs_tomas_kid"),
            (0x5640_fc52_5a6c_67c8, "cs_tomas_toddler"),
            (0x6692_8033_7599_ef83, "cs_tomas_baby"),
            (0xff2c_0baf_f73f_3582, "cs_kat_baby"),
            (0x372f_027e_7377_1625, "cs_tomas_cousin_00"),
            (0x4139_e30a_f994_94b2, "cs_tomas_cousin_01"),
            (0xab96_ad1e_06cf_4c34, "cs_tomas_cousin_02"),
        ];
        for (k, n) in kids {
            assert_eq!(model_key(n), k, "{n}");
            assert!(is_child_model(k) && !is_adult_model(k), "{n} on the child list");
            assert!(child_name(n), "{n} by name");
            assert!(adult_by_look(k, n, &[5]).is_err());
            assert!(adult_by_look(0x1234, n, &[5]).is_err(), "the name alone refuses {n}");
        }
        // adult roles whose names only look like it
        for n in ["a_f_y_aa_sugarbaby_casual_mixed_mid_00", "m_mny_kidnp_f_01", "cs_nicole_kidnap2", "a_f_x_aa_promotergirl_swim_athletic_mid_00", "cs_hotel_playboy"] {
            assert!(!child_name(n), "{n}");
            assert_eq!(adult_by_look(model_key(n), n, &[5]), Ok(()), "{n}");
        }
        // an unknown adult passes, unmeasured and whatever its height (heights are never read here)
        assert_eq!(adult_by_look(0x1234, "ie_abc_f_00", &[5]), Ok(()));
        assert!(is_adult_model(0x1234));
        // a child's piece refuses; an unknown model is refused (nothing can be checked)
        assert!(adult_by_look(0x1234, "ie_abc_f_00", &[CHILD_ITEMS[0]]).is_err());
        assert!(adult_by_look(0, "x", &[5]).is_err());
        // the list: no child, the rest listed
        let text = format!(
            "1111111111111111\tie_a_f_00\tUnnamed a\tF\t0\t0\tcheck\tunnamed\t-\n\
             {:016x}\tcs_tomas_kid\tTomas Kid\tM\t1\t1\tcheck\tnamed\t1.2\n\
             2222222222222222\tcs_new_teen\tTeen\tF\t1\t1\tcheck\tnamed\t1.0\n\
             3333333333333333\tie_short_m_00\tShort\tM\t0\t0\tcheck\tunnamed\t0.81\n",
            CHILD_MODELS[0]
        );
        let l = PeopleList::from_tsv(&text).unwrap();
        assert_eq!((l.len(), l.waiting, l.refused), (2, 0, 2), "a short body passes; the kid and the teen are refused");
        assert!(l.get(0x3333_3333_3333_3333).is_some());
        // pieces: any owner without a signifier
        let mut c = Catalog::new();
        assert_eq!(load_pieces("0000abcd\t1111111111111111\t44e21c90\tF\tHairstyles\tA's hair\n", &mut c).unwrap().len(), 1);
    }

    #[test]
    fn people_go_into_the_model_catalog() {
        let mut m = ModelCatalog::from_tsv(&format!("0x{ADULT:016x}\tcs_royce\tRoyce\tped\tnpc\tkerosene\n")).unwrap();
        let l = PeopleList::from_tsv(&format!("{ADULT:016x}\tcs_royce\tRoyce L\tM\t2\t1\tlisted\n{ADULT2:016x}\tcs_artim\tArtim\tM\t2\t1\tlisted\n")).unwrap();
        assert_eq!(l.apply(&mut m), 1);
        assert_eq!(m.get(ADULT).unwrap().category, ANY_PERSON);
        assert_eq!(m.get(ADULT).unwrap().display, "Royce", "a catalog name is kept");
        let a = m.get(ADULT2).unwrap();
        assert_eq!((a.display.as_str(), a.model.as_str(), a.kind), ("Artim", "cs_artim", Kind::Ped));
        assert!(m.categories().contains(&ANY_PERSON));
    }

    #[test]
    fn the_shipped_files_read_and_keep_to_adults() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
        if let Ok(text) = std::fs::read_to_string(format!("{dir}/{PIECES_FILE}")) {
            let mut c = Catalog::new();
            let p = load_pieces(&text, &mut c).unwrap();
            assert!(p.len() > 250, "{}", p.len()); // People's Pieces left out (owner 12-12)
            assert_eq!(p.skipped.not_adult + p.skipped.body_or_child, 0, "{:?}", p.skipped);
            for id in c.iter_ids() {
                let o = p.owner(id).unwrap();
                assert!(is_adult_model(o.model) && !is_child_item(id) && !is_head_or_body(id));
            }
            assert!(c.search(None, None, "artim's hair").len() == 1);
        }
        if let Ok(text) = std::fs::read_to_string(format!("{dir}/{PEOPLE_FILE}")) {
            let l = PeopleList::from_tsv(&text).unwrap();
            assert_eq!((l.len(), l.waiting, l.refused), (717, 0, 0), "the people list holds no child signifier");
            assert!(l.iter().all(|p| is_adult_model(p.key) && !child_name(&p.model)));
        }
    }
}
