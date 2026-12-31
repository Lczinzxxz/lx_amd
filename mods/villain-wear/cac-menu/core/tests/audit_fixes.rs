//! Regression tests for the AI safety review (findings/AI-safety-ux-review.md): H1, H3, M1, M2, M3, M5. Each test fails
//! on the code before the fix. Mock world, memory or file record stores only; nothing here touches a game.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use cac_core::presentation::mock::MockAdapter;
use cac_core::presentation::{Command, Phase as PPhase, Presentation, PresentationConfig, PresentationEvent, PresentationRecovery};
use cac_core::world::{DevOverride, Availability, CameraMode, Environment, Facet, FacetValue, GateInfo, Pose, Subject, World, WorldError, DEV_OVERRIDE_ACK};
use cac_core::world_machine::{
    unknown_gates, Input, Interrupt, WorldRecord as MachineRecord, MemoryRecordStore, Phase, RecordStore, RecoverOutcome, StudioConfig, StudioEvent, StudioWorld, GATE_UNKNOWN_TICKS, POSE_NEAR,
    RECORD_VERSION,
};
use cac_core::FileRecordStore;

const MOVE_ENV: Environment = Environment::DogIsland; // moves the player; unlocked by the test config
const HERE: Environment = Environment::CurrentLocation;

fn pose(x: f32) -> Pose {
    Pose { pos: [x, 200.0, 30.0], heading: 1.0 }
}
fn studio_pose() -> Pose {
    Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }
}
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

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    gates: GateInfo,
    gate_err: Option<WorldError>,
    fault_reads: bool,
    writes: Vec<FacetValue>,
    calls: usize,
}
impl W {
    fn new() -> W {
        let mut vals = BTreeMap::new();
        vals.insert(Facet::Pose, FacetValue::Pose(pose(100.0)));
        vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 8, minute: 30, second: 0 });
        vals.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
        vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        vals.insert(Facet::Input, FacetValue::Input { blocked: false });
        vals.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
        W { vals, gates: safe(), gate_err: None, fault_reads: false, writes: Vec::new(), calls: 0 }
    }
    fn original() -> BTreeMap<Facet, FacetValue> {
        W::new().vals
    }
}
impl World for W {
    fn subject(&mut self) -> Result<Subject, WorldError> {
        self.calls += 1;
        Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 })
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        self.calls += 1;
        if self.fault_reads {
            return Err(WorldError::Fault("boom"));
        }
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        self.calls += 1;
        self.writes.push(v);
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        self.calls += 1;
        match &self.gate_err {
            Some(e) => Err(e.clone()),
            None => Ok(self.gates.clone()),
        }
    }
}

fn cfg() -> StudioConfig {
    StudioConfig {
        weather_clear_id: Some(0),
        studio_pose: Some(studio_pose()),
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
    fn input(&mut self, i: Input) -> Vec<StudioEvent> {
        self.t += 300;
        self.m.input(i, &mut self.w, &mut self.s, self.t)
    }
    fn tick(&mut self) -> Vec<StudioEvent> {
        self.input(Input::Tick)
    }
    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }
    fn enter(&mut self, env: Environment) {
        let ev = self.input(Input::Open(env));
        assert_eq!(self.m.phase(), Phase::Entering, "{ev:?}");
        self.ticks(10);
        assert_eq!(self.m.phase(), Phase::Active);
    }
}

fn refused(ev: &[StudioEvent]) -> bool {
    ev.iter().any(|e| matches!(e, StudioEvent::Refused(_)))
}

/// A record as an earlier, crashed session would have left it (Input blocked, everything else original).
fn old_record(env: Environment) -> MachineRecord {
    MachineRecord {
        version: RECORD_VERSION,
        subject: Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 },
        originals: vec![FacetValue::Input { blocked: false }],
        ledger: vec![Facet::Input],
        environment: env,
        written_at_ms: 5_000,
        studio_pose: None,
    }
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vw-audit-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

// ------------------------------------------------------------------------------------------------------------ H1

#[test]
fn h1_has_record_sees_a_same_boot_record_that_load_hides() {
    let dir = tmpdir("h1-store");
    let mut s = FileRecordStore::new(dir.join("rec"), 7);
    assert_eq!(s.has_record(), Ok(false));
    s.save(&old_record(HERE)).unwrap();
    assert_eq!(s.load(), Ok(None), "recover keeps its own boot-id rule: a record of this run is a live session");
    assert_eq!(s.has_record(), Ok(true), "but the single-writer check must see it");
    // another boot sees it through both
    let mut s2 = FileRecordStore::new(dir.join("rec"), 8);
    assert_eq!(s2.has_record(), Ok(true));
    assert!(s2.load().unwrap().is_some());
    // a corrupt file is an error, not "absent"
    fs::write(dir.join("rec"), b"garbage").unwrap();
    assert!(s.has_record().is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn h1_studio_open_refuses_over_a_same_boot_record_in_the_file_store() {
    let dir = tmpdir("h1-studio");
    let mut s = FileRecordStore::new(dir.join("rec"), 7);
    s.save(&old_record(HERE)).unwrap();
    let before = fs::read(dir.join("rec")).unwrap();
    let mut w = W::new();
    let mut m = StudioWorld::new(cfg());
    let ev = m.input(Input::Open(HERE), &mut w, &mut s, 10_000);
    assert!(refused(&ev), "{ev:?}");
    assert_eq!(m.phase(), Phase::Closed);
    assert!(w.writes.is_empty());
    assert_eq!(fs::read(dir.join("rec")).unwrap(), before, "the real record was not overwritten");
    let _ = fs::remove_dir_all(dir);
}

fn deferred_presentation() -> (Presentation, MockAdapter, MemoryRecordStore) {
    let mut p = Presentation::new(PresentationConfig::all_on());
    let mut a = MockAdapter::verified();
    let mut s = MemoryRecordStore::default();
    let mut rec = old_record(HERE);
    rec.originals = vec![FacetValue::Input { blocked: false }];
    s.rec = Some(rec);
    a.not_ready = true;
    let rep = p.recover(&mut a, &mut s, 6_000, 86_400_000);
    assert!(matches!(rep.outcome, PresentationRecovery::Deferred(_)), "{:?}", rep.outcome);
    assert_eq!(p.phase(), PPhase::Closed);
    a.not_ready = false;
    (p, a, s)
}

#[test]
fn h1_presentation_open_refuses_over_a_deferred_record() {
    let (mut p, mut a, mut s) = deferred_presentation();
    let before = s.rec.clone();
    let ev = p.input(Command::Open, &mut a, &mut s, 7_000);
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::Refused(_))), "{ev:?}");
    assert_eq!(p.phase(), PPhase::Closed);
    assert_eq!(s.rec, before, "the kept record was not overwritten");
    assert_eq!(s.saves, 0);
    assert!(a.writes.is_empty());
}

#[test]
fn h1_presentation_open_refuses_over_a_foreign_record() {
    let mut p = Presentation::new(PresentationConfig::all_on());
    let mut a = MockAdapter::verified();
    let mut s = MemoryRecordStore::default();
    s.rec = Some(old_record(MOVE_ENV)); // not written by the presentation layer
    let rep = p.recover(&mut a, &mut s, 6_000, 86_400_000);
    assert!(matches!(rep.outcome, PresentationRecovery::Foreign(_)), "{:?}", rep.outcome);
    let before = s.rec.clone();
    let ev = p.input(Command::Open, &mut a, &mut s, 7_000);
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::Refused(_))), "{ev:?}");
    assert_eq!(s.rec, before);
}

#[test]
fn h1_presentation_open_refuses_over_a_same_boot_record_in_the_file_store() {
    let dir = tmpdir("h1-pres");
    let mut s = FileRecordStore::new(dir.join("rec"), 7);
    s.save(&old_record(HERE)).unwrap();
    let before = fs::read(dir.join("rec")).unwrap();
    let mut p = Presentation::new(PresentationConfig::all_on());
    let mut a = MockAdapter::verified();
    let ev = p.input(Command::Open, &mut a, &mut s, 7_000);
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::Refused(_))), "{ev:?}");
    assert_eq!(fs::read(dir.join("rec")).unwrap(), before);
    assert!(a.writes.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn h1_presentation_still_opens_when_the_store_is_empty() {
    let mut p = Presentation::new(PresentationConfig::all_on());
    let mut a = MockAdapter::verified();
    let mut s = MemoryRecordStore::default();
    let ev = p.input(Command::Open, &mut a, &mut s, 7_000);
    assert!(!ev.iter().any(|e| matches!(e, PresentationEvent::Refused(_))), "{ev:?}");
    assert!(s.rec.is_some());
}

// ------------------------------------------------------------------------------------------------------------ H3

#[test]
fn h3_studio_fault_during_recover_is_not_a_restored_world() {
    let mut w = W::new();
    w.fault_reads = true;
    let mut s = MemoryRecordStore::default();
    s.rec = Some(old_record(HERE));
    let mut m = StudioWorld::new(cfg());
    let rep = m.recover(&mut w, &mut s, 6_000, 86_400_000);
    assert!(matches!(rep.outcome, RecoverOutcome::Deferred(_)), "{:?}", rep.outcome);
    assert_eq!(m.phase(), Phase::Off);
    assert!(s.rec.is_some(), "the record is kept");
    assert!(!m.save_allowed(), "a save must not proceed while a record is kept");
    assert!(m.record_kept());
    let text = m.status().label().to_string();
    assert!(text.contains("NOT restored") && !text.contains("was put back"), "{text}");
    assert!(m.recovery().is_some());
    // never automatic: ticks, interrupts and Close make no game call and keep the record
    let calls = w.calls;
    m.input(Input::Tick, &mut w, &mut s, 6_100);
    m.input(Input::Close, &mut w, &mut s, 6_100);
    m.input(Input::Interrupt(Interrupt::SaveStarting), &mut w, &mut s, 6_100);
    assert_eq!(w.calls, calls);
    assert!(s.rec.is_some() && m.phase() == Phase::Off);
}

#[test]
fn h3_studio_retry_from_off_resolves_and_stays_off_while_the_game_keeps_faulting() {
    let mut w = W::new();
    w.vals.insert(Facet::Input, FacetValue::Input { blocked: true });
    w.fault_reads = true;
    let mut s = MemoryRecordStore::default();
    s.rec = Some(old_record(HERE));
    let mut m = StudioWorld::new(cfg());
    m.recover(&mut w, &mut s, 6_000, 86_400_000);
    assert_eq!(m.phase(), Phase::Off);
    // still faulting: back to Off, record kept
    m.input(Input::RetryRecovery, &mut w, &mut s, 6_200);
    assert_eq!(m.phase(), Phase::Off);
    assert!(m.record_kept() && s.rec.is_some() && !m.save_allowed());
    // the game answers: the explicit retry verifies, restores and clears
    w.fault_reads = false;
    m.input(Input::RetryRecovery, &mut w, &mut s, 6_400);
    assert_eq!(m.phase(), Phase::Closed);
    assert!(s.rec.is_none() && !m.record_kept() && m.save_allowed());
    assert_eq!(w.vals[&Facet::Input], FacetValue::Input { blocked: false });
}

#[test]
fn h3_studio_discard_from_off_clears_the_record_and_is_logged() {
    let mut w = W::new();
    w.fault_reads = true;
    let mut s = MemoryRecordStore::default();
    s.rec = Some(old_record(HERE));
    let mut m = StudioWorld::new(cfg());
    m.recover(&mut w, &mut s, 6_000, 86_400_000);
    assert_eq!(m.phase(), Phase::Off);
    let n = w.writes.len();
    let ev = m.input(Input::DiscardRecovery, &mut w, &mut s, 6_200);
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryDiscarded(_))), "{ev:?}");
    assert!(s.rec.is_none() && !m.record_kept() && m.phase() == Phase::Closed);
    assert_eq!(m.recovery_log().len(), 1);
    assert_eq!(w.writes.len(), n, "a discard writes nothing to the world");
}

#[test]
fn h3_retry_and_discard_are_ignored_from_off_when_no_record_is_kept() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.input(Input::Interrupt(Interrupt::Fault)); // verified restore, record cleared
    assert_eq!(rig.m.phase(), Phase::Off);
    assert!(!rig.m.record_kept() && rig.m.save_allowed());
    assert!(rig.input(Input::RetryRecovery).is_empty());
    assert!(rig.input(Input::DiscardRecovery).is_empty());
    assert_eq!(rig.m.phase(), Phase::Off);
}

#[test]
fn h3_presentation_fault_during_recover_is_not_a_restored_world() {
    let mut p = Presentation::new(PresentationConfig::all_on());
    let mut a = MockAdapter::verified();
    a.vals.insert(Facet::Input, FacetValue::Input { blocked: true });
    a.fault_on_nth_write = Some(1);
    let mut s = MemoryRecordStore::default();
    s.rec = Some(old_record(HERE));
    let rep = p.recover(&mut a, &mut s, 6_000, 86_400_000);
    assert!(matches!(rep.outcome, PresentationRecovery::Deferred(_)), "{:?}", rep.outcome);
    assert_eq!(p.phase(), PPhase::Off);
    assert!(s.rec.is_some());
    assert!(!p.save_allowed());
    assert!(p.record_kept());
    let text = p.status_text();
    assert!(text.contains("NOT restored") && !text.contains("was put back"), "{text}");
    // never automatic
    let writes = a.writes.len();
    p.input(Command::Tick, &mut a, &mut s, 6_100);
    p.input(Command::Close, &mut a, &mut s, 6_100);
    assert_eq!(a.writes.len(), writes);
    assert!(s.rec.is_some());
    // explicit retry (the fault was injected once): verified restore, record cleared
    p.input(Command::RetryRecovery, &mut a, &mut s, 6_200);
    assert_eq!(p.phase(), PPhase::Closed);
    assert!(s.rec.is_none() && !p.record_kept() && p.save_allowed());
    assert_eq!(a.vals[&Facet::Input], FacetValue::Input { blocked: false });
}

#[test]
fn h3_presentation_discard_from_off_clears_the_record() {
    let mut p = Presentation::new(PresentationConfig::all_on());
    let mut a = MockAdapter::verified();
    a.vals.insert(Facet::Input, FacetValue::Input { blocked: true });
    a.fault_on_nth_write = Some(1);
    let mut s = MemoryRecordStore::default();
    s.rec = Some(old_record(HERE));
    p.recover(&mut a, &mut s, 6_000, 86_400_000);
    assert_eq!(p.phase(), PPhase::Off);
    let ev = p.input(Command::DiscardRecovery, &mut a, &mut s, 6_200);
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::RecoveryDiscarded(_))), "{ev:?}");
    assert!(s.rec.is_none() && p.phase() == PPhase::Closed && !p.record_kept());
}

// ------------------------------------------------------------------------------------------------------------ M1

#[test]
fn m1_nan_health_is_unknown_everywhere_and_the_override_is_never_silent() {
    let mut g = safe();
    g.health_fraction = Some(f32::NAN);
    assert_eq!(unknown_gates(&g), vec!["health"], "unknown_gates agrees with gate_state");
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["health"]).unwrap();
    let mut rig = Rig::new();
    rig.w.gates = g;
    rig.m.set_dev_override(Some(ov));
    let ev = rig.input(Input::Open(HERE));
    assert_eq!(rig.m.phase(), Phase::Entering, "{ev:?}");
    assert!(rig.m.notes().iter().any(|n| n.contains("DEVELOPMENT OVERRIDE") && n.contains("health")), "{:?}", rig.m.notes());
    assert_eq!(rig.m.unknown_gates(), &["health"]);
}

#[test]
fn m1_override_note_is_emitted_whenever_a_gate_is_waived() {
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["cutscene", "mission"]).unwrap();
    let mut rig = Rig::new();
    rig.w.gates.cutscene = None;
    rig.w.gates.mission = None;
    rig.m.set_dev_override(Some(ov));
    rig.input(Input::Open(HERE));
    assert_eq!(rig.m.phase(), Phase::Entering);
    assert!(rig.m.notes().iter().any(|n| n.contains("DEVELOPMENT OVERRIDE") && n.contains("cutscene") && n.contains("mission")));
    // no override, nothing waived: no override note
    let mut rig = Rig::new();
    rig.input(Input::Open(HERE));
    assert!(!rig.m.notes().iter().any(|n| n.contains("DEVELOPMENT OVERRIDE")));
}

// ------------------------------------------------------------------------------------------------------------ M2

#[test]
fn m2_a_facet_that_matches_neither_original_nor_studio_is_left_alone_and_reported() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    // the game (or a load into another save) set the weather to something that is neither original nor studio
    let other = FacetValue::Weather { id: 9, locked: false };
    rig.w.vals.insert(Facet::Weather, other);
    let n = rig.w.writes.len();
    let ev = rig.input(Input::Close);
    assert!(!ev.contains(&StudioEvent::Restored), "{ev:?}");
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryRequired(m) if m.contains("weather"))), "{ev:?}");
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    assert_eq!(rig.m.recovery().unwrap().unresolved, vec![Facet::Weather]);
    assert_eq!(rig.w.vals[&Facet::Weather], other, "not overwritten with the old save's original");
    assert!(rig.w.writes[n..].iter().all(|v| v.facet() != Facet::Weather));
    assert!(rig.s.rec.is_some() && !rig.m.save_allowed());
    assert!(rig.m.notes().iter().any(|n| n.contains("Weather")));
    // the facets that did verify were restored on their own
    for f in [Facet::Clock, Facet::Input, Facet::Entities, Facet::Camera] {
        assert_eq!(rig.w.vals[&f], W::original()[&f], "{f:?}");
    }
    // only the explicit decision clears it
    rig.input(Input::DiscardRecovery);
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert!(rig.s.rec.is_none());
}

#[test]
fn m2_a_facet_at_the_studio_value_or_already_original_is_still_restored() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    // clock already original (someone put it back), the rest still at the studio value
    rig.w.vals.insert(Facet::Clock, W::original()[&Facet::Clock]);
    let ev = rig.input(Input::Close);
    assert!(ev.contains(&StudioEvent::Restored), "{ev:?}");
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_eq!(rig.w.vals, W::original());
    assert!(rig.s.rec.is_none());
}

#[test]
fn m2_an_unreadable_nan_pose_is_unresolved_and_keeps_the_record() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [f32::NAN, 0.0, 0.0], heading: 0.0 }));
    let ev = rig.input(Input::Close);
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryRequired(m) if m.contains("pose"))), "{ev:?}");
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    assert!(rig.s.rec.is_some());
    assert!(rig.w.writes.iter().all(|v| !(matches!(v, FacetValue::Pose(p) if p.pos[0] == 100.0))), "never teleported");
    assert!(rig.m.notes().iter().any(|n| n.contains("Pose")));
}

#[test]
fn m2_recovery_and_in_session_restore_agree_on_a_far_player() {
    // the same world through the in-session path and the start-up path ends in the same state
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-900.0)));
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    let mut m2 = StudioWorld::new(cfg());
    let mut w2 = W::new();
    w2.vals = rig.w.vals.clone();
    let rec = rig.s.rec.clone();
    let mut s2 = MemoryRecordStore::default();
    s2.rec = rec;
    let out = m2.recover(&mut w2, &mut s2, rig.t + 1, u64::MAX).outcome;
    let RecoverOutcome::RecoveryRequired(info) = out else { panic!("{out:?}") };
    assert_eq!(info.unresolved, rig.m.recovery().unwrap().unresolved);
}

// ------------------------------------------------------------------------------------------------------------ M3

fn open_move(rig: &mut Rig) {
    let ev = rig.input(Input::Open(MOVE_ENV));
    assert_eq!(rig.m.phase(), Phase::Entering, "{ev:?}");
}

fn assert_aborted_cleanly(rig: &Rig, ev: &[StudioEvent]) {
    assert!(refused(ev), "{ev:?}");
    assert!(rig.w.writes.is_empty(), "nothing was written: {:?}", rig.w.writes);
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert!(rig.s.rec.is_none(), "record cleared after a clean abort");
    assert_eq!(rig.w.vals, W::original());
}

#[test]
fn m3_a_gate_that_turned_unsafe_before_the_teleport_aborts_the_entry() {
    let mut rig = Rig::new();
    open_move(&mut rig);
    rig.w.gates.in_vehicle = Some(true); // the player got in a vehicle between Open and the first tick
    let ev = rig.tick();
    assert_aborted_cleanly(&rig, &ev);
}

#[test]
fn m3_a_gate_that_became_unknown_or_unreadable_before_the_teleport_aborts_the_entry() {
    let mut rig = Rig::new();
    open_move(&mut rig);
    rig.w.gates.paused = None; // required gate unreadable
    let ev = rig.tick();
    assert_aborted_cleanly(&rig, &ev);
    let mut rig = Rig::new();
    open_move(&mut rig);
    rig.w.gate_err = Some(WorldError::NotReady);
    let ev = rig.tick();
    assert_aborted_cleanly(&rig, &ev);
}

#[test]
fn m3_a_player_who_moved_before_the_teleport_aborts_the_entry() {
    for x in [100.0 + POSE_NEAR, 100.0 + POSE_NEAR / 2.0 + 0.5, 900.0, f32::NAN] {
        let mut rig = Rig::new();
        open_move(&mut rig);
        rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(x)));
        let ev = rig.tick();
        assert!(refused(&ev), "x {x}: {ev:?}");
        assert!(rig.w.writes.is_empty(), "x {x}");
        assert_eq!(rig.m.phase(), Phase::Closed, "x {x}");
        assert!(rig.s.rec.is_none(), "x {x}");
    }
}

#[test]
fn m3_a_small_move_recaptures_the_original_pose_in_memory_and_in_the_record() {
    let mut rig = Rig::new();
    open_move(&mut rig);
    let moved = pose(101.5);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(moved));
    rig.ticks(10);
    assert_eq!(rig.m.phase(), Phase::Active);
    let in_rec = rig.s.rec.as_ref().unwrap().originals.iter().find_map(|v| if let FacetValue::Pose(p) = v { Some(*p) } else { None }).unwrap();
    assert_eq!(in_rec, moved, "the durable record holds the fresh original");
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(moved), "restored to where the player was, not to a stale spot");
}

#[test]
fn m3_an_unchanged_situation_enters_normally() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(studio_pose()));
}

// ------------------------------------------------------------------------------------------------------------ M5

#[test]
fn m5_an_unreadable_required_gate_ends_the_session_after_the_bound_through_the_safe_restore() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.w.gates.player_present = None; // a REQUIRED gate becomes unreadable
    // drift while unverifiable: nothing is re-asserted (no studio writes) during the unknown ticks
    rig.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 20, minute: 0, second: 0 });
    let n = rig.w.writes.len();
    for i in 1..GATE_UNKNOWN_TICKS {
        let ev = rig.tick();
        assert_eq!(rig.m.phase(), Phase::Active, "tick {i}: {ev:?}");
        assert!(ev.is_empty(), "tick {i}: {ev:?}");
    }
    assert_eq!(rig.w.writes.len(), n, "no studio write while the state cannot be verified");
    let ev = rig.tick();
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::Yielded(r) if r.contains("verified"))), "{ev:?}");
    assert_ne!(rig.m.phase(), Phase::Active);
    // the world goes back through the normal restore
    rig.w.gates = safe();
    rig.ticks(5);
    assert_eq!(rig.m.phase() == Phase::Closed || rig.m.phase() == Phase::RecoveryRequired, true);
    assert_eq!(rig.w.vals[&Facet::Input], W::original()[&Facet::Input]);
    assert_eq!(rig.w.vals[&Facet::Entities], W::original()[&Facet::Entities]);
}

#[test]
fn m5_each_required_gate_counts_and_a_known_reading_resets_the_count() {
    type Setter = fn(&mut GateInfo);
    let setters: [(&str, Setter); 4] = [
        ("player", |g| g.player_present = None),
        ("pause", |g| g.paused = None),
        ("vehicle", |g| g.in_vehicle = None),
        ("loading", |g| g.loading = None),
    ];
    for (name, set) in setters {
        let mut rig = Rig::new();
        rig.enter(HERE);
        // one tick short of the bound, then a known reading, repeatedly: never ends
        for _ in 0..3 {
            set(&mut rig.w.gates);
            for _ in 1..GATE_UNKNOWN_TICKS {
                rig.tick();
            }
            rig.w.gates = safe();
            rig.tick();
            assert_eq!(rig.m.phase(), Phase::Active, "{name}");
        }
        // the bound itself
        set(&mut rig.w.gates);
        rig.ticks(GATE_UNKNOWN_TICKS as usize);
        assert_ne!(rig.m.phase(), Phase::Active, "{name}");
    }
}

#[test]
fn m5_a_gate_info_error_counts_like_unknown_but_a_fault_still_switches_off_at_once() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.w.gate_err = Some(WorldError::Unsupported);
    for _ in 1..GATE_UNKNOWN_TICKS {
        rig.tick();
        assert_eq!(rig.m.phase(), Phase::Active);
    }
    rig.tick();
    assert_ne!(rig.m.phase(), Phase::Active);
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.w.gate_err = Some(WorldError::Fault("boom"));
    rig.tick();
    assert_eq!(rig.m.phase(), Phase::Off);
}

#[test]
fn m5_a_deferred_gate_that_is_unknown_never_ends_the_session() {
    // only REQUIRED gates count: the deferred gates have no signal yet and were waived or unknown at entry
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.w.gates.cutscene = None;
    rig.w.gates.wanted_stars = None;
    rig.w.gates.health_fraction = None;
    rig.ticks(3 * GATE_UNKNOWN_TICKS as usize);
    assert_eq!(rig.m.phase(), Phase::Active);
}

#[test]
fn m5_known_unsafe_still_ends_the_session_at_once() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.w.gates.paused = Some(true);
    rig.tick();
    assert_ne!(rig.m.phase(), Phase::Active);
}
