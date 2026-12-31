//! The "WEARING NOW" chips show on every sub-tab of the Fur tab, the Outfits one included (owner 12-20: worn suit
//! pieces had no chips there). Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "1\tU\tMasks\tRabbit mask\n2\tU\tAnimal Suits\tRabbit suit\n3\tU\tAnimal Suits\tFox suit\n4\tU\tAnimal Suits\tCat suit\n5\tU\tMasks\tFox mask\n6\tU\tMasks\tCat mask\n7\tU\tShoes\tShoes\n";

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

#[test]
fn worn_chips_show_on_the_outfits_sub_tab_too() {
    let Ok(tx) = Text::load_system() else { return };
    let c = Catalog::from_tsv(CATALOG).unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[2, 1, 9], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    app.set_fur(vec![1, 2, 3, 4, 5, 6, 9]);
    // 9 is a fur piece no catalog lists (a suit preset's copy): the host's record says it is worn
    app.set_host_worn(Some(vec![2, 1, 9]));
    frames(&mut app, &mut cv, 3);
    let p = app.tab_pos(Tab::Fur);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 6);
    assert_eq!(app.tab, Tab::Fur);
    let names = app.chip_names();
    assert!(names.iter().any(|n| n == "Outfits"), "the Outfits chip exists: {names:?}");
    for n in names {
        app.set_category(if n == "All" { None } else { Some(n.clone()) });
        frames(&mut app, &mut cv, 4);
        let shown = app.wear_counts().0;
        assert_eq!(shown, 3, "worn chips on {n}");
    }
}
