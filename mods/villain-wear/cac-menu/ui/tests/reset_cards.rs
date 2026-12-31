//! The None / Default cards (owner 12-11, r18g: "Clicking 'default' or 'none' doesn't seem to actually apply those
//! options"): a click on the card changes the look, queues one change for the host's copy, and Undo brings it back.

use std::sync::Arc;

use cac_core::wardrobe_reset::Card;
use cac_core::{Catalog, Gender, Piece};
use cac_ui::app::{App, Input};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "00000001\tU\tHats & Caps\tCap\n00000002\tU\tHats & Caps\tBeanie\n00000003\tF\tHairstyles\tBob\n\
00000004\tF\tHairstyles\tPixie\n00000005\tU\tShoes\tBoot\n00000006\tU\tHats & Caps\tFedora\n";

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

impl Rig {
    fn new(start: &[u32]) -> Rig {
        let c = Catalog::from_tsv(CATALOG).unwrap();
        let mut b = MockBackend::new(Arc::new(c), start, Gender::Female);
        b.game_mut().slow = false;
        let app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
        let mut r = Rig { app, cv: Canvas::new(1920, 1080), mouse: None };
        r.idle(100);
        r
    }
    fn idle(&mut self, ms: u32) {
        let mut left = ms;
        while left > 0 {
            let dt = left.min(16);
            let i = Input { mouse: self.mouse, dt_ms: dt, ..Input::default() };
            self.app.frame(&i, &mut self.cv);
            left -= dt;
        }
    }
    fn click(&mut self) {
        let i = Input { mouse: self.mouse, dt_ms: 16, click: true, ..Input::default() };
        self.app.frame(&i, &mut self.cv);
        self.idle(100);
    }
    fn tab(&mut self, t: cac_ui::app::Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.idle(50);
        self.click();
    }
    fn chip(&mut self, name: &str) {
        self.mouse = Some(self.app.chip_pos(name).unwrap_or_else(|| panic!("no chip {name}")));
        self.idle(50);
        self.click();
    }
    fn card(&mut self, card: cac_core::wardrobe_reset::Card) {
        let i = (0..self.app.result_count())
            .find(|&i| self.app.card_items(i).and_then(|v| cac_core::wardrobe_reset::decode(v[0])).is_some_and(|(_, c)| c == card))
            .unwrap_or_else(|| panic!("no card {card:?}"));
        self.mouse = self.app.card_pos(i);
        self.idle(50);
        self.click();
    }
    fn worn(&self) -> Vec<u32> {
        self.app.status_view().committed.outfit.pieces().iter().map(|p| p.item).collect()
    }
}

#[test]
fn none_card_takes_the_kind_off_and_queues_one_host_change() {
    let mut r = Rig::new(&[1, 5]);
    r.tab(cac_ui::app::Tab::Headwear);
    r.chip("Hats & Caps");
    r.card(Card::None);
    assert!(!r.worn().contains(&1) && r.worn().contains(&5), "the cap is off, the boots stay: {:?}", r.worn());
    assert_eq!(r.app.take_kind_changes(), vec![(vec![1], vec![])]);
}

#[test]
fn default_card_puts_the_start_piece_back() {
    let mut r = Rig::new(&[1, 5]);
    r.tab(cac_ui::app::Tab::Headwear);
    r.chip("Hats & Caps");
    r.app.set_default_outfit(Some(vec![Piece::new(2), Piece::new(5)]));
    r.card(Card::Default);
    assert!(r.worn().contains(&2) && r.worn().contains(&5) && !r.worn().contains(&1), "{:?}", r.worn());
    assert_eq!(r.app.take_kind_changes(), vec![(vec![1], vec![(2, cac_core::DEFAULT_PACK)])]);
}

// r18g live: the cards read the menu's own look, but on the preview copy the worn pieces are the takeover's base
// (`set_host_worn`), which holds pieces the menu's look never had. None found nothing to take off ("already").
#[test]
fn none_card_takes_off_what_the_host_copy_wears_not_only_the_menus_look() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![1, 5]));
    r.tab(cac_ui::app::Tab::Headwear);
    r.chip("Hats & Caps");
    r.card(Card::None);
    assert_eq!(r.app.take_kind_changes(), vec![(vec![1], vec![])], "the host's cap comes off its copy");
    // the host publishes its new base: the cap is no longer shown as kept
    r.app.set_host_worn(Some(vec![5]));
    r.card(Card::None);
    assert!(r.app.take_kind_changes().is_empty(), "nothing left to take off");
}

#[test]
fn default_card_puts_the_default_outfits_piece_on_the_host_copy() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![1, 5]));
    r.app.set_default_outfit(Some(vec![Piece::new(2), Piece::new(5)]));
    r.tab(cac_ui::app::Tab::Headwear);
    r.chip("Hats & Caps");
    r.card(Card::Default);
    assert_eq!(r.app.take_kind_changes(), vec![(vec![1], vec![(2, cac_core::DEFAULT_PACK)])]);
}

#[test]
fn none_card_is_one_undo_step_that_brings_the_piece_back() {
    let mut r = Rig::new(&[1, 5]);
    r.app.set_host_worn(Some(vec![1, 5]));
    r.tab(cac_ui::app::Tab::Headwear);
    r.chip("Hats & Caps");
    r.card(Card::None);
    assert!(!r.worn().contains(&1));
    r.app.take_kind_changes();
    r.mouse = None;
    let i = Input { dt_ms: 16, pad: true, keys: vec![cac_ui::app::Key::Undo], ..Input::default() };
    r.app.frame(&i, &mut r.cv);
    r.idle(100);
    assert!(r.worn().contains(&1), "undo: {:?}", r.worn());
    assert!(!r.app.take_look_actions().is_empty(), "the host hears the undo");
}

// owner 12-13: "all worn items show as removable cards in the proper tabs": a worn piece no catalog lists (a story or
// Protagonist Swap look's) is a chip on Clothing under its id and comes off; a body part is never offered.
#[test]
fn a_worn_piece_no_catalog_lists_is_a_removable_chip_but_a_body_part_is_not() {
    let unknown = 0x9d40_f390;
    let body = 0x322b_75c7;
    assert!(cac_core::people::is_head_or_body(body));
    let mut r = Rig::new(&[5]);
    let lucia = cac_core::outfits::LUCIA_BODY[0];
    // owner 12-13: only pieces the host names as clothing get a chip (teeth and hair did, and taking one off stripped
    // the look), and only under their own category chip (Pants shows pants)
    let teeth = 0x1111_2222;
    let top = 0x3333_4444;
    r.app.set_worn_labels(vec![(unknown, "Mandy's shoes".into(), "Shoes".into()), (top, "Mandy's top".into(), "T-Shirts & Tops".into())]);
    r.app.set_host_worn(Some(vec![5, unknown, body, lucia, teeth, top]));
    r.tab(cac_ui::app::Tab::Clothing);
    r.idle(100);
    // one Shoes card is too few for its own chip (MIN_CHIP_CARDS): the shoes are under "Other"
    r.app.set_category(Some("Other".into()));
    r.idle(100);
    assert_eq!(r.app.current_category(), Some("Other"));
    let (shown, more) = r.app.wear_counts();
    assert_eq!(shown + more, 2, "the boot and the named shoes; not the body parts, the unnamed piece or the top");
    let i = (0..shown).find(|&i| r.app.wear_item(i) == Some(unknown)).expect("the unlisted piece has a chip");
    r.mouse = r.app.wear_pos(i);
    r.idle(50);
    r.click();
    assert!(r.app.take_removed().contains(&unknown), "its chip takes it off the host's copy");
}

// owner 12-16: a Random card first on every kind; it wears one of that kind's cards the body can wear.
#[test]
fn random_card_is_first_and_wears_another_piece_of_the_kind() {
    let mut r = Rig::new(&[1, 5]);
    r.tab(cac_ui::app::Tab::Headwear);
    r.chip("Hats & Caps");
    let first = r.app.card_items(0).and_then(|v| cac_core::wardrobe_reset::decode(v[0]));
    assert_eq!(first.map(|(_, c)| c), Some(Card::Random), "Random is the first card");
    r.card(Card::Random);
    r.idle(3000);
    let worn = r.worn();
    assert!(worn.contains(&2) || worn.contains(&6), "a new hat: {worn:?}");
    assert!(worn.contains(&5), "the boots stay: {worn:?}");
}

// owner 12-16: Random look in the top bar, left of Undo: a hairstyle goes on, the hat comes off, one host change.
#[test]
fn random_look_button_changes_hair_and_takes_the_hat_off_in_one_change() {
    let mut r = Rig::new(&[1, 5]);
    let undo = r.app.btn_pos(cac_ui::app::Btn::Undo).expect("Undo");
    let random = r.app.btn_pos(cac_ui::app::Btn::RandomLook).expect("Random look button");
    let character = r.app.btn_pos(cac_ui::app::Btn::RandomCharacter).expect("Random character button");
    assert!(random.0 < character.0 && character.0 < undo.0, "Random look, Random character, then Undo");
    r.mouse = Some(random);
    r.idle(50);
    r.click();
    let changes = r.app.take_kind_changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let (off, on) = &changes[0];
    assert_eq!(off, &vec![1], "the hat comes off");
    assert!(on.iter().any(|(i, _)| *i == 3 || *i == 4), "a hairstyle goes on: {on:?}");
}

#[test]
fn random_look_picks_dresses_layered_jackets_and_distinct_accessories() {
    let rich = "\
00000010\tF\tHairstyles\tBob\n\
00000011\tF\tT-Shirts & Tops\tPlain Crewneck T-Shirt\n\
00000012\tF\tShirts\tWhite Dress Shirt\n\
00000013\tF\tHoodies\tBulky Hoodie\n\
00000014\tF\tJackets & Coats\tBlack Denim Jacket\n\
00000015\tF\tJackets & Coats\tNavy Suit Blazer\n\
00000016\tF\tDresses & Jumpsuits\tRed Mini Dress\n\
00000017\tF\tPants\tTailored Pants\n\
00000018\tF\tShorts\tGym Shorts\n\
00000019\tF\tShoes\tSneakers\n\
00000020\tU\tGlasses\tAviators\n\
00000021\tU\tWatches\tGold Watch\n\
00000022\tU\tNecklaces & Chains\tSilver Chain\n\
00000023\tU\tBracelets\tBead Bracelet\n\
00000024\tU\tBags\tCrossbody Bag\n";

    let mut saw_dress = false;
    let mut saw_dress_jacket = false;
    let mut saw_formal_combo = false;
    let mut saw_casual_jacket = false;
    let mut saw_accessories = false;

    for seed in 0..80u64 {
        let c = Catalog::from_tsv(rich).unwrap();
        let mut b = MockBackend::new(Arc::new(c), &[], Gender::Female);
        b.game_mut().slow = false;
        let mut app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
        app.random_look_with_seed(seed.wrapping_mul(0x517cc1b727220a95) ^ 0x12345678);
        let changes = app.take_kind_changes();
        assert_eq!(changes.len(), 1);
        let on: Vec<u32> = changes[0].1.iter().map(|(i, _)| *i).collect();

        // Never layer a jacket over a bulky hoodie.
        let has_jacket = on.contains(&0x14) || on.contains(&0x15);
        assert!(!(has_jacket && on.contains(&0x13)), "seed {seed}: jacket over bulky hoodie: {on:?}");
        // Dress never pairs with pants or shorts.
        if on.contains(&0x16) {
            saw_dress = true;
            assert!(!on.contains(&0x17) && !on.contains(&0x18), "seed {seed}: dress with bottoms: {on:?}");
            if has_jacket {
                saw_dress_jacket = true;
            }
        }
        // Formal blazer pairs with dress shirt/plain tee + tailored pants (never gym shorts).
        if on.contains(&0x15) && !on.contains(&0x16) {
            saw_formal_combo = true;
            assert!(on.contains(&0x17) && !on.contains(&0x18), "seed {seed}: formal blazer with shorts: {on:?}");
        }
        if on.contains(&0x14) && !on.contains(&0x16) {
            saw_casual_jacket = true;
            assert!(on.contains(&0x11) || on.contains(&0x12), "seed {seed}: casual jacket needs inner shirt: {on:?}");
        }
        let acc_count = on.iter().filter(|&&id| (0x20..=0x24).contains(&id)).count();
        assert!((2..=4).contains(&acc_count), "seed {seed}: expected 2..=4 accessories, got {acc_count} ({on:?})");
        saw_accessories = true;
    }

    assert!(saw_dress, "should roll dresses");
    assert!(saw_dress_jacket, "should sometimes layer jacket over dress");
    assert!(saw_formal_combo, "should roll formal blazer + shirt + pants combos");
    assert!(saw_casual_jacket, "should roll casual jacket + shirt combos");
    assert!(saw_accessories);
}
