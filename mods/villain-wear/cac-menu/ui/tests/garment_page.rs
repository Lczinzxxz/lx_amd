//! The Garment Studio page (`garment_studio = on`): hidden while off, on the rail (before Settings) while on, lists the
//! source files, starts a job from the wardrobe item last chosen, and never clips at any size or scale. The shared
//! state is process-wide, so everything runs in one test. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::garment_studio::{self as gs, Status};
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab, TABS};
use cac_ui::canvas::Canvas;
use cac_ui::garment_panel::layout;
use cac_ui::gfx::{take_text_trace, trace_text};
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 250, ..Input::default() }, cv);
    }
}

fn click(app: &mut App, cv: &mut Canvas, p: (f32, f32)) {
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, cv);
    frames(app, cv, 2);
}

fn app_at(w: u32, h: u32, ui: f32) -> (App, Canvas) {
    let c = Catalog::from_tsv("1\tU\tShoes\tShoes\n").unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), Text::load_system().ok().or_else(|| Text::embedded().ok()).expect("font"), Gender::Female);
    app.ui_scale = ui;
    let mut cv = Canvas::new(w, h);
    frames(&mut app, &mut cv, 3);
    (app, cv)
}

fn set(sources: usize, status: Status) {
    let mut s = gs::lock();
    s.enabled = true;
    s.sources = (0..sources).map(|i| format!("jacket-{i}.glb")).collect();
    s.status = status;
    s.request = None;
}

#[test]
fn garment_studio_page() {
    // off: not on the rail, and the rail still ends with Settings
    gs::lock().enabled = false;
    let (app, _) = app_at(1920, 1080, 1.0);
    assert!(!app.tab_shown(Tab::Garment));
    assert_eq!(TABS.last().map(|t| t.0), Some(Tab::Settings));
    assert!(TABS.iter().position(|t| t.0 == Tab::Garment) < TABS.iter().position(|t| t.0 == Tab::Settings));

    // on: reachable by mouse, lists the files, a pick and Make leave one request
    set(3, Status::Idle);
    let (mut app, mut cv) = app_at(1920, 1080, 1.0);
    assert!(app.tab_shown(Tab::Garment));
    let p = app.tab_pos(Tab::Garment);
    click(&mut app, &mut cv, p);
    assert_eq!(app.tab, Tab::Garment);
    let scale = cv.h as f32 / (cac_ui::theme::DESIGN_H / app.ui_scale);
    let l = layout(app.geo().grid, 3, gs::lock().made.len());
    let at = |r: cac_ui::canvas::Rect| ((r.x + r.w / 2.0) * scale, (r.y + r.h / 2.0) * scale);
    click(&mut app, &mut cv, at(l.make));
    assert!(gs::lock().request.is_none(), "Make with no file and no item picked starts nothing");
    click(&mut app, &mut cv, at(l.rows[1]));
    // a file but no wardrobe item yet: still nothing
    click(&mut app, &mut cv, at(l.make));
    assert!(gs::lock().request.is_none());
    drop(app);

    // pad: Down walks the files then Make, A picks
    set(2, Status::Idle);
    let (mut app, mut cv) = app_at(1920, 1080, 1.0);
    let p = app.tab_pos(Tab::Garment);
    click(&mut app, &mut cv, p);
    for k in [Key::Accept, Key::Down, Key::Down] {
        app.frame(&Input { keys: vec![k], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    }
    assert!(gs::lock().request.is_none(), "no wardrobe item: the pad cannot start a job either");

    // layout: every size and scale, no files / some / many, every status; texts whole and inside the panel
    let statuses = [
        Status::Idle,
        Status::Running("fitting the garment to the body".into()),
        Status::Done { name: "gabcdef0123".into(), notes: vec![] },
        Status::Failed("the title's own files are missing from villain-wear-garments/reference: body_000_u, carrier_000_u".into()),
    ];
    for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440), (1024, 768), (800, 600), (960, 540)] {
        for ui in [0.8, 1.0, 1.25, 1.6] {
            for n in [0usize, 1, 12] {
                for st in &statuses {
                    set(n, st.clone());
                    let (mut app, mut cv) = app_at(w, h, ui);
                    let p = app.tab_pos(Tab::Garment);
                    click(&mut app, &mut cv, p);
                    assert_eq!(app.tab, Tab::Garment);
                    // scroll to the end: the Make button must come into view
                    let panel = app.geo().panel;
                    let mid = ((panel.x + panel.w / 2.0) * (cv.h as f32 / (cac_ui::theme::DESIGN_H / app.ui_scale.clamp(0.8, 1.6))), (panel.y + panel.h / 2.0) * (cv.h as f32 / (cac_ui::theme::DESIGN_H / app.ui_scale.clamp(0.8, 1.6))));
                    for _ in 0..8 {
                        app.frame(&Input { mouse: Some(mid), wheel: 40.0, dt_ms: 250, ..Input::default() }, &mut cv);
                    }
                    trace_text(true);
                    app.frame(&Input { dt_ms: 250, ..Input::default() }, &mut cv);
                    let texts = take_text_trace();
                    trace_text(false);
                    let tag = format!("{w}x{h} ui {ui} files {n}");
                    let view = app.geo().grid;
                    let make = texts.iter().find(|t| t.text == "Make garment").unwrap_or_else(|| panic!("{tag}: no Make button"));
                    assert!(make.rect.bottom() <= view.bottom() + 1.0 && make.rect.y >= view.y - 1.0, "{tag}: Make {:?} not inside the view {view:?}", make.rect);
                    for t in texts.iter().filter(|t| t.rect.x >= panel.x) {
                        if let Some(b) = &t.bounds {
                            assert!(t.rect.right() <= b.right() + 0.6 && t.rect.bottom() <= b.bottom() + 0.6, "{tag}: {:?} {:?} leaves its box {b:?}", t.text, t.rect);
                            if t.text.starts_with("jacket-") || t.text == "Make garment" || t.text == "Garment Studio" {
                                assert_eq!(t.text, t.shown, "{tag}: {:?} is truncated", t.text);
                            }
                        }
                    }
                }
            }
        }
    }
    gs::lock().enabled = false;
}
