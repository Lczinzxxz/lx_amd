//! Pure player-look and config-parsing helpers (`TitleHair`, `LUCIA_BODY`, config `key = value` / flags).

/// Lucia's own body parts (bodypart components of her wardrobe that cs_vicki's has not).
#[rustfmt::skip]
pub const LUCIA_BODY: [u32; 28] = [
    0x0156_dbab, 0x06be_d6f8, 0x07d2_7af3, 0x144e_6ee3, 0x1c2a_333b, 0x1da9_07af, 0x202c_c73f, 0x343c_3d48,
    0x4086_335a, 0x492e_ee75, 0x4940_0ca6, 0x5ba5_864b, 0x5ca5_6403, 0x5f68_91a8, 0x6675_a3a8, 0x998d_7603,
    0x9b09_8d4e, 0xa4ee_28a8, 0xabc6_37da, 0xb669_3d58, 0xc4a5_0ff5, 0xc692_bc3f, 0xcd0b_9b15, 0xdc18_0dce,
    0xdd50_0b66, 0xdde9_3772, 0xf058_5a87, 0xf4bb_0664,
];

/// The ones of them that other people's looks hold too (134 of the cast's and 11 passers-by's, none with her head,
/// torso or legs): they do not make a look hers.
const SHARED_BODY: [u32; 4] = [0x06be_d6f8, 0x6675_a3a8, 0x9b09_8d4e, 0xcd0b_9b15];

/// Whether `pieces` hold a body part that is Lucia's alone.
pub fn lucias_body(pieces: &[(u32, u32)]) -> bool {
    pieces.iter().any(|(c, _)| LUCIA_BODY.contains(c) && !SHARED_BODY.contains(c))
}

/// `studio_ui = on`: the Wardrobe Studio panel and model browser are connected to the studio bridge in the overlay (testkit only).
#[cfg(feature = "testkit")]
pub fn parse_studio_ui(text: &str) -> bool {
    parse_flag(text, "studio_ui")
}

/// The value of `key = value` in the config text (`#` starts a comment), lowercased; the last line wins. The key
/// must match exactly: `model = x` is not `mode`.
pub fn parse_value(text: &str, key: &str) -> Option<String> {
    let mut out = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key) {
            out = Some(v.trim().to_ascii_lowercase());
        }
    }
    out
}

/// `key = on` in the config text (`#` starts a comment); anything else, or no line, is off. The last line wins.
pub fn parse_flag(text: &str, key: &str) -> bool {
    let mut on = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key) {
            on = v.trim().eq_ignore_ascii_case("on");
        }
    }
    on
}

/// How the next log line is handled by a `LogBudget`.
#[cfg(feature = "testkit")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogStep {
    /// Write the line.
    Log,
    /// The budget just ran out: write one "logging stopped" notice instead of the line.
    LimitNotice,
    /// Over budget: write nothing.
    Skip,
}

/// Caps LOG LINES only. The sampler/adapter loops call `next()` before each line and keep pumping whatever it
/// answers: a spent budget must never stop the pump or the routing of a restore (shutdown, fault).
#[cfg(feature = "testkit")]
#[derive(Clone, Debug)]
pub struct LogBudget {
    max: usize,
    used: usize,
    noted: bool,
}

#[cfg(feature = "testkit")]
impl LogBudget {
    pub fn new(max: usize) -> Self {
        Self { max, used: 0, noted: false }
    }

    pub fn next(&mut self) -> LogStep {
        if self.used < self.max {
            self.used += 1;
            LogStep::Log
        } else if !self.noted {
            self.noted = true;
            LogStep::LimitNotice
        } else {
            LogStep::Skip
        }
    }
}

/// A worn hair piece (hairstyle, beard, ...): its category, item and variant.
pub type HairPiece = (u32, u32, u32);

/// The hair in the title's own outfits for a lead who plays as another character. Those outfits are made on the lead, so
/// their hair is the lead's and normally left out; hair that changes while the clothes do not was chosen at a barber or
/// mirror and goes onto the character (owner 12-23: every change made in the title works with any model). Clothes other
/// than those the title had on the lead when the look was picked are an outfit change (a mission, the wardrobe, a shop)
/// and go onto the character too; the title putting the same clothes on again is none.
#[derive(Clone, Debug, Default)]
pub struct TitleHair {
    /// The hair before the first choice: back to it (a barber left without buying), the choice is off.
    base: Vec<HairPiece>,
    last: Vec<HairPiece>,
    clothes: Option<Vec<u32>>,
    headwear: Vec<u32>,
    /// The title's clothes and headwear when the look was picked.
    picked_over: Option<(Vec<u32>, Vec<u32>)>,
    /// The story outfit the title named when the look was picked this session.
    picked_story: Option<u32>,
    /// The title names a story outfit the look was not picked over.
    story_on: bool,
    /// What was chosen, by category; None: shaved off.
    pub chosen: Vec<(u32, Option<(u32, u32)>)>,
}

impl TitleHair {
    pub const fn new() -> Self {
        TitleHair { base: Vec::new(), last: Vec::new(), clothes: None, headwear: Vec::new(), picked_over: None, picked_story: None, story_on: false, chosen: Vec::new() }
    }

    /// Before `see`: the story outfit the title names `now` (0: none), and the one the kept look was worn over. A new
    /// game or a mission dresses the lead in its own outfit first, with nothing seen before it to tell it from.
    pub fn story(&mut self, now: u32, kept: u32) {
        self.story_on = now != 0 && now != self.picked_story.unwrap_or(kept);
    }

    /// One outfit of the title: its hair, its clothes without headwear, and whether it has headwear (which may hide or
    /// tuck hair: no choice).
    pub fn see(&mut self, hair: Vec<HairPiece>, mut clothes: Vec<u32>, mut headwear: Vec<u32>) {
        clothes.sort_unstable();
        headwear.sort_unstable();
        let of = |v: &[HairPiece], cat: u32| v.iter().find(|p| p.0 == cat).map(|p| (p.1, p.2));
        if self.clothes.is_none() {
            self.base = hair.clone();
        } else if self.clothes.as_ref() == Some(&clothes) {
            let mut cats: Vec<u32> = self.last.iter().chain(&hair).map(|p| p.0).collect();
            cats.sort_unstable();
            cats.dedup();
            for cat in cats {
                let (old, new) = (of(&self.last, cat), of(&hair, cat));
                let tucked = |p: Option<(u32, u32)>| p.is_some_and(|p| cac_core::styles::is_headwear_hair_var(p.1));
                let same_item = old.map(|p| p.0) == new.map(|p| p.0);
                if old == new || (same_item && (tucked(old) || tucked(new))) || (new.is_none() && !headwear.is_empty()) {
                    continue;
                }
                self.chosen.retain(|c| c.0 != cat);
                if new != of(&self.base, cat) {
                    self.chosen.push((cat, new));
                }
            }
        }
        self.last = hair;
        if !self.story_on {
            self.picked_over.get_or_insert_with(|| (clothes.clone(), headwear.clone()));
        }
        self.clothes = Some(clothes);
        self.headwear = headwear;
    }

    /// A look was picked in the menu: what the title has on the lead now is no change to it.
    pub fn picked(&mut self, story: u32) {
        self.picked_story = Some(story);
        self.story_on = false;
        self.picked_over = self.clothes.clone().map(|c| (c, self.headwear.clone()));
    }

    /// What the outfit seen last changes on the look picked.
    pub fn change(&self) -> TitleChange {
        if self.story_on {
            return TitleChange::Outfit;
        }
        let (Some((clothes, headwear)), Some(now)) = (&self.picked_over, &self.clothes) else { return TitleChange::Nothing };
        if clothes != now {
            TitleChange::Outfit
        } else if *headwear != self.headwear {
            TitleChange::Headwear
        } else if !self.chosen.is_empty() {
            TitleChange::Hair
        } else {
            TitleChange::Nothing
        }
    }

    /// Another character, or hair picked in the menu: what was chosen before no longer counts.
    pub fn forget(&mut self) {
        self.chosen.clear();
        self.base = self.last.clone();
    }
}

/// What an outfit of the title's changes on the look picked for a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleChange {
    /// The look picked stays as it is.
    Nothing,
    /// The clothes picked stay, with the hair chosen in the title.
    Hair,
    /// The clothes picked stay, with the title's hats and masks.
    Headwear,
    /// The title's clothes go on.
    Outfit,
}

/// The clothes a character wears after `change`: `worn` are the picked look's, `native` the title's, both without the
/// body, head and hair.
pub fn clothes_after(change: TitleChange, worn: &[(u32, u32)], native: &[(u32, u32)], is_headwear: impl Fn(u32) -> bool) -> Vec<(u32, u32)> {
    match change {
        TitleChange::Outfit => native.to_vec(),
        TitleChange::Headwear => worn.iter().filter(|p| !is_headwear(p.0)).chain(native.iter().filter(|p| is_headwear(p.0))).copied().collect(),
        TitleChange::Nothing | TitleChange::Hair => worn.to_vec(),
    }
}

/// Whether an outfit made on lead `index` (0 Lucia: fr1, 1 Jason: mr1) is made for the body `code` (1 male, 2 female).
pub fn made_for_body(index: usize, code: u8) -> bool {
    matches!((index, code), (0, 2) | (1, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAIR: u32 = 0x864B_03AE;
    const BEARD: u32 = 0x7C36_89DC;

    #[test]
    fn parts_others_have_too_do_not_make_a_look_lucias() {
        let base = 0x44e2_1c90;
        assert!(lucias_body(&[(0x144e_6ee3, base), (0x06be_d6f8, base)]), "her head");
        assert!(lucias_body(&[(0x492e_ee75, base)]), "her torso alone");
        assert!(!lucias_body(&[(0x06be_d6f8, base), (0x6675_a3a8, base), (0x1234_5678, base)]), "Andrea's look");
    }

    #[test]
    fn a_barber_or_mirror_changes_the_hair_of_any_character() {
        let mut t = TitleHair::default();
        t.see(vec![(HAIR, 1, 9)], vec![5, 6], vec![]);
        assert!(t.chosen.is_empty(), "the lead's own hair is no choice");
        t.see(vec![(HAIR, 2, 9)], vec![6, 5], vec![]);
        assert_eq!(t.chosen, [(HAIR, Some((2, 9)))]);
        t.see(vec![(HAIR, 2, 9), (BEARD, 3, 9)], vec![5, 6], vec![]);
        assert_eq!(t.chosen, [(HAIR, Some((2, 9))), (BEARD, Some((3, 9)))]);
        // a colour at the mirror
        t.see(vec![(HAIR, 2, 8), (BEARD, 3, 9)], vec![5, 6], vec![]);
        assert!(t.chosen.contains(&(HAIR, Some((2, 8)))));
        // left without buying: back to before
        t.see(vec![(HAIR, 1, 9)], vec![5, 6], vec![]);
        assert!(t.chosen.is_empty(), "{:?}", t.chosen);
    }

    /// Issue #6: a new game's first outfit was taken for the clothes the look was picked over.
    #[test]
    fn a_story_outfit_goes_on_as_the_first_outfit_of_a_session() {
        let (jail, own) = (vec![70, 71], vec![5, 6]);
        let mut t = TitleHair::default();
        t.story(9, 0);
        t.see(vec![], jail.clone(), vec![]);
        assert_eq!(t.change(), TitleChange::Outfit);
        // the story lets go: the picked look is back, and stays the measure for a shop
        t.story(0, 0);
        t.see(vec![], own.clone(), vec![]);
        assert_eq!(t.change(), TitleChange::Nothing);
        t.see(vec![], vec![8], vec![]);
        assert_eq!(t.change(), TitleChange::Outfit);
        // a look picked over the story outfit stays on it, also after a load
        let mut t = TitleHair::default();
        t.story(9, 0);
        t.see(vec![], jail.clone(), vec![]);
        t.picked(9);
        t.story(9, 0);
        t.see(vec![], jail.clone(), vec![]);
        assert_eq!(t.change(), TitleChange::Nothing);
        let mut t = TitleHair::default();
        t.story(9, 9);
        t.see(vec![], jail, vec![]);
        assert_eq!(t.change(), TitleChange::Nothing);
    }

    #[test]
    fn an_outfit_a_hat_or_a_mask_is_no_hair_choice() {
        let mut t = TitleHair::default();
        t.see(vec![(HAIR, 1, 9)], vec![5, 6], vec![]);
        t.see(vec![(HAIR, 2, 9)], vec![7], vec![]);
        t.see(vec![(HAIR, 2, cac_core::styles::HAT_HAIR_VAR)], vec![7], vec![HAT]);
        t.see(vec![], vec![7], vec![HAT]);
        assert!(t.chosen.is_empty(), "{:?}", t.chosen);
    }

    #[test]
    fn shaving_is_kept_until_something_else_is_picked() {
        let mut t = TitleHair::default();
        t.see(vec![(HAIR, 1, 9), (BEARD, 3, 9)], vec![5], vec![]);
        t.see(vec![(HAIR, 1, 9)], vec![5], vec![]);
        assert_eq!(t.chosen, [(BEARD, None)]);
        t.forget();
        t.see(vec![(HAIR, 1, 9)], vec![5], vec![]);
        assert!(t.chosen.is_empty());
    }

    const HAT: u32 = 90;

    #[test]
    fn a_mission_outfit_goes_on_any_character_and_the_picked_look_comes_back_after_it() {
        let mut t = TitleHair::default();
        assert_eq!(t.change(), TitleChange::Nothing);
        t.see(vec![(HAIR, 1, 9)], vec![5, 6], vec![]);
        t.picked(0);
        // the title puts the same clothes on again
        t.see(vec![(HAIR, 1, 9)], vec![6, 5], vec![]);
        assert_eq!(t.change(), TitleChange::Nothing);
        t.see(vec![(HAIR, 1, 9)], vec![7, 8], vec![HAT]);
        assert_eq!(t.change(), TitleChange::Outfit);
        t.see(vec![(HAIR, 1, 9)], vec![7, 8], vec![HAT]);
        assert_eq!(t.change(), TitleChange::Outfit, "put on again during the mission");
        t.see(vec![(HAIR, 1, 9)], vec![5, 6], vec![]);
        assert_eq!(t.change(), TitleChange::Nothing);
    }

    #[test]
    fn a_look_picked_during_a_mission_stays_over_its_outfit() {
        let mut t = TitleHair::default();
        t.see(vec![], vec![5], vec![]);
        t.see(vec![], vec![7], vec![]);
        t.picked(0);
        t.see(vec![], vec![7], vec![]);
        assert_eq!(t.change(), TitleChange::Nothing);
    }

    #[test]
    fn the_saves_own_outfit_at_a_load_is_no_change() {
        let mut t = TitleHair::default();
        t.picked(0);
        t.see(vec![], vec![5], vec![HAT]);
        assert_eq!(t.change(), TitleChange::Nothing);
    }

    #[test]
    fn a_hat_or_a_haircut_changes_only_that() {
        let hat = |i| i == HAT || i == 91;
        let mut t = TitleHair::default();
        t.see(vec![(HAIR, 1, 9)], vec![5, 6], vec![]);
        t.see(vec![(HAIR, 2, 9)], vec![5, 6], vec![]);
        assert_eq!(t.change(), TitleChange::Hair);
        t.see(vec![(HAIR, 2, 9)], vec![5, 6], vec![HAT]);
        assert_eq!(t.change(), TitleChange::Headwear);
        let (worn, native) = ([(20, 0), (91, 0)], [(5, 0), (6, 0), (HAT, 3)]);
        assert_eq!(clothes_after(TitleChange::Headwear, &worn, &native, hat), [(20, 0), (HAT, 3)]);
        assert_eq!(clothes_after(TitleChange::Hair, &worn, &native, hat), worn);
        assert_eq!(clothes_after(TitleChange::Outfit, &worn, &native, hat), native);
    }

    #[test]
    fn an_outfit_goes_only_on_a_body_it_is_made_for() {
        assert!(made_for_body(0, 2) && made_for_body(1, 1));
        assert!(!made_for_body(0, 1) && !made_for_body(1, 2) && !made_for_body(0, 0) && !made_for_body(1, 0));
    }
}
