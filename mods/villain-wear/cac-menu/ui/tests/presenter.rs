//! The UI side of the overlay end to end on the mock backend: ownership, published canvases, resize, watchdog,
//! shutdown. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_render::cursor::PointerFrame;
use cac_render::{channel, Focus, Owner, Reader};
use cac_ui::app::{App, Tab};
use cac_ui::mock::MockBackend;
use cac_ui::presenter::{Presenter, RawFrame};
use cac_ui::text::Text;

fn rig() -> Option<(Presenter, Reader, Arc<Focus>)> {
    let tx = Text::load_system().ok()?;
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n2\tU\tShoes\tBoot\n").unwrap());
    let mut backend = MockBackend::new(catalog, &[], Gender::Female);
    backend.game_mut().slow = false;
    let (w, r) = channel();
    let focus = Arc::new(Focus::new());
    let app = App::new(Box::new(backend), tx, Gender::Female);
    Some((Presenter::new(app, w, focus.clone(), (960, 540)), r, focus))
}

fn idle() -> RawFrame {
    RawFrame::default()
}

#[test]
fn closed_means_nothing_is_drawn_published_or_owned() {
    let Some((mut p, mut r, focus)) = rig() else { return };
    for t in 0..30 {
        assert!(!p.tick(t * 16, 16, &idle()));
    }
    assert!(r.acquire().is_none());
    assert!(!r.visible());
    assert_eq!(focus.owner(1000), Owner::Game);
}

#[test]
fn opening_publishes_exact_size_premultiplied_frames_with_a_transparent_centre() {
    let Some((mut p, mut r, focus)) = rig() else { return };
    r.report_target(1280, 720);
    assert!(p.open(0));
    assert!(r.visible() && focus.owner(10) == Owner::Studio);
    assert!(p.tick(16, 16, &idle()));
    let f = r.acquire().expect("a frame");
    assert_eq!((f.w, f.h), (1280, 720));
    assert!(f.dirty.is_full());
    // the middle of the screen is the game: fully transparent, and premultiplied pixels never exceed alpha
    let (cx, cy) = (640usize, 360usize);
    let i = (cy * 1280 + cx) * 4;
    assert_eq!(&f.pixels[i..i + 4], &[0, 0, 0, 0], "the centre shows the game");
    assert!(f.pixels.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
    // a panel is there (right side, opaque enough)
    let j = (400 * 1280 + 1100) * 4;
    assert!(f.pixels[j + 3] > 200);
}

#[test]
fn an_unchanged_ui_publishes_nothing_and_the_pointer_moves_only_what_it_touches() {
    let Some((mut p, mut r, _)) = rig() else { return };
    r.report_target(960, 540);
    p.open(0);
    let mut now = 0;
    for _ in 0..20 {
        now += 16;
        p.tick(now, 16, &idle());
    }
    r.acquire();
    let before = p.published;
    for _ in 0..20 {
        now += 16;
        p.tick(now, 16, &idle());
    }
    assert_eq!(p.published, before, "a still studio costs the renderer nothing");
    p.pointer_mut().motion(60, 40);
    let raw = RawFrame { pointer: PointerFrame { pos: Some(p.pointer_mut().position()), ..PointerFrame::default() }, ..RawFrame::default() };
    now += 16;
    assert!(p.tick(now, 16, &raw), "a moved pointer changes the picture");
    let f = r.acquire().unwrap();
    assert!(!f.dirty.is_full(), "but only a small part of it");
    assert!(f.dirty.rects().iter().all(|q| q.area() < 960 * 540 / 4), "{:?}", f.dirty.rects());
}

#[test]
fn the_backbuffer_size_the_renderer_reports_is_the_canvas_size() {
    let Some((mut p, mut r, _)) = rig() else { return };
    r.report_target(800, 450);
    p.open(0);
    p.tick(16, 16, &idle());
    assert_eq!(r.acquire().map(|f| (f.w, f.h)), Some((800, 450)));
    r.report_target(1024, 576);
    p.tick(32, 16, &idle());
    let f = r.acquire().expect("a frame at the new size");
    assert_eq!((f.w, f.h), (1024, 576));
    assert!(f.dirty.is_full(), "a resize is a full upload");
}

#[test]
fn a_stalled_ui_loses_input_and_the_studio_closes_itself() {
    let Some((mut p, r, focus)) = rig() else { return };
    r.report_target(640, 360);
    p.open(0);
    assert!(p.tick(100, 16, &idle()));
    // the UI thread goes quiet for longer than the watchdog
    assert_eq!(focus.owner(100 + cac_render::focus::WATCHDOG_MS + 5), Owner::Game);
    assert!(!p.tick(2000, 16, &idle()));
    assert!(!p.is_open() && !r.visible());
}

#[test]
fn closing_drops_a_trial_and_hands_everything_back() {
    let Some((mut p, r, focus)) = rig() else { return };
    r.report_target(1280, 720);
    p.open(0);
    let mut now = 0u64;
    let mut frame = |p: &mut Presenter, raw: &RawFrame| {
        now += 16;
        p.tick(now, 16, raw);
    };
    for _ in 0..5 {
        frame(&mut p, &idle());
    }
    // click the Clothing tab area is the default; hover the first card by moving the pointer to its centre
    let neutral = RawFrame { pointer: PointerFrame { pos: Some((1.0, 1.0)), ..PointerFrame::default() }, ..RawFrame::default() };
    frame(&mut p, &neutral);
    let pos = p.app().card_pos(0).expect("a card");
    let raw = RawFrame { pointer: PointerFrame { pos: Some(pos), ..PointerFrame::default() }, ..RawFrame::default() };
    for _ in 0..60 {
        frame(&mut p, &raw);
    }
    assert!(p.app().status_view().preview.is_some(), "the studio is trying a piece on");
    p.close();
    assert_eq!(focus.owner(now + 1), Owner::Game);
    assert!(!r.visible());
    assert!(!p.tick(now + 16, 16, &idle()), "closed: no more frames");
    let _ = Tab::Clothing;
}

#[test]
fn shutdown_is_final_and_a_dead_renderer_closes_the_studio() {
    let Some((mut p, r, focus)) = rig() else { return };
    p.open(0);
    p.tick(16, 16, &idle());
    r.close(); // the renderer went away
    assert!(!p.tick(32, 16, &idle()));
    assert!(!p.is_open());
    p.shutdown();
    assert!(!p.open(100), "no input after shutdown");
    assert_eq!(focus.owner(101), Owner::Game);
}

#[test]
fn idle_frames_are_skipped_but_time_still_passes() {
    // Experiment 4 finding 5: every tick redrew the whole canvas, even with nothing happening
    let Some((mut p, _r, _focus)) = rig() else { return };
    assert!(p.open(0));
    let mut t = 0;
    for _ in 0..10 {
        t += 8;
        p.tick(t, 8, &idle());
    }
    let settled = p.drawn;
    for _ in 0..50 {
        t += 8;
        p.tick(t, 8, &idle());
    }
    // 400 ms idle: at most one frame per IDLE_FRAME_MS, not 50
    let idle_frames = p.drawn - settled;
    assert!(idle_frames <= 400 / cac_ui::presenter::IDLE_FRAME_MS as u64 + 1, "{idle_frames} frames drawn while idle");
    assert!(idle_frames >= 1, "an idle studio still draws now and then");
    // any input draws at once
    let before = p.drawn;
    let mut moved = idle();
    moved.pointer.pos = Some((100.0, 100.0));
    p.tick(t + 8, 8, &moved);
    assert_eq!(p.drawn, before + 1);
    let mut key = idle();
    key.keys.push(cac_ui::app::Key::Down);
    p.tick(t + 16, 8, &key);
    assert_eq!(p.drawn, before + 2);
}

#[test]
fn the_wheel_takes_input_draws_only_the_wheel_and_gives_everything_back() {
    use cac_ui::anim_wheel::{hints, WheelView};
    let Some((mut p, mut r, focus)) = rig() else { return };
    r.report_target(1280, 720);
    assert!(p.open_wheel(0));
    assert!(p.wheel_open() && !p.is_open());
    assert!(r.visible() && focus.owner(1) == Owner::Studio);
    assert!(p.wheel_alive(5));
    let v = WheelView { title: "Dances".into(), labels: vec!["Rock".into(), "Latin".into()], sel: Some(1), hints: hints(false, false), ..WheelView::default() };
    assert!(p.draw_wheel(&v));
    let f = r.acquire().expect("a frame");
    assert_eq!((f.w, f.h), (1280, 720));
    assert_eq!(&f.pixels[0..4], &[0, 0, 0, 0], "the corner shows the game");
    assert!(f.pixels[(360 * 1280 + 640) * 4 + 3] > 200, "the centre is the wheel's Stop");
    // a studio tick does nothing while only the wheel shows
    assert!(!p.tick(10, 10, &idle()));
    // the watchdog takes input back from a silent wheel
    assert!(!p.wheel_alive(5 + cac_render::focus::WATCHDOG_MS + 10));
    assert!(!p.wheel_open() && !r.visible() && focus.owner(2000) == Owner::Game);
    // the studio opening closes a wheel first
    assert!(p.open_wheel(3000));
    assert!(p.open(3001));
    assert!(!p.wheel_open() && p.is_open());
    assert!(!p.open_wheel(3002), "no wheel over the studio");
    p.close();
    assert!(p.open_wheel(4000));
    p.close_wheel();
    assert!(!r.visible() && focus.owner(4001) == Owner::Game);
}

#[test]
fn the_passive_wheel_shows_without_taking_input() {
    use cac_ui::anim_wheel::{game_hints, WheelView};
    let Some((mut p, r, focus)) = rig() else { return };
    r.report_target(1280, 720);
    assert!(p.show_wheel_passive());
    assert!(p.wheel_open() && r.visible());
    assert_eq!(focus.owner(1), Owner::Game, "the game keeps its input (LB holds its wheel open)");
    // no heartbeat needed: the watchdog has nothing to take back
    assert!(p.wheel_alive(5 + cac_render::focus::WATCHDOG_MS + 10));
    let v = WheelView { title: "Favourites".into(), labels: vec!["Rock".into()], hints: game_hints(false), game: true, ..WheelView::default() };
    assert!(p.draw_wheel(&v));
    p.close_wheel();
    assert!(!p.wheel_open() && !r.visible() && focus.owner(6000) == Owner::Game);
    // a passive page becomes a wheel that takes input when asked
    assert!(p.show_wheel_passive());
    assert!(p.open_wheel(7000));
    assert_eq!(focus.owner(7001), Owner::Studio);
    p.close_wheel();
    assert_eq!(focus.owner(7002), Owner::Game);
    // never over the studio
    assert!(p.open(8000));
    assert!(!p.show_wheel_passive());
}

#[test]
fn clean_hides_the_overlay_but_the_studio_keeps_working_and_ends_on_close() {
    let Some((mut p, r, focus)) = rig() else { return };
    p.set_clean(true);
    assert!(!p.is_clean(), "closed: nothing to hide");
    assert!(p.open(0));
    p.set_clean(true);
    assert!(p.is_clean() && !r.visible());
    assert!(p.tick(16, 16, &idle()) || p.is_open(), "still ticking");
    assert_eq!(focus.owner(20), Owner::Studio, "input stays with the studio");
    p.set_clean(false);
    assert!(r.visible());
    p.set_clean(true);
    p.close();
    assert!(!p.is_clean() && !r.visible());
    assert!(p.open(100));
    assert!(r.visible(), "the next opening shows the studio");
}
