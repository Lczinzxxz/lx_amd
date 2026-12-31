//! The Character tab carries Swap places, the leads' fighting moves, Keep It On, Match Body and the walking style
//! (owner 12-20): shown with the Settings page's values, edited by mouse and by pad / keyboard, and gone from the
//! Settings page. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_body_pure::walk as wk;
use cac_core::menu_settings::{self as ms, Values};
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Ctl, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::settings_panel::{Row, SettingsPanel};
use cac_ui::text::Text;

/// These tests share the settings and the walking style: one at a time.
static SHARED: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn rig() -> Option<(App, Canvas)> {
    let tx = Text::load_system().ok()?;
    ms::install(Values::default());
    ms::lock().story = false;
    let c = Catalog::from_tsv("1\tU\tShoes\tShoes\n").unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 4000);
    frames(&mut app, &mut cv, 3);
    let p = app.tab_pos(Tab::Character);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 4);
    Some((app, cv))
}

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

fn press(app: &mut App, cv: &mut Canvas, k: Key) {
    app.frame(&Input { keys: vec![k], dt_ms: 16, ..Input::default() }, cv);
    frames(app, cv, 2);
}

fn rect_of(app: &App, name: &str) -> Option<cac_ui::canvas::Rect> {
    app.page_rects().into_iter().find(|(n, _)| n == name).map(|(_, r)| r)
}

/// Canvas pixels of a point in design units.
fn px(app: &App, x: f32, y: f32) -> (f32, f32) {
    let s = app.scale();
    (x * s, y * s)
}

fn click_at(app: &mut App, cv: &mut Canvas, x: f32, y: f32) {
    let p = px(app, x, y);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, cv);
    frames(app, cv, 2);
}

/// Pad / keyboard: Down until `c` has the focus.
fn focus(app: &mut App, cv: &mut Canvas, c: Ctl) {
    for _ in 0..60 {
        if app.ctl_focus_now() == Some(c) {
            return;
        }
        press(app, cv, Key::Down);
    }
    panic!("never reached {c:?}");
}

#[test]
fn keep_it_on_and_match_body_are_on_the_character_tab_by_mouse_and_pad() {
    let _s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    let Some((mut app, mut cv)) = rig() else { return };
    assert_eq!(app.tab, Tab::Character);
    let wear = rect_of(&app, &format!("option{}", ms::KEEP_WEAR_LOOK)).expect("Keep Wear look row");
    assert!(!ms::snapshot().0.on(ms::KEEP_WEAR_LOOK), "Keep Wear look is off by default (follow game changes)");
    click_at(&mut app, &mut cv, wear.x + 40.0, wear.y + 10.0);
    assert!(ms::snapshot().0.on(ms::KEEP_WEAR_LOOK), "a click flips Keep Wear look on");
    let keep = rect_of(&app, &format!("option{}", ms::KEEP_IT_ON)).expect("Keep It On row");
    assert!(rect_of(&app, &format!("option{}", ms::MATCH_BODY)).is_some(), "Match Body row");
    assert!(rect_of(&app, &format!("option{}", ms::STORY_SWAP_PLACES)).is_none(), "story rows only with the swap");
    assert!(rect_of(&app, "walk").is_none(), "walking style only with its feature");
    assert!(ms::snapshot().0.on(ms::KEEP_IT_ON), "on by default");
    click_at(&mut app, &mut cv, keep.x + 40.0, keep.y + 10.0);
    assert!(!ms::snapshot().0.on(ms::KEEP_IT_ON), "a click on the row flips the switch");
    focus(&mut app, &mut cv, Ctl::Option(ms::MATCH_BODY));
    assert!(ms::snapshot().0.on(ms::MATCH_BODY), "on by default");
    press(&mut app, &mut cv, Key::Accept);
    assert!(!ms::snapshot().0.on(ms::MATCH_BODY), "A flips it");
    press(&mut app, &mut cv, Key::Left);
    assert!(ms::snapshot().0.on(ms::MATCH_BODY), "Left flips it back");
    ms::install(Values::default());
}

#[test]
fn story_rows_follow_the_built_in_protagonist_swap_and_step_their_values() {
    let _s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    let Some((mut app, mut cv)) = rig() else { return };
    ms::show_story(false, [0, 0]);
    frames(&mut app, &mut cv, 4);
    let lucia = rect_of(&app, &format!("option{}", ms::STORY_LUCIA_MOVES)).expect("Lucia's moves row while the swap runs");
    assert!(rect_of(&app, &format!("option{}", ms::STORY_SWAP_PLACES)).is_some());
    assert!(rect_of(&app, &format!("option{}", ms::STORY_JASON_MOVES)).is_some());
    // the + button of a value row
    let (_, plus) = SettingsPanel::minus_plus(lucia);
    click_at(&mut app, &mut cv, plus.x + 5.0, plus.y + 5.0);
    assert_eq!(ms::snapshot().0.get(ms::STORY_LUCIA_MOVES), 1.0, "+ steps the value, the same storage as the Settings page");
    focus(&mut app, &mut cv, Ctl::Option(ms::STORY_JASON_MOVES));
    press(&mut app, &mut cv, Key::Right);
    assert_eq!(ms::snapshot().0.get(ms::STORY_JASON_MOVES), 1.0, "Right steps a value");
    press(&mut app, &mut cv, Key::Accept);
    assert_eq!(ms::snapshot().0.get(ms::STORY_JASON_MOVES), 1.0, "A on a value does nothing");
    // none of the five rows is on the Settings page any more, with the swap running or not
    let page = SettingsPanel::new().rows();
    for i in [ms::KEEP_WEAR_LOOK, ms::STORY_SWAP_PLACES, ms::STORY_LUCIA_MOVES, ms::STORY_JASON_MOVES, ms::KEEP_IT_ON, ms::MATCH_BODY] {
        assert!(!page.contains(&Row::Opt(i)), "option {i} left the Settings page");
    }
    ms::lock().story = false;
    frames(&mut app, &mut cv, 4);
    assert!(rect_of(&app, &format!("option{}", ms::STORY_LUCIA_MOVES)).is_none(), "hidden again without the swap");
    ms::install(Values::default());
}

#[test]
fn walking_style_is_on_the_character_tab_and_steps_by_mouse_and_pad() {
    let _s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut w = wk::lock();
        w.enabled = true;
        w.ready = true;
        w.styles = vec![11, 22, 33];
        w.pick = 0;
    }
    let Some((mut app, mut cv)) = rig() else { return };
    let row = rect_of(&app, "walk").expect("walking style row");
    let (_, plus) = SettingsPanel::minus_plus(row);
    click_at(&mut app, &mut cv, plus.x + 5.0, plus.y + 5.0);
    assert_eq!(wk::lock().pick, 11, "+ picks the first style");
    focus(&mut app, &mut cv, Ctl::Walk);
    press(&mut app, &mut cv, Key::Right);
    assert_eq!(wk::lock().pick, 22, "Right steps on");
    press(&mut app, &mut cv, Key::Left);
    press(&mut app, &mut cv, Key::Left);
    assert_eq!(wk::lock().pick, 0, "Left steps back to own");
    press(&mut app, &mut cv, Key::Right);
    press(&mut app, &mut cv, Key::Accept);
    assert_eq!(wk::lock().pick, 0, "A goes back to own");
    let mut w = wk::lock();
    w.enabled = false;
    w.ready = false;
    w.styles.clear();
}
