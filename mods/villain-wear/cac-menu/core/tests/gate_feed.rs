//! Raw gate signals -> `GateFeed` -> `StudioWorld`: the whole integration on the host, with a mock world.

use std::collections::BTreeMap;

use cac_core::{
    decode_position, unknown_gates, Availability, CameraMode, Environment, Facet, FacetValue, GateFeed, GateInfo, MemoryRecordStore, Pose, RawSignals, StudioConfig, StudioEvent,
    StudioWorld, World, WorldError, WorldInput, WorldPhase, WorldSubject, LOAD_QUIET_MS, RESUME_RETRY_MS,
};

const P: [f32; 3] = [-3800.0, 2400.0, 20.0];

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    gate: GateInfo,
    subject_ready: bool,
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
        W { vals, gate: GateInfo::default(), subject_ready: true }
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
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(self.gate.clone())
    }
}

fn config() -> StudioConfig {
    StudioConfig { weather_clear_id: Some(0), studio_pose: Some(Pose { pos: [500.0, 1.0, 2.0], heading: 0.5 }), camera: None, availability: |_| Availability::Available }
}

fn raw(pause: u8, veh: u64, ped: u64, pos: [f32; 3]) -> RawSignals {
    RawSignals { pause_byte: Some(pause), vehicle_ptr: Some(veh), ped_ptr: Some(ped), position: Some(pos) }
}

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
    /// One sample at `now`, then the world's gate follows the feed (as the DLL's World adapter would).
    fn pump(&mut self, r: RawSignals) -> Vec<StudioEvent> {
        let ev = self.feed.pump(r, self.now, &mut self.sw, &mut self.w, &mut self.store);
        // Test-only: the deferred gates (no signal exists in the feed yet) are filled known-safe on the WORLD side so
        // these tests can exercise entry; the feed's own gate stays unfilled (production behaviour: entry refused,
        // see tests/gate_policy.rs).
        let mut g = self.feed.gate().clone();
        g.wanted_stars = g.wanted_stars.or(Some(0));
        g.health_fraction = g.health_fraction.or(Some(1.0));
        g.cutscene = g.cutscene.or(Some(false));
        g.mission = g.mission.or(Some(false));
        g.interior_transition = g.interior_transition.or(Some(false));
        g.swimming = g.swimming.or(Some(false));
        g.ragdoll = g.ragdoll.or(Some(false));
        g.phone_open = g.phone_open.or(Some(false));
        self.w.gate = g;
        ev
    }
    fn advance(&mut self, ms: u64) {
        self.now += ms;
    }
    fn open(&mut self) -> Vec<StudioEvent> {
        let mut ev = self.sw.input(WorldInput::Open(Environment::CharacterStudio), &mut self.w, &mut self.store, self.now);
        for _ in 0..40 {
            self.now += 16;
            ev.extend(self.sw.input(WorldInput::Tick, &mut self.w, &mut self.store, self.now));
        }
        ev
    }
    fn active(&mut self) {
        self.pump(raw(0, 0, 5, P));
        self.open();
        assert_eq!(self.sw.phase(), WorldPhase::Active);
        assert_eq!(self.w.clock(), FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
    }
    fn yielded(ev: &[StudioEvent]) -> usize {
        ev.iter().filter(|e| matches!(e, StudioEvent::Yielded(_))).count()
    }
}

#[test]
fn nonzero_pause_blocks_entry_for_any_value() {
    for b in [1u8, 2, 3, 255] {
        let mut r = Rig::new();
        r.pump(raw(b, 0, 5, P));
        assert_eq!(r.feed.gate().paused, Some(true));
        assert_eq!(r.feed.entry_check().unwrap_err().gate, if b == 2 { "loading" } else { "pause" });
        let ev = r.open();
        assert_eq!(r.sw.phase(), WorldPhase::Closed, "pause byte {b}");
        assert!(ev.iter().any(|e| matches!(e, StudioEvent::Refused(_))));
        assert!(r.store.rec.is_none(), "nothing persisted, nothing written");
    }
    // pause 0 enters
    let mut r = Rig::new();
    r.pump(raw(0, 0, 5, P));
    // the feed alone cannot verify the deferred gates: its own entry check is refused (fail-closed)
    assert_eq!(r.feed.entry_check().unwrap_err().gate, "unverified");
    r.open();
    assert_eq!(r.sw.phase(), WorldPhase::Active);
}

#[test]
fn vehicle_occupancy_blocks_entry() {
    let mut r = Rig::new();
    r.pump(raw(0, 0xdead_0000, 5, P));
    assert_eq!(r.feed.gate().in_vehicle, Some(true));
    assert_eq!(r.feed.entry_check().unwrap_err().gate, "vehicle");
    let ev = r.open();
    assert_eq!(r.sw.phase(), WorldPhase::Closed);
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::Refused(_))));
    // out of the vehicle: allowed
    r.pump(raw(0, 0, 5, P));
    r.open();
    assert_eq!(r.sw.phase(), WorldPhase::Active);
}

#[test]
fn load_start_interrupts_an_active_session_without_touching_the_world() {
    let mut r = Rig::new();
    r.active();
    r.advance(1_000);
    let ev = r.pump(raw(2, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert_eq!(Rig::yielded(&ev), 1);
    assert!(r.feed.loading());
    assert!(r.feed.clock_stale());
    // the entry gate shows the load
    assert_eq!(r.feed.entry_check().unwrap_err().gate, "loading");
    // a yield writes nothing: the studio clock is still what we set until the game overwrites it
    assert_eq!(r.w.clock(), FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
}

#[test]
fn load_end_resumes_and_reasserts_the_clock_after_the_quiet_window() {
    let mut r = Rig::new();
    r.active();
    r.advance(1_000);
    r.pump(raw(2, 0, 5, P));
    // the game's load overwrites the clock
    r.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 7, minute: 30, second: 0 });
    r.advance(100);
    r.pump(raw(0, 0, 5, P));
    // inside the quiet window: still loading, still yielded, still stale
    r.advance(LOAD_QUIET_MS - 200);
    r.pump(raw(0, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert!(r.feed.loading() && r.feed.clock_stale());
    assert_eq!(r.feed.entry_check().unwrap_err().gate, "loading", "entry stays refused during the window");
    // window over
    r.advance(300);
    r.pump(raw(0, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    assert!(!r.feed.loading());
    assert!(!r.feed.clock_stale(), "clock_reasserted after the machine consumed Resume");
    assert_eq!(r.w.clock(), FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 }, "studio clock put back");
    // after the load the feed's known gates are safe; the deferred ones are still unverified (fail-closed)
    let e = r.feed.entry_check().unwrap_err();
    assert_eq!(e.gate, "unverified");
    assert!(!e.reason.contains("loading") && !e.reason.contains("pause") && !e.reason.contains("vehicle"));
}

#[test]
fn placeholder_ped_gap_is_debounced_into_one_load() {
    let mut r = Rig::new();
    r.active();
    r.advance(1_000);
    // ped goes away (load starts), a placeholder ped appears, about 2 s later the real ped replaces it
    let mut yields = Rig::yielded(&r.pump(raw(0, 0, 0, P)));
    r.advance(200);
    yields += Rig::yielded(&r.pump(raw(0, 0, 7, [0.0, 0.0, 1.0])));
    r.advance(1_000);
    r.pump(raw(0, 0, 7, [0.0, 0.0, 1.0]));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded, "no resume on the placeholder");
    r.advance(1_000);
    let ev = r.pump(raw(0, 0, 8, [0.0, 0.0, 1.0])); // replaced: a second pulse
    yields += Rig::yielded(&ev);
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    // the quiet window restarts at the replacement
    r.advance(LOAD_QUIET_MS - 1);
    r.pump(raw(0, 0, 8, [0.0, 0.0, 1.0]));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert_eq!(yields, 1, "Started is latched: one interrupt for the whole load");
    r.advance(1);
    r.pump(raw(0, 0, 8, [0.0, 0.0, 1.0]));
    assert_ne!(r.sw.phase(), WorldPhase::Yielded, "resumed once, after the quiet window");
}

#[test]
fn position_jump_counts_as_a_load_and_walking_does_not() {
    let mut r = Rig::new();
    r.active();
    for i in 1..=5 {
        r.advance(100);
        let ev = r.pump(raw(0, 0, 5, [P[0] + 3.0 * i as f32, P[1], P[2]]));
        assert!(ev.is_empty());
    }
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    assert!(!r.feed.clock_stale());
    r.advance(100);
    let ev = r.pump(raw(0, 0, 5, [P[0] + 2355.0, P[1], P[2]]));
    assert_eq!(Rig::yielded(&ev), 1);
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert!(r.feed.clock_stale());
}

#[test]
fn unknown_signals_stay_unknown_and_are_never_turned_into_safe_or_into_a_load_end() {
    let mut r = Rig::new();
    // nothing readable: every gate unknown (listed), nothing claimed
    r.pump(RawSignals::default());
    assert_eq!(*r.feed.gate(), GateInfo::default());
    assert_eq!(unknown_gates(r.feed.gate()).len(), 12);
    assert!(!r.feed.loading() && !r.feed.clock_stale());
    // partial: pause unreadable stays None while the vehicle is known
    r.pump(RawSignals { vehicle_ptr: Some(0), ..Default::default() });
    assert_eq!(r.feed.gate().paused, None);
    assert_eq!(r.feed.gate().in_vehicle, Some(false));
    assert!(unknown_gates(r.feed.gate()).contains(&"pause"));
    // and a KNOWN-true gate still blocks while others are unknown
    r.pump(RawSignals { vehicle_ptr: Some(1), ..Default::default() });
    assert_eq!(r.feed.entry_check().unwrap_err().gate, "vehicle");
    // a load is never ended by unreadable samples, however long
    let mut r = Rig::new();
    r.active();
    r.advance(100);
    r.pump(raw(2, 0, 5, P));
    for _ in 0..20 {
        r.advance(1_000);
        r.pump(RawSignals::default());
    }
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert!(r.feed.loading());
    assert_eq!(r.feed.gate().loading, Some(true), "the debounced load stays reported");
    // first readable quiet sample after the long gap: the load had no indicator for the whole window, so it ends
    r.advance(100);
    r.pump(raw(0, 0, 5, P));
    assert_ne!(r.sw.phase(), WorldPhase::Yielded);
}

#[test]
fn a_resume_the_machine_cannot_take_yet_is_retried_then_dropped() {
    let mut r = Rig::new();
    r.active();
    r.advance(100);
    r.pump(raw(2, 0, 5, P));
    r.w.subject_ready = false; // game not answering
    r.advance(LOAD_QUIET_MS);
    r.pump(raw(0, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    assert!(r.feed.clock_stale(), "not reasserted while the machine is still yielded");
    r.advance(500);
    r.pump(raw(0, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded);
    // the game answers: the retry is consumed, clock back
    r.w.subject_ready = true;
    r.advance(500);
    r.pump(raw(0, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Active);
    assert!(!r.feed.clock_stale());
    // never answering: the retry stops after RESUME_RETRY_MS
    let mut r = Rig::new();
    r.active();
    r.advance(100);
    r.pump(raw(2, 0, 5, P));
    r.w.subject_ready = false;
    r.advance(LOAD_QUIET_MS);
    r.pump(raw(0, 0, 5, P));
    r.advance(RESUME_RETRY_MS);
    r.pump(raw(0, 0, 5, P));
    r.w.subject_ready = true;
    r.advance(100);
    r.pump(raw(0, 0, 5, P));
    assert_eq!(r.sw.phase(), WorldPhase::Yielded, "dropped: the machine's own lease is the backstop");
}

#[test]
fn a_load_with_no_session_is_harmless_and_clears_staleness_on_resume() {
    let mut r = Rig::new();
    r.pump(raw(0, 0, 5, P));
    r.advance(100);
    let ev = r.pump(raw(2, 0, 5, P));
    assert!(ev.is_empty());
    assert_eq!(r.sw.phase(), WorldPhase::Closed);
    assert!(r.feed.clock_stale());
    r.advance(LOAD_QUIET_MS);
    r.pump(raw(0, 0, 5, P));
    assert!(!r.feed.clock_stale());
    assert_eq!(r.w.clock(), FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 }, "no session: nothing written");
}

#[test]
fn decode_position_is_local_plus_sector_times_32_and_rejects_non_finite() {
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&1.5f32.to_le_bytes());
    b[4..8].copy_from_slice(&(-2.0f32).to_le_bytes());
    b[8..12].copy_from_slice(&20.0f32.to_le_bytes());
    b[12..14].copy_from_slice(&(-120i16).to_le_bytes());
    b[14..16].copy_from_slice(&75i16.to_le_bytes());
    assert_eq!(decode_position(&b), Some([1.5 - 3840.0, -2.0 + 2400.0, 20.0]));
    b[8..12].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(decode_position(&b), None);
    b[8..12].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert_eq!(decode_position(&b), None);
}
