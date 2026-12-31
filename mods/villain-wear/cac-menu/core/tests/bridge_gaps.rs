//! The core-to-UI API gaps closed for the studio bridge (DESIGN.md section 12): the structured blocking-gate list on
//! `GateRefusal`, the `fail_reason` / `world_restored` / `refusal` getters, read-only per-facet availability at the
//! studio layer and on a fresh-boot `Presentation`, presentation values readable while a record exists, and the event a
//! Retry that did nothing now emits. Everything is additive; adversarial inputs included.

use std::collections::{BTreeMap, BTreeSet};

use cac_core::presentation::mock::MockAdapter;
use cac_core::presentation::{Command, FacetAvailability, Phase as PPhase, Presentation, PresentationConfig, PresentationEvent, Support};
use cac_core::world_machine::REASSERT_MS;
use cac_core::{
    check_gate_policy, gate_spec, Availability, CameraMode, DevOverride, Environment, Facet, FacetValue, GateClass, GateInfo, MachineRecord, MemoryRecordStore, Pose, RecordStore,
    RecoverOutcome, StudioConfig, StudioEvent, StudioWorld, World, WorldError, WorldInput, WorldPhase, WorldSubject, DEV_OVERRIDE_ACK, GATE_TABLE, UNVERIFIED_HEADLINE,
};

fn pose(x: f32) -> Pose {
    Pose { pos: [x, 200.0, 30.0], heading: 1.0 }
}
fn calm() -> GateInfo {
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

// ------------------------------------------------------------------------------------------------ GateRefusal.blocking

#[test]
fn unverified_refusal_lists_every_blocking_gate_in_table_order_and_keeps_the_text() {
    let r = check_gate_policy(&GateInfo::default(), Environment::DressingRoom, None).unwrap_err();
    assert_eq!(r.gate, "unverified");
    let table: Vec<&str> = GATE_TABLE.iter().map(|s| s.name).collect();
    assert_eq!(r.blocking, table, "nothing is known: every Required and DeferredRequired gate blocks, in table order");
    // the text is byte-for-byte what it was before the structured field
    assert_eq!(r.reason, format!("{} Could not verify: {}.", UNVERIFIED_HEADLINE, table.join(", ")));
}

#[test]
fn a_single_unknown_required_gate_is_the_only_blocking_entry() {
    let mut g = calm();
    g.player_present = None;
    let r = check_gate_policy(&g, Environment::CurrentLocation, None).unwrap_err();
    assert_eq!((r.gate, r.blocking.clone()), ("unverified", vec!["player"]));
    assert!(r.reason.ends_with("Could not verify: player."), "{}", r.reason);
}

#[test]
fn a_waived_deferred_gate_is_not_blocking_but_a_required_one_still_is() {
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["mission", "cutscene"]).unwrap();
    let mut g = calm();
    g.mission = None;
    g.cutscene = None;
    g.paused = None;
    let r = check_gate_policy(&g, Environment::CurrentLocation, Some(&ov)).unwrap_err();
    assert_eq!(r.blocking, vec!["pause"], "the override can never waive a Required gate");
    assert!(!r.reason.contains("mission"), "{}", r.reason);
    // the same override for another environment is ignored: both deferred gates block again, and the text says so
    let r = check_gate_policy(&g, Environment::DressingRoom, Some(&ov)).unwrap_err();
    assert_eq!(r.blocking, vec!["pause", "cutscene", "mission"]);
    assert!(r.reason.contains("only applies to Current Location"));
}

#[test]
fn known_unsafe_and_locked_refusals_carry_no_blocking_list() {
    let mut g = calm();
    g.in_vehicle = Some(true);
    g.player_present = None; // an unknown gate does not turn a known-unsafe refusal into an unverified one
    let r = check_gate_policy(&g, Environment::CurrentLocation, None).unwrap_err();
    assert_eq!(r.gate, "vehicle");
    assert!(r.blocking.is_empty(), "{:?}", r.blocking);
    let r = cac_core::check_gate(&calm(), Environment::DressingRoom).unwrap_err();
    assert_eq!(r.gate, "environment");
    assert!(r.blocking.is_empty());
}

#[test]
fn a_non_finite_health_reading_is_blocking_never_healthy() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut g = calm();
        g.health_fraction = Some(bad);
        let r = check_gate_policy(&g, Environment::CurrentLocation, None).unwrap_err();
        assert_eq!((r.gate, r.blocking), ("unverified", vec!["health"]), "{bad}");
    }
}

#[test]
fn every_blocking_name_is_a_real_gate_and_never_a_derived_one() {
    // adversarial: unknown in every single position
    let mut seen = BTreeSet::new();
    for (i, spec) in GATE_TABLE.iter().enumerate() {
        let mut g = calm();
        match spec.name {
            "player" => g.player_present = None,
            "loading" => g.loading = None,
            "pause" => g.paused = None,
            "cutscene" => g.cutscene = None,
            "mission" => g.mission = None,
            "interior transition" => g.interior_transition = None,
            "vehicle" => g.in_vehicle = None,
            "wanted level" => g.wanted_stars = None,
            "health" => g.health_fraction = None,
            "phone" => g.phone_open = None,
            "swimming" => g.swimming = None,
            "ragdoll" => g.ragdoll = None,
            other => panic!("unhandled gate {other} at {i}"),
        }
        let r = check_gate_policy(&g, Environment::DressingRoom, None).unwrap_err();
        assert_eq!(r.blocking, vec![spec.name]);
        assert!(gate_spec(r.blocking[0]).is_some_and(|s| s.class != GateClass::Derived));
        seen.insert(spec.name);
    }
    assert_eq!(seen.len(), GATE_TABLE.len());
}

// ------------------------------------------------------------------------------------------------ studio world rig

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    gates: Result<GateInfo, WorldError>,
    not_ready: bool,
    refuse_writes: bool,
    unreadable: BTreeSet<Facet>,
    wrong_kind: BTreeSet<Facet>,
    reads: u32,
    writes: u32,
}
impl W {
    fn new() -> W {
        let mut v = BTreeMap::new();
        v.insert(Facet::Pose, FacetValue::Pose(pose(100.0)));
        v.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 8, minute: 30, second: 0 });
        v.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
        v.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        v.insert(Facet::Input, FacetValue::Input { blocked: false });
        v.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
        W { vals: v, gates: Ok(calm()), not_ready: false, refuse_writes: false, unreadable: BTreeSet::new(), wrong_kind: BTreeSet::new(), reads: 0, writes: 0 }
    }
}
const SUBJ: WorldSubject = WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 };
impl World for W {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        Ok(SUBJ)
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        self.reads += 1;
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        if self.unreadable.contains(&f) {
            return Err(WorldError::Unsupported);
        }
        if self.wrong_kind.contains(&f) {
            return Ok(FacetValue::Input { blocked: true });
        }
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        self.writes += 1;
        if self.refuse_writes {
            return Err(WorldError::Refused("no"));
        }
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        self.gates.clone()
    }
}

fn cfg() -> StudioConfig {
    StudioConfig {
        weather_clear_id: Some(0),
        studio_pose: Some(Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }),
        camera: Some(CameraMode::Studio { pos: [1.0, 2.0, 3.0], target: [4.0, 5.0, 6.0], fov_deg: 40.0 }),
        availability: |_| Availability::Available,
    }
}

struct Rig {
    m: StudioWorld,
    w: W,
    s: MemoryRecordStore,
    t: u64,
}
impl Rig {
    fn new() -> Rig {
        Rig { m: StudioWorld::new(cfg()), w: W::new(), s: MemoryRecordStore::default(), t: 10_000 }
    }
    fn input(&mut self, i: WorldInput) -> Vec<StudioEvent> {
        self.t += 1000;
        let t = self.t;
        self.m.input(i, &mut self.w, &mut self.s, t)
    }
    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.input(WorldInput::Tick);
        }
    }
    fn active() -> Rig {
        let mut r = Rig::new();
        r.input(WorldInput::Open(Environment::CurrentLocation));
        r.ticks(14);
        assert_eq!(r.m.phase(), WorldPhase::Active);
        r
    }
}

// ------------------------------------------------------------------------------------------------ studio getters

#[test]
fn world_restored_follows_the_session_and_fail_reason_is_empty_until_a_failure() {
    let mut r = Rig::new();
    assert!(r.m.world_restored() && r.m.fail_reason().is_empty());
    r.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(!r.m.world_restored(), "a session is outstanding");
    r.ticks(14);
    assert!(!r.m.world_restored() && r.m.fail_reason().is_empty());
    r.input(WorldInput::Close);
    r.ticks(20);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.m.world_restored() && r.m.save_allowed());
}

#[test]
fn a_failed_restore_exposes_its_reason_and_is_not_restored() {
    let mut r = Rig::active();
    r.w.refuse_writes = true;
    r.input(WorldInput::Close);
    r.ticks(20);
    assert_eq!(r.m.phase(), WorldPhase::Failed);
    assert!(!r.m.world_restored(), "never reported as restored while it failed");
    assert!(!r.m.fail_reason().is_empty());
    assert!(r.m.status().text.contains(r.m.fail_reason()), "{}", r.m.status().text);
    // the game takes writes again: close retries, the reason is cleared with the failure
    r.w.refuse_writes = false;
    r.input(WorldInput::Close);
    r.ticks(20);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.m.world_restored() && r.m.fail_reason().is_empty(), "{:?}", r.m.fail_reason());
}

#[test]
fn a_fault_that_kept_a_record_is_not_restored() {
    let mut r = Rig::active();
    r.w.not_ready = true;
    r.input(WorldInput::Interrupt(cac_core::WorldInterrupt::Fault));
    // whatever the restore managed, the getter agrees with `save_allowed` and the status words
    if r.m.record_kept() {
        assert!(!r.m.world_restored() && !r.m.save_allowed());
        assert!(r.m.status().text.contains("NOT restored"));
    } else {
        assert_eq!(r.m.world_restored(), r.m.save_allowed());
    }
}

#[test]
fn open_refusal_text_is_readable_and_cleared_by_the_next_open() {
    let mut r = Rig::new();
    assert_eq!(r.m.refusal(), None);
    r.w.gates = Ok(GateInfo::default());
    let ev = r.input(WorldInput::Open(Environment::CurrentLocation));
    let text = r.m.refusal().expect("refused");
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::Refused(m) if m == text)), "the event and the getter say the same");
    assert!(r.m.status().text.contains(text));
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    // a clean Open clears it
    r.w.gates = Ok(calm());
    r.input(WorldInput::Open(Environment::CurrentLocation));
    assert_eq!(r.m.refusal(), None);
    // a second Open while running must not replace or set the refusal
    r.input(WorldInput::Open(Environment::CurrentLocation));
    assert_eq!(r.m.refusal(), None);
}

#[test]
fn a_locked_environment_refusal_is_readable() {
    let mut r = Rig::new();
    r.input(WorldInput::Open(Environment::DressingRoom));
    let mut m = StudioWorld::new(StudioConfig { availability: |e| e.availability(), ..cfg() });
    let (mut w, mut s) = (W::new(), MemoryRecordStore::default());
    m.input(WorldInput::Open(Environment::DressingRoom), &mut w, &mut s, 1);
    assert!(m.refusal().is_some_and(|t| !t.is_empty()));
}

// ------------------------------------------------------------------------------------------------ studio availability

#[test]
fn assess_facets_is_read_only_lists_all_six_and_never_says_available() {
    let mut r = Rig::new();
    assert!(r.m.facet_availability().is_empty(), "nothing assessed before the first call");
    let a = r.m.assess_facets(&mut r.w).to_vec();
    assert_eq!(a.iter().map(|(f, _)| *f).collect::<Vec<_>>(), Facet::ALL.to_vec());
    assert!(a.iter().all(|(_, v)| matches!(v, FacetAvailability::Unverified(_))), "a read is not evidence of a write: {a:?}");
    assert_eq!(r.w.writes, 0, "no write, ever");
    assert_eq!(r.m.facet_availability(), &a[..]);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.load().unwrap().is_none(), "no record is written either");
}

#[test]
fn assess_facets_reports_unsupported_unreadable_and_unconfigured_facets() {
    let mut m = StudioWorld::new(StudioConfig { weather_clear_id: None, camera: None, ..cfg() });
    let mut w = W::new();
    w.unreadable.insert(Facet::Clock);
    w.wrong_kind.insert(Facet::Entities);
    let a = m.assess_facets(&mut w).to_vec();
    let of = |f: Facet| a.iter().find(|(x, _)| *x == f).unwrap().1.clone();
    assert!(matches!(of(Facet::Weather), FacetAvailability::Unsupported(_)), "no clear id configured");
    assert!(matches!(of(Facet::Camera), FacetAvailability::Unsupported(_)), "no studio camera configured");
    assert!(matches!(of(Facet::Clock), FacetAvailability::Unsupported(_)));
    assert!(matches!(of(Facet::Entities), FacetAvailability::Unsupported(_)), "wrong kind of value");
    assert!(matches!(of(Facet::Pose), FacetAvailability::Unverified(_)));
    assert_eq!(w.writes, 0);
}

#[test]
fn assess_facets_maps_not_ready_and_faults_to_unverified_not_unsupported() {
    let mut m = StudioWorld::new(cfg());
    let mut w = W::new();
    w.not_ready = true;
    let a = m.assess_facets(&mut w).to_vec();
    assert!(a.iter().all(|(_, v)| matches!(v, FacetAvailability::Unverified(_))), "{a:?}");
}

#[test]
fn assess_facets_does_nothing_while_a_session_runs() {
    let mut r = Rig::new();
    let before = r.m.assess_facets(&mut r.w).to_vec();
    r.input(WorldInput::Open(Environment::CurrentLocation));
    r.ticks(14);
    assert_eq!(r.m.phase(), WorldPhase::Active);
    r.w.unreadable.insert(Facet::Clock);
    let reads = r.w.reads;
    let after = r.m.assess_facets(&mut r.w).to_vec();
    assert_eq!(r.w.reads, reads, "no read while staged");
    assert_eq!(after, before, "the earlier assessment is kept");
}

// ------------------------------------------------------------------------------------------------ Retry emits an event

fn crashed() -> Rig {
    let mut r = Rig::active();
    // the process died: a new machine, the world and the record remain
    r.m = StudioWorld::new(cfg());
    r
}

#[test]
fn a_deferred_retry_says_so_and_a_working_retry_does_not() {
    let mut r = crashed();
    // far from both poses and an entity change nobody made: unresolved, so RecoveryRequired
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    let t = r.t;
    let out = r.m.recover(&mut r.w, &mut r.s, t, 86_400_000).outcome;
    assert!(matches!(out, RecoverOutcome::RecoveryRequired(_)), "{out:?}");
    // the game cannot be asked
    r.w.not_ready = true;
    let ev = r.input(WorldInput::RetryRecovery);
    let msg = ev.iter().find_map(|e| if let StudioEvent::Refused(m) = e { Some(m.clone()) } else { None }).expect("a Retry that did nothing must emit an event");
    assert!(msg.starts_with("Retry did nothing: "), "{msg}");
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired, "the machine is unchanged");
    assert!(r.s.rec.is_some(), "the record is kept");
    // the same Retry again says the same, it is not silent the second time
    let ev2 = r.input(WorldInput::RetryRecovery);
    assert_eq!(ev, ev2);
    // the game answers again and the other tool let go: a real retry clears and emits Restored, no "did nothing"
    r.w.not_ready = false;
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
    let ev = r.input(WorldInput::RetryRecovery);
    assert!(ev.contains(&StudioEvent::Restored), "{ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, StudioEvent::Refused(m) if m.starts_with("Retry did nothing"))));
}

#[test]
fn retry_outside_recovery_stays_silent_and_the_startup_recover_is_unchanged() {
    let mut r = Rig::new();
    assert!(r.input(WorldInput::RetryRecovery).is_empty(), "nothing to retry: no event");
    assert!(r.input(WorldInput::DiscardRecovery).is_empty());
    // the start-up `recover` itself still reports Deferred through its outcome only (no new event there)
    let mut r = crashed();
    r.w.not_ready = true;
    let t = r.t;
    let rep = r.m.recover(&mut r.w, &mut r.s, t, 86_400_000);
    assert!(matches!(rep.outcome, RecoverOutcome::Deferred(_)), "{:?}", rep.outcome);
    assert!(rep.events.is_empty(), "{:?}", rep.events);
}

// ------------------------------------------------------------------------------------------------ Presentation

fn pcfg() -> PresentationConfig {
    PresentationConfig::all_on()
}

struct P {
    p: Presentation,
    a: MockAdapter,
    s: MemoryRecordStore,
    t: u64,
}
impl P {
    fn new() -> P {
        P { p: Presentation::new(pcfg()), a: MockAdapter::verified(), s: MemoryRecordStore::default(), t: 1_000_000 }
    }
    fn cmd(&mut self, c: Command) -> Vec<PresentationEvent> {
        self.t += REASSERT_MS + 1;
        let t = self.t;
        self.p.input(c, &mut self.a, &mut self.s, t)
    }
    fn active() -> P {
        let mut r = P::new();
        r.cmd(Command::Open);
        for _ in 0..12 {
            r.cmd(Command::Tick);
        }
        assert_eq!(r.p.phase(), PPhase::Active);
        r
    }
}

#[test]
fn a_fresh_boot_presentation_lists_availability_only_after_a_read_only_refresh() {
    let mut r = P::new();
    assert!(r.p.facet_availability().is_empty(), "nothing is claimed before an assessment");
    r.p.refresh_availability(&mut r.a);
    let a = r.p.facet_availability();
    assert_eq!(a.iter().map(|(f, _)| *f).collect::<Vec<_>>(), vec![Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input]);
    assert!(a.iter().all(|(_, v)| *v == FacetAvailability::Available), "verified mock: {a:?}");
    assert_eq!(r.a.write_count, 0, "read-only");
    assert!(r.s.load().unwrap().is_none());
    assert_eq!(r.p.phase(), PPhase::Closed);
}

#[test]
fn availability_reflects_evidence_unsupported_unverified_and_unreadable() {
    let mut r = P::new();
    r.a.clear_id = None; // weather has no verified clear id
    r.a.support.insert(Facet::Entities, Support::Unverified("never written".into()));
    r.a.support.insert(Facet::Input, Support::Unsupported("no routine".into()));
    r.a.unreadable.insert(Facet::Clock);
    r.p.refresh_availability(&mut r.a);
    let a = r.p.facet_availability();
    let of = |f: Facet| a.iter().find(|(x, _)| *x == f).unwrap().1.clone();
    assert!(matches!(of(Facet::Weather), FacetAvailability::Unsupported(_)));
    assert!(matches!(of(Facet::Entities), FacetAvailability::Unverified(_)));
    assert_eq!(of(Facet::Input), FacetAvailability::Unsupported("no routine".into()));
    assert!(matches!(of(Facet::Clock), FacetAvailability::Unsupported(_)));
}

#[test]
fn a_session_reports_its_own_availability_and_refresh_is_inert_while_it_runs() {
    let mut r = P::new();
    r.p.refresh_availability(&mut r.a);
    let boot = r.p.facet_availability();
    r.cmd(Command::Open);
    r.a.unreadable.insert(Facet::Clock);
    r.p.refresh_availability(&mut r.a); // while staged: must not read or change anything
    r.a.unreadable.remove(&Facet::Clock);
    assert_eq!(r.p.facet_availability().len(), 4);
    for _ in 0..12 {
        r.cmd(Command::Tick);
    }
    r.cmd(Command::Close);
    for _ in 0..20 {
        r.cmd(Command::Tick);
    }
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert_eq!(r.p.facet_availability(), boot, "the in-session refresh was ignored, so the boot result is what remains");
}

#[test]
fn report_has_values_only_while_a_record_exists_and_actual_is_a_read() {
    let mut r = P::new();
    assert!(r.p.report().is_empty(), "no record, no values");
    let orig = r.a.vals.clone();
    r.cmd(Command::Open);
    let rep = r.p.report();
    assert!(!rep.is_empty());
    for f in &rep {
        assert_eq!(f.original, Some(orig[&f.facet]), "ORIGINAL is the value read before any write");
        assert_eq!(f.actual, Some(orig[&f.facet]), "before the first write the last read IS the original");
    }
    for _ in 0..12 {
        r.cmd(Command::Tick);
    }
    assert_eq!(r.p.phase(), PPhase::Active);
    for f in r.p.report() {
        let now = r.a.vals[&f.facet];
        assert_eq!(f.actual, Some(now), "{:?}: ACTUAL is what the game read back", f.facet);
        assert_eq!(f.original, Some(orig[&f.facet]));
        assert!(!f.drifted, "{:?}", f.facet);
        let s = f.studio.expect("studio value requested");
        assert_ne!(Some(s), f.original, "{:?}: the request differs from the original", f.facet);
    }
    // the game takes entities back behind our back: the report says drifted only after a READ shows it
    r.a.external_set(FacetValue::Entities { frozen: false, population_stopped: false });
    let before = r.p.report().into_iter().find(|f| f.facet == Facet::Entities).unwrap();
    assert!(!before.drifted, "no read yet: nothing is claimed");
    for _ in 0..3 {
        r.cmd(Command::Tick);
    }
    // after a close and a clean restore nothing remains
    r.cmd(Command::Close);
    for _ in 0..20 {
        r.cmd(Command::Tick);
    }
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert!(r.p.report().is_empty(), "no record, no values");
}

#[test]
fn presentation_getters_for_failure_refusal_and_restore_state() {
    let mut r = P::new();
    assert!(r.p.world_restored() && r.p.fail_reason().is_empty() && r.p.refusal().is_none());
    r.a.not_ready = true;
    let ev = r.cmd(Command::Open);
    let text = r.p.refusal().expect("refused").to_string();
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::Refused(m) if *m == text)));
    r.a.not_ready = false;
    let mut r = P::active();
    assert!(!r.p.world_restored());
    r.a.fail_writes.insert(Facet::Input);
    r.cmd(Command::Close);
    for _ in 0..30 {
        r.cmd(Command::Tick);
    }
    assert_eq!(r.p.phase(), PPhase::Failed);
    assert!(!r.p.world_restored() && !r.p.fail_reason().is_empty());
    assert!(r.p.status_text().contains(r.p.fail_reason()));
}

#[test]
fn a_presentation_retry_that_did_nothing_emits_an_event() {
    // build a kept record, then a new layer in RecoveryRequired
    let mut a = MockAdapter::verified();
    let mut s = MemoryRecordStore::default();
    let mut p = Presentation::new(pcfg());
    let mut t = 1_000_000u64;
    p.input(Command::Open, &mut a, &mut s, t);
    for _ in 0..12 {
        t += REASSERT_MS + 1;
        p.input(Command::Tick, &mut a, &mut s, t);
    }
    let mut p = Presentation::new(pcfg());
    a.external_set(FacetValue::Entities { frozen: true, population_stopped: false });
    let out = p.recover(&mut a, &mut s, t + 1000, 86_400_000).outcome;
    assert!(matches!(out, cac_core::presentation::PresentationRecovery::RecoveryRequired(_)), "{out:?}");
    a.not_ready = true;
    let ev = p.input(Command::RetryRecovery, &mut a, &mut s, t + 2000);
    let msg = ev.iter().find_map(|e| if let PresentationEvent::Refused(m) = e { Some(m.clone()) } else { None }).expect("event");
    assert!(msg.starts_with("Retry did nothing: "), "{msg}");
    assert_eq!(p.phase(), PPhase::RecoveryRequired);
    assert!(s.rec.is_some());
    // outside recovery: silent
    let mut q = Presentation::new(pcfg());
    assert!(q.input(Command::RetryRecovery, &mut a, &mut s, t).is_empty());
}

#[allow(dead_code)]
fn _uses(_: Option<MachineRecord>) {}
