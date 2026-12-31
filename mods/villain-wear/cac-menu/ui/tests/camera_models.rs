//! The camera widget, orbit, zoom and framing feeding `StagePresenter` for BOTH protagonists and arbitrary models
//! (the model browser's selection), with unknown bounds falling back to the default framing and saying so, the
//! requested versus applied readout, and the camera staying out of the way while the model browser owns the dock.

use std::sync::Arc;

use cac_core::camera::ViewPreset;
use cac_core::models::{Kind, ModelCatalog, JASON_KEY, LUCIA_KEY, VICKI_KEY};
use cac_core::presenter::{BodyPlan, CharacterBounds, Protagonist};
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key};
use cac_ui::camera_ui::{self, CameraAction, ANGLE_ROW, FRAMING_ROW};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::model_browser::Target as BT;
use cac_ui::text::Text;

const MODELS: &str = "# c\n\
    0x63073d1ee4a0783a\tcs_vicki\tVicki\tped\tnpc\tkerosene,menyoo\n\
    0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
    0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
    0x0000000000000044\tcrm_dog_01\tDog\tanimal\tAnimals/Mammals/Land\tmenyoo\n\
    0x0000000000000045\tcs_zed\tZed\tped\tnpc\tmenyoo\n";
const DOG: u64 = 0x44;
const ZED: u64 = 0x45;
const GIANT: u64 = 0x99;

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

fn rig() -> Rig {
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n6\tU\tJackets & Coats\tDenim Jacket\n").unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.camera_widget_shown = true;
    app.set_model_catalog(&ModelCatalog::from_tsv(MODELS).unwrap());
    let mut r = Rig { app, cv: Canvas::new(640, 360), mouse: None };
    r.step(16, |_| {});
    r
}

impl Rig {
    fn step(&mut self, dt: u32, f: impl FnOnce(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: dt, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn settle(&mut self) {
        for _ in 0..40 {
            self.step(64, |_| {});
        }
    }
    fn click_cam(&mut self, a: CameraAction) {
        self.mouse = self.app.camera_btn_pos(a);
        assert!(self.mouse.is_some());
        self.step(16, |i| i.click = true);
        self.mouse = None;
        self.step(16, |_| {});
    }
    fn click_at(&mut self, p: (f32, f32)) {
        self.mouse = Some(p);
        self.step(16, |i| i.click = true);
        self.mouse = None;
        self.step(16, |_| {});
    }
    fn drag_on_stage(&mut self, dx: f32) {
        let p = self.app.stage_point();
        self.mouse = Some(p);
        self.step(16, |i| i.mouse_down = true);
        for k in 1..=12 {
            self.mouse = Some((p.0 + dx * k as f32 / 12.0, p.1));
            self.step(16, |i| i.mouse_down = true);
        }
        self.mouse = None;
        self.step(16, |_| {});
        self.settle();
    }
}

fn bounds(h: f32) -> Option<CharacterBounds> {
    CharacterBounds::new(h, Some(h * 0.4))
}

type Case = (Protagonist, u64, Option<Kind>, f32, BodyPlan);

fn cases() -> Vec<Case> {
    vec![
        (Protagonist::Lucia, LUCIA_KEY, Some(Kind::Player), 1.70, BodyPlan::Upright),
        (Protagonist::Jason, JASON_KEY, Some(Kind::Player), 1.85, BodyPlan::Upright),
        // appearance replacement: the lead's rig wearing another look (protagonist stays, model is the look's)
        (Protagonist::Lucia, VICKI_KEY, Some(Kind::Ped), 1.65, BodyPlan::Upright),
        (Protagonist::Jason, ZED, Some(Kind::Ped), 1.80, BodyPlan::Upright),
        (Protagonist::Lucia, DOG, Some(Kind::Animal), 0.55, BodyPlan::Quadruped),
        // an uncatalogued model of any size: no kind, a giant
        (Protagonist::Jason, GIANT, None, 4.5, BodyPlan::Upright),
    ]
}

#[test]
fn presets_orbit_zoom_and_framing_feed_the_presenter_for_both_leads_and_arbitrary_models() {
    let mut full = vec![];
    for (who, key, kind, h, plan) in cases() {
        let mut r = rig();
        r.app.set_studio_active(true);
        r.app.set_character(who, key, kind);
        r.app.set_character_bounds(bounds(h));
        r.settle();
        let ro = r.app.camera_readout();
        assert_eq!((ro.protagonist, ro.model_key, ro.plan, ro.bounds_known), (who, key, plan, true), "{key:#x}");
        // every one of the 9 preset buttons is a request that reaches the presenter
        for v in ANGLE_ROW.iter().chain(FRAMING_ROW.iter()) {
            r.click_cam(CameraAction::View(*v));
            assert_eq!(r.app.camera_readout().view, Some(*v), "{key:#x}: {v:?}");
        }
        // framing: face is closer than full body, and the distance is finite and positive
        r.click_cam(CameraAction::View(ViewPreset::FullBody));
        r.settle();
        let d_full = r.app.camera_readout().distance;
        r.click_cam(CameraAction::View(ViewPreset::FaceCloseUp));
        r.settle();
        let d_face = r.app.camera_readout().distance;
        assert!(d_full.is_finite() && d_face.is_finite() && d_face > 0.0 && d_face < d_full, "{key:#x}: face {d_face} full {d_full}");
        full.push((h, d_full));
        // zoom: the wheel on the stage changes the distance
        r.click_cam(CameraAction::View(ViewPreset::FullBody));
        r.settle();
        let d0 = r.app.camera_readout().distance;
        r.mouse = Some(r.app.stage_point());
        for _ in 0..20 {
            r.step(16, |i| i.wheel = -1.0);
        }
        r.mouse = None;
        r.settle();
        assert!(r.app.camera_readout().distance < d0, "{key:#x}: zoom in");
        // orbit: a drag on the stage turns the camera and drops the named view
        let yaw0 = r.app.camera_readout().yaw_deg;
        r.drag_on_stage(300.0);
        assert!((r.app.camera_readout().yaw_deg - yaw0).abs() > 1.0, "{key:#x}: a drag orbits");
        assert_eq!(r.app.camera_readout().view, None, "{key:#x}: moving by hand leaves the named view");
        // Reset recentres
        r.click_cam(CameraAction::Reset);
        r.settle();
        assert!(r.app.camera_readout().yaw_deg.abs() < 2.0 || r.app.camera_readout().view.is_some());
    }
    // the framing follows the measured size: any positive height fits (a dog is nearer than a person, a giant farther)
    let by = |h: f32| full.iter().find(|(x, _)| (*x - h).abs() < 1e-3).unwrap().1;
    assert!(by(0.55) < by(1.70) && by(1.70) < by(4.5), "{full:?}");
}

#[test]
fn unknown_bounds_use_the_default_framing_and_the_readout_says_so() {
    for (who, key, kind, _, plan) in cases() {
        let mut r = rig();
        r.app.set_studio_active(true);
        r.app.set_character(who, key, kind);
        r.settle();
        let ro = r.app.camera_readout();
        assert!(!ro.bounds_known, "{key:#x}: a model's size is never assumed");
        assert_eq!(ro.plan, plan);
        assert!(ro.distance.is_finite() && ro.distance > 0.0, "{key:#x}: a safe default distance");
        let text = camera_ui::readout_text_applied(&ro, false);
        assert!(text.contains("framing estimated"), "{text}");
        // measured: the note goes away and the framing is refitted
        r.app.set_character_bounds(bounds(1.7));
        r.settle();
        assert!(r.app.camera_readout().bounds_known);
        assert!(!camera_ui::readout_text_applied(&r.app.camera_readout(), false).contains("framing estimated"));
        // a model change drops the old bounds at once (they belonged to the old model)
        r.app.set_model(0x77, Some(Kind::Ped));
        assert!(!r.app.camera_readout().bounds_known);
    }
    // a bad size is refused, never trusted
    assert!(bounds(0.0).is_none() && bounds(f32::NAN).is_none() && bounds(-1.0).is_none());
}

#[test]
fn the_browsers_selection_feeds_the_camera_only_when_the_host_shows_that_model() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.app.set_protagonist(Protagonist::Lucia);
    r.settle();
    r.app.set_model_browser_open(true);
    r.step(16, |_| {});
    r.step(16, |_| {});
    assert_eq!(r.app.browser_selection(), None);
    // select the dog
    let i = r.app.model_browser().visible().iter().position(|e| e.key == DOG).expect("dog listed");
    let p = r.app.model_browser_row_pos(i).unwrap();
    r.click_at(p);
    assert_eq!(r.app.browser_selection(), Some((DOG, Some(Kind::Animal))));
    // selecting is not displaying: the camera still frames Lucia
    let ro = r.app.camera_readout();
    assert_eq!((ro.protagonist, ro.model_key, ro.plan), (Protagonist::Lucia, LUCIA_KEY, BodyPlan::Upright));
    // the host shows it and says so: the camera frames the model (quadruped table, size unknown)
    let (k, kind) = r.app.browser_selection().unwrap();
    r.app.set_character(Protagonist::Lucia, k, kind);
    let ro = r.app.camera_readout();
    assert_eq!((ro.protagonist, ro.model_key, ro.plan, ro.bounds_known), (Protagonist::Lucia, DOG, BodyPlan::Quadruped, false));
    assert!(camera_ui::readout_text_applied(&ro, false).contains("framing estimated"));
    // a person model: upright table
    let i = r.app.model_browser().visible().iter().position(|e| e.key == ZED).expect("zed listed");
    let p = r.app.model_browser_row_pos(i).unwrap();
    r.click_at(p);
    let (k, kind) = r.app.browser_selection().unwrap();
    r.app.set_character(Protagonist::Lucia, k, kind);
    assert_eq!((r.app.camera_readout().model_key, r.app.camera_readout().plan), (ZED, BodyPlan::Upright));
    // the read protagonist of the browser follows set_character, never the model
    assert_eq!(r.app.read_protagonist(), cac_core::models::Protagonist::Lucia);
}

#[test]
fn requested_is_never_shown_as_applied() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.settle();
    r.click_cam(CameraAction::View(ViewPreset::UpperBody));
    assert!(!r.app.camera_applied());
    let t = camera_ui::readout_text_applied(&r.app.camera_readout(), r.app.camera_applied());
    assert!(t.starts_with("Camera requested (not confirmed)"), "{t}");
    // only the host's read-back flips it, and it flips back
    r.app.set_camera_applied(true);
    let t = camera_ui::readout_text_applied(&r.app.camera_readout(), r.app.camera_applied());
    assert!(t.starts_with("Camera applied (read back)"), "{t}");
    r.app.set_camera_applied(false);
    assert!(camera_ui::readout_text_applied(&r.app.camera_readout(), r.app.camera_applied()).starts_with("Camera requested"));
    // nothing the UI does (presets, a model change, a protagonist change, studio on and off) sets it
    r.click_cam(CameraAction::View(ViewPreset::FaceCloseUp));
    r.app.set_character(Protagonist::Jason, ZED, Some(Kind::Ped));
    r.app.set_protagonist(Protagonist::Lucia);
    r.app.set_studio_active(false);
    r.app.set_studio_active(true);
    assert!(!r.app.camera_applied());
}

#[test]
fn the_camera_stays_out_of_the_way_while_the_model_browser_owns_the_dock() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.settle();
    r.click_cam(CameraAction::View(ViewPreset::SideLeft));
    r.settle();
    let before = r.app.camera_readout();
    r.app.set_model_browser_open(true);
    r.step(16, |_| {});
    r.step(16, |_| {});
    // buttons are neither drawn nor hit; drag, wheel, stick and numpad keys do nothing; V does not reach the camera
    r.click_cam(CameraAction::View(ViewPreset::Rear));
    r.mouse = Some(r.app.stage_point());
    for _ in 0..30 {
        r.step(16, |i| {
            i.wheel = -1.0;
            i.mouse_down = true;
            i.cam_stick = (1.0, 0.5);
            i.cam_keys = cac_core::camera::CameraKeys { orbit_left: true, zoom_in: true, ..Default::default() };
        });
    }
    r.mouse = None;
    r.step(16, |i| i.keys = vec![Key::StudioFocus]);
    r.settle();
    assert_eq!(r.app.camera_readout(), before, "the camera did not move while the browser covers the dock");
    assert_ne!(r.app.camera_focus(), Some(CameraAction::Reset));
    // closed again: the camera is live again
    r.app.set_model_browser_open(false);
    r.step(16, |_| {});
    r.click_cam(CameraAction::View(ViewPreset::Rear));
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::Rear));
    let _ = BT::Search;
}
