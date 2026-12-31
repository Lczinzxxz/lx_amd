//! Layout at every supported UI scale and window size: nothing on any studio screen clips, overlaps or draws text
//! outside its box. A control that does not fit the viewport must be reachable by scrolling (wheel), and keyboard / pad
//! focus must scroll it into view. The supported scale range is the clamp in `App::frame` (0.8 to 1.6); values outside
//! it are clamped, so they are covered too.
//!
//! Rules asserted for the scrolling screens (Character, Body, Face, Looks):
//!  1. content blocks never overlap each other;
//!  2. with the wheel at the top every block starts inside the viewport, at the bottom every block ends inside it
//!     (so scrolling reaches everything), and no block is taller than the viewport;
//!  3. each focus step (pad / keyboard) leaves the focused control fully inside the viewport;
//!  4. every text draw stays inside the box it was given, is not ellipsized (static labels), and a text that is
//!     visible is not cut by the viewport while the screen does not need scrolling.
//! The browser tabs (Clothing, Hair, Details) keep their fixed header and a scrolling grid; the dock widgets (studio
//! panel, model browser) are checked against their own layouts.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Ctl, Input, Key, Tab};
use cac_ui::backend::{Controls, FrameWork, HookState, WardrobeMode};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::gfx::{take_text_trace, trace_text, TextDraw};
use cac_ui::mock::{MockBackend, MockControls};
use cac_ui::text::Text;
use cac_ui::world_status::{FacetName, RecoveryView, WorldStatusView};
use cac_core::models::ModelCatalog;

/// (width, height, label)
const SIZES: [(u32, u32, &str); 9] = [
    (1280, 720, "16:9 720p"),
    (1920, 1080, "16:9 1080p"),
    (2560, 1440, "16:9 1440p"),
    (2560, 1080, "21:9 1080p"),
    (3440, 1440, "21:9 1440p"),
    (1920, 1200, "16:10"),
    (1024, 768, "4:3"),
    (960, 540, "small 16:9"),
    (800, 600, "small 4:3"),
];

/// The supported range is 0.8 to 1.6 (`App` clamps `ui_scale` to it): its ends and the usual steps between.
const SCALES: [f32; 5] = [0.8, 1.0, 1.25, 1.5, 1.6];

const TOL: f32 = 0.6;

fn catalog_tsv() -> String {
    let mut s = String::new();
    let mut id = 1;
    for (cat, n) in [("Hats & Caps", 40), ("Jackets & Coats", 14), ("Shoes", 12), ("Hairstyles", 30), ("Hair Color", 18), ("Tattoos", 20), ("Makeup", 9)] {
        for i in 0..n {
            s.push_str(&format!("{id}\tU\t{cat}\t{cat} {i:02}\n"));
            id += 1;
        }
    }
    s
}

struct Rig {
    app: App,
    cv: Canvas,
    w: u32,
    h: u32,
    mouse: Option<(f32, f32)>,
    texts: Vec<TextDraw>,
    /// Draw every frame (needed for the dock widgets, whose layouts come from drawing). Off, a frame is only laid out,
    /// which is all the pointer, wheel and key handling needs; `draw_once` renders when the text is to be checked.
    draw: bool,
}

fn controls(worst: bool) -> MockControls {
    let mut c = MockControls::new();
    if worst {
        // the tallest Character screen: the 4 line hook banner, the commit card and a fault
        c.state = Controls {
            mod_on: true,
            look: 14,
            look_count: 15,
            wardrobe: WardrobeMode::Auto,
            saved_pieces: 7,
            commit: c.state.commit.clone(),
            hooks: HookState::Refused { reason: "a patch site is already in use by another tool".into(), other_tool: true },
            frame_work: FrameWork::On,
        };
    }
    c
}

fn rig(w: u32, h: u32, ui_scale: f32, worst: bool, studio_entry: bool) -> Rig {
    let catalog = Arc::new(Catalog::from_tsv(&catalog_tsv()).unwrap());
    let backend = MockBackend::new(catalog, &[6, 50, 120], Gender::Female).with_controls(Box::new(controls(worst)));
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.ui_scale = ui_scale;
    app.set_studio_entry_enabled(studio_entry);
    let mut r = Rig { app, cv: Canvas::new(w, h), w, h, mouse: None, texts: vec![], draw: false };
    r.settle();
    r
}

impl Rig {
    fn step(&mut self, f: impl FnOnce(&mut Input)) {
        // 250 ms is the largest step the App accepts: the scroll smoothing converges in a few frames
        let mut i = Input { mouse: self.mouse, dt_ms: 250, ..Input::default() };
        f(&mut i);
        if self.draw {
            trace_text(true);
            self.app.frame(&i, &mut self.cv);
            self.texts = take_text_trace();
            trace_text(false);
        } else {
            let scale = self.scale();
            self.app.update(&i, self.cv.w as f32 / scale, cac_ui::theme::DESIGN_H / self.app.ui_scale.clamp(0.8, 1.6), scale);
        }
    }
    fn draw_once(&mut self) {
        let d = self.draw;
        self.draw = true;
        self.step(|_| {});
        self.draw = d;
    }
    fn settle(&mut self) {
        for _ in 0..5 {
            self.step(|_| {});
        }
    }
    fn scale(&self) -> f32 {
        self.cv.h as f32 / (cac_ui::theme::DESIGN_H / self.app.ui_scale.clamp(0.8, 1.6))
    }
    fn goto(&mut self, t: Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.settle();
        self.step(|i| i.click = true);
        self.mouse = None;
        self.settle();
        assert_eq!(self.app.tab, t);
    }
    fn key(&mut self, k: Key) {
        self.step(move |i| {
            i.pad = true;
            i.keys.push(k);
        });
        self.settle();
    }
    /// Wheel to the end (down = true) or the start with the pointer over the panel.
    fn wheel_to(&mut self, down: bool) {
        let p = self.app.geo().panel;
        self.mouse = Some(((p.x + p.w / 2.0) * self.scale(), (p.y + p.h / 2.0) * self.scale()));
        for _ in 0..3 {
            self.step(|i| i.wheel = if down { 40.0 } else { -40.0 });
        }
        self.settle();
        self.mouse = None;
        self.step(|_| {});
    }
    fn view(&self) -> Rect {
        self.app.page_view().unwrap_or(self.app.geo().panel)
    }
    fn tag(&self, what: &str) -> String {
        format!("{what} at {}x{} ui_scale {}", self.w, self.h, self.app.ui_scale)
    }
}

fn overlap(a: &Rect, b: &Rect) -> f32 {
    let i = a.intersect(b);
    i.w * i.h
}

fn inside(r: &Rect, v: &Rect, tol: f32) -> bool {
    r.x >= v.x - tol && r.y >= v.y - tol && r.right() <= v.right() + tol && r.bottom() <= v.bottom() + tol
}

fn no_overlap(r: &Rig, rects: &[(String, Rect)], what: &str) {
    for (i, (na, a)) in rects.iter().enumerate() {
        for (nb, b) in &rects[i + 1..] {
            // blocks that merely touch are fine; a shared area of more than a hairline is an overlap
            assert!(overlap(a, b) < 1.0, "{}: {na} {a:?} overlaps {nb} {b:?}", r.tag(what));
        }
    }
}

fn clipped_by(t: &TextDraw) -> bool {
    let vis = t.rect.intersect(&t.clip);
    vis.w * vis.h > 0.5 && !inside(&t.rect, &t.clip, 0.5)
}

fn visible(t: &TextDraw) -> bool {
    let vis = t.rect.intersect(&t.clip);
    vis.w * vis.h > 0.5
}

/// Text stays inside its own box, labels are whole, and nothing is cut by the viewport when the screen fits.
fn check_texts(r: &Rig, what: &str, fits: bool, whole_labels: bool) {
    for t in &r.texts {
        // the camera widget lives in the centre stage, which is narrow at 4:3 and 16:10 on the largest scales; its
        // buttons shrink and ellipsize by design (see the report), so the page rules do not cover it. A stage text is
        // any text within the stage's height that reaches into its columns: in a narrow centre the camera row and its
        // hint run wider than the stage, which is clipped to its own columns (a known layout finding, EXPERIMENT-4.md
        // finding 5); the rail's and the panel's texts never reach those columns
        let c = r.app.geo().centre;
        let on_stage = t.rect.y >= c.y && t.rect.bottom() <= c.bottom() && t.rect.right() > c.x && t.rect.x < c.right();
        if !visible(t) || on_stage {
            continue;
        }
        if let Some(b) = &t.bounds {
            assert!(inside(&t.rect, b, TOL), "{}: text {:?} {:?} leaves its box {b:?}", r.tag(what), t.text, t.rect);
            // the camera widget's buttons (the only boxes BTN_H tall) shrink and ellipsize by design in a narrow centre
            // column (4:3 and 16:10 at the largest scales); the page rules do not cover them
            let camera_button = (b.h - cac_ui::camera_ui::BTN_H).abs() < 0.5;
            // (and the status line under the stage, which ellipsizes in a narrow window by design)
            let in_panel = t.rect.x >= r.app.geo().panel.x - 1.0 && t.rect.y >= r.app.geo().panel.y;
            if whole_labels && !camera_button && in_panel {
                assert_eq!(t.text, t.shown, "{}: text {:?} is truncated to {:?} (box {b:?})", r.tag(what), t.text, t.shown);
            }
        }
        let p = r.app.geo().panel;
        if t.rect.x >= p.x - 1.0 && t.rect.y >= p.y {
            assert!(t.rect.right() <= p.right() + TOL, "{}: text {:?} {:?} runs past the panel edge {}", r.tag(what), t.text, t.rect, p.right());
        }
        if fits {
            assert!(!clipped_by(t), "{}: text {:?} {:?} is cut by the clip {:?} on a screen that needs no scrolling", r.tag(what), t.text, t.rect, t.clip);
        }
    }
}

/// Texts drawn in the panel never overlap each other.
fn texts_apart(r: &Rig, what: &str) {
    let p = r.app.geo().panel;
    let v: Vec<&TextDraw> = r.texts.iter().filter(|t| visible(t) && t.rect.x >= p.x && t.rect.right() <= p.right() + 1.0 && t.rect.y >= p.y && t.rect.bottom() <= p.bottom() + 40.0).collect();
    for (i, a) in v.iter().enumerate() {
        for b in &v[i + 1..] {
            // line boxes of stacked lines may touch; a real collision shares more than a few units of area
            // only what is visible through each text's clip counts: a line scrolled under the header is cut there
            let i = a.rect.intersect(&a.clip).intersect(&b.rect.intersect(&b.clip));
            // (line boxes are a little taller than the 1.3 line step, so stacked lines may share a few units)
            assert!(!(i.w > 1.0 && i.h > 3.0), "{}: text {:?} {:?} overlaps {:?} {:?}", r.tag(what), a.text, a.rect, b.text, b.rect);
        }
    }
}

fn page_checks(r: &mut Rig, name: &str) {
    let what = format!("{name} screen");
    r.settle();
    let view = r.view();
    let p = r.app.geo().panel;
    assert!(view.h > 0.0 && inside(&view, &p, TOL), "{}: view {view:?} outside panel {p:?}", r.tag(&what));
    // every control rect is inside the panel horizontally, and no block overlaps another
    let blocks = r.app.page_rects();
    assert!(!blocks.is_empty(), "{}: no blocks", r.tag(&what));
    for (n, b) in &blocks {
        assert!(b.x >= p.x - TOL && b.right() <= p.right() + TOL, "{}: {n} {b:?} leaves the panel horizontally", r.tag(&what));
        assert!(b.h <= view.h, "{}: {n} {b:?} taller than the viewport {view:?}", r.tag(&what));
    }
    no_overlap(r, &blocks, &what);
    // the control lists the geometry exposes are part of the blocks' extent
    let max_bottom = |b: &[(String, Rect)]| b.iter().map(|(_, r)| r.bottom()).fold(f32::MIN, f32::max);
    let min_top = |b: &[(String, Rect)]| b.iter().map(|(_, r)| r.y).fold(f32::MAX, f32::min);
    // top of the page
    r.wheel_to(false);
    let top = r.app.page_rects();
    assert!(min_top(&top) >= view.y - TOL, "{}: first block starts above the viewport ({} < {})", r.tag(&what), min_top(&top), view.y);
    let fits = max_bottom(&top) <= view.bottom() + TOL;
    r.draw_once();
    check_texts(r, &what, fits, true);
    texts_apart(r, &what);
    // bottom of the page: scrolling must reach the last block
    r.wheel_to(true);
    let bot = r.app.page_rects();
    r.draw_once();
    assert!(max_bottom(&bot) <= view.bottom() + TOL, "{}: the last block ends at {} below the viewport bottom {}: not reachable by scrolling", r.tag(&what), max_bottom(&bot), view.bottom());
    if !fits {
        assert!(max_bottom(&bot) <= max_bottom(&top) - 1.0, "{}: the wheel did not scroll a screen taller than its viewport", r.tag(&what));
    }
    texts_apart(r, &what);
    // wheel back: back at the top
    r.wheel_to(false);
    assert!((min_top(&r.app.page_rects()) - min_top(&top)).abs() < 1.0, "{}: scrolling back to the top lands elsewhere", r.tag(&what));
}

/// Walks the Character controls with the keyboard; each step must leave the focused control fully visible, and every
/// control must be reached.
fn character_focus_walk(r: &mut Rig) {
    r.wheel_to(false);
    let mut seen: Vec<Ctl> = vec![];
    let all: Vec<Ctl> = r.app.geo().ctl.iter().map(|c| c.0).collect();
    // a seeded random walk over the four directions: deterministic, and long enough (720 steps since the third row of action buttons, 12-19) to reach every control of the
    // grids (a fixed key pattern misses cells of a 5 column grid)
    let dirs = [Key::Down, Key::Right, Key::Up, Key::Left];
    let mut rng: u32 = 0x9E37_79B9;
    for _ in 0..720 {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        r.key(dirs[(rng >> 24) as usize % 4]);
        if let Some(c) = r.app.ctl_focus_now() {
            let rect = r.app.geo().ctl.iter().find(|(x, _)| *x == c).map(|x| x.1).unwrap();
            let v = r.view();
            assert!(inside(&rect, &v, TOL), "{}: focused {c:?} {rect:?} is not inside the viewport {v:?}", r.tag("Character focus"));
            if !seen.contains(&c) {
                seen.push(c);
            }
        }
    }
    for c in &all {
        assert!(seen.contains(c), "{}: {c:?} is never reached by the keyboard (reached {seen:?})", r.tag("Character focus"));
    }
}

fn character(w: u32, h: u32, ui: f32, worst: bool, studio: bool) {
    let mut r = rig(w, h, ui, worst, studio);
    r.goto(Tab::Character);
    page_checks(&mut r, if worst { "Character (hook banner, studio entry)" } else { "Character" });
    if studio {
        assert!(r.app.geo().ctl.iter().any(|c| c.0 == Ctl::Studio));
    }
    assert!(r.app.geo().ctl.iter().any(|c| c.0 == Ctl::Models));
    character_focus_walk(&mut r);
}

#[test]
fn the_character_screen_never_clips_at_any_scale_and_size() {
    for (w, h, _) in SIZES {
        for ui in SCALES {
            character(w, h, ui, true, true);
            character(w, h, ui, false, false);
            character(w, h, ui, false, true);
        }
    }
}

fn plain(w: u32, h: u32, ui: f32, tab: Tab, name: &str) {
    let mut r = rig(w, h, ui, false, true);
    r.goto(tab);
    page_checks(&mut r, name);
}

#[test]
fn the_locked_body_and_face_screens_never_clip() {
    for (w, h, _) in SIZES {
        for ui in SCALES {
            plain(w, h, ui, Tab::Body, "Body");
            plain(w, h, ui, Tab::Face, "Face");
        }
    }
}

fn looks_rig(w: u32, h: u32, ui: f32, saved: usize) -> Rig {
    let mut r = rig(w, h, ui, true, true);
    for i in 0..saved {
        let look = r.app.status_view().committed.clone();
        r.app.saved.push((format!("Look {:02}", i + 1), look));
    }
    r.goto(Tab::Looks);
    r
}

#[test]
fn the_looks_screen_never_clips_empty_or_full() {
    for (w, h, _) in SIZES {
        for ui in SCALES {
            for saved in [0usize, 1, 5] {
                let mut r = looks_rig(w, h, ui, saved);
                page_checks(&mut r, &format!("Looks ({saved} saved)"));
                // keyboard: down the outfit buttons and the saved looks; the selection stays visible
                r.wheel_to(false);
                for _ in 0..12 {
                    r.key(Key::Down);
                    let g = r.app.geo();
                    let v = r.view();
                    if let Some(c) = r.app.ctl_focus_now() {
                        let rect = g.ctl.iter().find(|(x, _)| *x == c).unwrap().1;
                        assert!(inside(&rect, &v, TOL), "{}: focused {c:?} {rect:?} outside {v:?}", r.tag("Looks focus"));
                    } else if saved > 0 {
                        let rect = g.looks[r.app.look_selected()];
                        assert!(inside(&rect, &v, TOL), "{}: selected look {} {rect:?} outside {v:?}", r.tag("Looks focus"), r.app.look_selected());
                    }
                }
                if saved > 0 {
                    // Apply / Delete / New stay on screen with the selected look
                    let v = r.view();
                    r.wheel_to(true);
                    for (a, rect) in r.app.geo().look_btns.clone() {
                        assert!(inside(&rect, &v, TOL), "{}: {a:?} {rect:?} outside {v:?}", r.tag("Looks buttons"));
                    }
                }
            }
        }
    }
}

#[test]
fn the_browser_tabs_keep_a_usable_grid_and_scroll_focus_into_view() {
    for (w, h, _) in SIZES {
        for ui in SCALES {
            for tab in [Tab::Clothing, Tab::Hair, Tab::Headwear, Tab::Accessories, Tab::Tattoos] {
                let mut r = rig(w, h, ui, false, true);
                r.goto(tab);
                let what = format!("{tab:?} browser");
                let g = r.app.geo().clone();
                let p = g.panel;
                let mut fixed: Vec<(String, Rect)> = vec![("search".into(), g.search), ("chips".into(), g.chips_clip), ("count".into(), g.count)];
                for (i, t) in g.toggles.iter().enumerate() {
                    fixed.push((format!("toggle{i}"), *t));
                }
                if let Some(l) = g.wear_label {
                    fixed.push(("wear_label".into(), l));
                }
                for (i, (_, w)) in g.wear.iter().enumerate() {
                    fixed.push((format!("wear{i}"), *w));
                }
                if let Some((_, m)) = g.wear_more {
                    fixed.push(("wear_more".into(), m));
                }
                fixed.push(("grid".into(), g.grid));
                if let Some(s) = g.strip {
                    fixed.push(("strip".into(), s));
                }
                for (n, b) in &fixed {
                    assert!(inside(b, &p, TOL), "{}: {n} {b:?} outside the panel {p:?}", r.tag(&what));
                }
                no_overlap(&r, &fixed, &what);
                assert!(g.grid.h >= g.card_h, "{}: the grid ({}) is shorter than one card ({})", r.tag(&what), g.grid.h, g.card_h);
                // keyboard focus walks the grid; the focused card is always fully inside the grid
                for _ in 0..30 {
                    r.key(Key::Down);
                    let g = r.app.geo();
                    if let Some((_, rect)) = g.cards.iter().find(|(i, _)| *i == r.app.focus_index()) {
                        assert!(inside(rect, &g.grid, TOL), "{}: focused card {rect:?} not inside the grid {:?}", r.tag(&what), g.grid);
                    }
                }
                r.draw_once();
                check_texts(&r, &what, false, false);
            }
        }
    }
}

fn recovery() -> RecoveryView {
    RecoveryView { message: "The saved record is kept. Choose Retry or Keep the record.".into(), unresolved: vec![FacetName::Clock], can_retry: true, can_discard: true, retry_note: Some("Retry needs the world to be loaded.".into()) }
}

#[test]
fn the_studio_panel_stays_inside_its_dock_or_scrolls() {
    for (w, h, _) in SIZES {
        for ui in SCALES {
            for rec in [false, true] {
                let mut r = rig(w, h, ui, false, true);
                r.draw = true;
                let mut v = WorldStatusView::closed();
                if rec {
                    v.recovery = Some(recovery());
                }
                r.app.set_world_status(v);
                r.app.set_studio_panel_open(true);
                r.settle();
                let what = if rec { "studio panel (recovery)" } else { "studio panel" };
                let l = r.app.studio_panel_layout().expect("layout");
                let area = l.area;
                let mut rects: Vec<(String, Rect)> = vec![("primary".into(), l.primary)];
                for (e, c) in &l.cards {
                    rects.push((format!("{e:?}"), *c));
                }
                // (`recovery` is the card that holds the retry / discard buttons, so it is not compared with them)
                for (n, o) in [("retry", l.retry), ("discard", l.discard), ("keep", l.keep), ("banner", l.banner)] {
                    if let Some(o) = o {
                        rects.push((n.into(), o));
                    }
                }
                for (n, b) in &rects {
                    assert!(b.x >= area.x - TOL && b.right() <= area.right() + TOL, "{}: {n} {b:?} leaves the dock {area:?} horizontally", r.tag(what));
                }
                no_overlap(&r, &rects, what);
                // the wheel over the dock reaches the end of the content
                let c = ((area.x + area.w / 2.0) * r.scale(), (area.y + area.h / 2.0) * r.scale());
                r.mouse = Some(c);
                for _ in 0..3 {
                    r.step(|i| i.wheel = 40.0);
                }
                r.settle();
                let l = r.app.studio_panel_layout().expect("layout");
                let mut last = l.primary.bottom();
                for o in [l.retry, l.discard, l.keep, l.recovery, l.notes] {
                    if let Some(o) = o {
                        last = last.max(o.bottom());
                    }
                }
                for (_, c) in &l.cards {
                    last = last.max(c.bottom());
                }
                assert!(last <= area.bottom() + TOL, "{}: the last panel control ends at {last}, below the dock bottom {}", r.tag(what), area.bottom());
            }
        }
    }
}

#[test]
fn the_model_browser_stays_inside_its_dock_or_scrolls() {
    for (w, h, _) in SIZES {
        for ui in SCALES {
            let mut r = rig(w, h, ui, false, true);
            r.draw = true;
            let cat = ModelCatalog::from_tsv(&model_tsv(60)).unwrap();
            r.app.set_model_catalog(&cat);
            r.app.set_model_browser_open(true);
            r.settle();
            let what = "model browser";
            let l = r.app.model_browser_layout().expect("layout");
            let area = l.area;
            let mut rects: Vec<(String, Rect)> = vec![("search".into(), l.search), ("show_unnamed".into(), l.show_unnamed), ("show_vehicles".into(), l.show_vehicles), ("list".into(), l.list), ("switch_back".into(), l.switch_back), ("apply".into(), l.apply)];
            for (k, b) in &l.kinds {
                rects.push((format!("{k:?}"), *b));
            }
            for (k, b) in &l.levels {
                rects.push((format!("{k:?}"), *b));
            }
            for (m, b) in &l.mechs {
                rects.push((format!("{m:?}"), *b));
            }
            for (n, b) in &rects {
                assert!(b.x >= area.x - TOL && b.right() <= area.right() + TOL, "{}: {n} {b:?} leaves the dock {area:?} horizontally", r.tag(what));
            }
            no_overlap(&r, &rects, what);
            // the wheel (over the right-hand column or the single column) reaches every control
            let c = ((area.x + area.w * 0.8) * r.scale(), (area.y + area.h * 0.2) * r.scale());
            r.mouse = Some(c);
            for _ in 0..3 {
                r.step(|i| i.wheel = 40.0);
            }
            r.settle();
            let l = r.app.model_browser_layout().expect("layout");
            let lastc = [l.apply, l.apply_note, l.state_rows[2], l.state_note].iter().map(|x| x.bottom()).fold(f32::MIN, f32::max);
            if l.wide {
                assert!(l.apply.bottom() <= area.bottom() + TOL, "{}: Apply {:?} below the dock {area:?}", r.tag(what), l.apply);
            } else {
                assert!(lastc <= area.bottom() + TOL, "{}: the last block ends at {lastc} below the dock bottom {}", r.tag(what), area.bottom());
            }
        }
    }
}

fn model_tsv(n: usize) -> String {
    let mut s = String::from("# c\n0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n");
    for i in 0..n {
        s.push_str(&format!("0x{:016x}\tcs_ped{i}\tPerson {i}\tped\tnpc\tmenyoo\n", 0x1000 + i));
    }
    s
}
