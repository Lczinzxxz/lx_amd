//! The Body sliders by pad / keyboard: Up / Down pick a row, Left / Right change it, A puts it back, Reset all is a
//! row. One test (the shared body state is process-global). Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_body_pure::shared;
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn step(app: &mut App, cv: &mut Canvas, keys: &[Key]) {
    let i = Input { keys: keys.to_vec(), pad: true, dt_ms: 16, ..Input::default() };
    app.frame(&i, cv);
}

#[test]
fn pad_moves_body_sliders_and_reset_row_clears() {
    let Ok(tx) = Text::load_system() else { return };
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n").unwrap());
    let backend = MockBackend::new(catalog, &[], Gender::Female);
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    {
        let mut g = shared::lock();
        g.enabled = true;
        g.ready = true;
        g.own_size = Some(1.0);
        g.ov = cac_body_pure::Overrides::new();
    }
    for _ in 0..4 {
        step(&mut app, &mut cv, &[]);
    }
    let mouse = Some(app.tab_pos(Tab::Body));
    let i = Input { mouse, click: true, dt_ms: 16, ..Input::default() };
    app.frame(&i, &mut cv);
    for _ in 0..4 {
        step(&mut app, &mut cv, &[]);
    }
    // focus starts on Reset all: Right does nothing, Down reaches Size
    step(&mut app, &mut cv, &[Key::Right]);
    assert!(shared::lock().ov.is_empty());
    step(&mut app, &mut cv, &[Key::Down, Key::Right, Key::Right]);
    let size = shared::lock().ov.size.expect("Right raised the size");
    assert!(size > 1.0 && size <= 1.25, "{size}");
    step(&mut app, &mut cv, &[Key::Left, Key::Left]);
    assert_eq!(shared::lock().ov.size, None, "stepping back to own clears override");
    step(&mut app, &mut cv, &[Key::Left]);
    let shrunk = shared::lock().ov.size.expect("Left steps below own down to 0.80");
    assert!((0.80..1.0).contains(&shrunk), "{shrunk}");
    // next row: Weight, every fat control at once
    step(&mut app, &mut cv, &[Key::Down, Key::Right, Key::Right]);
    assert_eq!(shared::lock().ov.ctl.len(), 12, "every fat control moved");
    step(&mut app, &mut cv, &[Key::Accept]);
    assert!(shared::lock().ov.ctl.is_empty(), "A puts the weight back");
    // past Muscle: first slider
    step(&mut app, &mut cv, &[Key::Down, Key::Down, Key::Right, Key::Right, Key::Right]);
    assert_eq!(shared::lock().ov.ctl.len(), 1, "one slider moved");
    step(&mut app, &mut cv, &[Key::Accept]);
    assert!(shared::lock().ov.ctl.is_empty(), "A puts the slider back");
    // change again, then Up past Muscle, Weight and Size to Reset all, A
    step(&mut app, &mut cv, &[Key::Left]);
    assert_eq!(shared::lock().ov.ctl.len(), 1);
    step(&mut app, &mut cv, &[Key::Up, Key::Up, Key::Up, Key::Up, Key::Accept]);
    assert!(shared::lock().ov.is_empty(), "Reset all");
    let mut g = shared::lock();
    g.enabled = false;
    g.ready = false;
    g.ov = cac_body_pure::Overrides::new();
}
