//! The Outfits chip of the Clothing tab (owner 12-10, findings/CR-outfits.md): absent until the host lists outfits;
//! leads the chips; its cards are whole outfits in the game's order, listed under their own chip (and in a search),
//! not under All; a click keeps the outfit; the placeholder card ("Reading outfits", "Outfits not available") is never
//! tried on or kept. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::outfits::{look_id, story_id, Card, View, PLACEHOLDER};
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "1\tM\tShirts\tAlpha Shirt\n2\tM\tPants\tJeans\n3\tM\tPants\tCargo Pants\n4\tM\tShirts\tBeta Shirt\n5\tM\tShirts\tGamma Shirt\n";

fn rig() -> Option<(App, Canvas)> {
    let tx = Text::load_system().ok()?;
    let c = Catalog::from_tsv(CATALOG).unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Male);
    backend.game_mut().slow = false;
    Some((App::new(Box::new(backend), tx, Gender::Male), Canvas::new(1920, 1080)))
}

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

fn click(app: &mut App, cv: &mut Canvas, p: (f32, f32)) {
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, cv);
    frames(app, cv, 3);
}

fn names(app: &App) -> Vec<String> {
    (0..app.result_count()).filter_map(|i| app.result_name(i).map(str::to_string)).collect()
}

fn cards(n: usize) -> View {
    let mut v: Vec<Card> = (0..n).map(|i| Card { id: look_id(i).unwrap(), title: format!("Outfit {i}"), subtitle: "Biker Jacket, Cargo Pants".into(), meta: "37 pieces".into() }).collect();
    v.push(Card { id: story_id(0).unwrap(), title: "Story outfit".into(), subtitle: "Prison Jumpsuit".into(), meta: "30 pieces".into() });
    View::Ready(v)
}

#[test]
fn no_chip_until_the_host_lists_outfits() {
    let Some((mut app, mut cv)) = rig() else { return };
    frames(&mut app, &mut cv, 2);
    assert!(app.chip_pos("Outfits").is_none());
    assert!(app.outfits_view().is_none());
}

#[test]
fn outfits_lead_the_chips_and_list_in_game_order() {
    let Some((mut app, mut cv)) = rig() else { return };
    app.set_outfits(cards(11));
    frames(&mut app, &mut cv, 2);
    // the Outfits chip leads, so the tab opens on it: All is the last chip
    let all_chip = app.chip_pos("All").expect("All chip");
    click(&mut app, &mut cv, all_chip);
    let all = names(&app);
    assert!(!all.iter().any(|n| n.starts_with("Outfit") || n == "Story outfit"), "All lists pieces only: {all:?}");
    let p = app.chip_pos("Outfits").expect("Outfits chip");
    let shirts = app.chip_pos("Shirts").expect("Shirts chip");
    assert!(p.0 < shirts.0, "the Outfits chip leads");
    click(&mut app, &mut cv, p);
    let got = names(&app);
    assert_eq!(got.len(), 12);
    assert_eq!(&got[..3], &["Outfit 0", "Outfit 1", "Outfit 2"], "game order, not name order");
    assert_eq!(got[10], "Outfit 10");
    assert_eq!(got[11], "Story outfit");
    // a click keeps the whole outfit (the host turns the id into its pieces)
    let c = app.card_pos(1).unwrap();
    click(&mut app, &mut cv, c);
    assert_eq!(app.take_kept(), vec![look_id(1).unwrap()]);
}

#[test]
fn one_outfit_keeps_its_own_chip() {
    let Some((mut app, mut cv)) = rig() else { return };
    app.set_outfits(View::Ready(vec![Card { id: look_id(0).unwrap(), title: "Outfit 0".into(), subtitle: String::new(), meta: "3 pieces".into() }]));
    frames(&mut app, &mut cv, 2);
    assert!(app.chip_pos("Outfits").is_some(), "never folded into Other");
}

#[test]
fn the_placeholder_is_never_tried_or_kept() {
    let Some((mut app, mut cv)) = rig() else { return };
    app.set_outfits(View::Unavailable("this game version is not supported".into()));
    frames(&mut app, &mut cv, 2);
    let p = app.chip_pos("Outfits").expect("the chip says why");
    click(&mut app, &mut cv, p);
    assert_eq!(names(&app), vec!["Outfits not available"]);
    let c = app.card_pos(0).unwrap();
    click(&mut app, &mut cv, c);
    assert!(app.take_kept().is_empty());
    // the host's table arrives: the placeholder goes, the cards come (the chip stays selected)
    app.set_outfits(View::Reading);
    frames(&mut app, &mut cv, 2);
    assert_eq!(names(&app), vec!["Reading outfits"]);
    app.set_outfits(cards(2));
    frames(&mut app, &mut cv, 2);
    assert_eq!(names(&app), vec!["Outfit 0", "Outfit 1", "Story outfit"]);
    assert!(!names(&app).iter().any(|n| n.contains("not available")));
    let _ = PLACEHOLDER;
}

#[test]
fn a_shorter_outfit_list_never_leaves_the_grid_pointing_past_the_cards() {
    let Some((mut app, mut cv)) = rig() else { return };
    app.set_outfits(cards(11));
    frames(&mut app, &mut cv, 2);
    let last = app.result_count().saturating_sub(1);
    // the host swaps in a shorter list before the grid has rebuilt (owner 12-16: the menu thread panicked)
    app.set_outfits(cards(2));
    for i in 0..=last {
        let _ = app.selected_variant(i);
    }
    frames(&mut app, &mut cv, 2);
    assert_eq!(names(&app), vec!["Outfit 0", "Outfit 1", "Story outfit"]);
}
