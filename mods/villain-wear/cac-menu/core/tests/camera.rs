use cac_core::camera::*;
use cac_core::CameraMode;

fn pm(c: &StudioCamera) -> ([f32; 3], [f32; 3], f32) {
    match c.camera_mode() {
        CameraMode::Studio { pos, target, fov_deg } => (pos, target, fov_deg),
        _ => panic!("not studio"),
    }
}
fn none() -> CameraInput {
    CameraInput::default()
}
fn run(c: &mut StudioCamera, secs: f32, hz: f32) {
    let n = (secs * hz) as usize;
    for _ in 0..n {
        c.step(1000.0 / hz, &none());
    }
}
fn cam(h: f32, heading: f32) -> StudioCamera {
    let mut c = StudioCamera::new();
    c.set_subject([10.0, -5.0, 2.0], Some(h), heading);
    c.snap_to_goal();
    c
}
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f32 {
        (self.next() % 2_000_001) as f32 / 1_000_000.0 - 1.0
    }
}
fn finite_mode(c: &StudioCamera) {
    let (p, t, f) = pm(c);
    for v in p.iter().chain(t.iter()) {
        assert!(v.is_finite());
    }
    assert!(f.is_finite() && (10.0..=125.0).contains(&f));
    let po = c.pose();
    for v in po.pos.iter().chain(po.forward.iter()).chain(po.up.iter()) {
        assert!(v.is_finite());
    }
}

#[test]
fn framing_fits_vertical_fov_independently() {
    let fr = Framing::default();
    for &h in &[1.5f32, 1.75, 2.2] {
        for &fov in &[30.0f32, 45.0, 70.0] {
            for (p, shot) in [
                (FramingPreset::FullBody, fr.full_body),
                (FramingPreset::UpperBody, fr.upper_body),
                (FramingPreset::Face, fr.face),
                (FramingPreset::Feet, fr.feet),
            ] {
                let mut c = cam(h, 0.0);
                c.set_aspect(16.0 / 9.0);
                c.set_fov(fov);
                c.set_framing(p);
                c.set_angle(AnglePreset::Front);
                c.snap_to_goal();
                let (pos, tgt, f) = pm(&c);
                let d = ((pos[0] - tgt[0]).powi(2) + (pos[1] - tgt[1]).powi(2) + (pos[2] - tgt[2]).powi(2)).sqrt() as f64;
                // independent: visible height at distance d, and the shot's height
                let visible = 2.0 * d * ((f as f64 / 2.0).to_radians()).tan();
                let framed = shot.extent * h as f64;
                let frac = framed / visible;
                assert!(frac <= 1.0 + 1e-3, "{p:?} h{h} fov{fov}: {frac}");
                if d > 0.151 && p == FramingPreset::FullBody {
                    assert!(frac >= 0.7, "{p:?} fov{fov}: {frac}");
                    assert!((frac - 1.0 / 1.15).abs() < 0.01 || shot.width * h as f64 / (visible * 16.0 / 9.0) > 0.8);
                }
                // width also fits
                assert!(shot.width * h as f64 <= visible * 16.0 / 9.0 + 1e-3);
                // target height matches the table
                assert!(((tgt[2] - 2.0) as f64 - shot.target * h as f64).abs() < 1e-3);
            }
        }
    }
}

#[test]
fn horizontal_fov_convention_flip() {
    let mut c = cam(1.8, 0.0);
    c.conv.vertical_fov = false;
    c.set_fov(60.0);
    c.snap_to_goal();
    let mut d = cam(1.8, 0.0);
    d.set_fov(60.0);
    d.snap_to_goal();
    // a horizontal 60 is a narrower vertical fov on 16:9, so the camera stands farther back
    assert!(c.distance() > d.distance());
}

#[test]
fn orbit_symmetry() {
    let mut c = cam(1.8, 33.0);
    let (p0, _, _) = pm(&c);
    let mut i = none();
    i.drag_dx = 120.0;
    c.step(16.0, &i);
    i.drag_dx = -120.0;
    c.step(16.0, &i);
    run(&mut c, 2.0, 60.0);
    let (p1, _, _) = pm(&c);
    for k in 0..3 {
        assert!((p0[k] - p1[k]).abs() < 1e-3);
    }
    // sideways drag moved it in between
    let mut c2 = cam(1.8, 33.0);
    let mut i = none();
    i.drag_dx = 120.0;
    c2.step(16.0, &i);
    run(&mut c2, 2.0, 60.0);
    let (p2, _, _) = pm(&c2);
    assert!((p0[0] - p2[0]).abs() + (p0[1] - p2[1]).abs() > 0.1);
}

#[test]
fn drag_right_moves_camera_to_character_right() {
    let mut c = cam(1.8, 0.0);
    let (p0, t, _) = pm(&c);
    assert!(p0[1] > t[1]); // front: camera on +Y for heading 0
    let mut i = none();
    i.drag_dx = 90.0;
    c.step(16.0, &i);
    run(&mut c, 2.0, 60.0);
    let (p1, _, _) = pm(&c);
    assert!(p1[0] > t[0]); // +X is the character's right at heading 0
}

#[test]
fn pitch_clamps_both_ends() {
    let mut c = cam(1.8, 0.0);
    let mut i = none();
    i.drag_dy = 1.0e5;
    for _ in 0..20 {
        c.step(16.0, &i);
    }
    run(&mut c, 3.0, 60.0);
    assert!(c.elev_deg() <= 85.001 && c.elev_deg() > 84.0);
    i.drag_dy = -1.0e5;
    for _ in 0..20 {
        c.step(16.0, &i);
    }
    run(&mut c, 3.0, 60.0);
    assert!(c.elev_deg() >= -8.001 && c.elev_deg() < -7.0);
}

#[test]
fn never_below_floor_even_for_feet_and_after_zoom() {
    for p in [FramingPreset::Feet, FramingPreset::Face, FramingPreset::FullBody, FramingPreset::UpperBody] {
        let mut c = cam(1.8, 90.0);
        c.set_framing(p);
        let mut i = none();
        i.drag_dy = -300.0;
        let mut rng = Rng(7);
        for k in 0..2000 {
            i.drag_dy = rng.f() * 100.0 - 20.0;
            i.wheel_notches = if k % 50 == 0 { rng.f() * 5.0 } else { 0.0 };
            c.step(8.0, &i);
            let (pos, _, _) = pm(&c);
            assert!(pos[2] >= 2.0 + 0.1 - 1e-4, "{p:?}: z {}", pos[2]);
        }
    }
}

#[test]
fn zoom_bounds_and_never_locked() {
    let mut c = cam(1.8, 0.0);
    let mut i = none();
    i.wheel_notches = 20.0;
    for _ in 0..50 {
        c.step(16.0, &i);
    }
    run(&mut c, 2.0, 60.0);
    assert!((c.distance() - 0.15).abs() < 1e-3);
    i.wheel_notches = -1.0;
    c.step(16.0, &i);
    run(&mut c, 1.0, 60.0);
    assert!(c.distance() > 0.15 * 1.1, "zoom-out right after the stop works");
    i.wheel_notches = -20.0;
    for _ in 0..50 {
        c.step(16.0, &i);
    }
    run(&mut c, 3.0, 60.0);
    assert!((c.distance() - 30.0).abs() < 1e-2);
    i.wheel_notches = 1.0;
    c.step(16.0, &i);
    run(&mut c, 1.0, 60.0);
    assert!(c.distance() < 30.0 * 0.95);
    // triggers
    let mut c = cam(1.8, 0.0);
    let d0 = c.distance();
    let mut i = none();
    i.zoom_trigger = 1.0;
    for _ in 0..30 {
        c.step(16.0, &i);
    }
    assert!(c.distance() < d0);
    i.zoom_trigger = -1.0;
    for _ in 0..300 {
        c.step(16.0, &i);
    }
    assert!(c.distance() > d0);
}

fn script(c: &mut StudioCamera, hz: f32) {
    let dt = 1000.0 / hz;
    let n = (3.0 * hz) as usize;
    for k in 0..n {
        let t = k as f32 / hz;
        let mut i = none();
        // drags spread uniformly over the first second, stick between 1 and 2 s, trigger 2..2.5 s
        if t < 1.0 {
            i.drag_dx = 200.0 * dt / 1000.0;
            i.drag_dy = 40.0 * dt / 1000.0;
        }
        if (1.0..2.0).contains(&t) {
            i.stick_x = 0.5;
            i.stick_y = -0.25;
        }
        if (2.0..2.5).contains(&t) {
            i.zoom_trigger = 0.6;
        }
        c.step(dt, &i);
    }
    for _ in 0..(hz as usize * 3) {
        c.step(dt, &none());
    }
}

#[test]
fn frame_rate_independent() {
    let mut a = cam(1.8, 0.0);
    let mut b = cam(1.8, 0.0);
    script(&mut a, 30.0);
    script(&mut b, 144.0);
    let (pa, _, _) = pm(&a);
    let (pb, _, _) = pm(&b);
    for k in 0..3 {
        assert!((pa[k] - pb[k]).abs() < 0.02, "{pa:?} {pb:?}");
    }
    assert!((a.yaw_deg() - b.yaw_deg()).abs() < 0.3);
}

#[test]
fn presets_consistent_with_heading() {
    for &h in &[0.0f32, 30.0, 90.0, 181.0, -75.0, 400.0] {
        let hr = (h as f64).to_radians();
        let fwd = [-hr.sin(), hr.cos()]; // independent from the library
        let left = [-hr.cos(), -hr.sin()];
        for (a, f_sign, l_sign) in [
            (AnglePreset::Front, 1.0, 0.0),
            (AnglePreset::Back, -1.0, 0.0),
            (AnglePreset::SideLeft, 0.0, 1.0),
            (AnglePreset::SideRight, 0.0, -1.0),
        ] {
            let mut c = cam(1.8, h);
            c.set_angle(a);
            c.snap_to_goal();
            let (p, t, _) = pm(&c);
            let r = [(p[0] - t[0]) as f64, (p[1] - t[1]) as f64];
            let len = (r[0] * r[0] + r[1] * r[1]).sqrt();
            let df = (r[0] * fwd[0] + r[1] * fwd[1]) / len;
            let dl = (r[0] * left[0] + r[1] * left[1]) / len;
            assert!((df - f_sign).abs() < 1e-3, "{a:?} h{h}: {df}");
            assert!((dl - l_sign).abs() < 1e-3, "{a:?} h{h}: {dl}");
            // the camera looks at the character: forward points back along the offset
            let fw = c.pose().forward;
            assert!(((fw[0] as f64) * r[0] + (fw[1] as f64) * r[1]) / len < -0.5);
        }
        let mut c = cam(1.8, h);
        c.set_angle(AnglePreset::ThreeQuarter);
        c.snap_to_goal();
        let (p, t, _) = pm(&c);
        let r = [(p[0] - t[0]) as f64, (p[1] - t[1]) as f64];
        assert!(r[0] * fwd[0] + r[1] * fwd[1] > 0.0); // in front
        assert!(r[0] * left[0] + r[1] * left[1] < 0.0); // toward the right side
    }
}

#[test]
fn heading_convention_can_be_flipped() {
    let mut a = cam(1.8, 90.0);
    a.set_angle(AnglePreset::Front);
    a.snap_to_goal();
    let mut b = cam(1.8, 90.0);
    b.conv.heading_sign = -1.0;
    b.set_angle(AnglePreset::Front);
    b.snap_to_goal();
    let (pa, t, _) = pm(&a);
    let (pb, _, _) = pm(&b);
    assert!(pa[0] < t[0] - 1.0 && pb[0] > t[0] + 1.0);
}

#[test]
fn camera_looks_at_target_with_orthonormal_basis() {
    let mut c = cam(1.8, 20.0);
    c.set_angle(AnglePreset::ThreeQuarter);
    c.snap_to_goal();
    let (p, t, _) = pm(&c);
    let po = c.pose();
    let d: Vec<f64> = (0..3).map(|k| (t[k] - p[k]) as f64).collect();
    let l = d.iter().map(|v| v * v).sum::<f64>().sqrt();
    for k in 0..3 {
        assert!((d[k] / l - po.forward[k] as f64).abs() < 1e-3);
    }
    let dotfu: f32 = (0..3).map(|k| po.forward[k] * po.up[k]).sum();
    assert!(dotfu.abs() < 1e-4);
    assert!(po.up[2] > 0.0);
}

#[test]
fn transitions_reach_target_and_are_continuous() {
    let mut c = cam(1.8, 0.0);
    let (p0, _, _) = pm(&c);
    c.set_angle(AnglePreset::Back);
    c.set_framing(FramingPreset::Face);
    assert!(c.transitioning());
    let mut prev = p0;
    let mut maxjump = 0.0f32;
    for _ in 0..600 {
        c.step(16.0, &none());
        let (p, _, _) = pm(&c);
        let j = ((p[0] - prev[0]).powi(2) + (p[1] - prev[1]).powi(2) + (p[2] - prev[2]).powi(2)).sqrt();
        maxjump = maxjump.max(j);
        prev = p;
    }
    assert!(maxjump < 1.0, "no teleport: {maxjump}");
    assert!(c.settled() && !c.transitioning());
    let mut r = cam(1.8, 0.0);
    r.set_angle(AnglePreset::Back);
    r.set_framing(FramingPreset::Face);
    r.snap_to_goal();
    let (a, _, _) = pm(&c);
    let (b, _, _) = pm(&r);
    for k in 0..3 {
        assert!((a[k] - b[k]).abs() < 1e-3);
    }
}

#[test]
fn transitions_interruptible() {
    let mut c = cam(1.8, 0.0);
    c.set_angle(AnglePreset::Back);
    for _ in 0..5 {
        c.step(16.0, &none());
    }
    let y = c.yaw_deg();
    assert!(y.abs() > 1.0 && y.abs() < 179.0);
    let (pm0, _, _) = pm(&c);
    c.set_angle(AnglePreset::Front); // reverses mid-way, no jump
    c.step(16.0, &none());
    let (pm1, _, _) = pm(&c);
    assert!(((pm1[0] - pm0[0]).powi(2) + (pm1[1] - pm0[1]).powi(2)).sqrt() < 0.5);
    run(&mut c, 3.0, 60.0);
    assert!(c.yaw_deg().abs() < 0.05);
    // manual input cancels the transition flag
    c.set_angle(AnglePreset::SideLeft);
    let mut i = none();
    i.drag_dx = 10.0;
    c.step(16.0, &i);
    assert!(!c.transitioning());
}

#[test]
fn reset_returns_to_default() {
    let mut c = cam(1.8, 0.0);
    let d = cam(1.8, 0.0);
    c.set_angle(AnglePreset::Back);
    c.set_framing(FramingPreset::Feet);
    let mut i = none();
    i.drag_dy = 200.0;
    i.wheel_notches = 3.0;
    c.step(16.0, &i);
    c.reset();
    run(&mut c, 4.0, 60.0);
    let (a, _, _) = pm(&c);
    let (b, _, _) = pm(&d);
    for k in 0..3 {
        assert!((a[k] - b[k]).abs() < 1e-2);
    }
}

#[test]
fn aspect_change_recomputes_framing() {
    let mut c = cam(1.8, 0.0);
    c.set_framing(FramingPreset::FullBody);
    c.set_aspect(16.0 / 9.0);
    c.snap_to_goal();
    let wide = c.distance();
    c.set_aspect(0.25); // very narrow: width limits
    run(&mut c, 3.0, 60.0);
    assert!(c.distance() > wide * 1.5);
    c.set_aspect(16.0 / 9.0);
    run(&mut c, 3.0, 60.0);
    assert!((c.distance() - wide).abs() < 1e-3);
    c.set_aspect(f32::NAN);
    c.set_aspect(0.0);
    finite_mode(&c);
}

#[test]
fn height_unknown_flag_and_smooth_height_change() {
    let mut c = StudioCamera::new();
    assert!(!c.height_known());
    c.set_subject([0.0; 3], None, 0.0);
    assert!(!c.height_known() && c.height() == DEFAULT_HEIGHT_M);
    c.set_subject([0.0; 3], Some(f32::NAN), 0.0);
    assert!(!c.height_known());
    c.set_subject([0.0; 3], Some(1.5), 0.0);
    assert!(c.height_known());
    c.set_subject([0.0; 3], Some(1.0e9), 0.0);
    assert_eq!(c.height(), 3.0);
    c.set_subject([0.0; 3], Some(-4.0), 0.0);
    assert_eq!(c.height(), 0.3);
    // height change glides (no jump in the target)
    let mut c = cam(1.5, 0.0);
    let (_, t0, _) = pm(&c);
    c.set_subject([10.0, -5.0, 2.0], Some(2.5), 0.0);
    c.step(16.0, &none());
    let (_, t1, _) = pm(&c);
    assert!((t1[2] - t0[2]).abs() < 0.5);
}

#[test]
fn nonfinite_and_extreme_inputs() {
    let mut c = cam(1.8, 0.0);
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.0e30, -1.0e30, f32::MAX, f32::MIN];
    for &b in &bad {
        let i = CameraInput { drag_dx: b, drag_dy: b, stick_x: b, stick_y: b, wheel_notches: b, zoom_trigger: b };
        for &dt in &bad {
            c.step(dt, &i);
            finite_mode(&c);
        }
        c.set_subject([b, b, b], Some(b), b);
        c.set_aspect(b);
        c.set_fov(b);
        c.nudge_target(b);
        c.set_angle(AnglePreset::Back);
        c.step(16.0, &none());
        finite_mode(&c);
    }
    let (p, _, _) = pm(&c);
    assert!(p[2] >= c.pose().pos[2] - 1.0e-3);
}

#[test]
fn dt_zero_and_huge() {
    let mut c = cam(1.8, 0.0);
    let (p0, _, _) = pm(&c);
    c.set_angle(AnglePreset::Back);
    for _ in 0..100 {
        c.step(0.0, &none());
        c.step(-5.0, &none());
    }
    let (p1, _, _) = pm(&c);
    assert_eq!(p0, p1, "dt 0 does not move");
    // a drag still lands as a goal at dt 0
    let mut i = none();
    i.drag_dx = 50.0;
    c.step(0.0, &i);
    // huge dt is clamped: one step cannot overshoot or break
    c.step(1.0e9, &none());
    finite_mode(&c);
    let y = c.yaw_deg();
    assert!(y.is_finite());
    for _ in 0..40 {
        c.step(1.0e9, &none());
    }
    assert!(c.settled());
}

#[test]
fn deterministic() {
    let mk = || {
        let mut c = cam(1.7, 12.0);
        let mut r = Rng(99);
        for _ in 0..500 {
            let i = CameraInput { drag_dx: r.f() * 30.0, drag_dy: r.f() * 30.0, stick_x: r.f(), stick_y: r.f(), wheel_notches: r.f(), zoom_trigger: r.f() };
            c.step(10.0 + r.f().abs() * 10.0, &i);
        }
        c.camera_mode()
    };
    assert_eq!(mk(), mk());
}

#[test]
fn random_walks_finite_and_bounded() {
    for seed in 1..=40u64 {
        let mut r = Rng(seed * 0x9E37_79B9 + 1);
        let mut c = StudioCamera::new();
        c.set_subject([r.f() * 1000.0, r.f() * 1000.0, r.f() * 50.0], Some(1.0 + r.f().abs()), r.f() * 720.0);
        for k in 0..3000 {
            let spike = |r: &mut Rng| match r.next() % 40 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => 1.0e20,
                _ => r.f() * 50.0,
            };
            let i = CameraInput { drag_dx: spike(&mut r), drag_dy: spike(&mut r), stick_x: spike(&mut r), stick_y: spike(&mut r), wheel_notches: spike(&mut r), zoom_trigger: spike(&mut r) };
            let dt = match r.next() % 30 {
                0 => 0.0,
                1 => 5000.0,
                2 => f32::NAN,
                _ => 1.0 + r.f().abs() * 33.0,
            };
            c.step(dt, &i);
            match r.next() % 97 {
                0 => c.set_angle([AnglePreset::Front, AnglePreset::Back, AnglePreset::SideLeft, AnglePreset::SideRight, AnglePreset::ThreeQuarter][(r.next() % 5) as usize]),
                1 => c.set_framing([FramingPreset::FullBody, FramingPreset::Face, FramingPreset::Feet, FramingPreset::UpperBody][(r.next() % 4) as usize]),
                2 => c.set_aspect(0.3 + r.f().abs() * 4.0),
                3 => c.reset(),
                4 => c.set_fov(5.0 + r.f().abs() * 150.0),
                5 => c.set_subject([r.f() * 1000.0, r.f() * 1000.0, r.f() * 50.0], Some(r.f() * 4.0), r.f() * 720.0),
                _ => {}
            }
            finite_mode(&c);
            let (p, t, _) = pm(&c);
            let az = c.pose().pos[2];
            assert!(az >= c.pose().pos[2] - 1e-3);
            let d = ((p[0] - t[0]).powi(2) + (p[1] - t[1]).powi(2) + (p[2] - t[2]).powi(2)).sqrt();
            assert!(d >= 0.1 && d <= 30.5, "seed {seed} step {k}: d {d}");
            assert!(c.elev_deg() >= -8.01 && c.elev_deg() <= 85.01);
        }
    }
}

fn pose(pos: [f32; 3], t: [f32; 3], fov: f32) -> CameraPose {
    CameraPose::look_at(pos, t, fov)
}

#[test]
fn blend_exact_ends_and_monotonic() {
    let a = pose([0.0, 0.0, 2.0], [0.0, 5.0, 2.0], 60.0);
    let b = pose([3.0, 3.0, 1.0], [0.0, 0.0, 1.0], 35.0);
    assert_eq!(blend_from_gameplay(&a, &b, 0.0, 400.0), a);
    assert_eq!(blend_from_gameplay(&a, &b, -5.0, 400.0), a);
    assert_eq!(blend_from_gameplay(&a, &b, 400.0, 400.0), b);
    assert_eq!(blend_from_gameplay(&a, &b, 9999.0, 400.0), b);
    assert_eq!(blend_from_gameplay(&a, &b, 10.0, 0.0), b);
    assert_eq!(blend_from_gameplay(&a, &b, f32::NAN, 400.0), a);
    let mut last = 0.0f32;
    let mut last_fov = 60.0f32;
    for k in 0..=400 {
        let f = blend_factor(k as f32, 400.0);
        assert!(f >= last && (0.0..=1.0).contains(&f));
        last = f;
        let p = blend_from_gameplay(&a, &b, k as f32, 400.0);
        assert!(p.fov_deg <= last_fov + 1e-4);
        last_fov = p.fov_deg;
        let fl = (p.forward.iter().map(|v| v * v).sum::<f32>()).sqrt();
        assert!((fl - 1.0).abs() < 1e-3);
        let dp: f32 = (0..3).map(|i| p.forward[i] * p.up[i]).sum();
        assert!(dp.abs() < 1e-3);
    }
    // ease in/out: slow at both ends
    assert!(blend_factor(40.0, 400.0) < 0.1 && blend_factor(360.0, 400.0) > 0.9);
    assert!((blend_factor(200.0, 400.0) - 0.5).abs() < 1e-6);
    // back is the mirror
    assert_eq!(blend_to_gameplay(&b, &a, 400.0, 400.0), a);
    assert_eq!(blend_to_gameplay(&b, &a, 0.0, 400.0), b);
}

#[test]
fn blend_handles_opposite_directions() {
    let a = pose([0.0, 0.0, 1.0], [0.0, 5.0, 1.0], 50.0);
    let b = pose([0.0, 0.0, 1.0], [0.0, -5.0, 1.0], 50.0);
    for k in 0..=20 {
        let p = blend_from_gameplay(&a, &b, k as f32 * 20.0, 400.0);
        for v in p.forward.iter().chain(p.up.iter()).chain(p.pos.iter()) {
            assert!(v.is_finite());
        }
    }
    let same = blend_poses(&a, &CameraPose::look_at([0.0; 3], [0.0; 3], 50.0), 200.0, 400.0);
    assert!(same.forward[0].is_finite());
}

#[test]
fn look_basis_matches_menyoo_formula() {
    let (r, f, u) = look_basis(0.0, 0.0);
    assert_eq!((r, f, u), ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
    let (_, f, _) = look_basis(std::f64::consts::FRAC_PI_2, 0.0);
    assert!(f[0].abs() < 1e-12 && (f[1] - 1.0).abs() < 1e-12);
}

// ---- view presets as data, keyboard equivalents, and every unproven convention behind one switch ---------------

fn settle(c: &mut StudioCamera, hz: f32) {
    for _ in 0..(10.0 * hz) as usize {
        c.step(1000.0 / hz, &none());
    }
}

#[test]
fn view_table_is_complete_unique_and_sane() {
    assert_eq!(VIEW_PRESETS.len(), ViewPreset::ALL.len());
    for (i, v) in ViewPreset::ALL.iter().enumerate() {
        assert_eq!(VIEW_PRESETS[i].id, *v, "table order matches ALL");
        assert_eq!(v.spec().id, *v);
        assert!(!v.label().is_empty());
        assert!(VIEW_PRESETS[i + 1..].iter().all(|o| o.id != *v && o.label != v.label()), "unique {v:?}");
        let s = v.spec();
        assert!(s.yaw_deg.is_some() || s.framing.is_some(), "{v:?} changes something");
    }
}

#[test]
fn every_view_settles_where_the_table_says() {
    for v in ViewPreset::ALL {
        let mut c = cam(1.8, 30.0);
        c.set_view(v);
        settle(&mut c, 60.0);
        assert!(c.settled() && !c.transitioning(), "{v:?}");
        let s = v.spec();
        if let Some(y) = s.yaw_deg {
            let d = (c.yaw_deg() as f64 - y + 180.0).rem_euclid(360.0) - 180.0;
            assert!(d.abs() < 0.05, "{v:?} yaw {} want {y}", c.yaw_deg());
        }
        if let Some(f) = s.framing {
            assert_eq!(c.framing(), f);
        }
        if let Some(e) = s.elev_deg {
            assert!((c.elev_deg() as f64 - e).abs() < 0.1, "{v:?} elev {} want {e}", c.elev_deg());
        }
        finite_mode(&c);
    }
}

#[test]
fn side_views_are_on_the_characters_own_sides() {
    // heading 0: forward +Y, right +X (Menyoo convention)
    for (v, sign) in [(ViewPreset::SideLeft, -1.0f32), (ViewPreset::SideRight, 1.0)] {
        let mut c = StudioCamera::new();
        c.set_subject([0.0; 3], Some(1.8), 0.0);
        c.set_view(v);
        c.snap_to_goal();
        let (p, t, _) = pm(&c);
        assert!(sign * (p[0] - t[0]) > 1.0 && (p[1] - t[1]).abs() < 0.05, "{v:?}");
    }
    let mut c = StudioCamera::new();
    c.set_subject([0.0; 3], Some(1.8), 0.0);
    c.set_view(ViewPreset::Rear);
    c.snap_to_goal();
    let (p, t, _) = pm(&c);
    assert!(p[1] < t[1] - 1.0, "rear camera is behind the character");
}

#[test]
fn view_transitions_are_deterministic_continuous_and_interruptible_at_a_fixed_step() {
    let seq = [ViewPreset::Rear, ViewPreset::FaceCloseUp, ViewPreset::ThreeQuarter, ViewPreset::FeetInspection, ViewPreset::SideLeft, ViewPreset::FullBody];
    let play = |c: &mut StudioCamera| -> Vec<([f32; 3], [f32; 3], f32)> {
        let mut out = vec![];
        for (i, v) in seq.iter().enumerate() {
            c.set_view(*v);
            // interrupt the previous move after only 7 steps, except for the last
            let n = if i + 1 == seq.len() { 400 } else { 7 };
            for _ in 0..n {
                c.step(1000.0 / 60.0, &none());
                out.push(pm(c));
            }
        }
        out
    };
    let (mut a, mut b) = (cam(1.8, 20.0), cam(1.8, 20.0));
    let (ta, tb) = (play(&mut a), play(&mut b));
    assert_eq!(ta, tb, "same inputs, same steps, same bits");
    // no pops: position AND velocity are continuous (eases in from rest, also at the instants of interruption)
    let mut prev = pm(&cam(1.8, 20.0)).0;
    let mut vel = [0.0f32; 3];
    let (mut max_acc, mut max_step) = (0.0f32, 0.0f32);
    for (i, s) in ta.iter().enumerate() {
        let v = [s.0[0] - prev[0], s.0[1] - prev[1], s.0[2] - prev[2]];
        let acc = ((v[0] - vel[0]).powi(2) + (v[1] - vel[1]).powi(2) + (v[2] - vel[2]).powi(2)).sqrt();
        let step = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if i == 0 {
            assert!(step < 0.1, "starts from rest: first step {step}");
        }
        max_acc = max_acc.max(acc);
        max_step = max_step.max(step);
        prev = s.0;
        vel = v;
    }
    assert!(max_acc < 0.25, "velocity jump {max_acc} (max step {max_step})");
    assert!(a.settled());
    assert_eq!(a.framing(), FramingPreset::FullBody);
}

#[test]
fn a_view_preset_keeps_what_it_does_not_name() {
    let mut c = cam(1.8, 0.0);
    c.set_view(ViewPreset::SideLeft);
    settle(&mut c, 60.0);
    let (e, d) = (c.elev_deg(), c.distance());
    assert_eq!(c.framing(), FramingPreset::FullBody);
    assert!((e - DEFAULT_ELEV_DEG as f32).abs() < 0.1);
    c.set_view(ViewPreset::FaceCloseUp);
    settle(&mut c, 60.0);
    assert!((c.yaw_deg() - 90.0).abs() < 0.1, "angle kept");
    assert!(c.distance() < d, "closer for the face");
}

#[test]
fn keyboard_keys_equal_the_stick_and_obey_the_stick_conventions() {
    let keys = CameraKeys { orbit_right: true, orbit_up: true, zoom_in: true, ..CameraKeys::default() };
    let i = keys.to_input();
    assert_eq!((i.stick_x, i.stick_y, i.zoom_trigger), (1.0, 1.0, 1.0));
    assert_eq!(CameraKeys { orbit_left: true, orbit_right: true, zoom_in: true, zoom_out: true, ..CameraKeys::default() }.to_input(), none());
    let run_with = |c: &mut StudioCamera, inp: CameraInput| {
        for _ in 0..30 {
            c.step(1000.0 / 60.0, &inp);
        }
    };
    let (mut k, mut s) = (cam(1.8, 0.0), cam(1.8, 0.0));
    run_with(&mut k, keys.to_input());
    run_with(&mut s, CameraInput { stick_x: 1.0, stick_y: 1.0, zoom_trigger: 1.0, ..none() });
    assert_eq!(pm(&k), pm(&s), "same path as the stick");
    // flipping the stick convention flips the keyboard too
    let mut f = cam(1.8, 0.0);
    f.conv.stick_x_sign = -1.0;
    run_with(&mut f, CameraKeys { orbit_right: true, ..CameraKeys::default() }.to_input());
    let mut n = cam(1.8, 0.0);
    run_with(&mut n, CameraKeys { orbit_right: true, ..CameraKeys::default() }.to_input());
    assert!(f.yaw_deg() > 5.0 && n.yaw_deg() < -5.0);
}

fn after(mut c: StudioCamera, i: CameraInput, steps: usize) -> StudioCamera {
    for _ in 0..steps {
        c.step(1000.0 / 60.0, &i);
    }
    c
}

#[test]
fn flipping_each_input_sign_flips_exactly_that_axis() {
    let base = |f: fn(&mut CameraConventions)| {
        let mut c = cam(1.8, 0.0);
        f(&mut c.conv);
        c
    };
    // mouse X
    let drag_x = CameraInput { drag_dx: 40.0, ..none() };
    let (a, b) = (after(base(|_| {}), drag_x, 1), after(base(|c| c.drag_x_sign = -1.0), drag_x, 1));
    assert!(a.yaw_deg() < -1.0 && b.yaw_deg() > 1.0 && (a.yaw_deg() + b.yaw_deg()).abs() < 1e-3);
    assert!((a.elev_deg() - b.elev_deg()).abs() < 1e-6, "y untouched");
    // mouse Y
    let drag_y = CameraInput { drag_dy: 20.0, ..none() };
    let (a, b) = (after(base(|_| {}), drag_y, 1), after(base(|c| c.drag_y_sign = -1.0), drag_y, 1));
    let e0 = DEFAULT_ELEV_DEG as f32;
    assert!(a.elev_deg() > e0 + 0.5 && b.elev_deg() < e0 - 0.5);
    assert!((a.yaw_deg() - b.yaw_deg()).abs() < 1e-6, "x untouched");
    // stick X / Y
    let sx = CameraInput { stick_x: 1.0, ..none() };
    let (a, b) = (after(base(|_| {}), sx, 20), after(base(|c| c.stick_x_sign = -1.0), sx, 20));
    assert!(a.yaw_deg() < -1.0 && b.yaw_deg() > 1.0 && (a.yaw_deg() + b.yaw_deg()).abs() < 1e-3);
    let sy = CameraInput { stick_y: 1.0, ..none() };
    let (a, b) = (after(base(|_| {}), sy, 20), after(base(|c| c.stick_y_sign = -1.0), sy, 20));
    assert!(a.elev_deg() < e0 - 0.5 && b.elev_deg() > e0 + 0.5);
    // drag and stick agree by default (drag right and stick right both go the same way)
    let (d, s) = (after(base(|_| {}), drag_x, 1), after(base(|_| {}), sx, 20));
    assert!(d.yaw_deg() < 0.0 && s.yaw_deg() < 0.0);
}

#[test]
fn heading_encodings_decode_and_the_raw_path_follows_them() {
    let mut cv = CameraConventions::default();
    assert_eq!(cv.decode_heading(90.0), Some(90.0), "default: degrees");
    assert_eq!(cv.decode_heading(-90.0), Some(270.0));
    cv.heading_encoding = HeadingEncoding::Radians;
    assert!((cv.decode_heading(std::f32::consts::FRAC_PI_2).unwrap() - 90.0).abs() < 1e-3);
    cv.heading_encoding = HeadingEncoding::HalfTurns;
    assert_eq!(cv.decode_heading(0.5), Some(90.0));
    assert_eq!(cv.decode_heading(-0.5), Some(270.0));
    cv.heading_encoding = HeadingEncoding::SinOfHeading;
    assert!((cv.decode_heading(0.5).unwrap() - 30.0).abs() < 1e-3);
    cv.heading_branch_flip = true;
    assert!((cv.decode_heading(0.5).unwrap() - 150.0).abs() < 1e-3, "the other solution of sin");
    cv.heading_encoding = HeadingEncoding::CosOfHeading;
    assert!((cv.decode_heading(0.5).unwrap() - 300.0).abs() < 1e-3, "mirrored branch of cos");
    cv.heading_branch_flip = false;
    assert!((cv.decode_heading(0.5).unwrap() - 60.0).abs() < 1e-3);
    // not a sine or cosine, not finite: refused, never guessed
    for e in [HeadingEncoding::SinOfHeading, HeadingEncoding::CosOfHeading] {
        cv.heading_encoding = e;
        assert_eq!(cv.decode_heading(1.5), None);
    }
    for e in [HeadingEncoding::Degrees, HeadingEncoding::Radians, HeadingEncoding::HalfTurns, HeadingEncoding::SinOfHeading] {
        cv.heading_encoding = e;
        assert_eq!(cv.decode_heading(f32::NAN), None);
        assert_eq!(cv.decode_heading(f32::INFINITY), None);
    }
    // both components known: unambiguous
    let q = cv.decode_heading_pair(0.5, -(0.75f32).sqrt()).unwrap();
    assert!((q - 150.0).abs() < 1e-2);
    assert_eq!(cv.decode_heading_pair(0.0, 0.0), None);
    assert_eq!(cv.decode_heading_pair(f32::NAN, 1.0), None);

    // the camera built from the same raw value differs per encoding, and an undecodable value keeps the heading
    let place = |enc: HeadingEncoding, raw: f32| {
        let mut c = StudioCamera::new();
        c.conv.heading_encoding = enc;
        let ok = c.set_subject_raw([0.0; 3], Some(1.8), raw);
        c.snap_to_goal();
        (ok, pm(&c).0)
    };
    let (_, a) = place(HeadingEncoding::HalfTurns, 0.5);
    let (_, b) = place(HeadingEncoding::SinOfHeading, 0.5);
    let (_, d) = place(HeadingEncoding::Degrees, 90.0);
    assert!((a[0] - d[0]).abs() < 1e-3 && (a[1] - d[1]).abs() < 1e-3, "0.5 half turns == 90 degrees");
    assert!((a[0] - b[0]).abs() > 0.5, "sin reading of 0.5 is a different heading");
    let mut c = StudioCamera::new();
    c.conv.heading_encoding = HeadingEncoding::SinOfHeading;
    assert!(c.set_subject_raw([0.0; 3], Some(1.8), 0.5));
    let h = c.heading_deg();
    assert!(!c.set_subject_raw([0.0; 3], Some(1.8), 7.0));
    assert_eq!(c.heading_deg(), h);
}

#[test]
fn heading_sign_and_offset_flip_after_the_encoding() {
    let mut a = StudioCamera::new();
    a.conv.heading_encoding = HeadingEncoding::HalfTurns;
    a.set_subject_raw([0.0; 3], Some(1.8), 0.5);
    a.snap_to_goal();
    let mut b = a.clone();
    b.conv.heading_sign = -1.0;
    b.snap_to_goal();
    let (pa, _, _) = pm(&a);
    let (pb, _, _) = pm(&b);
    assert!((pa[0] + pb[0]).abs() < 1e-3, "sign mirrors across the Y axis: {pa:?} {pb:?}");
    let mut c = a.clone();
    c.conv.heading_offset_deg = 180.0;
    c.snap_to_goal();
    let (pc, t, _) = pm(&c);
    assert!((pc[0] - t[0]) * (pa[0] - t[0]) < 0.0, "offset turns the character around");
}

#[test]
fn origin_above_feet_and_fov_axis_flip_their_own_behaviour() {
    let mut a = StudioCamera::new();
    a.set_subject_origin([0.0, 0.0, 10.0], Some(1.8), 0.0);
    a.snap_to_goal();
    let mut b = StudioCamera::new();
    b.conv.origin_above_feet = 1.0;
    b.set_subject_origin([0.0, 0.0, 10.0], Some(1.8), 0.0);
    b.snap_to_goal();
    let (ta, tb) = (pm(&a).1, pm(&b).1);
    assert!((ta[2] - tb[2] - 1.0).abs() < 1e-3, "target drops by exactly the origin offset");
    let mut h = StudioCamera::new();
    h.conv.vertical_fov = false;
    h.set_subject([0.0; 3], Some(1.8), 0.0);
    h.snap_to_goal();
    let mut v = StudioCamera::new();
    v.set_subject([0.0; 3], Some(1.8), 0.0);
    v.snap_to_goal();
    assert!(h.distance() > v.distance() * 1.1, "a horizontal block fov at 16:9 needs more distance for the same vertical view");
}
