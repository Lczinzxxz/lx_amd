//! Worn indicators (owner 12-11): a keep shows WORN on the card and WEARING on the character at once; a refusal
//! reverts it with a note; undo clears it; Wear turns the top pill to Worn.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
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
    fn cap(&mut self) -> usize {
        self.tab(cac_ui::app::Tab::Headwear);
        self.chip("Hats & Caps");
        (0..self.app.result_count()).find(|&i| self.app.card_items(i).is_some_and(|v| v.contains(&1))).expect("cap card")
    }
    fn click_card(&mut self, i: usize) {
        self.mouse = self.app.card_pos(i);
        self.idle(50);
        self.click();
        self.idle(600);
    }
    fn key(&mut self, k: cac_ui::app::Key) {
        self.mouse = None;
        let i = Input { dt_ms: 16, pad: true, keys: vec![k], ..Input::default() };
        self.app.frame(&i, &mut self.cv);
        self.idle(50);
    }
}

#[test]
fn keep_shows_worn_at_once_and_stays_when_the_host_confirms() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![5]));
    let c = r.cap();
    assert!(!r.app.card_worn(c));
    r.click_card(c);
    assert!(r.app.card_worn(c), "optimistic WORN before the host confirms");
    assert!(r.app.character_wear_label().is_some_and(|t| t.starts_with("WEARING")), "{:?}", r.app.character_wear_label());
    r.app.set_host_worn(Some(vec![1, 5]));
    r.idle(200);
    assert!(r.app.card_worn(c));
    assert!(r.app.card_wear_note(c).is_none());
}

#[test]
fn refusal_reverts_the_card_with_a_note() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![5]));
    let c = r.cap();
    r.click_card(c);
    assert!(r.app.card_worn(c));
    r.app.report_wear_refused(1);
    r.idle(50);
    assert!(!r.app.card_worn(c));
    assert_eq!(r.app.card_wear_note(c), Some("Couldn't wear this"));
    assert_eq!(r.app.character_wear_label(), None);
    r.idle(4500);
    assert_eq!(r.app.card_wear_note(c), None, "the note goes");
}

#[test]
fn an_unconfirmed_keep_times_out_as_a_refusal() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![5]));
    let c = r.cap();
    r.click_card(c);
    r.idle(13000);
    assert!(!r.app.card_worn(c));
    assert_eq!(r.app.card_wear_note(c), Some("Couldn't wear this"));
}

#[test]
fn undo_removes_the_badge_and_the_label() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![5]));
    let c = r.cap();
    r.click_card(c);
    assert!(r.app.card_worn(c));
    r.key(cac_ui::app::Key::Undo);
    assert!(!r.app.card_worn(c), "undo");
    assert_eq!(r.app.character_wear_label(), None);
}

#[test]
fn label_reads_wearing_with_the_name_then_plain() {
    let mut r = Rig::new(&[5]);
    let c = r.cap();
    r.click_card(c);
    let t = r.app.character_wear_label().expect("label");
    assert!(t.starts_with("WEARING "), "{t}");
    r.idle(2600);
    assert_eq!(r.app.character_wear_label().as_deref(), Some("WEARING"));
}

#[test]
fn pad_accept_keeps_too() {
    let mut r = Rig::new(&[5]);
    r.app.set_host_worn(Some(vec![5]));
    let c = r.cap();
    r.mouse = None;
    for _ in 0..40 {
        if r.app.focus_index() == c {
            break;
        }
        r.key(cac_ui::app::Key::Right);
    }
    assert_eq!(r.app.focus_index(), c);
    r.idle(700);
    r.key(cac_ui::app::Key::Accept);
    assert!(r.app.card_worn(c));
}

#[test]
fn wear_turns_the_pill_to_worn_until_the_next_change() {
    let mut r = Rig::new(&[5]);
    let c = r.cap();
    r.click_card(c);
    assert_eq!(r.app.look_chip().0, "Changed");
    r.key(cac_ui::app::Key::Wear);
    r.key(cac_ui::app::Key::Accept);
    assert!(r.app.take_wear());
    assert_eq!(r.app.look_chip().0, "Worn");
    r.key(cac_ui::app::Key::Undo);
    assert_ne!(r.app.look_chip().0, "Worn");
}
