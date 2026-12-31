//! The compact layout at the owner's screen sizes (owner 12-11: "Make the UI slightly more compact", "Make sure the UI
//! scales based on user's screen size"): with `ui_scale = auto`, at 1280x720, 1920x1080, 2560x1440, 3840x2160 and the
//! ultrawides 3440x1440 / 2560x1080 (plus 4:3, 5:4 and portrait windows), the rail, stage and panel never overlap,
//! every rail tab, top-bar button, chip, toggle and visible card stays inside its column without overlapping another,
//! captions stay readable, and extra width goes to the stage (the rail and panel keep their design widths).

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;
use cac_ui::theme;

const SIZES: [(u32, u32); 9] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160), (3440, 1440), (2560, 1080), (1024, 768), (1280, 1024), (1080, 1920)];

fn catalog() -> Arc<Catalog> {
    let mut s = String::new();
    let mut id = 1;
    for (cat, n) in [("T-Shirts & Tops", 12), ("Jackets & Coats", 9), ("Shoes", 8), ("Pants", 7), ("Dresses & Jumpsuits", 5), ("Bodysuits & Swimsuits", 4), ("Hats & Caps", 6)] {
        for i in 0..n {
            s.push_str(&format!("{id}\tU\t{cat}\t{cat} {i:02}\tBlack\tkerosene\n"));
            id += 1;
        }
    }
    Arc::new(Catalog::from_tsv(&s).unwrap())
}

fn app_at(w: u32, h: u32) -> (App, Canvas) {
    let backend = MockBackend::new(catalog(), &[], Gender::Female);
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.ui_scale_auto = true;
    let mut cv = Canvas::new(w, h);
    for _ in 0..6 {
        app.frame(&Input { dt_ms: 250, ..Input::default() }, &mut cv);
    }
    (app, cv)
}

fn inside(a: Rect, b: Rect) -> bool {
    a.x >= b.x - 0.5 && a.y >= b.y - 0.5 && a.right() <= b.right() + 0.5 && a.bottom() <= b.bottom() + 0.5
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.right() - 0.5 && b.x < a.right() - 0.5 && a.y < b.bottom() - 0.5 && b.y < a.bottom() - 0.5
}

fn no_overlaps(what: &str, size: (u32, u32), rs: &[Rect]) {
    for (i, a) in rs.iter().enumerate() {
        for b in &rs[i + 1..] {
            assert!(!overlap(*a, *b), "{}x{}: {what} overlap: {a:?} {b:?}", size.0, size.1);
        }
    }
}

#[test]
fn the_layout_fits_without_overlap_at_every_owner_size() {
    for (w, h) in SIZES {
        let (app, _cv) = app_at(w, h);
        let g = app.geo();
        let (s, dw, dh) = app.fit(w, h);
        // the whole design fills the window exactly, at one scale for both axes
        assert!((dw * s - w as f32).abs() < 1.0 && (dh * s - h as f32).abs() < 1.0, "{w}x{h}: design {dw}x{dh} at {s}");
        assert!((g.w - dw).abs() < 0.5 && (g.h - dh).abs() < 0.5);
        // readable captions (theme::MIN_PX_PER_UNIT), except where the window is narrower than the layout's minimum
        if (w as f32) / (h as f32) >= 1.2 {
            assert!(theme::T_CAPTION * s >= 9.5, "{w}x{h}: captions {} px", theme::T_CAPTION * s);
        }
        // three columns side by side, no overlap, the stage not negative
        assert!(g.rail.right() <= g.centre.x + 0.5 && g.centre.right() <= g.panel.x + 0.5, "{w}x{h}: {:?} {:?} {:?}", g.rail, g.centre, g.panel);
        assert!(g.centre.w >= 0.0 && g.panel.right() <= dw + 0.5);
        assert!(g.rail.y >= theme::TOP_BAR_H - 0.5 && g.rail.bottom() <= dh - theme::STATUS_H + 0.5);
        // rail tabs: inside the rail, one under the other
        let tabs: Vec<Rect> = g.tabs.iter().copied().filter(|r| r.w > 0.0).collect();
        assert!(!tabs.is_empty());
        for t in &tabs {
            assert!(inside(*t, g.rail), "{w}x{h}: tab {t:?} outside the rail {:?}", g.rail);
        }
        no_overlaps("tabs", (w, h), &tabs);
        // top bar buttons: in the bar, right of the title block, apart
        let bar = Rect::new(0.0, 0.0, dw, theme::TOP_BAR_H);
        let btns: Vec<Rect> = g.btns.iter().map(|(_, r)| *r).collect();
        for b in &btns {
            assert!(inside(*b, bar), "{w}x{h}: button {b:?} outside the top bar");
            assert!(b.x >= theme::RAIL_W, "{w}x{h}: button {b:?} over the title block");
        }
        no_overlaps("top bar buttons", (w, h), &btns);
        // the browser: search, chips, toggles and the cards in view inside the panel, none on another
        let inner = Rect::new(g.panel.x + theme::PAD - 0.5, g.panel.y, g.panel.w - 2.0 * theme::PAD + 1.0, g.panel.h);
        assert!(inside(g.search, inner), "{w}x{h}: search {:?}", g.search);
        let chips: Vec<Rect> = g.chips.iter().map(|(_, r)| *r).collect();
        for c in &chips {
            assert!(inside(*c, inner), "{w}x{h}: chip {c:?} outside the panel");
        }
        no_overlaps("chips", (w, h), &chips);
        no_overlaps("toggles", (w, h), &g.toggles);
        let cards: Vec<Rect> = g.cards.iter().map(|(_, r)| *r).collect();
        assert!(!cards.is_empty(), "{w}x{h}: no cards laid out");
        for c in &cards {
            assert!(c.x >= inner.x && c.right() <= inner.right(), "{w}x{h}: card {c:?} outside the panel");
        }
        no_overlaps("cards", (w, h), &cards);
        assert!(g.grid.y >= g.count.bottom() - 0.5, "{w}x{h}: grid over the toggles");
    }
}

#[test]
fn extra_width_goes_to_the_stage_not_the_ui() {
    for ((w, h), (ww, wh)) in [((2560, 1440), (3440, 1440)), ((1920, 1080), (2560, 1080))] {
        let (a, _) = app_at(w, h);
        let (b, _) = app_at(ww, wh);
        let (ga, gb) = (a.geo(), b.geo());
        assert_eq!(ga.panel.w, gb.panel.w, "the panel keeps its width");
        assert_eq!(ga.rail.w, gb.rail.w, "the rail keeps its width");
        // ultrawide: the shell stays in a centred 16:9 span and the world shows edge-to-edge in the wings beside it
        // (5e892e3b3), so the extra width becomes the two equal wings, not a wider stage
        assert!((gb.centre.w - ga.centre.w).abs() < 1.5, "the shell keeps its 16:9 width: {} vs {}", gb.centre.w, ga.centre.w);
        let (_, dwb, _) = b.fit(ww, wh);
        assert!(gb.rail.x > 100.0, "the extra width becomes a left wing: {}", gb.rail.x);
        assert!((gb.rail.x - (dwb - gb.panel.right())).abs() < 1.5, "the wings are equal: {} vs {}", gb.rail.x, dwb - gb.panel.right());
        assert_eq!(a.fit(w, h).0, b.fit(ww, wh).0, "same height, same scale");
    }
}

#[test]
fn ui_scale_auto_and_config() {
    // auto: 1.0 from 1080 up; bigger on small screens so captions stay readable
    assert_eq!(theme::auto_ui_scale(1440), 1.0);
    assert_eq!(theme::auto_ui_scale(2160), 1.0);
    assert_eq!(theme::auto_ui_scale(1080), 1.0);
    assert!((theme::auto_ui_scale(720) - 1.2).abs() < 1e-4);
    assert!(theme::auto_ui_scale(200) <= theme::UI_SCALE_MAX);
    // the scale follows the window's height: 4K draws at 1.5 px per unit, 720p (auto) at 0.6
    assert!((theme::fit(3840, 2160, 1.0).0 - 1.5).abs() < 1e-4);
    assert!((theme::fit(1280, 720, theme::auto_ui_scale(720)).0 - 0.6).abs() < 1e-4);
    // a portrait window gets a smaller scale instead of overlapping columns
    let (_, dw, _) = theme::fit(1080, 1920, 1.0);
    assert!(dw >= theme::MIN_DESIGN_W - 0.5);
    // config
    assert_eq!(theme::parse_ui_scale(""), Ok(None));
    assert_eq!(theme::parse_ui_scale("ui_scale = auto"), Ok(None));
    assert_eq!(theme::parse_ui_scale("ui_scale = 1.25 # bigger"), Ok(Some(1.25)));
    assert!(theme::parse_ui_scale("ui_scale = 3").is_err());
    assert!(theme::parse_ui_scale("ui_scale = big").is_err());
}

#[test]
fn the_section_camera_puts_the_character_in_the_middle_of_the_stage() {
    // owner 12-11 "Character is off-center": the shift comes from the laid-out stage, for every lens the views use
    for (w, h) in SIZES {
        let (app, _cv) = app_at(w, h);
        let g = app.geo();
        let cx = (g.centre.x + g.centre.w / 2.0) / g.w;
        let aspect = g.w / g.h;
        for fov in [14.0f32, 32.0, 50.0] {
            let side = theme::stage_side(cx, aspect, fov);
            // where the target lands: a camera moved by side*d to its right sees the target side*d left of its middle
            let half_w = (fov.to_radians() / 2.0).tan() * aspect; // per unit of distance
            let x = 0.5 - side / (2.0 * half_w);
            let stage_l = g.centre.x / g.w;
            let stage_r = g.centre.right() / g.w;
            assert!((x - cx).abs() < 0.02 * (stage_r - stage_l).max(0.05), "{w}x{h} fov {fov}: lands at {x:.3}, stage centre {cx:.3}");
            assert!(x > stage_l && x < stage_r, "{w}x{h}: inside the stage");
        }
    }
    assert_eq!(theme::stage_side(0.5, 16.0 / 9.0, 32.0), 0.0, "a centred stage needs no shift");
    assert!(theme::stage_side(0.4, 16.0 / 9.0, 32.0) > 0.0, "a stage left of the middle shifts the camera right");
}

