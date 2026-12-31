//! Chip rows (owner 12-11): "All" is the last chip of every tab, a freshly opened tab starts on its first real chip
//! (Hair on Hairstyles), and clicking All still shows everything.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn rig() -> Option<(App, Canvas)> {
    let tx = Text::load_system().ok()?;
    let text = std::fs::read_to_string("../catalog-kerosene.tsv").ok()?;
    let backend = MockBackend::new(Arc::new(Catalog::from_tsv(&text).unwrap()), &[], Gender::Male);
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

const TABS: [Tab; 5] = [Tab::Clothing, Tab::Hair, Tab::Headwear, Tab::Accessories, Tab::Tattoos];

fn open(app: &mut App, cv: &mut Canvas, t: Tab) {
    frames(app, cv, 2);
    let p = app.tab_pos(t);
    click(app, cv, p);
    frames(app, cv, 3);
}

/// Reading order of a chip's centre: row, then column.
fn order(p: (f32, f32)) -> (i32, i32) {
    (p.1 as i32, p.0 as i32)
}

#[test]
fn all_is_the_last_chip_of_every_tab() {
    let Some((mut app, mut cv)) = rig() else { return };
    for t in TABS {
        open(&mut app, &mut cv, t);
        let names = app.chip_names();
        assert_eq!(names.last().map(String::as_str), Some("All"), "{t:?}");
        assert!(names.len() > 1, "{t:?} has chips");
        let all = order(app.chip_pos("All").expect("All chip laid out"));
        for n in &names[..names.len() - 1] {
            let p = order(app.chip_pos(n).unwrap_or_else(|| panic!("{t:?}: chip {n}")));
            assert!(p < all, "{t:?}: {n} comes before All");
        }
    }
}

#[test]
fn each_tab_opens_on_its_first_chip() {
    let Some((mut app, mut cv)) = rig() else { return };
    for t in TABS {
        open(&mut app, &mut cv, t);
        let first = app.chip_names()[0].clone();
        let want = if t == Tab::Hair { "Hairstyles".to_string() } else { first };
        assert_eq!(app.current_category(), Some(want.as_str()), "{t:?}");
        assert!(app.result_count() > 0, "{t:?} shows cards");
    }
}

#[test]
fn hair_defaults_to_hairstyles_and_all_still_lists_everything() {
    let Some((mut app, mut cv)) = rig() else { return };
    open(&mut app, &mut cv, Tab::Hair);
    assert_eq!(app.current_category(), Some("Hairstyles"));
    let only = app.result_count();
    let p = app.chip_pos("All").unwrap();
    click(&mut app, &mut cv, p);
    assert_eq!(app.current_category(), None);
    assert!(app.result_count() > only, "All lists more than Hairstyles");
    // leaving and coming back starts on the default again
    open(&mut app, &mut cv, Tab::Headwear);
    open(&mut app, &mut cv, Tab::Hair);
    assert_eq!(app.current_category(), Some("Hairstyles"));
}
