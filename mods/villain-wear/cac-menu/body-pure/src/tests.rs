use super::*;

fn b0(_: u32) -> f32 {
    0.0
}

#[test]
fn table_has_36_sliders_55_ids_no_dupes_no_forbidden() {
    assert_eq!(SLIDERS.len(), 36);
    let pairs = SLIDERS.iter().filter(|s| matches!(s.kind, Kind::Pair { .. })).count();
    assert_eq!(pairs, 19);
    let ids = all_ids();
    assert_eq!(ids.len(), 55);
    let mut u = ids.clone();
    u.sort_unstable();
    u.dedup();
    assert_eq!(u.len(), 55);
    assert!(ids.iter().all(|i| !forbidden(*i)));
    // every group is used and every label is non-empty
    for g in Group::ORDER {
        assert!(SLIDERS.iter().any(|s| s.group == g), "{g:?}");
    }
    assert!(SLIDERS.iter().all(|s| !s.label.is_empty()));
}

#[test]
fn forbidden_ids() {
    assert!(forbidden(0x976B_DCAB) && forbidden(0x9C97_8205) && forbidden(0x5EBE_BBE7));
    assert!(!offered(0x976B_DCAB) && !offered(0x9C97_8205) && !offered(0x5EBE_BBE7));
    assert!(!offered(0x1234_5678));
    let mut ov = Overrides::new();
    assert!(!ov.set(AGE_CONTROL, Some(0.5)));
    assert!(ov.is_empty());
}

#[test]
fn ctl_clamp() {
    assert_eq!(clamp_ctl(9.0), Some(1.5));
    assert_eq!(clamp_ctl(-9.0), Some(-0.5));
    assert_eq!(clamp_ctl(0.25), Some(0.25));
    assert_eq!(clamp_ctl(f32::NAN), None);
    assert_eq!(clamp_ctl(f32::INFINITY), None);
}

#[test]
fn size_clamps() {
    assert_eq!(clamp_size(0.5, None), Some(0.80));
    assert_eq!(clamp_size(2.0, None), Some(1.25));
    assert_eq!(clamp_size(0.85, Some(1.05)), Some(0.85), "allows scaling smaller than character's own down to 0.80");
    assert_eq!(clamp_size(0.5, Some(0.90)), Some(0.80), "clamped at CC_MIN_SIZE");
    assert_eq!(clamp_size(1.1, Some(0.95)), Some(1.1));
    assert_eq!(clamp_size(f32::NAN, None), None);
    // an absurd own value is not believed
    assert_eq!(size_floor(Some(5.0)), 0.80);
    assert_eq!(size_floor(Some(f32::NAN)), 0.80);
    // own above the ceiling band cannot make the floor exceed the ceiling
    assert!(size_floor(Some(1.29)) <= CC_MAX_SIZE);
    assert_eq!(size_to_w(0.80), 0.80 - 1.0);
}

#[test]
fn set_size_erases_when_own() {
    let mut ov = Overrides::new();
    assert!(set_size(&mut ov, Some(1.1), Some(1.0)));
    assert_eq!(ov.size, Some(1.1));
    assert!(set_size(&mut ov, Some(1.0), Some(1.0)));
    assert_eq!(ov.size, None);
    assert!(set_size(&mut ov, Some(0.3), Some(1.0)));
    assert_eq!(ov.size, Some(0.80), "clamped to CC_MIN_SIZE (0.80)");
    assert!(!set_size(&mut ov, Some(f32::NAN), None));
}

#[test]
fn pair_slider_maths() {
    let kind = Kind::Pair { more: SLIDERS[0].kind.ids()[0], less: SLIDERS[0].kind.ids()[1] };
    let (m, l) = (kind.ids()[0], kind.ids()[1]);
    let base = move |id: u32| if id == m { 0.25 } else if id == l { 0.5 } else { 0.0 };
    let (lo, hi) = range(kind, &base);
    assert!((lo - -(1.5 - 0.5)).abs() < 1e-6);
    assert!((hi - (1.5 - 0.25)).abs() < 1e-6);
    let mut ov = Overrides::new();
    assert!(set_position(kind, &base, &mut ov, 0.5));
    assert_eq!(ov.get(m), Some(0.75));
    assert_eq!(ov.get(l), None, "less stays at its own value");
    assert!((position(kind, &base, &ov) - 0.5).abs() < 1e-6);
    assert!(set_position(kind, &base, &mut ov, -0.25));
    assert_eq!(ov.get(m), None);
    assert_eq!(ov.get(l), Some(0.75));
    assert!((position(kind, &base, &ov) + 0.25).abs() < 1e-6);
    assert!(set_position(kind, &base, &mut ov, 0.0));
    assert!(ov.is_empty(), "equal to base erases the override");
    // out of range is clamped, never past 1.5
    assert!(set_position(kind, &base, &mut ov, 99.0));
    assert_eq!(ov.get(m), Some(1.5));
    assert!(!set_position(kind, &base, &mut ov, f32::NAN));
}

#[test]
fn single_slider_range() {
    let kind = Kind::Single(SLIDERS[1].kind.ids()[0]);
    let base = |_| 0.3;
    let (lo, hi) = range(kind, &base);
    assert!((lo - -0.8).abs() < 1e-6 && (hi - 1.2).abs() < 1e-6);
    let mut ov = Overrides::new();
    assert!(set_position(kind, &b0, &mut ov, 5.0));
    assert_eq!(ov.ctl[0].1, 1.5);
}

#[test]
fn text_round_trip_and_filters() {
    let mut ov = Overrides::new();
    ov.size = Some(1.1);
    assert!(ov.set(0x722b_3991, Some(0.25)));
    assert!(ov.set(0x083e_8443, Some(-0.3)));
    let t = to_text(&ov, Some(1.0));
    assert!(t.starts_with(FILE_HEADER));
    assert_eq!(t, to_text(&ov, Some(1.0)), "deterministic");
    let back = from_text(&t);
    assert_eq!(back.refused, 0);
    assert_eq!(back.own, Some(1.0));
    assert_eq!(back.ov.size, Some(1.1));
    assert_eq!(back.ov.get(0x722b_3991), Some(0.25));
    assert_eq!(back.ov.get(0x083e_8443), Some(-0.3));
    assert_eq!(back.ov.ctl.len(), 2);
}

#[test]
fn load_filters_age_head_unknown_and_clamps() {
    let t = "own 1.0\nsize 5\nc 976bdcab 1.0\nc 9c978205 1.0\nc 5ebebbe7 -1\nc 12345678 0.5\nc 722b3991 9.0\nc 083e8443 -9\nc 860a629a nan\ngarbage\nc zz 1\n";
    let l = from_text(t);
    assert_eq!(l.ov.size, Some(1.25));
    assert_eq!(l.ov.get(AGE_CONTROL), None);
    assert_eq!(l.ov.get(0x9C97_8205), None);
    assert_eq!(l.ov.get(0x5EBE_BBE7), None);
    assert_eq!(l.ov.get(0x1234_5678), None);
    assert_eq!(l.ov.get(0x722b_3991), Some(1.5));
    assert_eq!(l.ov.get(0x083e_8443), Some(-0.5));
    assert_eq!(l.ov.get(0x860a_629a), None);
    assert_eq!(l.refused, 7);
}

#[test]
fn load_size_floor_clamps_to_min_size() {
    assert_eq!(from_text("own 1.05\nsize 0.5\n").ov.size, Some(0.80));
    assert_eq!(from_text("size 0.85\nown 1.05\n").ov.size, Some(0.85), "allows size smaller than own");
    assert_eq!(from_text("size 0.1\n").ov.size, Some(0.80));
    assert_eq!(from_text("size inf\n").ov.size, None);
}

#[test]
fn write_text_never_emits_forbidden() {
    let ov = Overrides { size: None, ctl: vec![(AGE_CONTROL, 1.0), (0x722b_3991, 0.5)] };
    let t = to_text(&ov, None);
    assert!(!t.contains("976bdcab"));
    assert!(t.contains("c 722b3991 0.5000"));
}

#[test]
fn file_name_form() {
    assert_eq!(file_name(0x6B13_B6B4_3F95_9856), "villain-wear-body-6b13b6b43f959856.txt");
}

#[test]
fn hold_in_sync_and_write() {
    let mut h = Hold::new();
    assert_eq!(h.decide(1, 0.0, 0.5, 0), Decision::Write);
    assert_eq!(h.decide(1, 0.5, 0.5, 10), Decision::InSync);
    // a new slider value is a write, not a rewrite
    for t in 0..100u64 {
        let want = 0.1 * t as f32;
        assert_ne!(h.decide(1, want - 1.0, want, 20 + t), Decision::LetGo);
    }
}

#[test]
fn hold_lets_go_after_45_rewrites_in_3s() {
    let mut h = Hold::new();
    assert_eq!(h.decide(7, 0.0, 0.5, 0), Decision::Write);
    let mut res = vec![];
    for i in 1..=60u64 {
        res.push(h.decide(7, 0.0, 0.5, i * 10)); // game keeps putting 0.0 back
    }
    // 45 rewrites are tolerated; the 46th lets go
    assert!(res[..45].iter().all(|d| *d == Decision::Write));
    assert_eq!(res[45], Decision::LetGo);
    assert!(res[46..].iter().all(|d| *d == Decision::Skip));
    assert!(h.is_let_go(7));
    assert_eq!(h.let_go_ids(), vec![7]);
    // slider move: held again
    h.reset(7);
    assert!(!h.is_let_go(7));
    assert_eq!(h.decide(7, 0.0, 0.5, 5000), Decision::Write);
}

#[test]
fn hold_slow_rewrites_never_let_go() {
    let mut h = Hold::new();
    h.decide(3, 0.0, 0.5, 0);
    for i in 1..500u64 {
        assert_eq!(h.decide(3, 0.0, 0.5, i * 100), Decision::Write); // 10 per second at most 30 in a window
    }
}

#[test]
fn hold_reset_all() {
    let mut h = Hold::new();
    h.decide(7, 0.0, 0.5, 0);
    for i in 1..=60u64 {
        h.decide(7, 0.0, 0.5, i);
    }
    assert!(h.is_let_go(7));
    h.reset_all();
    assert!(h.let_go_ids().is_empty());
}

#[test]
fn gate_blocks_and_settles() {
    let mut g = Gate::new();
    assert!(!g.update(true, 0));
    assert!(!g.update(false, 100));
    assert!(!g.update(false, 100 + SETTLE_MS - 1));
    assert!(g.update(false, 100 + SETTLE_MS));
    assert!(!g.update(true, 10_000), "a fade starts again");
    assert!(!g.update(false, 10_001));
    assert!(g.update(false, 10_001 + SETTLE_MS));
}

fn ident() -> [f32; 16] {
    let mut m = [0.0; 16];
    m[0] = 1.0;
    m[5] = 1.0;
    m[10] = 1.0;
    m[12] = 10.0;
    m[13] = 20.0;
    m[14] = 30.0;
    m
}

#[test]
fn matrix_rule() {
    let ped = ident();
    let mut m = ident();
    m[7] = -0.058;
    m[11] = -0.058;
    assert_eq!(matrix_verdict(&m, &ped, -0.058), MatrixVerdict::Equal);
    assert_eq!(matrix_verdict(&m, &ped, 0.1), MatrixVerdict::Write);
    let mut far = m;
    far[12] = 12.0;
    assert_eq!(matrix_verdict(&far, &ped, 0.1), MatrixVerdict::NotHers);
    let mut big = m;
    big[7] = 1.0;
    big[11] = 1.0;
    assert_eq!(matrix_verdict(&big, &ped, 0.1), MatrixVerdict::NotHers);
    let mut unequal = m;
    unequal[11] = -0.03;
    assert_eq!(matrix_verdict(&unequal, &ped, 0.1), MatrixVerdict::NotHers);
    let mut nan = m;
    nan[7] = f32::NAN;
    assert_eq!(matrix_verdict(&nan, &ped, 0.1), MatrixVerdict::NotHers);
    // a matrix left at either experimental end is still hers, so the floor can go back on
    for size in [EXP_MIN_SIZE, EXP_MAX_SIZE] {
        let mut x = m;
        x[7] = size_to_w(size);
        x[11] = size_to_w(size);
        assert_eq!(matrix_verdict(&x, &ped, size_to_w(CC_MIN_SIZE)), MatrixVerdict::Write, "size {size}");
        assert_eq!(matrix_verdict(&x, &ped, size_to_w(size)), MatrixVerdict::Equal);
    }
}

#[test]
fn own_size_band() {
    assert_eq!(own_size_from_w(-0.058), Some(1.0 - 0.058));
    assert_eq!(own_size_from_w(0.9), None);
    assert_eq!(own_size_from_w(f32::NAN), None);
}

#[test]
fn config_key() {
    assert!(!parse_config(""));
    assert!(!parse_config("preview_copy = on\n"));
    assert!(parse_config("body_shape = on\n"));
    assert!(parse_config("Body_Shape=ON # x\n"));
    assert!(!parse_config("body_shape = off\n"));
    assert!(!parse_config("body_shape = on\nbody_shape = off\n"));
}

#[test]
fn shared_ui_gating() {
    let _one = shared::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut s = shared::lock();
        s.enabled = true;
        s.ready = false;
        s.moved.clear();
    }
    assert!(!shared::ui_set_slider(0, 0.2), "not ready: refused");
    {
        let mut s = shared::lock();
        s.ready = true;
        s.own_size = Some(1.0);
    }
    assert!(shared::available());
    assert!(shared::ui_set_slider(0, 0.2));
    assert!(!shared::ui_set_slider(999, 0.2));
    assert!(shared::ui_set_size(Some(0.1)));
    {
        let s = shared::lock();
        assert_eq!(s.ov.size, Some(0.80), "clamped to CC_MIN_SIZE (0.80)");
        assert_eq!(s.ov.ctl.len(), 1);
        assert_eq!(s.moved.len(), 2);
        let (pos, lo, hi) = shared::slider_view(&s, SLIDERS[0].kind);
        assert!((pos - 0.2).abs() < 1e-6 && lo < 0.0 && hi > 0.0);
    }
    shared::ui_reset_all();
    assert!(shared::lock().ov.is_empty());
    let mut s = shared::lock();
    (s.enabled, s.ready, s.own_size) = (false, false, None);
}

#[test]
fn target_is_the_copy_only() {
    assert_eq!(target(0, 0x1000), Err("not_copy"), "no copy: the player is refused");
    assert_eq!(target(0, 0), Err("not_copy"));
    assert_eq!(target(0x2000, 0x1000), Ok(0x2000));
    assert_eq!(target(0x1000, 0x1000), Err("not_copy"), "a copy that is the player is no copy");
}

#[test]
fn experimental_ranges_widen_body_only() {
    assert_eq!(clamp_ctl_in(-3.0, false), Some(CTL_MIN));
    assert_eq!(clamp_ctl_in(-3.0, true), Some(EXP_CTL_MIN));
    assert_eq!(clamp_ctl_in(9.0, true), Some(EXP_CTL_MAX));
    assert_eq!(clamp_ctl_in(f32::NAN, true), None);
    assert_eq!(clamp_size_in(0.1, false), Some(CC_MIN_SIZE));
    assert_eq!(clamp_size_in(0.1, true), Some(EXP_MIN_SIZE));
    assert_eq!(clamp_size_in(9.0, true), Some(EXP_MAX_SIZE));
    assert_eq!(clamp_size_in(f32::INFINITY, true), None);
    // the default mode is the one every other test runs in
    assert!(!experimental());
    assert_eq!(size_floor(None), CC_MIN_SIZE);
    assert_eq!(size_ceiling(), CC_MAX_SIZE);
    // fixed in every mode: the age and head-scale controls are never offered, the face's head and eye maxima stay
    assert!(forbidden(AGE_CONTROL) && !offered(AGE_CONTROL));
    assert!(HEAD_SCALE_CONTROLS.iter().all(|&id| forbidden(id) && !offered(id)));
    assert_eq!((face::HEAD_MAX, face::EYE_MAX), (0.10, 0.12));
    // every size either mode can write is still a recognised size matrix value
    for exp in [false, true] {
        let (lo, hi) = size_bounds_in(exp);
        assert!(size_to_w(lo).abs() < SIZE_W_LIMIT && size_to_w(hi).abs() < SIZE_W_LIMIT);
    }
}

#[test]
fn small_size_only_when_dressed() {
    assert_eq!(safe_size(0.5, true), 0.5);
    assert_eq!(safe_size(0.5, false), CC_MIN_SIZE);
    assert_eq!(safe_size(1.5, false), 1.5, "bigger sizes are never held back");
    assert_eq!(safe_size(CC_MIN_SIZE, false), CC_MIN_SIZE);
}

#[test]
fn small_gate_tightens_at_once_and_loosens_after_settling() {
    let mut g = SmallGate::default();
    let t0 = 10_000;
    // dressed, but not settled yet
    assert!(!g.update(Some((1, true)), 0, t0));
    assert!(!g.update(Some((1, true)), 0, t0 + SMALL_SETTLE_MS - 1));
    assert!(g.update(Some((1, true)), 0, t0 + SMALL_SETTLE_MS));
    // dressed to dressed (another top) keeps it
    assert!(g.update(Some((2, true)), 0, t0 + SMALL_SETTLE_MS + 5));
    // undressed: off at once
    assert!(!g.update(Some((3, false)), 0, t0 + SMALL_SETTLE_MS + 6));
    // dressed again: settles again from the change
    let t1 = t0 + SMALL_SETTLE_MS + 7;
    assert!(!g.update(Some((4, true)), 0, t1));
    assert!(g.update(Some((4, true)), 0, t1 + SMALL_SETTLE_MS));
    // unreadable (or the worn list does not decide): off at once, settles again after
    assert!(!g.update(None, 0, t1 + SMALL_SETTLE_MS + 1));
    let t2 = t1 + SMALL_SETTLE_MS + 2;
    assert!(!g.update(Some((4, true)), 0, t2));
    assert!(g.update(Some((4, true)), 0, t2 + SMALL_SETTLE_MS));
    // an announced dress ends it even when the worn list has not changed yet
    let t3 = t2 + SMALL_SETTLE_MS + 1;
    assert!(!g.update(Some((4, true)), 1, t3));
    assert!(!g.update(Some((4, true)), 1, t3 + SMALL_SETTLE_MS - 1));
    assert!(g.update(Some((4, true)), 1, t3 + SMALL_SETTLE_MS));
    // another ped or model: settles again
    g.reset();
    let t4 = t3 + SMALL_SETTLE_MS + 1;
    assert!(!g.update(Some((4, true)), 1, t4));
    assert!(g.update(Some((4, true)), 1, t4 + SMALL_SETTLE_MS));
}

#[test]
fn weight_and_muscle_move_every_part_the_same_share() {
    let fat: Vec<_> = SLIDERS.iter().filter(|s| Mass::Fat.has(s)).collect();
    let muscle: Vec<_> = SLIDERS.iter().filter(|s| Mass::Muscle.has(s)).collect();
    assert_eq!((fat.len(), muscle.len()), (12, 14), "every fat and muscle control of the title");
    // a trained body: its muscles stand high already, its belly fat not
    let mut base: Vec<(u32, f32)> = all_ids().into_iter().map(|id| (id, 0.0)).collect();
    for (id, v) in &mut base {
        if muscle.iter().any(|s| s.kind.ids().contains(id)) {
            *v = 1.0;
        }
    }
    let own = |id: u32| base.iter().find(|(i, _)| *i == id).unwrap().1;
    let mut ov = Overrides::new();
    let (pos, lo, hi) = mass_view(Mass::Muscle, &base, &ov);
    assert!(pos == 0.0 && (lo + 1.5).abs() < 1e-5 && (hi - 0.5).abs() < 1e-5);
    assert!(set_mass(Mass::Muscle, &base, &mut ov, hi));
    assert!(muscle.iter().all(|s| (position(s.kind, &own, &ov) - 0.5).abs() < 1e-5), "more muscle than the trained body has");
    assert!(set_mass(Mass::Fat, &base, &mut ov, 0.75));
    assert!((mass_view(Mass::Fat, &base, &ov).0 - 0.75).abs() < 1e-5, "the knob stands where it was put");
    assert!(ov.get(0xefc8_58c0).is_some_and(|v| v > 0.7) && ov.get(0x3346_33c1).is_some_and(|v| v > 0.7), "belly and neck");
    assert!(set_mass(Mass::Fat, &base, &mut ov, -0.5));
    assert!(ov.get(0xefc8_58c0).is_none() && ov.get(0x74a5_940e).is_some());
    assert!(set_mass(Mass::Fat, &base, &mut ov, 0.0) && set_mass(Mass::Muscle, &base, &mut ov, 0.0));
    assert!(ov.is_empty(), "0 is the character's own");
    assert!(!set_mass(Mass::Fat, &base, &mut ov, f32::NAN));
}

#[test]
fn a_slider_uses_the_controls_the_body_has() {
    let pair = Kind::Pair { more: 1, less: 2 };
    assert_eq!(on_body(pair, &[]), Some(pair), "not read yet");
    assert_eq!(on_body(pair, &[(1, 0.0), (2, 0.0)]), Some(pair));
    assert_eq!(on_body(pair, &[(1, 0.0)]), Some(Kind::Single(1)));
    assert_eq!(on_body(pair, &[(3, 0.0)]), None);
    assert_eq!(on_body(Kind::Single(3), &[(1, 0.0)]), None);
}
