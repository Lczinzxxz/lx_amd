//! Regression tests for the 2026-12-13 UI bug hunt: search focus owns the editing keys, a tab switch resets the focus
//! zone, a search that matches nothing in the chosen category keeps the category, a changed search starts at the first
//! card, and the model browser's list returns to its top when a filter changes. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Zone};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "\
1\tU\tShirts\tAlpha Hat\n\
2\tU\tShirts\tBeta Hat\tRed\n\
3\tU\tShirts\tBeta Hat\tBlue\n\
8\tU\tShirts\tGamma Hat\n\
5\tF\tShoes\tBoot\n\
6\tU\tJackets & Coats\tDenim Jacket\n\
7\tU\tHairstyles\tBob\n";

struct Rig {
    app: App,
    cv: Canvas,
}

fn rig() -> Option<Rig> {
    let tx = Text::load_system().ok()?;
    let catalog = Arc::new(Catalog::from_tsv(CATALOG).unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    app.choose_all_chip();
    Some(Rig { app, cv: Canvas::new(960, 540) })
}

impl Rig {
    fn frame(&mut self, f: impl Fn(&mut Input)) {
        let mut i = Input { dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn key(&mut self, k: Key) {
        self.frame(move |i| {
            i.pad = true;
            i.keys.push(k);
        });
    }
    fn type_text(&mut self, s: &str) {
        let s = s.to_string();
        self.frame(move |i| i.typed = s.clone());
    }
    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(|_| {});
        }
    }
}

macro_rules! rig {
    () => {
        match rig() {
            Some(r) => r,
            None => return,
        }
    };
}

#[test]
fn editing_keys_do_nothing_while_the_search_box_is_focused() {
    let mut r = rig!();
    r.idle(6);
    r.key(Key::Search);
    r.type_text("hat");
    r.idle(3);
    let n = r.app.result_count();
    assert!(n > 0);
    for k in [Key::TabNext, Key::TabPrev, Key::Reset, Key::ClearKind, Key::Undo, Key::Redo, Key::Save, Key::Wear, Key::CatNext, Key::Fits] {
        r.key(k);
        r.idle(2);
        assert_eq!(r.app.result_count(), n, "{k:?} acted while typing");
    }
    // Accept leaves the box; Tab then switches the tab (the search is cleared with it)
    r.key(Key::Accept);
    r.key(Key::TabNext);
    r.key(Key::Accept);
    r.idle(3);
    assert_ne!(r.app.result_count(), n);
}

#[test]
fn a_tab_switch_returns_the_focus_to_the_grid() {
    let mut r = rig!();
    r.idle(6);
    r.key(Key::Categories);
    assert_eq!(r.app.zone(), Zone::Chips);
    r.key(Key::TabNext);
    r.key(Key::Accept);
    r.idle(3);
    assert_eq!(r.app.zone(), Zone::Grid);
}

#[test]
fn a_search_with_no_match_in_the_chosen_category_keeps_the_category() {
    let mut r = rig!();
    r.idle(6);
    r.app.set_category(Some("Shirts".into()));
    r.idle(3);
    r.key(Key::Search);
    r.type_text("boot");
    r.idle(3);
    assert_eq!(r.app.result_count(), 1, "the search falls back to every category");
    assert_eq!(r.app.current_category(), Some("Shirts"), "the chosen chip is kept");
    for _ in 0..4 {
        r.key(Key::Backspace);
    }
    r.idle(3);
    assert_eq!(r.app.result_count(), 6, "clearing the search brings the chosen category back (3 cards, its None / Default and Random)");
}

#[test]
fn a_changed_search_starts_at_the_first_card() {
    let mut r = rig!();
    r.idle(6);
    r.key(Key::Right);
    r.key(Key::Right);
    assert!(r.app.focus_index() > 0);
    r.key(Key::Search);
    r.type_text("o");
    r.idle(3);
    assert_eq!(r.app.focus_index(), 0);
}

#[test]
fn the_tab_keys_highlight_a_tab_and_accept_opens_it() {
    let mut r = rig!();
    r.idle(6);
    let start = r.app.tab;
    r.key(Key::TabNext);
    let picked = r.app.rail_pick().expect("Tab highlights a tab");
    assert_ne!(picked, start);
    assert_eq!(r.app.tab, start, "the highlight alone opens nothing");
    r.key(Key::Down);
    let next = r.app.rail_pick().expect("Down moves the highlight");
    assert_ne!(next, picked);
    r.key(Key::Back);
    assert_eq!(r.app.rail_pick(), None, "B drops the highlight");
    assert_eq!(r.app.tab, start);
    r.key(Key::TabNext);
    r.key(Key::Accept);
    assert_eq!(r.app.tab, picked, "A opens the highlighted tab");
    assert_eq!(r.app.rail_pick(), None);
}
