//! The Settings page (owner 12-11): last on the rail, reached by mouse and by the tab keys, and its rows change the
//! shared values at once (cac_core::menu_settings). Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::menu_settings::{self as ms, Values, NPC, NPC_RADIUS};
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab, TABS};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

fn keys(app: &mut App, cv: &mut Canvas, k: &[Key]) {
    app.frame(&Input { keys: k.to_vec(), dt_ms: 16, ..Input::default() }, cv);
    frames(app, cv, 2);
}

#[test]
fn settings_is_last_on_the_rail_and_changes_apply_live() {
    assert_eq!(TABS.last().map(|t| t.0), Some(Tab::Settings));
    let Ok(tx) = Text::load_system() else { return };
    ms::install(Values::default());
    let c = Catalog::from_tsv("1\tU\tShoes\tShoes\n").unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    frames(&mut app, &mut cv, 3);
    // mouse: the rail entry
    let p = app.tab_pos(Tab::Settings);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 3);
    assert_eq!(app.tab, Tab::Settings);
    // pad / keyboard: Furry Settings is closed until opened (owner 12-12); A opens it, then A flips NPC aggro and
    // Down + Right steps the NPC radius
    let (v0, ver0) = ms::snapshot();
    assert!(!v0.on(NPC), "furry aggro defaults to off");
    // the general rows above the Furry Settings header: the options outside the Furry and Random look sections
    // that the page shows (NSFW only with the add-on; the Character tab's options are not here), as SettingsPanel::rows;
    // Experimental sliders is the page's last row; Fur hostility sits in the Furry section
    let general = (0..ms::DEFS.len())
        .filter(|i| !(NPC..=ms::WILDLIFE_RADIUS).contains(i) && !(ms::RANDOM_HAIR..=ms::RANDOM_COVERING).contains(i) && *i != ms::RANDOM_ACCESSORIES)
        .filter(|&i| i != ms::EXPERIMENTAL_SLIDERS && i != ms::FUR_ANGER)
        .filter(|i| !ms::is_character_option(*i) && (*i != ms::NSFW || cac_core::addon::is_present()))
        .count();
    for _ in 0..general {
        keys(&mut app, &mut cv, &[Key::Down]);
    }
    keys(&mut app, &mut cv, &[Key::Accept]);
    assert_eq!(ms::snapshot().1, ver0, "opening the section changes no option");
    keys(&mut app, &mut cv, &[Key::Down]);
    keys(&mut app, &mut cv, &[Key::Accept]);
    let (v1, ver1) = ms::snapshot();
    assert!(v1.on(NPC), "A flipped NPC aggro");
    assert!(ver1 > ver0);
    keys(&mut app, &mut cv, &[Key::Down]);
    keys(&mut app, &mut cv, &[Key::Right]);
    assert_eq!(ms::snapshot().0.get(NPC_RADIUS), 25.0);
    keys(&mut app, &mut cv, &[Key::Left, Key::Left]);
    assert_eq!(ms::snapshot().0.get(NPC_RADIUS), 15.0);
    // the tab keys leave the page as on any other
    keys(&mut app, &mut cv, &[Key::TabPrev, Key::Accept]);
    assert_ne!(app.tab, Tab::Settings);
    keys(&mut app, &mut cv, &[Key::TabNext, Key::Accept]);
    assert_eq!(app.tab, Tab::Settings);
    ms::install(Values::default());
}
