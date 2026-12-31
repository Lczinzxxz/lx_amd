//! Items the game does not load (owner 12-11, villain-wear-unavailable.tsv, findings/DQ-unloaded-packs.md): hidden
//! unless "Show unavailable" is on; shown, the card says "Not loaded in this game" and is never previewed. Skipped
//! when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "1\tU\tMasks\tPlain Mask\n2\tU\tMasks\tRabbit mask\n3\tU\tTails\tTail A\n4\tU\tShoes\tShoes\n5\tU\tAnimal Suits\tSuit\n6\tU\tGloves\tNovelty gloves\n";

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

fn listed(app: &App, item: u32) -> Option<usize> {
    (0..app.result_count()).find(|&i| app.card_items(i).unwrap_or(&[]).contains(&item))
}

#[test]
fn unavailable_cards_hide_until_the_toggle_and_never_preview() {
    let Ok(tx) = Text::load_system() else { return };
    let c = Catalog::from_tsv(CATALOG).unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    app.set_fur(vec![2, 3, 5, 6]);
    app.set_unavailable([3u32, 5]);
    frames(&mut app, &mut cv, 3);
    let p = app.tab_pos(Tab::Fur);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 4);
    assert_eq!(app.tab, Tab::Fur);
    app.choose_all_chip();
    frames(&mut app, &mut cv, 3);
    assert!(listed(&app, 3).is_none() && listed(&app, 5).is_none(), "hidden by default");
    assert!(listed(&app, 2).is_some() && listed(&app, 6).is_some(), "loaded fur items stay");
    // the fourth toggle is there on this tab; turning it on lists them with the note
    let t = app.toggle_pos(3).expect("Show unavailable toggle on the Fur tab");
    app.frame(&Input { mouse: Some(t), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(t), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 3);
    let i = listed(&app, 3).expect("shown with the toggle on");
    assert_eq!(app.card_note(i), Some(cac_core::unavailable::NOTE));
    assert_ne!(listed(&app, 2).and_then(|k| app.card_note(k)), Some(cac_core::unavailable::NOTE), "a loaded mask is not marked");
    // hovering it previews nothing and says why
    let cp = app.card_pos(i).expect("card on screen");
    frames(&mut app, &mut cv, 1);
    for _ in 0..4 {
        app.frame(&Input { mouse: Some(cp), dt_ms: 16, ..Input::default() }, &mut cv);
    }
    assert_eq!(app.note_text(), Some(cac_core::unavailable::NOTE));
    // other tabs hold none of them: no fourth toggle there
    let p = app.tab_pos(Tab::Clothing);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 4);
    assert!(app.toggle_pos(3).is_none(), "no Show unavailable where nothing is unavailable");
}
