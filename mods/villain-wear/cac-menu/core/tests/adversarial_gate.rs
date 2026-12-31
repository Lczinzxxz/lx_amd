//! Adversarial tester 3, gate side: the entry gate policy (written against the REQUIRED fail-closed policy: known safe
//! proceeds, known unsafe refuses, unknown refuses), the signal decoder and the GateFeed integration.
//! `#[ignore = "fails until fail-closed gate lands"]` marks what the pre-fail-closed code cannot pass; `BUG:` marks other defects.

use std::collections::BTreeMap;

use cac_core::coordination::appearance_input_for;
use cac_core::{
    check_gate_info, decode_position, unknown_gates, Availability, CameraMode, Environment, Facet, FacetValue, GateFeed, GateInfo, GateSignals, LoadEdge, MemoryRecordStore, Pose,
    RawSignals, StudioConfig, StudioEvent, StudioWorld, World, WorldError, WorldInput, WorldPhase, WorldSubject, LOAD_QUIET_MS, POSITION_JUMP, RESUME_RETRY_MS,
};

const P: [f32; 3] = [-3800.0, 2400.0, 20.0];

fn safe() -> GateInfo {
    GateInfo {
        player_present: Some(true),
        paused: Some(false),
        in_vehicle: Some(false),
        wanted_stars: Some(0),
        health_fraction: Some(1.0),
        loading: Some(false),
        cutscene: Some(false),
        mission: Some(false),
        interior_transition: Some(false),
        phone_open: Some(false),
        swimming: Some(false),
        ragdoll: Some(false),
    }
}

type Setter = fn(&mut GateInfo);
fn unsafe_setters() -> Vec<(&'static str, Setter)> {
    vec![
        ("player_present", |g| g.player_present = Some(false)),
        ("paused", |g| g.paused = Some(true)),
        ("in_vehicle", |g| g.in_vehicle = Some(true)),
        ("wanted_stars", |g| g.wanted_stars = Some(1)),
        ("wanted_stars max", |g| g.wanted_stars = Some(u32::MAX)),
        ("health 0", |g| g.health_fraction = Some(0.0)),
        ("health just below", |g| g.health_fraction = Some(0.2499)),
        ("health negative", |g| g.health_fraction = Some(-1.0)),
        ("loading", |g| g.loading = Some(true)),
        ("cutscene", |g| g.cutscene = Some(true)),
        ("mission", |g| g.mission = Some(true)),
        ("interior_transition", |g| g.interior_transition = Some(true)),
        ("phone_open", |g| g.phone_open = Some(true)),
        ("swimming", |g| g.swimming = Some(true)),
        ("ragdoll", |g| g.ragdoll = Some(true)),
    ]
}
fn unknown_setters() -> Vec<(&'static str, Setter)> {
    vec![
        ("player_present", |g| g.player_present = None),
        ("paused", |g| g.paused = None),
        ("in_vehicle", |g| g.in_vehicle = None),
        ("wanted_stars", |g| g.wanted_stars = None),
        ("health_fraction", |g| g.health_fraction = None),
        ("loading", |g| g.loading = None),
        ("cutscene", |g| g.cutscene = None),
        ("mission", |g| g.mission = None),
        ("interior_transition", |g| g.interior_transition = None),
        ("phone_open", |g| g.phone_open = None),
        ("swimming", |g| g.swimming = None),
        ("ragdoll", |g| g.ragdoll = None),
    ]
}

#[test]
fn known_safe_proceeds_boundaries() {
    assert!(check_gate_info(&safe()).is_ok());
    for h in [0.25f32, 0.2500001, 0.5, 1.0] {
        let mut g = safe();
        g.health_fraction = Some(h);
        assert!(check_gate_info(&g).is_ok(), "health {h}");
    }
}

#[test]
fn each_known_unsafe_signal_refuses_alone_and_with_others() {
    for (name, set) in unsafe_setters() {
        let mut g = safe();
        set(&mut g);
        assert!(check_gate_info(&g).is_err(), "{name}");
        // plus unknowns elsewhere still refuses
        let mut g2 = g.clone();
        g2.cutscene = if name == "cutscene" { Some(true) } else { None };
        assert!(check_gate_info(&g2).is_err(), "{name} + unknown");
    }
}

#[test]
fn unknown_gates_lists_exactly_the_unknown_ones_in_table_order() {
    assert!(unknown_gates(&safe()).is_empty());
    assert_eq!(unknown_gates(&GateInfo::default()).len(), 12);
    for (name, set) in unknown_setters() {
        let mut g = safe();
        set(&mut g);
        assert_eq!(unknown_gates(&g).len(), 1, "{name}");
    }
}

#[test]
#[ignore = "fails until fail-closed gate lands"]
fn every_single_unknown_signal_refuses_entry() {
    let mut proceeded = vec![];
    for (name, set) in unknown_setters() {
        let mut g = safe();
        set(&mut g);
        if check_gate_info(&g).is_ok() {
            proceeded.push(name);
        }
    }
    assert!(proceeded.is_empty(), "entry allowed with these signals unknown: {proceeded:?}");
}

#[test]
#[ignore = "fails until fail-closed gate lands"]
fn all_unknown_refuses_entry() {
    assert!(check_gate_info(&GateInfo::default()).is_err());
}

#[test]
#[ignore = "fails until fail-closed gate lands (NaN health is an unusable value, i.e. unknown; `NaN < 0.25` is false so it passes today)"]
fn nan_health_refuses_entry() {
    let mut g = safe();
    g.health_fraction = Some(f32::NAN);
    assert!(check_gate_info(&g).is_err());
}

// ---------------------------------------------------------------------------------------------- machine open vs unreadable gate_info

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    gate: GateInfo,
    gate_err: Option<WorldError>,
    subject_ready: bool,
    writes: usize,
}
impl W {
    fn new() -> W {
        let mut vals = BTreeMap::new();
        vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [10.0, 1.0, 2.0], heading: 0.5 }));
        vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 });
        vals.insert(Facet::Weather, FacetValue::Weather { id: 2, locked: false });
        vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        vals.insert(Facet::Input, FacetValue::Input { blocked: false });
        vals.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
        W { vals, gate: safe(), gate_err: None, subject_ready: true, writes: 0 }
    }
    fn clock(&self) -> FacetValue {
        self.vals[&Facet::Clock]
    }
}
impl World for W {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        if self.subject_ready { Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 1 }) } else { Err(WorldError::NotReady) }
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        self.writes += 1;
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        match &self.gate_err {
            Some(e) => Err(e.clone()),
            None => Ok(self.gate.clone()),
        }
    }
}

fn config() -> StudioConfig {
    StudioConfig { weather_clear_id: Some(0), studio_pose: Some(Pose { pos: [500.0, 1.0, 2.0], heading: 0.5 }), camera: None, availability: |_| Availability::Available }
}

#[test]
fn open_refuses_when_the_game_is_not_ready_to_answer_the_gate() {
    let mut w = W::new();
    w.gate_err = Some(WorldError::NotReady);
    let mut s = MemoryRecordStore::default();
    let mut sw = StudioWorld::new(config());
    let ev = sw.input(WorldInput::Open(Environment::CharacterStudio), &mut w, &mut s, 1000);
    assert!(matches!(ev[0], StudioEvent::Refused(_)));
    assert!(w.writes == 0 && s.saves == 0);
}

#[test]
#[ignore = "fails until fail-closed gate lands (Unsupported/Refused gate_info is treated as all-unknown-and-proceed today)"]
fn open_refuses_when_gate_info_is_unsupported_or_refused() {
    for e in [WorldError::Unsupported, WorldError::Refused("x")] {
        let mut w = W::new();
        w.gate_err = Some(e.clone());
        let mut s = MemoryRecordStore::default();
        let mut sw = StudioWorld::new(config());
        let ev = sw.input(WorldInput::Open(Environment::CharacterStudio), &mut w, &mut s, 1000);
        assert!(ev.iter().any(|x| matches!(x, StudioEvent::Refused(_))), "{e:?}: entered with no gate information");
        assert_eq!(sw.phase(), WorldPhase::Closed);
    }
}

#[test]
#[ignore = "fails until fail-closed gate lands (an all-None GateInfo enters today)"]
fn open_refuses_when_every_gate_is_unknown() {
    let mut w = W::new();
    w.gate = GateInfo::default();
    let mut s = MemoryRecordStore::default();
    let mut sw = StudioWorld::new(config());
    let ev = sw.input(WorldInput::Open(Environment::CharacterStudio), &mut w, &mut s, 1000);
    assert!(ev.iter().any(|x| matches!(x, StudioEvent::Refused(_))));
    assert_eq!(w.writes, 0);
}

// ---------------------------------------------------------------------------------------------- decoder

fn raw(pause: u8, veh: u64, ped: u64, pos: [f32; 3]) -> RawSignals {
    RawSignals { pause_byte: Some(pause), vehicle_ptr: Some(veh), ped_ptr: Some(ped), position: Some(pos) }
}

#[test]
fn pause_byte_table_0_1_2_3_255_and_unreadable() {
    // (byte, paused, loading-cause)
    for (b, paused, trans) in [(0u8, false, false), (1, true, false), (2, true, true), (3, true, false), (127, true, false), (255, true, false)] {
        let mut s = GateSignals::new();
        let o = s.observe(raw(b, 0, 5, P));
        assert_eq!(o.gate.paused, Some(paused), "byte {b}");
        assert_eq!(o.cause.transition_byte, trans, "byte {b}");
        assert_eq!(o.gate.loading, Some(trans), "byte {b}");
        // the deferred gates have no signal yet and now refuse entry while unknown (fail-closed): fill only them safe here
        let mut g = o.gate.clone();
        g.wanted_stars.get_or_insert(0);
        g.health_fraction.get_or_insert(1.0);
        g.cutscene.get_or_insert(false);
        g.mission.get_or_insert(false);
        g.interior_transition.get_or_insert(false);
        g.phone_open.get_or_insert(false);
        g.swimming.get_or_insert(false);
        g.ragdoll.get_or_insert(false);
        assert_eq!(check_gate_info(&g).is_err(), paused, "byte {b}");
    }
    let mut s = GateSignals::new();
    let o = s.observe(RawSignals { pause_byte: None, vehicle_ptr: Some(0), ped_ptr: Some(5), position: Some(P) });
    assert_eq!(o.gate.paused, None);
    assert!(!o.cause.any(), "an unreadable pause byte is not a load");
}

#[test]
fn vehicle_pointer_any_nonzero_is_in_vehicle() {
    for v in [1u64, 0xdead_beef, u64::MAX] {
        let mut s = GateSignals::new();
        assert_eq!(s.observe(raw(0, v, 5, P)).gate.in_vehicle, Some(true));
    }
}

#[test]
fn ped_pointer_extremes() {
    let mut s = GateSignals::new();
    s.observe(raw(0, 0, u64::MAX, P));
    let o = s.observe(raw(0, 0, 1, P));
    assert!(o.cause.ped_replaced && o.edge == Some(LoadEdge::Started));
    let o = s.observe(raw(0, 0, 1, P));
    assert_eq!(o.edge, Some(LoadEdge::Ended));
}

#[test]
fn position_jump_boundary_at_the_provisional_threshold() {
    assert_eq!(POSITION_JUMP, 200.0);
    let at = |d: [f32; 3]| {
        let mut s = GateSignals::new();
        s.observe(raw(0, 0, 5, P));
        s.observe(raw(0, 0, 5, [P[0] + d[0], P[1] + d[1], P[2] + d[2]])).cause.position_jump
    };
    assert!(!at([200.0, 0.0, 0.0]), "exactly the threshold is not a jump");
    assert!(at([200.01, 0.0, 0.0]));
    assert!(!at([199.99, 0.0, 0.0]));
    assert!(at([0.0, 0.0, 200.5]), "vertical jump counts");
    assert!(at([120.0, 120.0, 120.0]), "3D distance 207");
    assert!(!at([115.0, 115.0, 0.0]), "3D distance 162");
    assert!(at([1.0e30, 0.0, 0.0]));
    assert!(at([-1.0e30, 1.0e30, 0.0]), "squares overflow to infinity: still a jump");
}

#[test]
fn sub_threshold_hops_are_invisible_documented_false_negative() {
    // A teleport staged in hops of 199 units, one per sample, is never seen (nor is a very fast mover): the threshold is per sample.
    let mut s = GateSignals::new();
    let mut p = P;
    s.observe(raw(0, 0, 5, p));
    for _ in 0..30 {
        p[0] += 199.0;
        assert!(!s.observe(raw(0, 0, 5, p)).cause.any());
    }
    // and the converse false positive: a legitimate long gap between samples
    let o = s.observe(raw(0, 0, 5, [p[0] + 300.0, p[1], p[2]]));
    assert!(o.cause.position_jump && o.edge == Some(LoadEdge::Started));
}

#[test]
fn unreadable_position_keeps_last_good_one_for_comparison() {
    let mut s = GateSignals::new();
    s.observe(raw(0, 0, 5, P));
    for _ in 0..5 {
        let o = s.observe(RawSignals { pause_byte: Some(0), vehicle_ptr: Some(0), ped_ptr: Some(5), position: None });
        assert!(!o.cause.any());
    }
    let o = s.observe(raw(0, 0, 5, [P[0] + 5000.0, P[1], P[2]]));
    assert!(o.cause.position_jump);
}

#[test]
fn nan_position_must_not_hide_the_next_jump() {
    let mut s = GateSignals::new();
    s.observe(raw(0, 0, 5, P));
    let o = s.observe(raw(0, 0, 5, [f32::NAN, 0.0, 0.0]));
    // fail-closed: an unusable position is at least not a silent 'fine'
    let flagged_now = o.cause.any();
    let o2 = s.observe(raw(0, 0, 5, [P[0] + 5000.0, P[1], P[2]]));
    assert!(flagged_now || o2.cause.position_jump, "neither the NaN sample nor the 5000-unit teleport after it was noticed");
}

#[test]
fn infinite_position_is_one_event_not_two() {
    let mut s = GateSignals::new();
    s.observe(raw(0, 0, 5, P));
    assert!(s.observe(raw(0, 0, 5, [f32::INFINITY, 0.0, 0.0])).cause.position_jump);
    // back to the real place: this is the return from the same glitch, the studio gets one more yield only through the debounce
    let o = s.observe(raw(0, 0, 5, P));
    assert!(!o.cause.position_jump || o.edge.is_none());
}

#[test]
fn decode_position_extremes() {
    let mk = |x: f32, y: f32, z: f32, sx: i16, sy: i16| {
        let mut b = [0u8; 16];
        b[0..4].copy_from_slice(&x.to_le_bytes());
        b[4..8].copy_from_slice(&y.to_le_bytes());
        b[8..12].copy_from_slice(&z.to_le_bytes());
        b[12..14].copy_from_slice(&sx.to_le_bytes());
        b[14..16].copy_from_slice(&sy.to_le_bytes());
        b
    };
    assert_eq!(decode_position(&mk(0.0, 0.0, 0.0, 0, 0)), Some([0.0, 0.0, 0.0]));
    assert_eq!(decode_position(&mk(1.0, 2.0, 3.0, -1, 1)), Some([1.0 - 32.0, 2.0 + 32.0, 3.0]));
    assert!(decode_position(&mk(0.0, 0.0, 0.0, i16::MIN, i16::MAX)).is_some());
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(decode_position(&mk(bad, 0.0, 0.0, 0, 0)), None);
        assert_eq!(decode_position(&mk(0.0, bad, 0.0, 0, 0)), None);
        assert_eq!(decode_position(&mk(0.0, 0.0, bad, 0, 0)), None);
    }
    for i in 0..16 {
        let mut b = mk(1.0, 2.0, 3.0, 1, 1);
        for v in 0..=255u8 {
            b[i] = v; // never panics
            let _ = decode_position(&b);
        }
    }
}

// ---------------------------------------------------------------------------------------------- feed integration

struct Rig {
    feed: GateFeed,
    sw: StudioWorld,
    w: W,
    store: MemoryRecordStore,
    now: u64,
}
impl Rig {
    fn new() -> Rig {
        Rig { feed: GateFeed::new(), sw: StudioWorld::new(config()), w: W::new(), store: MemoryRecordStore::default(), now: 1_000 }
    }
    fn pump(&mut self, r: RawSignals) -> Vec<StudioEvent> {
        let ev = self.feed.pump(r, self.now, &mut self.sw, &mut self.w, &mut self.store);
        self.w.gate = self.feed.gate().clone();
        // the world adapter only knows what the feed knows; unknown stays unknown, except the four signals the readers cannot give
        // are filled safe here so that the machine's own open() sees only the feed's verdict
        let g = &mut self.w.gate;
        g.wanted_stars.get_or_insert(0);
        g.health_fraction.get_or_insert(1.0);
        g.cutscene.get_or_insert(false);
        g.mission.get_or_insert(false);
        g.interior_transition.get_or_insert(false);
        g.phone_open.get_or_insert(false);
        g.swimming.get_or_insert(false);
        g.ragdoll.get_or_insert(false);
        ev
    }
    fn adv(&mut self, ms: u64) {
        self.now += ms;
    }
    fn tick(&mut self) -> Vec<StudioEvent> {
        self.now += 16;
        self.sw.input(WorldInput::Tick, &mut self.w, &mut self.store, self.now)
    }
    fn open(&mut self, env: Environment) -> Vec<StudioEvent> {
        self.sw.input(WorldInput::Open(env), &mut self.w, &mut self.store, self.now)
    }
    fn active(&mut self) {
        self.pump(raw(0, 0, 5, P));
        self.open(Environment::CharacterStudio);
        for _ in 0..12 {
            self.tick();
        }
        assert_eq!(self.sw.phase(), WorldPhase::Active);
    }
    fn quiet_window(&mut self, r: RawSignals) -> Vec<StudioEvent> {
        let mut ev = vec![];
        for _ in 0..4 {
            self.adv(1_000);
            ev.extend(self.pump(r));
        }
        ev
    }
}
fn yields(ev: &[StudioEvent]) -> usize {
    ev.iter().filter(|e| matches!(e, StudioEvent::Yielded(_))).count()
}

#[test]
fn entry_gate_for_each_pause_byte_through_the_feed() {
    for b in [0u8, 1, 2, 3, 255] {
        let mut r = Rig::new();
        r.pump(raw(b, 0, 5, P));
        assert_eq!(r.feed.gate().paused, Some(b != 0));
        let ev = r.open(Environment::CharacterStudio);
        assert_eq!(matches!(ev.first(), Some(StudioEvent::Refused(_))), b != 0, "byte {b}");
    }
}

#[test]
fn quiet_window_boundary_entry_refused_until_exactly_load_quiet_ms() {
    let mut r = Rig::new();
    r.pump(raw(0, 0, 5, P));
    r.adv(10);
    r.pump(raw(2, 0, 5, P)); // load indicator at t
    let t = r.now;
    for dt in [1u64, 1_000, LOAD_QUIET_MS - 1] {
        r.now = t + dt;
        r.pump(raw(0, 0, 5, P));
        assert!(r.feed.loading() && r.feed.entry_check().is_err(), "dt {dt}");
        assert!(matches!(r.open(Environment::CharacterStudio).first(), Some(StudioEvent::Refused(_))));
    }
    r.now = t + LOAD_QUIET_MS;
    r.pump(raw(0, 0, 5, P));
    assert!(!r.feed.loading());
    // the feed alone never verifies the deferred gates (fail-closed); the rig's world side fills them
    assert!(r.feed.entry_check().is_err());
    assert!(check_gate_info(&r.w.gate).is_ok());
    r.open(Environment::CharacterStudio);
    assert_eq!(r.sw.phase(), WorldPhase::Entering);
}

#[test]
fn ped_replaced_mid_session_is_a_load_pulse_never_a_model_change() {
    let mut r = Rig::new();
    r.active();
    let mut all = vec![];
    all.extend(r.pump(raw(0, 0, 6, P))); // ped pointer replaced, same place
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    all.extend(r.quiet_window(raw(0, 0, 6, P)));
    for _ in 0..3 {
        all.extend(r.tick());
    }
    assert_eq!(r.sw.phase(), WorldPhase::Active, "session survives a ped pointer change");
    assert!(!all.contains(&StudioEvent::SubjectChanged));
    assert!(all.iter().all(|e| appearance_input_for(e).is_none()), "the appearance side must hear nothing: {all:?}");
    assert_eq!(r.w.clock(), FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
}

#[test]
fn ped_replaced_while_entering_ends_clean_and_original() {
    for after_ticks in 0..5 {
        let mut r = Rig::new();
        r.pump(raw(0, 0, 5, P));
        r.open(Environment::CharacterStudio);
        for _ in 0..after_ticks {
            r.tick();
        }
        r.adv(100);
        r.pump(raw(0, 0, 6, P));
        r.quiet_window(raw(0, 0, 6, P));
        for _ in 0..15 {
            r.tick();
        }
        assert_eq!(r.sw.phase(), WorldPhase::Closed, "after_ticks {after_ticks}");
        assert!(r.store.rec.is_none());
        assert_eq!(r.w.clock(), FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 });
        assert_eq!(r.w.vals[&Facet::Input], FacetValue::Input { blocked: false });
    }
}

#[test]
fn placeholder_then_real_ped_flapping_is_one_yield_and_one_resume() {
    let mut r = Rig::new();
    r.active();
    let mut all = vec![];
    // ped 0 -> placeholder 7 -> 0 -> real 8 -> 9 (two replacements), each ~1 s apart
    for ped in [0u64, 0, 7, 0, 8, 9, 9] {
        r.adv(1_000);
        all.extend(r.pump(raw(0, 0, ped, P)));
    }
    assert_eq!(yields(&all), 1, "{all:?}");
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert!(r.feed.loading());
    // the debounce restarts at the LAST indicator
    let last_indicator = r.now - 1_000; // the replacement 8->9 sample
    r.now = last_indicator + LOAD_QUIET_MS - 1;
    r.pump(raw(0, 0, 9, P));
    assert!(r.feed.loading());
    r.now = last_indicator + LOAD_QUIET_MS;
    r.pump(raw(0, 0, 9, P));
    assert!(!r.feed.loading());
    for _ in 0..3 {
        r.tick();
    }
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    assert!(!all.contains(&StudioEvent::SubjectChanged));
}

#[test]
fn pause_byte_flapping_2_0_2_0_is_one_load() {
    let mut r = Rig::new();
    r.active();
    let mut all = vec![];
    for i in 0..20 {
        r.adv(400);
        all.extend(r.pump(raw(if i % 2 == 0 { 2 } else { 0 }, 0, 5, P)));
    }
    assert_eq!(yields(&all), 1);
    r.quiet_window(raw(0, 0, 5, P));
    r.tick();
    assert_eq!(r.sw.phase(), WorldPhase::Active);
}

#[test]
fn pause_menu_byte_1_mid_session_ends_the_studio_and_restores() {
    // premise update (lead decision): pause byte 1 (pause menu or phone) is an unsafe state mid-session; the machine ends
    // the studio through the normal safe restore (the pause menu is where saves start).
    let mut r = Rig::new();
    r.active();
    r.adv(500);
    r.pump(raw(1, 0, 5, P));
    for _ in 0..10 {
        r.adv(500);
        r.pump(raw(1, 0, 5, P));
        r.tick();
    }
    assert_eq!(r.sw.phase(), WorldPhase::Closed);
    assert!(r.feed.entry_check().is_err(), "and a new entry would be refused");
}

#[test]
fn vehicle_signal_mid_session_ends_the_studio_and_blocks_reentry() {
    // premise update (lead decision, see adversarial3::vehicle_appearing_mid_session_ends_the_studio).
    let mut r = Rig::new();
    r.active();
    r.adv(100);
    r.pump(raw(0, 0xabc, 5, P));
    r.tick();
    r.tick();
    // premise update: the vehicle owns the position (skipped), so it is unresolved: record kept, RecoveryRequired
    assert_eq!(r.sw.phase(), WorldPhase::RecoveryRequired);
    assert!(r.store.rec.is_some());
    assert_eq!(r.feed.gate().in_vehicle, Some(true));
    assert_eq!(r.feed.entry_check().unwrap_err().gate, "vehicle");
}

#[test]
fn teleport_during_a_load_ends_the_studio_without_teleporting_back() {
    let mut r = Rig::new();
    r.active();
    // ped goes away, comes back far away (save loaded elsewhere)
    r.adv(100);
    r.pump(raw(0, 0, 0, P));
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [-3000.0, 2000.0, 5.0], heading: 0.0 }));
    r.adv(100);
    r.pump(raw(0, 0, 11, [-3000.0, 2000.0, 5.0]));
    r.quiet_window(raw(0, 0, 11, [-3000.0, 2000.0, 5.0]));
    for _ in 0..10 {
        r.tick();
    }
    // premise update: the skipped position is unresolved: record kept, RecoveryRequired
    assert_eq!(r.sw.phase(), WorldPhase::RecoveryRequired);
    assert!(r.store.rec.is_some());
    assert_eq!(r.w.vals[&Facet::Pose], FacetValue::Pose(Pose { pos: [-3000.0, 2000.0, 5.0], heading: 0.0 }), "never teleport back");
    assert_eq!(r.w.vals[&Facet::Input], FacetValue::Input { blocked: false });
}

#[test]
fn unreadable_samples_never_start_or_end_a_load_in_any_phase() {
    let none = RawSignals::default();
    let partial = [
        RawSignals { pause_byte: None, ..raw(0, 0, 5, P) },
        RawSignals { vehicle_ptr: None, ..raw(0, 0, 5, P) },
        RawSignals { position: None, ..raw(0, 0, 5, P) },
        RawSignals { ped_ptr: None, ..raw(0, 0, 5, P) },
    ];
    // before entry, during entry, active
    let mut r = Rig::new();
    r.pump(raw(0, 0, 5, P));
    for s in std::iter::once(none).chain(partial) {
        r.adv(50);
        assert!(r.pump(s).is_empty());
        assert!(!r.feed.loading());
    }
    // an unreadable last sample leaves a required gate unknown, and entry refuses (fail-closed): a good sample first
    r.pump(raw(0, 0, 5, P));
    r.open(Environment::CharacterStudio);
    // premise update: entering re-checks the gate before the teleport, so the entry ticks see a good sample; fewer than
    // GATE_UNKNOWN_TICKS consecutive unreadable active ticks keep the session (the bound itself: world_machine tests)
    for i in 0..7 {
        r.adv(50);
        let good = i < 6;
        assert!(r.pump(if good { raw(0, 0, 5, P) } else { none }).is_empty(), "tick {i}");
        r.tick();
    }
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    for s in std::iter::once(none).chain(partial) {
        r.adv(50);
        assert!(r.pump(s).is_empty());
        r.tick();
    }
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    // during a load: unreadable never ends it, even long after the quiet window
    r.pump(raw(2, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    for _ in 0..20 {
        r.adv(1_000);
        let ev = r.pump(none);
        assert!(ev.iter().all(|e| !matches!(e, StudioEvent::Restored | StudioEvent::EnteredStudio)));
        assert!(r.feed.loading());
    }
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    // the first readable quiet sample ends it
    r.adv(1_000);
    r.pump(raw(0, 0, 5, P));
    assert!(!r.feed.loading());
    r.tick();
    assert_eq!(r.sw.phase(), WorldPhase::Active);
}

#[test]
fn unreadable_gate_fields_stay_none_never_safe() {
    let mut r = Rig::new();
    r.pump(RawSignals::default());
    let g = r.feed.gate();
    assert_eq!((g.paused, g.in_vehicle, g.player_present, g.loading), (None, None, None, None));
}

#[test]
#[ignore = "fails until fail-closed gate lands"]
fn entry_check_refuses_when_any_of_the_four_readers_is_unreadable() {
    let cases = [
        ("pause", RawSignals { pause_byte: None, ..raw(0, 0, 5, P) }),
        ("vehicle", RawSignals { vehicle_ptr: None, ..raw(0, 0, 5, P) }),
        ("ped", RawSignals { ped_ptr: None, ..raw(0, 0, 5, P) }),
        ("all", RawSignals::default()),
    ];
    let mut bad = vec![];
    for (n, s) in cases {
        let mut f = GateFeed::new();
        let mut sw = StudioWorld::new(config());
        let mut w = W::new();
        let mut st = MemoryRecordStore::default();
        f.pump(s, 1_000, &mut sw, &mut w, &mut st);
        // the machine's own table is the policy: feed gate with every OTHER field known safe
        let mut g = f.gate().clone();
        g.wanted_stars = Some(0);
        g.health_fraction = Some(1.0);
        g.cutscene = Some(false);
        g.mission = Some(false);
        g.interior_transition = Some(false);
        g.phone_open = Some(false);
        g.swimming = Some(false);
        g.ragdoll = Some(false);
        if check_gate_info(&g).is_ok() {
            bad.push(n);
        }
    }
    assert!(bad.is_empty(), "entry allowed with unreadable: {bad:?}");
}

#[test]
fn resume_the_game_cannot_take_is_dropped_after_retry_window_then_the_lease_finishes_it() {
    let mut r = Rig::new();
    r.active();
    r.adv(100);
    r.pump(raw(2, 0, 5, P));
    r.w.subject_ready = false;
    r.quiet_window(raw(0, 0, 5, P));
    let t = r.now;
    for dt in [0u64, RESUME_RETRY_MS + 1_000] {
        r.now = t + dt;
        r.pump(raw(0, 0, 5, P));
        assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    }
    // the game answers again, no feed involvement: the machine's lease resumes it (first tick starts the lease clock)
    r.w.subject_ready = true;
    r.now += 100;
    r.sw.input(WorldInput::Tick, &mut r.w, &mut r.store, r.now);
    r.now += 60_000;
    r.sw.input(WorldInput::Tick, &mut r.w, &mut r.store, r.now);
    assert_eq!(r.sw.phase(), WorldPhase::Active);
}

#[test]
fn clock_stale_is_cleared_once_the_studio_is_active_again() {
    let mut r = Rig::new();
    r.active();
    r.adv(100);
    r.pump(raw(2, 0, 5, P));
    r.w.subject_ready = false;
    r.quiet_window(raw(0, 0, 5, P));
    r.now += RESUME_RETRY_MS + 1_000;
    r.pump(raw(0, 0, 5, P));
    r.w.subject_ready = true;
    r.sw.input(WorldInput::Tick, &mut r.w, &mut r.store, r.now + 1);
    r.sw.input(WorldInput::Tick, &mut r.w, &mut r.store, r.now + 61_000);
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    // premise update: the feed can only observe the machine on a pump, so the host pumps once more after the lease resume
    r.pump(raw(0, 0, 5, P));
    assert!(!r.feed.clock_stale());
}

#[test]
fn clock_stepping_backwards_does_not_wedge_loading() {
    let mut r = Rig::new();
    r.now = 1_000_000;
    r.pump(raw(2, 0, 5, P));
    r.now = 10_000; // wall clock set back
    for i in 0..10u64 {
        r.now = 10_000 + i * 1_000;
        r.pump(raw(0, 0, 5, P));
    }
    assert!(!r.feed.loading(), "still 'loading' 9 s of monotonic quiet after the clock stepped back");
}

#[test]
fn no_signal_sequence_panics() {
    // pseudo-random raw samples, random times, random machine inputs
    let mut x = 0x1234_5678_9abc_def1u64;
    let mut n = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut r = Rig::new();
    for _ in 0..4000 {
        let s = RawSignals {
            pause_byte: if n() % 5 == 0 { None } else { Some([0, 0, 0, 1, 2, 3, 255][(n() % 7) as usize]) },
            vehicle_ptr: if n() % 5 == 0 { None } else { Some([0, 0, 0, 1, u64::MAX][(n() % 5) as usize]) },
            ped_ptr: if n() % 5 == 0 { None } else { Some([0, 5, 5, 5, 6, u64::MAX][(n() % 6) as usize]) },
            position: if n() % 6 == 0 { None } else { Some([P, P, [P[0] + 250.0, P[1], P[2]], [f32::NAN, 0.0, 0.0], [f32::INFINITY, 0.0, 0.0], [1e30, -1e30, 0.0]][(n() % 6) as usize]) },
        };
        r.now += [1u64, 16, 500, 3_000, 70_000][(n() % 5) as usize];
        r.pump(s);
        match n() % 12 {
            0 => {
                r.open(Environment::CharacterStudio);
            }
            1 => {
                r.sw.input(WorldInput::Close, &mut r.w, &mut r.store, r.now);
            }
            2 => r.w.subject_ready = n() % 2 == 0,
            _ => {
                r.tick();
            }
        }
    }
    // settle
    r.w.subject_ready = true;
    r.pump(raw(0, 0, 5, P));
    for _ in 0..6 {
        r.now += 70_000;
        r.pump(raw(0, 0, 5, P));
        r.sw.input(WorldInput::Close, &mut r.w, &mut r.store, r.now);
        for _ in 0..10 {
            r.tick();
        }
    }
    assert!(matches!(r.sw.phase(), WorldPhase::Closed | WorldPhase::Off | WorldPhase::Failed), "{:?}", r.sw.phase());
}
