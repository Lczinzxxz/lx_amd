//! The camera widget and StagePresenter wired into App, on the mock backend and the software canvas.

use std::sync::Arc;

use cac_core::camera::{CameraKeys, ViewPreset};
use cac_core::models::Kind;
use cac_core::presenter::{CharacterBounds, Focus, Protagonist};
use cac_core::world::CameraMode;
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Tab};
use cac_ui::camera_ui::{CameraAction, Orbit};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "\
1\tU\tHats & Caps\tAlpha Hat\n\
5\tF\tShoes\tBoot\n\
6\tU\tJackets & Coats\tDenim Jacket\n\
7\tU\tHairstyles\tBob\n\
9\tU\tMakeup\tLipstick\n\
10\tF\tShoes\tSneaker\n\
11\tF\tShoes\tSandal\n\
12\tU\tJackets & Coats\tBomber Jacket\n\
13\tU\tJackets & Coats\tRain Coat\n\
14\tU\tMakeup\tBlush\n\
15\tU\tMakeup\tEyeliner\n";
// (a chip needs 3 cards to stand on its own: models::MIN_CHIP_CARDS)

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

fn rig(w: u32, h: u32) -> Rig {
    let catalog = Arc::new(Catalog::from_tsv(CATALOG).unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut r = Rig { app: App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female), cv: Canvas::new(w, h), mouse: None };
    r.app.camera_widget_shown = true; // the buttons are off by default (owner 12-10); these tests exercise them
    r.step(16, |_| {});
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
    fn click_cam(&mut self, a: CameraAction) {
        self.mouse = self.app.camera_btn_pos(a);
        assert!(self.mouse.is_some());
        self.step(16, |i| i.click = true);
        self.mouse = None;
    }
    fn tab(&mut self, t: Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.step(16, |i| i.click = true);
        self.mouse = None;
        self.step(16, |_| {});
    }
}

fn dist(r: &Rig) -> f32 {
    r.app.camera_readout().distance
}

#[test]
fn locked_until_the_studio_is_active_then_live() {
    let mut r = rig(1920, 1080);
    assert!(!r.app.camera_widget().is_ready());
    assert_eq!(r.app.camera_mode(), CameraMode::Gameplay);
    let before = r.app.camera_readout();
    // locked: no button, key, wheel or pad input moves anything
    assert_eq!(r.app.camera_btn_pos(CameraAction::View(ViewPreset::FaceCloseUp)).is_some(), true);
    r.click_cam(CameraAction::View(ViewPreset::FaceCloseUp));
    r.mouse = Some(r.app.stage_point());
    r.run(300, 16, |i| {
        i.wheel = -1.0;
        i.cam_keys = CameraKeys { orbit_left: true, ..Default::default() };
        i.cam_stick = (1.0, 0.0);
    });
    assert_eq!(r.app.camera_readout(), before);
    r.app.set_studio_active(true);
    r.step(16, |_| {});
    assert!(r.app.camera_widget().is_ready());
    assert!(matches!(r.app.camera_mode(), CameraMode::Studio { .. }));
    r.click_cam(CameraAction::View(ViewPreset::FaceCloseUp));
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FaceCloseUp));
    assert_eq!(r.app.camera_readout().focus, Focus::Face);
    r.app.set_studio_active(false);
    assert!(!r.app.camera_widget().is_ready());
    assert_eq!(r.app.camera_mode(), CameraMode::Gameplay);
}

#[test]
fn view_buttons_wheel_keys_stick_and_reset_drive_the_presenter() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    r.run(2000, 16, |_| {});
    r.click_cam(CameraAction::View(ViewPreset::SideLeft));
    r.run(2000, 16, |_| {});
    assert!((r.app.camera_readout().yaw_deg - 90.0).abs() < 2.0, "{}", r.app.camera_readout().yaw_deg);
    // wheel on the stage zooms in (wheel up = negative notches in the app's convention)
    r.mouse = Some(r.app.stage_point());
    let d0 = dist(&r);
    r.run(400, 16, |i| i.wheel = -1.0);
    r.run(600, 16, |_| {});
    assert!(dist(&r) < d0, "{} !< {d0}", dist(&r));
    assert_eq!(r.app.camera_readout().view, None, "manual input leaves the named view");
    // keys and stick orbit through the same path (the keyboard keys only act while the camera has the focus)
    r.mouse = None;
    r.step(16, |i| i.keys = vec![cac_ui::app::Key::StudioFocus]);
    assert_eq!(r.app.focus_target(), cac_ui::app::FocusTarget::Camera);
    let y0 = r.app.camera_readout().yaw_deg;
    r.run(300, 16, |i| i.cam_keys = CameraKeys { orbit_right: true, ..Default::default() });
    let y1 = r.app.camera_readout().yaw_deg;
    assert!((y1 - y0).abs() > 1.0);
    r.run(300, 16, |i| i.cam_stick = (-1.0, 0.0));
    assert!((r.app.camera_readout().yaw_deg - y1).abs() > 1.0);
    // held zoom button zooms, then reset returns to the default view
    let d1 = dist(&r);
    r.mouse = r.app.camera_btn_pos(CameraAction::ZoomOut);
    r.step(16, |i| {
        i.click = true;
        i.mouse_down = true;
    });
    r.run(400, 16, |i| i.mouse_down = true);
    r.mouse = None;
    r.run(400, 16, |_| {});
    assert!(dist(&r) > d1);
    r.click_cam(CameraAction::Reset);
    r.run(3000, 16, |_| {});
    let ro = r.app.camera_readout();
    assert_eq!(ro.view, Some(ViewPreset::FullBody));
    assert!(ro.yaw_deg.abs() < 2.0 && !ro.transitioning);
    let _ = CameraAction::Orbit(Orbit::Left);
}

#[test]
fn drag_on_the_stage_orbits_but_a_drag_from_a_panel_or_button_does_not() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    r.run(2000, 16, |_| {});
    let y0 = r.app.camera_readout().yaw_deg;
    let (x, y) = r.app.stage_point();
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    for k in 1..=10 {
        r.mouse = Some((x + 12.0 * k as f32, y));
        r.step(16, |i| i.mouse_down = true);
    }
    r.step(16, |_| {});
    r.run(500, 16, |_| {});
    assert!((r.app.camera_readout().yaw_deg - y0).abs() > 3.0);
    // a drag that starts on the tab rail never orbits
    let y1 = r.app.camera_readout().yaw_deg;
    let (tx, ty) = r.app.tab_pos(Tab::Hair);
    r.mouse = Some((tx, ty));
    r.step(16, |i| i.mouse_down = true);
    for k in 1..=10 {
        r.mouse = Some((tx + 40.0 * k as f32, ty));
        r.step(16, |i| i.mouse_down = true);
    }
    r.step(16, |_| {});
    r.run(500, 16, |_| {});
    assert_eq!(r.app.camera_readout().yaw_deg, y1);
}

#[test]
fn screen_change_frames_once_and_never_locks() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FullBody)); // Clothing
    r.tab(Tab::Hair);
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::UpperBody));
    r.tab(Tab::Face);
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FaceCloseUp));
    r.tab(Tab::Tattoos);
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FullBody));
    // the player picks another view on the Hair screen: it stays (framed once per change, not every frame)
    r.tab(Tab::Hair);
    r.click_cam(CameraAction::View(ViewPreset::Rear));
    r.run(1500, 16, |_| {});
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::Rear));
    assert!((r.app.camera_readout().yaw_deg.abs() - 180.0).abs() < 2.0);
}

#[test]
fn footwear_and_makeup_categories_frame_feet_and_face_and_auto_frame_off_is_respected() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    r.step(16, |_| {});
    // Shoes chip on Clothing
    let shoes = r.app.chip_pos("Shoes").expect("Shoes chip");
    r.mouse = Some(shoes);
    r.step(16, |i| i.click = true);
    r.mouse = None;
    r.step(16, |_| {});
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FeetInspection));
    // another category leaves feet
    let jk = r.app.chip_pos("Jackets & Coats").expect("chip");
    r.mouse = Some(jk);
    r.step(16, |i| i.click = true);
    r.mouse = None;
    r.step(16, |_| {});
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FullBody));
    // makeup
    r.tab(Tab::Makeup);
    let mk = r.app.chip_pos("Makeup").expect("Makeup chip");
    r.mouse = Some(mk);
    r.step(16, |i| i.click = true);
    r.mouse = None;
    r.step(16, |_| {});
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FaceCloseUp));
    // auto_frame off: screens do not move the camera
    r.app.set_auto_frame(false);
    r.click_cam(CameraAction::View(ViewPreset::Rear));
    r.tab(Tab::Face);
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::Rear));
    r.tab(Tab::Clothing);
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::Rear));
}

#[test]
fn protagonist_and_model_switch_drop_bounds_and_reframe_and_bounds_come_from_input() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    r.run(2000, 16, |_| {});
    assert!(!r.app.camera_readout().bounds_known);
    let d_default = dist(&r);
    // a giant, then a dog, via the input
    r.app.set_character_bounds(CharacterBounds::new(4.0, Some(1.5)));
    r.run(3000, 16, |_| {});
    let d_giant = dist(&r);
    assert!(r.app.camera_readout().bounds_known);
    assert!(d_giant > d_default * 1.5, "{d_giant} vs {d_default}");
    // switching protagonist drops the bounds at once
    r.app.set_protagonist(Protagonist::Jason);
    let ro = r.app.camera_readout();
    assert_eq!(ro.protagonist, Protagonist::Jason);
    assert!(!ro.bounds_known);
    r.run(3000, 16, |_| {});
    assert!((dist(&r) - d_default).abs() < 0.2);
    // an arbitrary model key with a quadruped plan
    r.app.set_character_bounds(CharacterBounds::new(0.6, Some(1.0)));
    r.app.set_model(0xdead_beef, Some(Kind::Animal));
    let ro = r.app.camera_readout();
    assert_eq!(ro.model_key, 0xdead_beef);
    assert!(!ro.bounds_known, "a model change drops the old bounds");
    r.app.set_character_bounds(CharacterBounds::new(0.6, Some(1.0)));
    r.run(3000, 16, |_| {});
    assert!(dist(&r) < d_default, "a small model is framed closer");
    // invalid bounds are rejected by the type
    assert!(CharacterBounds::new(0.0, None).is_none() && CharacterBounds::new(f32::NAN, None).is_none());
}

#[test]
fn transitions_are_deterministic_and_frame_rate_independent() {
    let run = |dt: u32| {
        let mut r = rig(1920, 1080);
        r.app.set_studio_active(true);
        r.run(500, 16, |_| {});
        r.click_cam(CameraAction::View(ViewPreset::FaceCloseUp));
        r.run(1000, dt, |_| {});
        r.app.camera_readout()
    };
    assert_eq!(run(16), run(16));
    let (a, b, c) = (run(16), run(8), run(33));
    for o in [b, c] {
        assert!((a.distance - o.distance).abs() < 0.05, "{} {}", a.distance, o.distance);
        assert!((a.elev_deg - o.elev_deg).abs() < 0.8);
    }
}

#[test]
fn a_huge_frame_gap_is_bounded_and_resize_is_safe() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    r.step(5000, |i| i.cam_stick = (1.0, 1.0));
    let ro = r.app.camera_readout();
    assert!(ro.yaw_deg.is_finite() && ro.distance.is_finite() && ro.distance > 0.0);
    for (w, h) in [(1280u32, 720u32), (640, 360), (1920, 1080), (320, 240), (2560, 1440)] {
        r.cv = Canvas::new(w, h);
        r.run(64, 16, |_| {});
        assert!(r.app.camera_readout().distance.is_finite());
    }
}

#[test]
fn readout_text_reports_what_the_presenter_says() {
    let mut r = rig(1920, 1080);
    r.app.set_studio_active(true);
    r.run(500, 16, |_| {});
    let t = cac_ui::camera_ui::readout_text(&r.app.camera_readout());
    assert!(t.contains("Full body") && t.contains("framing estimated"), "{t}");
    r.app.set_character_bounds(CharacterBounds::new(1.7, None));
    r.mouse = Some(r.app.stage_point());
    r.run(100, 16, |i| i.wheel = -1.0);
    let t = cac_ui::camera_ui::readout_text(&r.app.camera_readout());
    assert!(t.contains("Free camera") && !t.contains("estimated"), "{t}");
}

#[test]
fn conventions_setter_reaches_the_camera_and_drawing_differs_between_live_and_locked() {
    let mut r = rig(1920, 1080);
    let hash = |r: &Rig| r.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
    r.step(16, |_| {});
    let locked = hash(&r);
    r.app.set_studio_active(true);
    r.run(2000, 16, |_| {});
    assert_ne!(hash(&r), locked);
    let mut c = r.app.stage().camera().conv;
    c.drag_x_sign = -c.drag_x_sign;
    r.app.set_camera_conventions(c);
    assert_eq!(r.app.stage().camera().conv.drag_x_sign, c.drag_x_sign);
    let y0 = r.app.camera_readout().yaw_deg;
    let (x, y) = r.app.stage_point();
    r.mouse = Some((x, y));
    r.step(16, |i| i.mouse_down = true);
    r.mouse = Some((x + 80.0, y));
    r.step(16, |i| i.mouse_down = true);
    r.step(16, |_| {});
    r.run(300, 16, |_| {});
    let dy_flipped = r.app.camera_readout().yaw_deg - y0;
    assert!(dy_flipped.abs() > 0.5);
}

#[test]
fn section_camera_mode_makes_the_widget_live_and_queues_its_input() {
    let mut r = rig(1920, 1080);
    assert!(!r.app.camera_widget().is_ready());
    r.app.set_section_cam(true);
    r.step(16, |_| {});
    assert!(r.app.camera_widget().is_ready());
    assert!(!r.app.studio_active());
    // the presenter is not the camera here: Gameplay stays the mode written
    assert_eq!(r.app.camera_mode(), CameraMode::Gameplay);
    r.click_cam(CameraAction::View(ViewPreset::Rear));
    let w = r.app.take_section_cam_input();
    assert!(w.yaw_to.is_some_and(|y| (y - std::f32::consts::PI).abs() < 1e-4));
    assert_eq!(r.app.camera_widget().active, Some(ViewPreset::Rear));
    r.click_cam(CameraAction::View(ViewPreset::FaceCloseUp));
    let w = r.app.take_section_cam_input();
    assert_eq!(w.frame, Some(ViewPreset::FaceCloseUp));
    assert_eq!(w.yaw_to, None);
    // a held zoom-out button zooms out (factor above 1)
    r.mouse = r.app.camera_btn_pos(CameraAction::ZoomOut);
    r.step(16, |i| {
        i.click = true;
        i.mouse_down = true;
    });
    r.run(300, 16, |i| i.mouse_down = true);
    r.mouse = None;
    r.run(200, 16, |_| {});
    assert!(r.app.take_section_cam_input().zoom > 1.05);
    r.click_cam(CameraAction::Reset);
    let w = r.app.take_section_cam_input();
    assert!(w.reset);
    assert_eq!(r.app.camera_widget().active, None);
    // drained: nothing left
    assert!(r.app.take_section_cam_input().is_empty());
    // off again: locked
    r.app.set_section_cam(false);
    assert!(!r.app.camera_widget().is_ready());
}
