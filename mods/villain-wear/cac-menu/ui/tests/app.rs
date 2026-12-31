//! The interface driven end to end on the mock game: try-on, keep, revert, compare, undo, filters, pad input,
//! resolution and frame-rate independence. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender, Piece, TryOnStatus as S};
use cac_ui::app::{App, Btn, Input, Key, Tab, Zone};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "\
1\tU\tShirts\tAlpha Hat\n\
2\tU\tShirts\tBeta Hat\tRed\n\
3\tU\tShirts\tBeta Hat\tBlue\n\
4\tM\tShirts\tGents Hat\n\
5\tF\tShoes\tBoot\n\
6\tU\tJackets & Coats\tDenim Jacket\n\
7\tU\tHairstyles\tBob\n\
8\tU\tHair Color\tAsh Blonde\n\
9\tU\tTattoos\tRose\n";

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
    dt: u32,
}

fn rig(dt: u32, w: u32, h: u32) -> Option<Rig> {
    rig_with(CATALOG, &[6], dt, w, h)
}

fn rig_with(cat: &str, start: &[u32], dt: u32, w: u32, h: u32) -> Option<Rig> {
    let tx = Text::load_system().ok()?;
    let catalog = Arc::new(Catalog::from_tsv(cat).unwrap());
    let mut backend = MockBackend::new(catalog, start, Gender::Female);
    backend.game_mut().slow = false;
    Some(Rig { app: { let mut a = App::new(Box::new(backend), tx, Gender::Female); a.choose_all_chip(); a }, cv: Canvas::new(w, h), mouse: None, dt })
}

impl Rig {
    fn frames(&mut self, ms: u32, f: impl Fn(&mut Input)) {
        let mut left = ms;
        while left > 0 {
            let dt = self.dt.min(left);
            let mut i = Input { mouse: self.mouse, dt_ms: dt, ..Input::default() };
            f(&mut i);
            self.app.frame(&i, &mut self.cv);
            left -= dt;
        }
    }
    fn idle(&mut self, ms: u32) {
        self.frames(ms, |_| {});
    }
    fn hover(&mut self, idx: usize) {
        if self.mouse.is_none() {
            self.mouse = Some((1.0, 1.0));
        }
        self.idle(self.dt.max(16));
        self.mouse = self.app.card_pos(idx);
        assert!(self.mouse.is_some(), "card {idx} not visible");
    }
    /// One frame carrying an edge-triggered input, then the rest of the 16 ms with none (a click is one event).
    fn once(&mut self, f: impl Fn(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: self.dt, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
        if self.dt < 16 {
            self.idle(16 - self.dt);
        }
    }
    fn click(&mut self) {
        self.once(|i| i.click = true);
    }
    fn key(&mut self, k: Key) {
        self.once(move |i| {
            i.pad = true;
            i.keys.push(k);
        });
    }
    fn status(&self) -> S {
        self.app.status_view().status.clone()
    }
    fn worn_items(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.app.status_view().committed.outfit.pieces().iter().map(|p| p.item).collect();
        v.sort();
        v
    }
    fn actual_items(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.app.status_view().actual.iter().map(|p| p.item).collect();
        v.sort();
        v
    }
}

macro_rules! rig {
    () => {
        match rig(16, 960, 540) {
            Some(r) => r,
            None => return,
        }
    };
}

fn card_named(r: &Rig, name: &str) -> usize {
    (0..r.app.result_count()).find(|&i| r.app.result_name(i) == Some(name)).unwrap_or_else(|| panic!("no card {name}"))
}

#[test]
fn hover_shows_the_piece_and_leaving_restores() {
    let mut r = rig!();
    r.idle(100);
    let before = r.actual_items();
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(600);
    assert_eq!(r.status(), S::Previewing(Piece::new(1)));
    assert!(r.actual_items().contains(&1), "the character shows the trial piece");
    assert!(!r.worn_items().contains(&1), "a trial is not part of the look");
    r.mouse = Some((5.0, 5.0)); // leave
    r.idle(1500);
    assert_eq!(r.status(), S::Idle);
    assert_eq!(r.actual_items(), before, "leaving puts the look back");
}

#[test]
fn click_keeps_and_undo_removes() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(600);
    r.click();
    r.idle(800);
    assert!(r.worn_items().contains(&1));
    let u = r.app.btn_pos(Btn::Undo).unwrap();
    r.mouse = Some(u);
    r.idle(32);
    r.click();
    r.idle(1500);
    assert!(!r.worn_items().contains(&1), "undo takes the piece off the committed look");
    assert!(!r.actual_items().contains(&1), "and off the character");
}

#[test]
fn a_quick_click_waits_for_the_trial_then_keeps_it() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Alpha Hat"));
    r.click(); // before the 120 ms debounce
    r.idle(1500);
    assert!(r.worn_items().contains(&1), "the click was not lost");
}

#[test]
fn escape_discards_the_trial() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(600);
    assert_eq!(r.status(), S::Previewing(Piece::new(1)));
    r.mouse = None;
    r.key(Key::Back);
    r.idle(1500);
    assert_eq!(r.status(), S::Idle);
    assert!(!r.actual_items().contains(&1));
}

#[test]
fn holding_compare_shows_the_look_from_before() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(600);
    r.frames(500, |i| i.compare_held = true);
    assert_eq!(r.status(), S::Peeking);
    assert!(!r.actual_items().contains(&1));
    r.frames(500, |_| {});
    assert_eq!(r.status(), S::Previewing(Piece::new(1)));
    assert!(r.actual_items().contains(&1));
}

#[test]
fn a_piece_for_the_other_body_is_never_sent_to_the_game() {
    let mut r = rig!();
    r.idle(100);
    // turn "Fits my body" off so the male hat is listed (dimmed)
    let toggle = r.app.toggle_pos(0).unwrap();
    r.mouse = Some(toggle);
    r.idle(32);
    r.click();
    r.idle(50);
    r.hover(card_named(&r, "Gents Hat"));
    r.idle(600);
    assert_eq!(r.status(), S::Idle);
    assert!(!r.actual_items().contains(&4));
    assert_eq!(r.app.note_text(), Some("Not compatible with this body"));
}

#[test]
fn search_narrows_the_grid_and_clearing_restores_it() {
    let mut r = rig!();
    r.idle(100);
    let all = r.app.result_count();
    r.frames(16, |i| i.keys.push(Key::Search));
    r.frames(16, |i| i.typed = "beta".into());
    r.idle(50);
    assert_eq!(r.app.result_count(), 1, "two colours of one model are one card");
    for _ in 0..4 {
        r.frames(16, |i| i.keys.push(Key::Backspace));
    }
    assert_eq!(r.app.result_count(), all);
}

#[test]
fn colours_are_variants_of_one_card_and_hovering_one_tries_that_colour() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Beta Hat"));
    r.idle(100);
    assert!(!r.app.geo_has_strip(), "hovering a card does not open its variations");
    r.click();
    r.idle(100);
    assert!(r.app.geo_has_strip(), "a click opens them under the card's row");
    let sw = r.app.swatch_pos(1).expect("second colour");
    r.mouse = Some(sw);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece::new(3)));
}

#[test]
fn controller_navigation_moves_focus_and_a_keeps() {
    let mut r = rig!();
    r.idle(100);
    r.key(Key::Right);
    r.key(Key::Right);
    assert_eq!(r.app.focus_index(), 2);
    r.idle(700);
    assert!(matches!(r.status(), S::Previewing(_)), "focus alone tries a piece on");
    r.key(Key::Accept);
    r.idle(800);
    assert_eq!(r.worn_items().len(), 5, "base pieces, the jacket and the kept piece");
}

#[test]
fn switching_area_ends_the_trial_and_locked_screens_send_nothing() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(600);
    let body = r.app.tab_pos(Tab::Body);
    r.mouse = Some(body);
    r.idle(32);
    r.click();
    r.idle(1500);
    assert_eq!(r.status(), S::Idle);
    assert!(!r.actual_items().contains(&1));
    r.mouse = Some((900.0, 400.0));
    r.idle(500);
    assert_eq!(r.status(), S::Idle);
}

#[test]
fn saving_is_refused_while_a_trial_is_on_the_character() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(600);
    let b = r.app.btn_pos(Btn::Save).unwrap();
    r.mouse = Some(b);
    r.idle(32);
    r.click();
    assert!(r.app.note_text().is_some_and(|n| n.starts_with("Not yet")), "{:?}", r.app.note_text());
    assert!(r.app.saved.is_empty());
}

#[test]
fn saving_a_verified_look_adds_it_to_looks() {
    let mut r = rig!();
    r.idle(200);
    let b = r.app.btn_pos(Btn::Save).unwrap();
    r.mouse = Some(b);
    r.idle(32);
    r.click();
    assert_eq!(r.app.saved.len(), 1);
}

#[test]
fn the_wear_strip_takes_a_piece_off_and_undo_puts_it_back() {
    let mut r = rig!();
    r.idle(100);
    let p = r.app.wear_pos(0).expect("the jacket is listed as worn");
    r.mouse = Some(p);
    r.idle(32);
    r.click();
    r.idle(1500);
    assert!(!r.worn_items().contains(&6));
    r.app.undo_via_key_for_test();
    r.idle(1500);
    assert!(r.worn_items().contains(&6));
}

#[test]
fn only_the_visible_cards_are_laid_out() {
    // the real catalog has thousands of pieces
    let Some(tx) = Text::load_system().ok() else { return };
    let base = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let Ok(text) = std::fs::read_to_string(format!("{base}/catalog-kerosene.tsv")) else { return };
    let catalog = Arc::new(Catalog::from_tsv(&text).unwrap());
    let backend = MockBackend::new(catalog, &[], Gender::Female);
    let mut app = { let mut a = App::new(Box::new(backend), tx, Gender::Female); a.choose_all_chip(); a };
    let mut cv = Canvas::new(960, 540);
    for _ in 0..3 {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, &mut cv);
    }
    assert!(app.result_count() > 300, "{}", app.result_count());
    assert!(app.visible_card_count() < 40, "{}", app.visible_card_count());
}

#[test]
fn state_does_not_depend_on_frame_rate_or_resolution() {
    let (Some(mut a), Some(mut b)) = (rig(8, 960, 540), rig(33, 1920, 1080)) else { return };
    for r in [&mut a, &mut b] {
        r.idle(100);
        r.hover(card_named(r, "Alpha Hat"));
        r.idle(900);
        r.click();
        r.idle(900);
    }
    assert_eq!(a.status(), b.status());
    assert_eq!(a.worn_items(), b.worn_items());
    assert_eq!(a.actual_items(), b.actual_items());
}

#[test]
fn every_screen_draws_at_odd_sizes() {
    for (w, h) in [(1280, 720), (1920, 1080), (3440, 1440), (800, 600)] {
        let Some(mut r) = rig(16, w, h) else { return };
        r.idle(32);
        for t in [Tab::Clothing, Tab::Hair, Tab::Headwear, Tab::Accessories, Tab::Tattoos, Tab::Looks, Tab::Body, Tab::Face, Tab::Character] {
            let p = r.app.tab_pos(t);
            r.mouse = Some(p);
            r.idle(32);
            r.click();
            r.idle(48);
        }
    }
}

#[test]
fn many_worn_pieces_stay_removable() {
    let mut cat = String::new();
    for i in 1..=9u32 {
        cat.push_str(&format!("{i:x}\tU\tShirts\tTop Number {i} With A Long Name\n"));
    }
    let Some(mut r) = rig_with(&cat, &[1, 2, 3, 4, 5, 6, 7, 8, 9], 16, 1920, 1080) else { return };
    r.idle(200);
    let (shown, more) = r.app.wear_counts();
    assert_eq!(shown + more, 9, "every worn piece is either removable or counted in +N more");
    assert!(shown >= 2);
}

#[test]
fn a_model_with_many_colours_keeps_its_swatches_inside_the_panel() {
    let mut cat = String::new();
    for i in 1..=15u32 {
        cat.push_str(&format!("{i:x}\tU\tShirts\tRainbow Tee\tColour {i}\n"));
    }
    let Some(mut r) = rig_with(&cat, &[], 16, 1920, 1080) else { return };
    r.idle(100);
    r.hover(0);
    r.idle(100);
    r.click();
    r.idle(100);
    let (shown, all) = r.app.strip_counts();
    // the inline strip lays out every variation (rows as needed), inside the panel
    assert_eq!((shown, all), (15, 15));
    assert!(r.app.strip_inside_panel());
}

#[test]
fn the_strip_stays_open_until_closed_and_closing_keeps_the_trial() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Beta Hat"));
    r.click();
    r.idle(100);
    assert!(r.app.geo_has_strip());
    // the pointer wanders over another card and off the panel: the strip stays
    r.mouse = r.app.card_pos(card_named(&r, "Alpha Hat"));
    r.idle(300);
    r.mouse = Some((5.0, 5.0));
    r.idle(600);
    assert!(r.app.geo_has_strip(), "only a close, a switch or another card's click closes it");
    // try a variation on, then close with a right click: the strip goes, the trial stays
    r.mouse = r.app.swatch_pos(1);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece::new(3)));
    r.once(|i| i.right_click = true);
    r.idle(700);
    assert!(!r.app.geo_has_strip());
    assert_eq!(r.status(), S::Previewing(Piece::new(3)), "closing the strip is not reverting");
}

#[test]
fn a_shortcut_key_does_not_start_a_trial() {
    let mut r = rig!();
    r.idle(100);
    r.frames(16, |i| i.keys.push(Key::Undo));
    r.idle(700);
    assert_eq!(r.status(), S::Idle, "Undo is not navigation: it must not focus a card");
}

#[test]
fn typing_in_search_never_triggers_compare() {
    let mut r = rig!();
    r.idle(100);
    r.frames(16, |i| i.keys.push(Key::Search));
    r.frames(200, |i| i.compare_held = true);
    assert_ne!(r.status(), S::Peeking);
}

#[test]
fn the_controller_reaches_filters_and_worn_pieces() {
    let mut r = rig!();
    r.idle(100);
    assert!(r.app.fits_body_on());
    r.key(Key::Up); // grid top row -> worn pieces
    assert_eq!(r.app.zone(), cac_ui::app::Zone::Wear);
    r.key(Key::Up); // -> filters
    assert_eq!(r.app.zone(), cac_ui::app::Zone::Toggles);
    r.key(Key::Accept);
    assert!(!r.app.fits_body_on(), "A flips the focused filter");
    r.key(Key::Down); // -> worn pieces
    r.key(Key::Accept); // take the jacket off
    r.idle(1500);
    assert!(!r.worn_items().contains(&6));
}

#[test]
fn looks_can_be_chosen_and_deleted_from_the_keyboard_with_a_confirm() {
    let mut r = rig!();
    r.idle(200);
    for _ in 0..2 {
        // Save new directly on the Looks tab creates a new slot each time (up to 16 per character)
        let n = r.app.tab_pos(Tab::Looks);
        r.mouse = Some(n);
        r.idle(32);
        r.click();
        r.idle(32);
        let new = r.app.look_btn_pos(cac_ui::app::LookAct::New).unwrap();
        r.mouse = Some(new);
        r.idle(32);
        r.click();
        r.idle(32);
    }
    assert_eq!(r.app.saved.len(), 2, "{:?}", r.app.saved.iter().map(|s| &s.0).collect::<Vec<_>>());
    let n = r.app.tab_pos(Tab::Looks);
    r.mouse = Some(n);
    r.idle(32);
    r.click();
    r.mouse = None;
    r.idle(32);
    r.key(Key::Down);
    assert_eq!(r.app.look_selected(), 1);
    let d = r.app.look_btn_pos(cac_ui::app::LookAct::Delete).unwrap();
    r.mouse = Some(d);
    r.idle(32);
    r.click();
    assert_eq!(r.app.saved.len(), 2, "the first press only asks");
    r.click();
    assert_eq!(r.app.saved.len(), 1);
}

#[test]
fn an_empty_search_offers_a_way_out() {
    let mut r = rig!();
    r.idle(100);
    r.frames(16, |i| i.keys.push(Key::Search));
    r.frames(16, |i| i.typed = "zzzz".into());
    r.idle(60);
    assert_eq!(r.app.result_count(), 0);
    let b = r.app.empty_btn_pos().expect("a clear button");
    r.mouse = Some(b);
    r.idle(32);
    r.click();
    r.idle(60);
    assert!(r.app.result_count() > 0);
}

#[test]
fn clicking_a_worn_card_takes_it_off() {
    let mut r = rig!();
    r.idle(100);
    r.hover(card_named(&r, "Denim Jacket"));
    r.idle(400);
    r.click();
    r.idle(1500);
    assert!(!r.worn_items().contains(&6));
}

#[test]
fn the_cached_base_layer_draws_the_same_frame_as_a_fresh_one() {
    // the base layer (backdrop, panel, rail and their shadows) is drawn once per size, scale, mode and layout, then
    // copied in: a frame from the copy must match one drawn after the cache was rebuilt, in both modes
    let Some(mut r) = rig(16, 1280, 720) else { return };
    r.idle(200);
    r.hover(card_named(&r, "Alpha Hat"));
    r.idle(100);
    for overlay in [false, true] {
        r.app.overlay = overlay;
        let still = Input { mouse: r.mouse, dt_ms: 0, ..Input::default() };
        r.app.frame(&still, &mut r.cv); // drawn for this mode: the cache is rebuilt
        r.app.frame(&still, &mut r.cv); // copied from the cache
        let cached = r.cv.px.clone();
        r.app.overlay = !overlay;
        r.app.frame(&still, &mut r.cv); // the other mode invalidates the cache
        r.app.overlay = overlay;
        r.app.frame(&still, &mut r.cv); // rebuilt
        assert!(cached == r.cv.px, "overlay {overlay}: cached and rebuilt frames differ");
        // a different canvas size is never served the old layer: at the new size (once its layout settled), a frame
        // drawn right after a rebuild matches the next one, copied from the cache
        let mut small = Canvas::new(960, 540);
        r.app.frame(&still, &mut small); // the first frame at a new size settles the layout
        r.app.overlay = !overlay;
        r.app.frame(&still, &mut small);
        r.app.overlay = overlay;
        r.app.frame(&still, &mut small); // rebuilt at 960x540
        let rebuilt = small.px.clone();
        r.app.frame(&still, &mut small); // copied
        assert!(rebuilt == small.px, "overlay {overlay}: resized frames differ");
        r.app.frame(&still, &mut r.cv);
        r.app.frame(&still, &mut r.cv);
        assert!(cached == r.cv.px, "overlay {overlay}: frame after resizing back differs");
    }
}

#[test]
fn the_rail_keeps_icons_only_when_the_stage_would_be_narrow() {
    // 1024x768 at ui_scale 1.5 (the narrowest stage) and 1280x720 at 1.6 get the compact rail; 1920x1080 at 1.0 not
    for (w, h, s, compact) in [(1024, 768, 1.5, true), (1280, 720, 1.6, true), (1920, 1080, 1.0, false), (1280, 720, 1.0, false)] {
        let Some(mut r) = rig(16, w, h) else { return };
        r.app.ui_scale = s;
        r.idle(50);
        assert_eq!(r.app.rail_compact(), compact, "{w}x{h} s{s}");
        let g = r.app.geo();
        assert!((g.centre.x - g.rail.right()).abs() < 0.01 && (g.centre.right() - g.panel.x).abs() < 0.01, "stage between rail and panel");
        if compact {
            assert!(g.centre.w >= 450.0, "{w}x{h} s{s}: stage {}", g.centre.w);
        }
        // every tab still switches the screen from the rail
        r.mouse = Some(r.app.tab_pos(Tab::Looks));
        r.idle(32);
        r.click();
        r.idle(32);
        assert_eq!(r.app.tab, Tab::Looks, "{w}x{h} s{s}");
    }
}

/// Seven cards with two colours each (Red, Blue): rows of three, so cards 3..5 sit in the row under card 0.
fn two_colour_cards() -> String {
    let mut s = String::new();
    for (k, n) in ["Tee A", "Tee B", "Tee C", "Tee D", "Tee E", "Tee F", "Tee G"].iter().enumerate() {
        s.push_str(&format!("{:x}\tU\tShirts\t{n}\tRed\n{:x}\tU\tShirts\t{n}\tBlue\n", 0x100 + 2 * k, 0x101 + 2 * k));
    }
    s
}

#[test]
fn a_click_opens_the_variations_under_the_row_and_the_card_stays_put() {
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1920, 1080) else { return };
    r.idle(100);
    // the first card of the second row (3 or 4 columns: the panel grows on a wide stage, owner 12-11)
    let cols = r.app.geo().cols;
    let (c0, c3) = (r.app.card_rect(0).unwrap(), r.app.card_rect(cols).unwrap());
    r.hover(0);
    r.click();
    r.idle(100);
    let s = r.app.geo().strip.expect("open");
    let k = r.app.card_rect(0).unwrap().h / r.app.geo().card_h;
    assert_eq!(r.app.card_rect(0).unwrap(), c0, "the opened card does not move");
    assert!(s.y * k > c0.bottom(), "the strip is under the card's row");
    assert!(r.app.card_rect(cols).unwrap().y > c3.y + s.h * k * 0.9, "the next row moves down past the strip");
    // another card's click switches the strip. Card 4 sits under the strip that closes, at the top of the grid: it
    // cannot stay put (the grid cannot scroll above its top), so it moves up by the closed strip, stays in view, and
    // nothing under the still pointer is tried on (`closing_the_strip_under_a_still_pointer_tries_on_nothing_new`)
    r.hover(cols + 1);
    r.idle(700);
    let trial = r.status();
    r.click();
    r.idle(700);
    assert_eq!(r.app.strip_card(), Some(cols + 1));
    let after = r.app.card_rect(cols + 1).unwrap();
    let grid = r.app.geo().grid;
    assert!(after.y >= grid.y * k - 0.5 && after.bottom() <= grid.bottom() * k + 0.5, "the clicked card stays in view");
    assert_eq!(r.status(), trial, "the switch tries on nothing new under the still pointer");
    let s = r.app.geo().strip.unwrap();
    assert!(s.y * k > after.bottom(), "card 4's strip is under its row");
    // clicking the open card again wears the variation it shows
    r.hover(cols + 1);
    r.click();
    r.idle(700);
    assert!(!r.worn_items().is_empty(), "the second click wears the card");
}

#[test]
fn closing_the_strip_under_a_still_pointer_tries_on_nothing_new() {
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1920, 1080) else { return };
    r.idle(100);
    r.hover(0);
    r.click();
    r.idle(100);
    // Tee A Blue (0x101) from the strip
    r.mouse = r.app.swatch_pos(1);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece::new(0x101)));
    // close with a right click: the row below slides up under the still pointer
    r.once(|i| i.right_click = true);
    r.idle(900);
    assert!(!r.app.geo_has_strip());
    assert_eq!(r.status(), S::Previewing(Piece::new(0x101)), "nothing under the still pointer is tried on");
    // once the pointer moves, hovering works again
    let p = r.app.card_pos(3).unwrap();
    r.mouse = Some((p.0 + 3.0, p.1 + 3.0));
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece::new(0x106)), "Tee D Red");
}

#[test]
fn the_pad_moves_between_a_card_and_its_variations() {
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1920, 1080) else { return };
    r.idle(100);
    while r.app.zone_now() != Zone::Grid {
        r.key(Key::Down);
    }
    assert_eq!(r.app.focus_index(), 0);
    r.key(Key::Accept);
    assert_eq!(r.app.zone_now(), Zone::Variants, "A opens the card's variations and enters them");
    assert!(r.app.geo_has_strip());
    r.key(Key::Right);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece::new(0x101)), "focus on a variation tries it on");
    r.key(Key::Up);
    assert_eq!((r.app.zone_now(), r.app.focus_index()), (Zone::Grid, 0), "up from the strip returns to the card");
    r.key(Key::Down);
    assert_eq!(r.app.zone_now(), Zone::Variants, "down from the card's row enters the strip");
    r.key(Key::Down);
    assert_eq!((r.app.zone_now(), r.app.focus_index()), (Zone::Grid, r.app.geo().cols), "down from the strip's last row: the card below");
    r.key(Key::Up);
    assert_eq!(r.app.zone_now(), Zone::Variants, "up from the row under the strip enters it");
    // B closes the strip and keeps the trial
    r.key(Key::Right);
    r.idle(700);
    let trial = r.status();
    r.key(Key::Back);
    r.idle(700);
    assert!(!r.app.geo_has_strip());
    assert_eq!(r.app.zone_now(), Zone::Grid);
    assert_eq!(r.status(), trial, "closing is not reverting");
}

#[test]
fn switching_strips_in_a_scrolled_grid_keeps_the_clicked_card_put() {
    let mut cat = String::new();
    for k in 0..18u32 {
        cat.push_str(&format!("{:x}\tU\tShirts\tTee {k:02}\tRed\n{:x}\tU\tShirts\tTee {k:02}\tBlue\n", 0x200 + 2 * k, 0x201 + 2 * k));
    }
    let Some(mut r) = rig_with(&cat, &[], 16, 1920, 1080) else { return };
    r.app.ui_scale = 0.8; // more rows on screen: the strip under the second row fits without scrolling
    r.idle(100);
    // scroll down two rows' worth, then open a card in the first visible row
    r.hover(3);
    r.once(|i| i.wheel = 5.0);
    r.idle(600);
    let first = (0..r.app.result_count()).find(|&i| r.app.card_rect(i).is_some_and(|c| c.y >= r.app.geo().grid.y * (c.h / r.app.geo().card_h))).unwrap();
    r.hover(first);
    r.click();
    r.idle(400);
    assert_eq!(r.app.strip_card(), Some(first));
    // the card under it, one row down: closing the strip above would pull it up; the grid scrolls to keep it put
    let below = first + 3;
    r.hover(below);
    let before = r.app.card_rect(below).unwrap();
    r.click();
    r.idle(600);
    assert_eq!(r.app.strip_card(), Some(below));
    let after = r.app.card_rect(below).unwrap();
    assert!((after.y - before.y).abs() < 1.0, "the clicked card stays put: {} -> {}", before.y, after.y);
}

#[test]
fn back_cancels_a_keep_still_waiting_for_its_piece_and_keeps_the_trial() {
    // a slow game: the click waits for the preview; Back before it lands must not let it land later
    let Some(tx) = Text::load_system().ok() else { return };
    let backend = MockBackend::new(Arc::new(Catalog::from_tsv(&two_colour_cards()).unwrap()), &[], Gender::Female); // slow
    let mut r = Rig { app: { let mut a = App::new(Box::new(backend), tx, Gender::Female); a.choose_all_chip(); a }, cv: Canvas::new(1920, 1080), mouse: None, dt: 16 };
    r.idle(100);
    r.hover(0);
    r.click();
    r.idle(100);
    r.mouse = r.app.swatch_pos(1);
    r.idle(40);
    r.click(); // keep Tee A Blue, still loading
    r.once(|i| i.right_click = true); // Back: closes the strip, cancels the waiting keep
    r.idle(4000);
    assert!(!r.worn_items().contains(&0x101), "a keep cancelled by Back landed later: {:?}", r.worn_items());
    assert!(matches!(r.status(), S::Previewing(p) | S::Loading(p) if p.item == 0x101), "the trial stays: {:?}", r.status());
}

#[test]
fn a_click_during_a_scroll_glide_stops_it_and_the_card_stays_put() {
    let mut cat = String::new();
    for k in 0..18u32 {
        cat.push_str(&format!("{:x}\tU\tShirts\tTee {k:02}\tRed\n{:x}\tU\tShirts\tTee {k:02}\tBlue\n", 0x200 + 2 * k, 0x201 + 2 * k));
    }
    let Some(mut r) = rig_with(&cat, &[], 16, 1920, 1080) else { return };
    r.idle(100);
    r.hover(0);
    r.once(|i| i.wheel = 3.0);
    r.idle(32); // mid-glide
    // a card near the top of the grid, so its strip fits below it (no reveal scroll follows the click)
    let gy = r.app.geo().grid.y * r.app.card_rect(0).map_or(0.75, |c| c.h / r.app.geo().card_h);
    let i = (0..r.app.result_count()).find(|&i| r.app.card_rect(i).is_some_and(|c| c.y > gy + 20.0 && c.y < gy + 200.0)).unwrap();
    r.mouse = r.app.card_pos(i);
    let y0 = r.app.card_rect(i).unwrap().y;
    r.click();
    r.idle(600);
    let y1 = r.app.card_rect(i).unwrap().y;
    assert!((y1 - y0).abs() < 1.0, "the clicked card moved from {y0} to {y1}");
}

#[test]
fn the_whole_strip_scrolls_into_view_when_it_fits_and_its_caption_is_at_the_top() {
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1280, 720) else { return };
    r.idle(100);
    // a card in the last visible row: its strip would open below the grid's bottom
    let last = (0..r.app.result_count()).filter(|&i| r.app.card_rect(i).is_some_and(|c| c.bottom() <= r.app.geo().grid.bottom() * (c.h / r.app.geo().card_h))).max().unwrap();
    r.hover(last);
    r.click();
    r.idle(800);
    let g = r.app.geo();
    let s = g.strip.expect("open");
    let c = r.app.card_rect(last).unwrap();
    let k = c.h / g.card_h;
    assert!(c.y >= g.grid.y * k - 0.5, "the card stays in view");
    if c.h / k + 16.0 + s.h <= g.grid.h {
        assert!(s.bottom() <= g.grid.bottom() + 0.5, "the whole strip is in view when card and strip fit: strip {s:?} grid {:?}", g.grid);
    }
    // at ui_scale 1.6 the strip is taller than what is left of the grid: opened on the last visible card, its header
    // (with the exact item id caption) comes into view, the card staying in view
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1280, 720) else { return };
    r.app.ui_scale = 1.6;
    r.idle(100);
    let k = r.app.card_rect(0).unwrap().h / r.app.geo().card_h;
    let last = (0..r.app.result_count()).filter(|&i| r.app.card_rect(i).is_some_and(|c| c.bottom() <= r.app.geo().grid.bottom() * k + 0.5)).max().unwrap();
    r.hover(last);
    r.click();
    r.idle(800);
    let g = r.app.geo();
    let s = g.strip.expect("open");
    assert!(r.app.card_rect(last).unwrap().y >= g.grid.y * k - 0.5, "the card stays in view");
    assert!(s.y + 66.0 <= g.grid.bottom(), "the header with the caption is in view: strip {s:?} grid {:?}", g.grid);
}

#[test]
fn a_switch_at_the_top_keeps_the_card_put_and_the_next_scroll_closes_the_gap() {
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1920, 1080) else { return };
    r.idle(100);
    r.hover(0);
    r.click();
    r.idle(300);
    r.hover(3);
    let y0 = r.app.card_rect(3).unwrap().y;
    r.click();
    r.idle(400);
    assert_eq!(r.app.strip_card(), Some(3));
    assert!((r.app.card_rect(3).unwrap().y - y0).abs() < 1.0, "the card stays put at the top of the grid");
    // the grid rests above its top; a wheel scroll up glides it back
    r.once(|i| i.wheel = -1.0);
    r.idle(800);
    let g = r.app.geo();
    let first = r.app.card_rect(0).unwrap();
    assert!((first.y / (first.h / g.card_h) - g.grid.y).abs() < 1.0, "the first row is back at the grid's top");
}

#[test]
fn after_an_undo_the_variation_under_a_still_pointer_is_tried_and_kept_again() {
    // keep Tee A Blue from its strip, undo, and click again without moving: the click must keep it again (the undo
    // forgets the trial it had sent, so the pointer's variation is tried on afresh and the click lands)
    let Some(mut r) = rig_with(&two_colour_cards(), &[], 16, 1920, 1080) else { return };
    r.idle(100);
    r.hover(0);
    r.click();
    r.idle(200);
    r.mouse = r.app.swatch_pos(1);
    r.idle(600);
    r.click();
    r.idle(600);
    assert!(r.worn_items().contains(&0x101));
    r.app.undo_via_key_for_test();
    r.idle(600);
    assert!(!r.worn_items().contains(&0x101), "undone");
    assert_eq!(r.status(), S::Previewing(Piece::new(0x101)), "the still pointer's variation is tried on again");
    r.click();
    r.idle(600);
    assert!(r.worn_items().contains(&0x101), "the click keeps it again: {:?}", r.worn_items());
}

#[test]
fn wear_asks_first_and_only_the_cards_wear_button_asks_the_host() {
    use cac_ui::model_confirm::ConfirmButton;
    let mut r = rig!();
    r.idle(100);
    // the key opens the card, nothing is asked yet; B cancels
    r.key(Key::Wear);
    assert_eq!(r.app.wear_confirm_focus(), Some(ConfirmButton::Apply), "Wear is focused: A wears");
    assert!(!r.app.take_wear());
    r.key(Key::Undo); // swallowed while the card is shown
    assert!(r.app.wear_confirm_open());
    r.key(Key::Back);
    assert!(!r.app.wear_confirm_open() && !r.app.take_wear(), "B cancels");
    // A on the focused Wear asks the host, once
    r.key(Key::Wear);
    r.key(Key::Accept);
    assert!(!r.app.wear_confirm_open());
    assert!(r.app.take_wear());
    assert!(!r.app.take_wear(), "taken once");
    // the focus moved to Cancel: A cancels
    r.key(Key::Wear);
    r.key(Key::Right);
    assert_eq!(r.app.wear_confirm_focus(), Some(ConfirmButton::Keep));
    r.key(Key::Accept);
    assert!(!r.app.take_wear());
    // the top bar button opens the card, a click on its Wear button asks
    let b = r.app.btn_pos(Btn::Wear).unwrap();
    r.mouse = Some(b);
    r.idle(32);
    r.click();
    assert!(r.app.wear_confirm_open());
    r.mouse = r.app.wear_confirm_pos(ConfirmButton::Apply);
    r.idle(32);
    r.click();
    assert!(r.app.take_wear());
}

#[test]
fn fits_my_body_hides_items_a_source_names_for_the_other_body() {
    if Text::load_system().is_err() {
        return;
    }
    // 0x61 is unisex in one source and female in the other (merge: female); 0x62 unisex; 0x63 male
    let mut cat = Catalog::from_tsv("61\tU\tShirts\tBeachy Top\t\tkerosene\n62\tU\tShirts\tPlain Top\t\tkerosene\n63\tM\tShirts\tGents Top\t\tkerosene\n").unwrap();
    cat.merge(Catalog::from_tsv("61\tF\tShirts\tTop #1\t\tmenyoo\n").unwrap());
    let cat = Arc::new(cat);
    let count = |body: Gender| {
        let mut backend = MockBackend::new(cat.clone(), &[], body);
        backend.game_mut().slow = false;
        let mut r = Rig { app: { let mut a = App::new(Box::new(backend), Text::load_system().unwrap(), body); a.choose_all_chip(); a }, cv: Canvas::new(1280, 720), mouse: None, dt: 16 };
        r.idle(300);
        r.app.result_count()
    };
    assert_eq!(count(Gender::Male), 2, "Jason: unisex + male, not the female-only top");
    assert_eq!(count(Gender::Female), 2, "Lucia: unisex + female, not the male-only top");
}
