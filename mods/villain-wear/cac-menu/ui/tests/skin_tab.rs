//! The Skin tab: its place on the rail (right after Body, only while skin tone is on), Tab / LB / RB highlight then
//! Accept opens it, and its swatches and Reset by pad. One test (the shared skin state is process-global). Skipped when
//! the system fonts are missing.

use std::sync::Arc;

use cac_body_pure::skin as sk;
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab, TABS};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn step(app: &mut App, cv: &mut Canvas, keys: &[Key]) {
    let i = Input { keys: keys.to_vec(), pad: true, dt_ms: 16, ..Input::default() };
    app.frame(&i, cv);
}

#[test]
fn skin_is_its_own_tab_after_body() {
    let body = TABS.iter().position(|t| t.0 == Tab::Body).unwrap();
    assert_eq!(TABS[body + 1].0, Tab::Skin, "Skin sits right after Body on the rail");
    assert_eq!(TABS[body + 1].1, "Skin");

    let Ok(tx) = Text::load_system() else { return };
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n").unwrap());
    let mut app = App::new(Box::new(MockBackend::new(catalog, &[], Gender::Female)), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    sk::lock().enabled = false;
    for _ in 0..4 {
        step(&mut app, &mut cv, &[]);
    }
    assert!(!app.tab_shown(Tab::Skin), "hidden while skin tone is off");

    {
        let mut g = sk::lock();
        g.enabled = true;
        g.ready = true;
        g.values = sk::Values::default();
    }
    for _ in 0..4 {
        step(&mut app, &mut cv, &[]);
    }
    assert!(app.tab_shown(Tab::Skin));
    let click = Input { mouse: Some(app.tab_pos(Tab::Body)), click: true, dt_ms: 16, ..Input::default() };
    app.frame(&click, &mut cv);
    step(&mut app, &mut cv, &[]);
    assert_eq!(app.tab, Tab::Body);
    // Tab / RB highlights the next tab (Skin), A opens it; LB goes back to Body's side
    step(&mut app, &mut cv, &[Key::TabNext]);
    assert_eq!(app.rail_pick(), Some(Tab::Skin), "the highlight lands on Skin after Body");
    assert_eq!(app.tab, Tab::Body, "the highlight alone opens nothing");
    step(&mut app, &mut cv, &[Key::Accept]);
    assert_eq!(app.tab, Tab::Skin, "A opens Skin");
    step(&mut app, &mut cv, &[Key::TabPrev]);
    assert_eq!(app.rail_pick(), Some(Tab::Body), "LB highlights the tab before Skin");
    step(&mut app, &mut cv, &[Key::Back]);

    // pad: focus starts on Reset, Down reaches the swatches, Right picks one, A on Reset puts the skin back
    step(&mut app, &mut cv, &[Key::Down, Key::Right]);
    assert!(sk::lock().values.preset_index().is_some(), "Right on the swatches picks one");
    step(&mut app, &mut cv, &[Key::Down, Key::Right]);
    assert!(sk::lock().values.0[0] != 0.0 || sk::lock().values.0.iter().any(|v| *v != 0.0));
    step(&mut app, &mut cv, &[Key::Up, Key::Up, Key::Accept]);
    assert!(sk::lock().values.is_default(), "Reset puts the skin back");
    // the tab stays on the rail while open, even if skin tone drops out for a moment
    sk::lock().enabled = false;
    step(&mut app, &mut cv, &[]);
    assert!(app.tab_shown(Tab::Skin));
    let mut g = sk::lock();
    g.ready = false;
}
