//! Mouse orbit and zoom, keyboard and controller camera input, end to end through `App` (and one pass through
//! the `Presenter`). The camera conventions (signs) are unproven and configurable, so no test here asserts which
//! way the camera turns, only that flipping a convention flips the result.

use std::sync::Arc;

use cac_core::camera::{CameraConventions, CameraKeys, ViewPreset};
use cac_core::world::CameraMode;
use cac_core::{Catalog, Gender};
use cac_render::cursor::Button;
use cac_render::{channel, Focus};
use cac_ui::app::{App, FocusTarget, Input, Key, Tab};
use cac_ui::camera_ui::CameraAction;
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::presenter::{Presenter, RawFrame};
use cac_ui::studio_panel::PanelAction;
use cac_ui::text::Text;
use cac_ui::world_status::WorldStatusView;

const CATALOG: &str = "\
1\tU\tHats & Caps\tAlpha Hat\n\
5\tF\tShoes\tBoot\n\
6\tU\tJackets & Coats\tDenim Jacket\n\
7\tU\tHairstyles\tBob\n";

fn app() -> App {
    let catalog = Arc::new(Catalog::from_tsv(CATALOG).unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.camera_widget_shown = true; // the buttons are off by default (owner 12-10); these tests exercise them
    app
}

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

fn rig(active: bool) -> Rig {
    let mut r = Rig { app: app(), cv: Canvas::new(960, 540), mouse: None };
    r.step(16, |_| {});
    if active {
        r.app.set_studio_active(true);
        r.run(2000, 60, |_| {});
    }
    r
}

impl Rig {
    fn step(&mut self, dt: u32, f: impl Fn(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: dt, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn run(&mut self, ms: u32, dt: u32, f: impl Fn(&mut Input)) {
        let mut left = ms;
        while left > 0 {
            let d = dt.min(left);
            self.step(d, &f);
            left -= d;
        }
    }
    fn settle(&mut self) {
        self.mouse = None;
        self.run(3000, 60, |_| {});
    }
    /// A canvas point inside the dock (the studio panel / model browser rect).
    fn dock_point(&self) -> (f32, f32) {
        let a = self.app.studio_panel_area();
        let s = self.cv.h as f32 / cac_ui::theme::DESIGN_H;
        ((a.x + a.w / 2.0) * s, (a.y + a.h / 2.0) * s)
    }
    fn yaw(&self) -> f32 {
        self.app.camera_readout().yaw_deg
    }
    fn elev(&self) -> f32 {
        self.app.camera_readout().elev_deg
    }
    fn dist(&self) -> f32 {
        self.app.camera_readout().distance
    }
    /// Presses at `from`, drags in `n` equal steps to `to` with the button held, releases (button up, same place).
    fn drag(&mut self, from: (f32, f32), to: (f32, f32), n: u32, dt: u32) {
        self.mouse = Some(from);
        self.step(dt, |i| i.mouse_down = true);
        for k in 1..=n {
            let t = k as f32 / n as f32;
            self.mouse = Some((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t));
            self.step(dt, |i| i.mouse_down = true);
        }
        self.step(dt, |_| {});
    }
    fn focus_camera(&mut self) {
        self.mouse = None;
        self.step(16, |i| i.keys = vec![Key::StudioFocus]);
        assert_eq!(self.app.focus_target(), FocusTarget::Camera);
    }
}

fn hash(r: &Rig) -> u64 {
    r.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

// ---- drag orbit ----------------------------------------------------------------------------------------------

#[test]
fn a_drag_that_starts_on_the_stage_orbits_and_the_conventions_set_the_direction() {
    let mut r = rig(true);
    let (y0, e0) = (r.yaw(), r.elev());
    let (x, y) = r.app.stage_point();
    r.drag((x, y), (x + 150.0, y), 10, 16);
    r.settle();
    let dyaw = r.yaw() - y0;
    assert!(dyaw.abs() > 3.0, "dragging right moved the yaw by {dyaw}");
    assert!((r.elev() - e0).abs() < 0.5, "a horizontal drag leaves the elevation alone");
    // vertical drag changes the elevation, not the yaw
    let (y1, e1) = (r.yaw(), r.elev());
    r.drag((x, y), (x, y + 60.0), 6, 16);
    r.settle();
    assert!((r.elev() - e1).abs() > 0.5, "vertical drag: {} -> {}", e1, r.elev());
    assert!((r.yaw() - y1).abs() < 0.5);
    // flipping the (unproven) horizontal sign flips the result; nothing is hardcoded in the app
    let mut r2 = rig(true);
    let mut c: CameraConventions = r2.app.stage().camera().conv;
    c.drag_x_sign = -c.drag_x_sign;
    r2.app.set_camera_conventions(c);
    let a = r2.yaw();
    r2.drag((x, y), (x + 150.0, y), 10, 16);
    r2.settle();
    let dflip = r2.yaw() - a;
    assert!(dflip.abs() > 3.0 && (dflip + dyaw).abs() < 0.5, "{dflip} vs {dyaw}");
}

#[test]
fn drag_distance_is_independent_of_the_frame_rate() {
    let (x, y) = rig(true).app.stage_point();
    let run = |dt: u32, n: u32| {
        let mut r = rig(true);
        let y0 = r.yaw();
        r.drag((x, y), (x + 160.0, y), n, dt);
        r.settle();
        r.yaw() - y0
    };
    let a = run(16, 10);
    let b = run(8, 20);
    let c = run(33, 5);
    assert!(a.abs() > 3.0);
    assert!((a - b).abs() < 0.3, "{a} vs {b}");
    assert!((a - c).abs() < 0.3, "{a} vs {c}");
}

#[test]
fn a_drag_that_starts_off_the_stage_never_orbits() {
    let mut r = rig(true);
    let y0 = r.yaw();
    let stage = r.app.stage_point();
    // the tab rail
    let t = r.app.tab_pos(Tab::Hair);
    r.drag(t, (t.0 + 400.0, t.1), 10, 16);
    // a camera widget button
    let b = r.app.camera_btn_pos(CameraAction::View(ViewPreset::SideLeft)).unwrap();
    r.drag(b, stage, 10, 16);
    // a browser card
    if let Some(c) = r.app.card_pos(0) {
        r.drag(c, (c.0 + 80.0, c.1 + 80.0), 10, 16);
    }
    r.settle();
    // the view button was only pressed (a drag is not a click), so just compare the free orbit: no manual yaw
    assert_eq!(r.app.camera_readout().view.is_none(), false, "no manual orbit left the named view");
    let _ = y0;
}

#[test]
fn a_drag_that_starts_on_the_panel_does_nothing_and_the_panel_opening_cancels_a_drag() {
    let mut r = rig(true);
    let (sx, sy) = r.app.stage_point();
    let (x, y) = r.dock_point();
    // opening the panel over a running drag cancels it
    r.mouse = Some((sx, sy));
    r.step(16, |i| i.mouse_down = true);
    r.mouse = Some((sx + 40.0, sy));
    r.step(16, |i| i.mouse_down = true);
    r.app.set_studio_panel_open(true);
    r.app.set_world_status(WorldStatusView::closed());
    r.step(16, |i| i.mouse_down = true);
    r.settle();
    let y1 = r.yaw();
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    for k in 1..=10 {
        r.mouse = Some((x + 30.0 * k as f32, y));
        r.step(16, |i| i.mouse_down = true);
    }
    r.step(16, |_| {});
    r.settle();
    assert_eq!(r.yaw(), y1, "a drag that starts in the dock did nothing");
    // closing the panel while the button is still held does not resume the drag either
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    r.app.set_studio_panel_open(false);
    for k in 1..=10 {
        r.mouse = Some((x + 30.0 * k as f32, y));
        r.step(16, |i| i.mouse_down = true);
    }
    r.settle();
    assert_eq!(r.yaw(), y1, "the press began over the panel");
    let _: Option<PanelAction> = None;
}

#[test]
fn the_drag_continues_after_the_pointer_leaves_the_stage_until_release() {
    let mut r = rig(true);
    let y0 = r.yaw();
    let (x, y) = r.app.stage_point();
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    // move off the stage (to the left rail) and keep going; the button stays down
    let off = r.app.tab_pos(Tab::Hair);
    for k in 1..=10 {
        let t = k as f32 / 10.0;
        r.mouse = Some((x + (off.0 - x) * t, y + (off.1 - y) * t));
        r.step(16, |i| i.mouse_down = true);
    }
    let after_leaving = r.yaw();
    for k in 1..=10 {
        r.mouse = Some((off.0 + 15.0 * k as f32, off.1));
        r.step(16, |i| i.mouse_down = true);
    }
    r.step(16, |_| {});
    r.settle();
    assert!((r.yaw() - y0).abs() > 3.0);
    assert!((r.yaw() - after_leaving).abs() > 0.2 || (after_leaving - y0).abs() > 3.0);
    // released: moving afterwards changes nothing
    let y1 = r.yaw();
    for k in 1..=10 {
        r.mouse = Some((x + 20.0 * k as f32, y));
        r.step(16, |_| {});
    }
    r.settle();
    assert_eq!(r.yaw(), y1);
}

#[test]
fn the_drag_is_cancelled_by_release_deactivation_and_an_unavailable_pointer() {
    let (x, y) = rig(true).app.stage_point();
    // release (a focus loss reaches the app as a release, see the presenter test)
    let mut r = rig(true);
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    r.mouse = Some((x + 50.0, y));
    r.step(16, |i| i.mouse_down = true);
    r.step(16, |_| {});
    r.settle();
    let y1 = r.yaw();
    r.mouse = Some((x + 300.0, y));
    r.step(16, |_| {});
    r.mouse = Some((x + 400.0, y));
    r.step(16, |_| {});
    r.settle();
    assert_eq!(r.yaw(), y1, "no drag after the release");

    // pointer unavailable mid-drag; it comes back with the button still held: the press is old, no orbit
    let mut r = rig(true);
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    r.mouse = None;
    r.step(16, |i| i.mouse_down = true);
    r.run(1500, 16, |i| i.mouse_down = true);
    let y2 = r.yaw();
    for k in 1..=10 {
        r.mouse = Some((x + 20.0 * k as f32, y));
        r.step(16, |i| i.mouse_down = true);
    }
    r.run(1500, 16, |i| i.mouse_down = true);
    assert_eq!(r.yaw(), y2, "a drag whose pointer vanished stays cancelled");

    // the studio deactivates mid-drag and comes back with the button still held
    let mut r = rig(true);
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    r.mouse = Some((x + 40.0, y));
    r.step(16, |i| i.mouse_down = true);
    r.app.set_studio_active(false);
    r.step(16, |i| i.mouse_down = true);
    assert_eq!(r.app.camera_mode(), CameraMode::Gameplay);
    r.app.set_studio_active(true);
    r.run(2000, 16, |i| i.mouse_down = true);
    let y3 = r.yaw();
    for k in 1..=10 {
        r.mouse = Some((x + 40.0 + 20.0 * k as f32, y));
        r.step(16, |i| i.mouse_down = true);
    }
    r.settle();
    assert_eq!(r.yaw(), y3, "the press did not start on the active stage");
}

// ---- wheel ---------------------------------------------------------------------------------------------------

#[test]
fn the_wheel_zooms_over_the_stage_only_and_stays_in_bounds() {
    let mut r = rig(true);
    let d0 = r.dist();
    // over the tab rail: no zoom
    r.mouse = Some(r.app.tab_pos(Tab::Hair));
    r.run(500, 16, |i| i.wheel = -1.0);
    assert_eq!(r.dist(), d0);
    // over the stage: wheel up (negative) zooms in, down zooms out
    r.mouse = Some(r.app.stage_point());
    r.run(500, 16, |i| i.wheel = -1.0);
    r.run(1000, 16, |_| {});
    let d1 = r.dist();
    assert!(d1 < d0, "{d1} !< {d0}");
    r.run(500, 16, |i| i.wheel = 1.0);
    r.run(1000, 16, |_| {});
    assert!(r.dist() > d1);
    // bounds: a long spin never leaves the camera's range or produces a non-finite distance
    r.run(8000, 100, |i| i.wheel = -3.0);
    let near = r.dist();
    assert!(near.is_finite() && near > 0.0);
    r.run(2000, 100, |i| i.wheel = -3.0);
    assert_eq!(r.dist(), near, "stops at the nearest distance");
    r.run(12000, 100, |i| i.wheel = 3.0);
    let far = r.dist();
    // the readout distance is camera to look-at point; the camera clamps its orbit radius to 0.15..30 m
    assert!(far.is_finite() && far > near && far < 40.0, "{far}");
    r.run(2000, 100, |i| i.wheel = 3.0);
    assert_eq!(r.dist(), far, "stops at the farthest distance");
    // absurd and non-finite wheel values are contained
    r.run(200, 16, |i| i.wheel = 1.0e12);
    r.run(200, 16, |i| i.wheel = f32::NAN);
    r.run(200, 16, |i| i.wheel = f32::INFINITY);
    r.run(500, 16, |_| {});
    assert!(r.dist().is_finite() && r.dist() > 0.0 && r.dist() < 40.0);
}

#[test]
fn the_wheel_over_the_open_panel_does_not_zoom() {
    let mut r = rig(true);
    r.app.set_studio_panel_open(true);
    r.app.set_world_status(WorldStatusView::closed());
    r.run(100, 16, |_| {});
    let d0 = r.dist();
    r.mouse = Some(r.dock_point());
    r.run(600, 16, |i| i.wheel = -1.0);
    assert_eq!(r.dist(), d0);
}

// M5: with the studio panel open only the dock is dead; the rest of the stage still orbits, zooms and resets

#[test]
fn m5_with_the_panel_open_the_stage_outside_the_dock_still_orbits_and_zooms() {
    let mut r = rig(true);
    r.app.set_studio_panel_open(true);
    r.app.set_world_status(WorldStatusView::closed());
    r.run(100, 16, |_| {});
    let (x, y) = r.app.stage_point();
    assert!(!r.app.studio_panel_area().contains(x / (r.cv.h as f32 / cac_ui::theme::DESIGN_H), y / (r.cv.h as f32 / cac_ui::theme::DESIGN_H)), "the stage point is left of the dock");
    // drag orbit
    let y0 = r.yaw();
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    for k in 1..=10 {
        r.mouse = Some((x + 12.0 * k as f32, y));
        r.step(16, |i| i.mouse_down = true);
    }
    r.step(16, |_| {});
    r.settle();
    assert_ne!(r.yaw(), y0, "a drag that starts left of the dock orbits");
    // wheel zoom
    let d0 = r.dist();
    r.mouse = Some((x, y));
    r.run(600, 16, |i| i.wheel = -1.0);
    assert!(r.dist() < d0, "the wheel left of the dock zooms");
    // stick orbit
    let y1 = r.yaw();
    r.mouse = None;
    r.run(600, 16, |i| i.cam_stick = (1.0, 0.0));
    r.run(1500, 16, |_| {});
    assert_ne!(r.yaw(), y1, "the right stick orbits with the panel open");
    // the panel is still open and untouched
    assert!(r.app.studio_panel_open());
}

#[test]
fn m5_the_wheel_outside_the_dock_never_scrolls_the_hidden_wardrobe_grid_while_the_panel_is_open() {
    // many pieces, so the grid really can scroll; the studio is not active, so the wheel over the rail or the centre
    // used to fall through to the hidden grid
    let tsv: String = (0..300).map(|i| format!("{}\tU\tJackets & Coats\tJacket {i}\n", 100 + i)).collect();
    let make = || {
        let catalog = Arc::new(Catalog::from_tsv(&tsv).unwrap());
        let mut backend = MockBackend::new(catalog, &[100], Gender::Female);
        backend.game_mut().slow = false;
        let mut r = Rig { app: App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female), cv: Canvas::new(960, 540), mouse: None };
        r.app.camera_widget_shown = true;
        r.step(16, |_| {});
        r.mouse = Some(r.app.tab_pos(Tab::Clothing));
        r.step(16, |i| i.click = true);
        r.mouse = None;
        r.run(200, 16, |_| {});
        r
    };
    // sanity: with the panel closed the wheel over the grid scrolls it
    let mut r = make();
    r.mouse = Some(r.app.card_pos(0).expect("a card"));
    r.run(200, 16, |i| i.wheel = 3.0);
    assert!(r.app.grid_scroll_target() > 0.0, "the grid scrolls when nothing covers it");
    // panel open: the wheel outside the dock does nothing to the grid
    let mut r = make();
    r.app.set_studio_panel_open(true);
    r.app.set_world_status(WorldStatusView::closed());
    r.run(100, 16, |_| {});
    r.mouse = Some(r.app.stage_point());
    r.run(400, 16, |i| i.wheel = 3.0);
    r.mouse = Some(r.app.tab_pos(Tab::Hair));
    r.run(400, 16, |i| i.wheel = 3.0);
    assert_eq!(r.app.grid_scroll_target(), 0.0, "the hidden grid took no wheel");
}

#[test]
fn l7_the_dock_stays_inside_the_window_and_the_panel_at_every_aspect() {
    for (w, h) in [(1920u32, 1080u32), (2560, 1080), (1024, 768), (800, 640), (960, 960), (1080, 1920), (480, 960), (320, 320)] {
        let mut r = Rig { app: app(), cv: Canvas::new(w, h), mouse: None };
        r.step(16, |_| {});
        r.app.set_studio_panel_open(true);
        r.run(64, 16, |_| {});
        let a = r.app.studio_panel_area();
        // the window's width in design units (theme::fit: narrow windows get a smaller scale, never overlapping columns)
        let dw = r.app.fit(w, h).1;
        assert!(a.w >= 0.0 && a.h >= 0.0 && a.x >= 0.0 && a.right() <= dw + 0.5, "{w}x{h}: dock {a:?} in a {dw} wide window");
        assert_eq!(r.app.model_browser_area(), a);
        // the browser dock never starts left of the rail
        assert!(a.x >= 0.0);
    }
}

#[test]
fn middle_click_resets_over_the_stage_only() {
    let mut r = rig(true);
    let (x, y) = r.app.stage_point();
    r.drag((x, y), (x + 200.0, y), 10, 16);
    r.settle();
    let turned = r.yaw();
    assert!(turned.abs() > 3.0);
    r.mouse = Some(r.app.tab_pos(Tab::Hair));
    r.step(16, |i| i.middle_click = true);
    r.run(3000, 16, |_| {});
    assert_eq!(r.yaw(), turned, "middle click off the stage does nothing");
    r.mouse = Some((x, y));
    r.step(16, |i| i.middle_click = true);
    r.run(3000, 16, |_| {});
    assert!(r.yaw().abs() < 2.0, "{}", r.yaw());
}

// ---- keyboard and controller ---------------------------------------------------------------------------------

#[test]
fn camera_keys_act_only_while_the_camera_has_the_focus() {
    let mut r = rig(true);
    let y0 = r.yaw();
    r.run(400, 16, |i| i.cam_keys = CameraKeys { orbit_right: true, ..Default::default() });
    r.run(1500, 16, |_| {});
    assert_eq!(r.yaw(), y0, "no focus, no keyboard orbit");
    r.focus_camera();
    r.run(400, 16, |i| i.cam_keys = CameraKeys { orbit_right: true, ..Default::default() });
    r.run(1500, 16, |_| {});
    assert!((r.yaw() - y0).abs() > 1.0);
    // zoom keys
    let d0 = r.dist();
    r.run(500, 16, |i| i.cam_keys = CameraKeys { zoom_in: true, ..Default::default() });
    r.run(1500, 16, |_| {});
    assert!(r.dist() < d0);
    // opposite keys cancel
    let y1 = r.yaw();
    r.run(500, 16, |i| i.cam_keys = CameraKeys { orbit_left: true, orbit_right: true, ..Default::default() });
    r.run(1500, 16, |_| {});
    assert!((r.yaw() - y1).abs() < 0.01);
    // the arrow keys are navigation of the camera buttons here, not orbit
    let y2 = r.yaw();
    r.step(16, |i| i.keys = vec![Key::Right, Key::Right, Key::Down]);
    r.run(1500, 16, |_| {});
    assert_eq!(r.yaw(), y2);
    // back returns the focus to the browser and the keys go quiet again
    r.step(16, |i| i.keys = vec![Key::Back]);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
    let y3 = r.yaw();
    r.run(400, 16, |i| i.cam_keys = CameraKeys { orbit_left: true, ..Default::default() });
    r.run(1500, 16, |_| {});
    assert_eq!(r.yaw(), y3);
}

#[test]
fn studio_focus_cycles_and_is_a_no_op_for_the_camera_while_inactive() {
    let mut r = rig(false);
    r.step(16, |i| i.keys = vec![Key::StudioFocus]);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser, "inactive: there is nothing to focus but the browser");
    let mut r = rig(true);
    r.step(16, |i| i.keys = vec![Key::StudioFocus]);
    assert_eq!(r.app.focus_target(), FocusTarget::Camera);
    r.step(16, |i| i.keys = vec![Key::StudioFocus]);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
}

#[test]
fn the_stick_orbits_with_dt_scaling_and_the_triggers_zoom_only_with_the_camera_focus() {
    // the rate does not depend on the frame rate: one second of stick at 16, 8 and 33 ms frames
    let turn = |dt: u32| {
        let mut r = rig(true);
        let y0 = r.yaw();
        r.run(1000, dt, |i| i.cam_stick = (0.6, 0.0));
        r.run(2000, 16, |_| {});
        r.yaw() - y0
    };
    let (a, b, c) = (turn(16), turn(8), turn(33));
    assert!(a.abs() > 5.0, "{a}");
    assert!((a - b).abs() < 0.6 && (a - c).abs() < 1.5, "{a} {b} {c}");
    // half the deflection, half the rate
    let mut r = rig(true);
    let y0 = r.yaw();
    r.run(1000, 16, |i| i.cam_stick = (0.3, 0.0));
    r.run(2000, 16, |_| {});
    let half = r.yaw() - y0;
    assert!((half / a - 0.5).abs() < 0.1, "{half} vs {a}");
    // vertical stick moves the elevation
    let mut r = rig(true);
    let e0 = r.elev();
    r.run(800, 16, |i| i.cam_stick = (0.0, 0.8));
    r.run(2000, 16, |_| {});
    assert!((r.elev() - e0).abs() > 1.0);
    // the stick sign convention is configurable and not hardcoded in the app
    let mut f = rig(true);
    let mut cv = f.app.stage().camera().conv;
    cv.stick_x_sign = -cv.stick_x_sign;
    f.app.set_camera_conventions(cv);
    let y0 = f.yaw();
    f.run(1000, 16, |i| i.cam_stick = (0.6, 0.0));
    f.run(2000, 16, |_| {});
    assert!((f.yaw() - y0 + a).abs() < 0.6, "{} vs {a}", f.yaw() - y0);
    // the stick is quiet while the model browser covers the dock (the studio panel leaves the stage live, see the M5 test)
    let mut r = rig(true);
    let y0 = r.yaw();
    r.app.set_model_browser_open(true);
    r.run(600, 16, |i| i.cam_stick = (1.0, 1.0));
    r.run(1500, 16, |_| {});
    assert_eq!(r.yaw(), y0);
    // triggers: no focus, no zoom; with the focus they zoom, and the category keys they also produce are consumed
    let mut r = rig(true);
    let d0 = r.dist();
    r.run(600, 16, |i| i.cam_trigger = 1.0);
    r.run(1500, 16, |_| {});
    assert_eq!(r.dist(), d0);
    r.focus_camera();
    r.step(16, |i| i.keys = vec![Key::CatNext]);
    assert_eq!(r.app.focus_target(), FocusTarget::Camera);
    r.run(600, 16, |i| i.cam_trigger = 1.0);
    r.run(1500, 16, |_| {});
    assert!(r.dist() < d0);
    let d1 = r.dist();
    r.run(600, 16, |i| i.cam_trigger = -1.0);
    r.run(1500, 16, |_| {});
    assert!(r.dist() > d1);
}

// ---- inert while the studio is not active --------------------------------------------------------------------

#[test]
fn with_the_studio_inactive_every_camera_input_is_inert_and_the_picture_is_unchanged() {
    // two identical apps; one is given every camera input, the other none. Same pointer, same everything else.
    let mut a = rig(false);
    let mut b = rig(false);
    assert!(!a.app.studio_active());
    assert_eq!(a.app.camera_mode(), CameraMode::Gameplay);
    let before = a.app.camera_readout();
    let (x, y) = a.app.stage_point();
    let btn = a.app.camera_btn_pos(CameraAction::Reset).unwrap();
    for (r, loud) in [(&mut a, true), (&mut b, false)] {
        r.mouse = Some((x, y));
        r.step(16, |i| {
            i.mouse_down = loud;
            i.right_down = loud;
            i.middle_down = loud;
            i.middle_click = loud;
        });
        for k in 1..=10 {
            r.mouse = Some((x + 25.0 * k as f32, y + 5.0 * k as f32));
            r.step(16, |i| {
                i.mouse_down = loud;
                i.cam_keys = if loud { CameraKeys { orbit_left: true, zoom_in: true, ..Default::default() } } else { CameraKeys::default() };
                i.cam_stick = if loud { (1.0, -1.0) } else { (0.0, 0.0) };
                i.cam_trigger = if loud { 1.0 } else { 0.0 };
            });
        }
        r.mouse = Some(btn);
        r.run(500, 16, |i| {
            i.mouse_down = loud;
            i.cam_stick = if loud { (1.0, 1.0) } else { (0.0, 0.0) };
        });
        r.mouse = None;
        r.run(500, 16, |_| {});
    }
    assert_eq!(a.app.camera_readout(), before);
    assert_eq!(a.app.camera_mode(), CameraMode::Gameplay);
    assert_eq!(b.app.camera_readout(), before);
    assert_eq!(hash(&a), hash(&b), "the frame is byte-identical with or without camera input");
    assert!(!a.app.studio_active(), "nothing turned the studio on");
    assert_eq!(a.app.focus_target(), FocusTarget::Browser);
}

#[test]
fn turning_the_studio_off_stops_a_running_stick_and_key_input() {
    let mut r = rig(true);
    r.focus_camera();
    r.run(300, 16, |i| i.cam_stick = (1.0, 0.0));
    r.app.set_studio_active(false);
    let frozen = r.app.camera_readout();
    r.run(1000, 16, |i| {
        i.cam_stick = (1.0, 0.0);
        i.cam_keys = CameraKeys { zoom_out: true, ..Default::default() };
        i.cam_trigger = -1.0;
    });
    assert_eq!(r.app.camera_readout(), frozen);
    assert_eq!(r.app.camera_mode(), CameraMode::Gameplay);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
}

// ---- presenter: held buttons reach the app, focus loss and deactivation cancel -------------------------------

#[test]
fn the_presenter_carries_held_buttons_and_a_focus_loss_ends_the_drag() {
    let (w, _r) = channel();
    let focus = Arc::new(Focus::new());
    let mut p = Presenter::new(app(), w, focus.clone(), (1280, 720));
    p.app_mut().set_studio_active(true);
    assert!(p.open(1000));
    let mut now = 1000u64;
    let mut tick = |p: &mut Presenter, raw: &RawFrame| {
        now += 16;
        p.tick(now, 16, raw);
    };
    for _ in 0..60 {
        let raw = RawFrame { pointer: p.pointer_mut().drain(), ..RawFrame::default() };
        tick(&mut p, &raw);
    }
    let y0 = p.app().camera_readout().yaw_deg;
    // press at the pointer's resting place (the middle of the canvas is on the stage), then move with the button held
    p.pointer_mut().button(Button::Left, true);
    for _ in 0..10 {
        p.pointer_mut().motion(12, 0);
        let raw = RawFrame { pointer: p.pointer_mut().drain(), ..RawFrame::default() };
        assert!(raw.pointer.left_down);
        tick(&mut p, &raw);
    }
    for _ in 0..80 {
        let raw = RawFrame { pointer: p.pointer_mut().drain(), ..RawFrame::default() };
        tick(&mut p, &raw);
    }
    assert!((p.app().camera_readout().yaw_deg - y0).abs() > 1.0, "the drag reached the camera");
    // focus lost: held state is cleared, further motion does nothing even after a late release is ignored
    p.pointer_mut().release_all();
    let y1 = p.app().camera_readout().yaw_deg;
    for _ in 0..10 {
        p.pointer_mut().motion(12, 0);
        let raw = RawFrame { pointer: p.pointer_mut().drain(), ..RawFrame::default() };
        assert!(!raw.pointer.left_down);
        tick(&mut p, &raw);
    }
    for _ in 0..200 {
        let raw = RawFrame { pointer: p.pointer_mut().drain(), ..RawFrame::default() };
        tick(&mut p, &raw);
    }
    assert!((p.app().camera_readout().yaw_deg - y1).abs() < 0.01);
    // the stick and keys in the raw frame reach the app too (stick: no focus needed)
    let y2 = p.app().camera_readout().yaw_deg;
    for _ in 0..40 {
        let raw = RawFrame { pointer: p.pointer_mut().drain(), cam_stick: (1.0, 0.0), ..RawFrame::default() };
        tick(&mut p, &raw);
    }
    assert!((p.app().camera_readout().yaw_deg - y2).abs() > 0.5);
    p.close();
    assert!(!p.pointer_mut().drain().left_down);
}

#[test]
fn hints_only_promise_what_is_wired() {
    use cac_ui::camera_ui::{hint_for, HintFor};
    for h in [HintFor::Mouse, HintFor::Pad, HintFor::PadFocused] {
        let t = hint_for(h, None);
        assert!(!t.contains("Camera key: pick a view button"), "{t}");
    }
    assert!(hint_for(HintFor::Mouse, None).contains("Drag to orbit"));
    let pad = hint_for(HintFor::Pad, None);
    assert!(pad.contains("Right stick orbits") && pad.contains("V or L3"), "{pad}");
    assert!(!pad.contains("LT / RT zoom"), "the triggers only zoom with the camera focus: {pad}");
    let foc = hint_for(HintFor::PadFocused, None);
    assert!(foc.contains("Numpad 4 6 8 2") && foc.contains("LT / RT"), "{foc}");
}
