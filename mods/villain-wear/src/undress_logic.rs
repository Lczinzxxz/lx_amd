//! Take Off Everything, Stay Undressed and persistent Off rows: the pure part (no game access; host-tested).
//!
//! THIRD-PARTY (method, ported in outline): Kerosene v0.14.0-alpha `src/wardrobe.cpp` (MIT, Copyright 2026 ACDevkit and
//! the Kerosene contributors; see NOTICE.md): Take Off Everything (`takeAll`), Stay Undressed (`g_keep`, a watcher that
//! takes the clothes off again when the game dresses the character, shut off when the game keeps putting them back:
//! `kKeepMaxPerMinute`) and Wearing Now's Off rows (`jason_wearing_off` / `lucia_wearing_off`, kept per character).
//!
//! One state: `stay` (every clothing category off) and `off` (single categories set to Off). A category is "off" when
//! the watcher must keep it empty. Only clothing categories are ever kept off: hair, tattoos, makeup and the body
//! itself are never stripped, and Lucia's body parts (`LUCIA_BODY`) are put back by `keep_body` if a look would lose
//! them.

use std::collections::BTreeSet;

pub const STATE_FILE: &str = "villain-wear-undressed.txt";

/// Catalog categories that count as clothing (what Take Off Everything and Stay Undressed take off). Not here: hair,
/// hair and brow colour, facial and chest hair, makeup, tattoos, nails and the "Other" categories.
pub const CLOTHING: &[&str] = &[
    "T-Shirts & Tops", "Shoes", "Hats & Caps", "Pants", "Glasses", "Shorts", "Jackets & Coats", "Shirts", "Masks",
    "Piercings & Earrings", "Underwear", "Bags", "Dresses & Jumpsuits", "Watches", "Sweatshirts", "Skirts",
    "Bras & Bikini Tops", "Hoodies", "Gloves", "Bikini Bottoms & Leggings", "Bodysuits & Swimsuits", "Bracelets",
    "Helmets", "Necklaces & Chains", "Headphones & Earbuds", "Outfits & Uniforms", "Grills", "Body Armor",
    "Coveralls & Unitards", "Rings", "Vests & Gilets", "Socks", "Leggings",
];

/// One of these covers the body on its own.
pub const COVER_FULL: &[&str] = &["Dresses & Jumpsuits", "Outfits & Uniforms", "Coveralls & Unitards"];
/// A top and a bottom together cover it. Underwear, bras, bikinis, bodysuits and swimsuits never count.
pub const COVER_TOP: &[&str] = &["T-Shirts & Tops", "Shirts", "Sweatshirts", "Hoodies", "Jackets & Coats"];
pub const COVER_BOTTOM: &[&str] = &["Pants", "Shorts", "Skirts", "Leggings"];

/// The worn pieces (each piece's catalog category, `None` outside the catalog) dress the body: a full-body garment, or
/// a top and a bottom, and no add-on piece (`is_addon`) at all. Pieces outside the catalog never count as cover.
pub fn dressed(cats: &[Option<&str>], is_addon: &dyn Fn(&str) -> bool) -> bool {
    let known = || cats.iter().flatten();
    if known().any(|c| is_addon(c)) {
        return false;
    }
    let has = |list: &[&str]| known().any(|c| list.contains(c));
    has(COVER_FULL) || (has(COVER_TOP) && has(COVER_BOTTOM))
}

/// Most Off rows kept (the list is small: one per clothing category).
pub const MAX_OFF: usize = CLOTHING.len();

pub fn is_clothing(cat: &str) -> bool {
    CLOTHING.contains(&cat)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Stay Undressed: every clothing category stays off.
    pub stay: bool,
    /// Categories set to Off.
    pub off: BTreeSet<String>,
}

impl State {
    /// Whether anything must be kept off.
    pub fn active(&self) -> bool {
        self.stay || !self.off.is_empty()
    }

    /// Whether `cat` must stay empty.
    pub fn is_off(&self, cat: &str) -> bool {
        is_clothing(cat) && (self.stay || self.off.contains(cat))
    }

    /// The state file: `stay = on|off`, then one `off = Category` line per Off row.
    pub fn text(&self) -> String {
        let mut s = format!("# Villain Wear: Stay Undressed and Off rows, written by the menu.\nstay = {}\n", if self.stay { "on" } else { "off" });
        for c in &self.off {
            s.push_str(&format!("off = {c}\n"));
        }
        s
    }

    /// Reads `text` (unknown lines and unknown categories are ignored).
    pub fn parse(text: &str) -> State {
        let mut st = State::default();
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}').trim();
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match k.as_str() {
                "stay" => st.stay = matches!(v.to_ascii_lowercase().as_str(), "on" | "true" | "1"),
                "off" if is_clothing(v) && st.off.len() < MAX_OFF => {
                    st.off.insert(v.to_string());
                }
                _ => {}
            }
        }
        st
    }
}

/// The look left after the categories `off` (a clothing test on the category) come off the worn items, or None when
/// nothing is worn in them. `cat_of` is the category of an item, by the catalog or its slot (None: neither knows it: stays). `keep` items never come off (a body item, Lucia's body parts).
pub fn strip_look(worn: &[u32], cat_of: &dyn Fn(u32) -> Option<String>, off: &dyn Fn(&str) -> bool, keep: &dyn Fn(u32) -> bool) -> Option<Vec<u32>> {
    let mut look: Vec<u32> = Vec::with_capacity(worn.len());
    let mut removed = false;
    for &i in worn {
        if !keep(i) && cat_of(i).is_some_and(|c| off(&c)) {
            removed = true;
        } else {
            look.push(i);
        }
    }
    if !removed {
        return None;
    }
    // Lucia: a look that lost every one of her body parts draws an invisible body (compose.rs `keep_body`)
    crate::probe_logic::keep_body(&mut look, &cac_core::outfits::LUCIA_BODY, &[worn]);
    Some(look)
}

/// A wear through the menu: the categories of the pieces removed in the menu (`removed`) and not worn again become Off
/// rows; every clothing category the look wears is no longer Off. True when the state changed.
pub fn after_wear(st: &mut State, removed: &[String], worn: &[String]) -> bool {
    let before = st.off.clone();
    for c in removed {
        if is_clothing(c) && !worn.contains(c) && st.off.len() < MAX_OFF {
            st.off.insert(c.clone());
        }
    }
    for c in worn {
        st.off.remove(c);
    }
    st.off != before
}

/// Kerosene `kKeepMaxPerMinute`: a game that keeps dressing the character again and again switches the watcher off.
pub const MAX_PER_MINUTE: u32 = 30;
const WINDOW_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Guard {
    start: u64,
    count: u32,
}

impl Guard {
    pub const fn new() -> Guard {
        Guard { start: 0, count: 0 }
    }

    /// One more take-off at `now_ms`; false when this minute's limit is passed (the watcher must switch off).
    pub fn hit(&mut self, now_ms: u64) -> bool {
        if self.count == 0 || now_ms.saturating_sub(self.start) >= WINDOW_MS {
            self.start = now_ms;
            self.count = 0;
        }
        self.count += 1;
        self.count <= MAX_PER_MINUTE
    }
}

/// What the watcher does this tick about a look being on (Kerosene `wardrobe.cpp` 4918-4945: a Wear Their Look look
/// is on, so the strip is skipped and Stay Undressed turns itself off).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watch {
    /// Strip as usual.
    Run,
    /// A look is on and Stay Undressed was on: turn Stay Undressed off, strip nothing.
    StayOffLookOn,
    /// A look is on and only Off rows are set: strip nothing this tick, keep the rows.
    HoldLookOn,
}

/// `once`: the owner pressed Take Off Everything (always runs: it is asked for). `look_on`: a look from the
/// appearance feature (Wear Their Look / Keep It On) is on the played lead.
pub fn watch_gate(state: &State, once: bool, look_on: bool) -> Watch {
    if once || !look_on {
        Watch::Run
    } else if state.stay {
        Watch::StayOffLookOn
    } else {
        Watch::HoldLookOn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dressed_needs_full_cover_and_no_addon_piece() {
        let no = |_: &str| false;
        let d = |c: &[Option<&str>]| dressed(c, &no);
        assert!(d(&[Some("Dresses & Jumpsuits")]));
        assert!(d(&[Some("Hoodies"), Some("Pants"), Some("Shoes"), None]));
        assert!(!d(&[Some("Hoodies"), Some("Shoes")]), "a top alone");
        assert!(!d(&[Some("Pants")]), "a bottom alone");
        assert!(!d(&[Some("Bras & Bikini Tops"), Some("Bikini Bottoms & Leggings")]), "swimwear");
        assert!(!d(&[Some("Underwear"), Some("Bodysuits & Swimsuits")]), "underwear and a swimsuit");
        assert!(!d(&[None, None]), "pieces outside the catalog never count");
        assert!(!d(&[]));
        let addon = |c: &str| c == "Body Layers";
        assert!(!dressed(&[Some("Dresses & Jumpsuits"), Some("Body Layers")], &addon), "an add-on piece worn");
        assert!(dressed(&[Some("Dresses & Jumpsuits")], &addon));
        // every cover category is a clothing category (Take Off Everything takes it off)
        assert!(COVER_FULL.iter().chain(COVER_TOP).chain(COVER_BOTTOM).all(|c| is_clothing(c)));
    }

    const SHIRT: u32 = 1;
    const SHOES: u32 = 2;
    const HAIR: u32 = 3;
    const TATTOO: u32 = 4;
    const UNKNOWN: u32 = 5;
    const BODY: u32 = 6;

    fn cat(i: u32) -> Option<String> {
        match i {
            SHIRT => Some("T-Shirts & Tops".into()),
            SHOES => Some("Shoes".into()),
            HAIR => Some("Hairstyles".into()),
            TATTOO => Some("Tattoos".into()),
            BODY => Some("Outfits & Uniforms".into()),
            _ => None,
        }
    }

    #[test]
    fn everything_off_keeps_hair_tattoos_unlisted_and_kept_items() {
        let worn = [SHIRT, SHOES, HAIR, TATTOO, UNKNOWN, BODY];
        let look = strip_look(&worn, &cat, &|c| is_clothing(c), &|i| i == BODY).unwrap();
        assert_eq!(look, vec![HAIR, TATTOO, UNKNOWN, BODY]);
    }

    #[test]
    fn nothing_to_take_off_is_none() {
        assert_eq!(strip_look(&[HAIR, TATTOO, UNKNOWN], &cat, &|c| is_clothing(c), &|_| false), None);
    }

    #[test]
    fn lucia_keeps_her_body_parts() {
        // a body part that the catalog calls clothing: it comes back (keep_body); the shirt does not
        let part = cac_core::outfits::LUCIA_BODY[0];
        let c = |i: u32| match i {
            SHIRT => Some("Shirts".to_string()),
            HAIR => Some("Hairstyles".to_string()),
            i if i == part => Some("Shirts".to_string()),
            _ => None,
        };
        let look = strip_look(&[part, SHIRT, HAIR], &c, &|c| is_clothing(c), &|_| false).unwrap();
        assert!(look.contains(&part) && look.contains(&HAIR) && !look.contains(&SHIRT), "{look:?}");
        // marked kept, it never leaves
        let look = strip_look(&[part, SHIRT, HAIR], &c, &|c| is_clothing(c), &|i| i == part).unwrap();
        assert!(look.contains(&part) && !look.contains(&SHIRT));
    }

    #[test]
    fn one_off_row_only_strips_its_category() {
        let mut st = State::default();
        st.off.insert("Shoes".into());
        assert!(st.active());
        let look = strip_look(&[SHIRT, SHOES, HAIR], &cat, &|c| st.is_off(c), &|_| false).unwrap();
        assert_eq!(look, vec![SHIRT, HAIR]);
    }

    #[test]
    fn stay_covers_clothing_but_not_hair() {
        let st = State { stay: true, off: BTreeSet::new() };
        assert!(st.is_off("Shoes") && !st.is_off("Hairstyles") && !st.is_off("Tattoos"));
        assert!(!State::default().active());
    }

    #[test]
    fn state_round_trips_and_ignores_junk() {
        let mut st = State { stay: true, off: BTreeSet::new() };
        st.off.insert("Shoes".into());
        st.off.insert("Gloves".into());
        assert_eq!(State::parse(&st.text()), st);
        let junk = State::parse("\u{feff}stay = maybe\noff = Hairstyles\noff = Rings\nnonsense\noff=\n");
        assert!(!junk.stay);
        assert_eq!(junk.off.iter().collect::<Vec<_>>(), vec!["Rings"]);
    }

    #[test]
    fn wear_sets_removed_categories_off_and_worn_ones_on() {
        let mut st = State::default();
        st.off.insert("Hats & Caps".into());
        let changed = after_wear(&mut st, &["Shoes".into(), "Hairstyles".into(), "Gloves".into()], &["Gloves".into(), "Hats & Caps".into()]);
        assert!(changed);
        assert_eq!(st.off.iter().cloned().collect::<Vec<_>>(), vec!["Shoes".to_string()]);
        assert!(!after_wear(&mut st, &[], &["Pants".into()]));
    }

    #[test]
    fn guard_trips_after_the_limit_and_resets_next_minute() {
        let mut g = Guard::default();
        for n in 0..MAX_PER_MINUTE {
            assert!(g.hit(1_000 + u64::from(n)), "{n}");
        }
        assert!(!g.hit(2_000));
        assert!(g.hit(1_000 + WINDOW_MS));
    }

    #[test]
    fn a_look_on_stops_the_watcher_but_not_a_pressed_take_off() {
        let stay = State { stay: true, ..State::default() };
        let rows = State { off: ["Hats".to_string()].into_iter().collect(), ..State::default() };
        assert_eq!(watch_gate(&stay, false, false), Watch::Run);
        assert_eq!(watch_gate(&stay, false, true), Watch::StayOffLookOn);
        assert_eq!(watch_gate(&rows, false, true), Watch::HoldLookOn);
        assert_eq!(watch_gate(&stay, true, true), Watch::Run, "Take Off Everything was asked for");
    }
}
