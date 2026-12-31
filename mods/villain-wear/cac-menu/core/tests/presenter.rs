use cac_core::camera::*;
use cac_core::presenter::*;
use cac_core::world::CameraMode;
use cac_core::ModelKind;

fn mode(p: &StagePresenter) -> ([f32; 3], [f32; 3], f32) {
    match p.camera().camera_mode() {
        CameraMode::Studio { pos, target, fov_deg } => (pos, target, fov_deg),
        _ => panic!("not studio"),
    }
}

fn settle(p: &mut StagePresenter) {
    for _ in 0..600 {
        p.frame(1000.0 / 60.0, &CameraInput::default());
    }
}

/// Normalised screen coordinates (-1..1 is on screen) of a world point, from the written pose.
fn ndc(p: &StagePresenter, pt: [f32; 3]) -> (f32, f32) {
    let po = p.camera().pose();
    let r = po.right();
    let d = [pt[0] - po.pos[0], pt[1] - po.pos[1], pt[2] - po.pos[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let z = dot(d, po.forward);
    let t = (po.fov_deg.to_radians() / 2.0).tan();
    (dot(d, r) / (z * t * p.camera().aspect()), dot(d, po.up) / (z * t))
}

fn on_screen(p: &StagePresenter, pt: [f32; 3]) -> bool {
    let po = p.camera().pose();
    let d = [pt[0] - po.pos[0], pt[1] - po.pos[1], pt[2] - po.pos[2]];
    let z = d[0] * po.forward[0] + d[1] * po.forward[1] + d[2] * po.forward[2];
    if z <= 0.0 {
        return false;
    }
    let (x, y) = ndc(p, pt);
    x.abs() <= 1.0 && y.abs() <= 1.0
}

fn staged(h: f32, w: Option<f32>) -> StagePresenter {
    let mut p = StagePresenter::new();
    p.set_bounds(CharacterBounds::new(h, w));
    p.set_pose_raw([5.0, 5.0, 100.0], 0.0);
    p
}

#[test]
fn bounds_reject_nonsense_and_accept_any_size() {
    for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(CharacterBounds::new(bad, None).is_none());
    }
    assert_eq!(CharacterBounds::new(1.0, Some(f32::NAN)).unwrap().width, None);
    let b = CharacterBounds::from_box([-0.4, -0.2, 0.0], [0.4, 0.2, 2.5]).unwrap();
    assert_eq!((b.height, b.width), (2.5, Some(0.8)));
    assert!(CharacterBounds::from_box([0.0; 3], [1.0, 1.0, 0.0]).is_none());
    for h in [0.3f32, 0.6, 1.2, 1.75, 2.9] {
        assert!(CharacterBounds::new(h, None).is_some());
    }
}

#[test]
fn every_view_fits_its_region_for_any_height() {
    // Body views: the whole region is on screen and fills most of it; face: head top and chin; feet: floor and shin.
    for h in [0.12f32, 0.4, 0.9, 1.75, 2.8, 9.0] {
        let mut p = staged(h, None);
        p.camera_mut().conv.origin_above_feet = 0.0;
        let feet = 100.0;
        let at = |frac: f32| [5.0, 5.0, feet + frac * h];
        for (v, lo, hi) in [(ViewPreset::FullBody, 0.0, 1.0), (ViewPreset::UpperBody, 0.5, 1.0), (ViewPreset::FaceCloseUp, 0.85, 1.0), (ViewPreset::FeetInspection, 0.0, 0.14)] {
            p.select_view(v);
            settle(&mut p);
            let (_, y_lo) = ndc(&p, at(lo));
            let (_, y_hi) = ndc(&p, at(hi));
            assert!(y_lo > -1.0 && y_hi < 1.0, "{v:?} h={h}: region off screen ({y_lo}, {y_hi})");
            assert!(y_hi - y_lo > 0.5, "{v:?} h={h}: region too small ({})", y_hi - y_lo);
        }
    }
}

#[test]
fn feet_frames_the_lower_body_and_face_frames_the_head() {
    let mut p = staged(1.8, None);
    let feet_z = 100.0;
    p.select_view(ViewPreset::FeetInspection);
    settle(&mut p);
    let t = mode(&p).1;
    assert!(t[2] - feet_z < 0.3 * 1.8, "feet shot looks at the lower body: {}", t[2] - feet_z);
    assert!(!on_screen(&p, [5.0, 5.0, feet_z + 1.8]), "the head is out of frame when inspecting the feet");
    assert!(on_screen(&p, [5.0, 5.0, feet_z + 0.03]), "the floor under the feet is in frame");
    p.select_view(ViewPreset::FaceCloseUp);
    settle(&mut p);
    let t = mode(&p).1;
    assert!(t[2] - feet_z > 0.85 * 1.8, "face shot looks at the head");
    assert!(!on_screen(&p, [5.0, 5.0, feet_z]), "feet are out of frame in the face close-up");
    assert!(on_screen(&p, [5.0, 5.0, feet_z + 1.75]), "the head is in frame");
    assert_eq!(p.readout().focus, Focus::Face);
}

#[test]
fn distance_scales_with_the_size_of_the_model() {
    let mut d = vec![];
    for h in [0.5f32, 1.0, 2.0, 4.0, 8.0] {
        let mut p = staged(h, None);
        settle(&mut p);
        d.push(p.camera().distance());
    }
    for w in d.windows(2) {
        assert!((w[1] / w[0] - 2.0).abs() < 0.05, "doubling the height doubles the distance: {d:?}");
    }
}

#[test]
fn a_wide_model_backs_the_camera_off_and_a_narrow_one_does_not() {
    let mut a = staged(1.0, None);
    let mut b = staged(1.0, Some(3.0));
    let mut c = staged(1.0, Some(0.2));
    for p in [&mut a, &mut b, &mut c] {
        settle(p);
    }
    assert!(b.camera().distance() > a.camera().distance() * 1.5);
    assert!((c.camera().distance() - a.camera().distance()).abs() < 1e-3 || c.camera().distance() <= a.camera().distance());
    // the face shot ignores body width
    for p in [&mut a, &mut b] {
        p.select_view(ViewPreset::FaceCloseUp);
        settle(p);
    }
    assert!((a.camera().distance() - b.camera().distance()).abs() < 1e-3);
    // the wide body is still fully in frame at 16:9
    b.select_view(ViewPreset::FullBody);
    settle(&mut b);
    let po = b.camera().pose();
    let _ = po;
    let (x, _) = ndc(&b, [5.0 + 1.5, 5.0, 100.5]);
    assert!(x.abs() < 1.0, "half the width fits horizontally: {x}");
}

#[test]
fn a_model_change_drops_the_old_bounds_and_reframes() {
    let mut p = staged(1.8, None);
    settle(&mut p);
    let d0 = p.camera().distance();
    assert!(p.readout().bounds_known);
    assert!(!p.set_character(Protagonist::Lucia, p.readout().model_key, None), "no change, no effect");
    assert!(p.readout().bounds_known);
    assert!(p.set_character(Protagonist::Lucia, 0x63073d1ee4a0783a, Some(ModelKind::Ped)));
    let r = p.readout();
    assert!(!r.bounds_known && !p.camera().height_known(), "bounds belong to the old model");
    assert_eq!(r.model_key, 0x63073d1ee4a0783a);
    settle(&mut p);
    assert!((p.camera().distance() - d0).abs() > 0.0 || p.camera().height() != 1.8);
    // the measured size of the new model arrives later
    p.set_bounds(CharacterBounds::new(0.6, Some(1.0)));
    settle(&mut p);
    assert!(p.camera().distance() < d0);
    // protagonists are separate subjects
    assert!(p.set_character(Protagonist::Jason, Protagonist::Jason.key(), None));
    assert_eq!(p.readout().protagonist, Protagonist::Jason);
    assert!(!p.readout().bounds_known);
}

#[test]
fn animals_use_their_own_table_without_touching_humans() {
    let mut p = staged(0.6, Some(1.0));
    p.set_character(Protagonist::Lucia, 7, Some(ModelKind::Animal));
    p.set_bounds(CharacterBounds::new(0.6, Some(1.0)));
    assert_eq!(p.readout().plan, BodyPlan::Quadruped);
    p.select_view(ViewPreset::FaceCloseUp);
    settle(&mut p);
    let t = mode(&p).1;
    let frac = (t[2] - 100.0) / 0.6;
    assert!((frac - 0.80).abs() < 0.01, "quadruped head height fraction, got {frac}");
    p.set_character(Protagonist::Lucia, LUCIA_KEY_FOR_TEST, None);
    assert_eq!(p.readout().plan, BodyPlan::Upright);
    assert_eq!(BodyPlan::Upright.framing(), Framing::default());
}
const LUCIA_KEY_FOR_TEST: u64 = cac_core::LUCIA_KEY;

#[test]
fn screens_frame_once_and_never_lock() {
    let mut p = staged(1.8, None);
    p.area_changed(StudioArea::Face, false);
    assert_eq!((p.readout().view, p.readout().focus), (Some(ViewPreset::FaceCloseUp), Focus::Face));
    p.area_changed(StudioArea::Clothing, true);
    assert_eq!(p.readout().view, Some(ViewPreset::FeetInspection));
    p.area_changed(StudioArea::Clothing, false);
    assert_eq!(p.readout().view, Some(ViewPreset::FullBody));
    assert_eq!(StudioArea::Hair.default_view(false), ViewPreset::UpperBody);
    assert_eq!(StudioArea::Body.default_view(true), ViewPreset::FullBody, "shoe flag only matters in Clothing");
    // the player drags: no longer on a named view, and the next frame is not forced back
    settle(&mut p);
    p.frame(16.0, &CameraInput { drag_dx: 30.0, ..Default::default() });
    assert_eq!(p.readout().view, None);
    let yaw = p.camera().yaw_deg();
    settle(&mut p);
    assert!((p.camera().yaw_deg() - yaw).abs() < 40.0 && p.camera().yaw_deg() < -1.0, "stays where the player put it");
    // auto framing off: a screen change moves nothing
    p.auto_frame = false;
    let before = p.readout();
    p.area_changed(StudioArea::Face, false);
    assert_eq!(p.readout().framing, before.framing);
}

#[test]
fn focus_toggle_returns_to_the_last_body_view() {
    let mut p = staged(1.8, None);
    p.select_view(ViewPreset::UpperBody);
    p.set_focus(Focus::Face);
    assert_eq!(p.readout().framing, FramingPreset::Face);
    p.set_focus(Focus::Body);
    assert_eq!((p.readout().framing, p.readout().focus), (FramingPreset::UpperBody, Focus::Body));
    p.select_view(ViewPreset::Rear);
    assert_eq!(p.readout().view, Some(ViewPreset::Rear));
    assert_eq!(p.readout().focus, Focus::Body);
    p.reset();
    settle(&mut p);
    assert_eq!(p.readout().framing, FramingPreset::FullBody);
    assert!(p.camera().yaw_deg().abs() < 0.1);
}

#[test]
fn raw_heading_goes_through_the_camera_conventions() {
    let mut p = staged(1.8, None);
    p.camera_mut().conv.heading_encoding = HeadingEncoding::HalfTurns;
    assert!(p.set_pose_raw([5.0, 5.0, 100.0], 0.5));
    p.select_view(ViewPreset::Front);
    for _ in 0..600 {
        p.frame(16.0, &CameraInput::default());
    }
    let (pos, t, _) = mode(&p);
    // 90 degrees heading: character forward is -X, camera in front of it
    assert!(pos[0] < t[0] - 1.0);
    assert!(!p.set_pose_raw([5.0, 5.0, 100.0], f32::NAN));
}

#[test]
fn keyboard_orbit_and_zoom_through_the_presenter_are_deterministic_and_clamped() {
    let run = || {
        let mut p = staged(1.8, None);
        let keys = CameraKeys { orbit_left: true, orbit_up: true, zoom_in: true, ..Default::default() };
        let mut out = vec![];
        for i in 0..900 {
            let k = if i < 600 { keys } else { CameraKeys::default() };
            p.frame_keys(1000.0 / 60.0, &k, &CameraInput::default());
            out.push(mode(&p));
        }
        (out, p.readout())
    };
    let (a, ra) = run();
    let (b, _) = run();
    assert_eq!(a, b);
    let tu = staged(1.8, None).camera().tuning;
    assert!(ra.elev_deg <= tu.max_elev_deg as f32 + 1e-3);
    assert!(ra.distance >= tu.min_dist as f32 - 1e-4);
    for (p, t, f) in &a {
        assert!(p.iter().chain(t.iter()).all(|v| v.is_finite()) && f.is_finite());
    }
}

#[test]
fn unknown_bounds_are_reported_and_the_default_is_used() {
    let p = StagePresenter::new();
    assert!(!p.readout().bounds_known && !p.camera().height_known());
    assert_eq!(p.camera().height(), DEFAULT_HEIGHT_M);
    assert_eq!(p.readout().protagonist, Protagonist::Lucia);
    assert_eq!(Protagonist::Jason.name(), "Jason");
}
