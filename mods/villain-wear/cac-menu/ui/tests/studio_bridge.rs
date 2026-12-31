//! The bridge from core's Studio state to the UI views, driven by the REAL core machines against mock worlds.

use std::collections::BTreeMap;

use cac_core::presentation::mock::MockAdapter;
use cac_core::presentation::{Command, Phase as PPhase, Presentation, PresentationConfig, PresentationRecovery};
use cac_core::world_machine::REASSERT_MS;
use cac_core::{
    check_gate_policy, Availability, CameraMode, DevOverride, Environment, Facet, FacetValue, GateInfo, MemoryRecordStore, Pose, RecordStore, RecoverOutcome, StudioConfig,
    StudioWorld, World, WorldError, WorldInput, WorldInterrupt, WorldPhase, WorldSubject, DEV_OVERRIDE_ACK, UNVERIFIED_HEADLINE,
};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::environment::{EntryRefusal, RefusalKind};
use cac_ui::gfx::Gfx;
use cac_ui::studio_bridge::*;
use cac_ui::studio_panel::{PanelAction, StudioPanel};
use cac_ui::text::Text;
use cac_ui::theme::*;
use cac_ui::world_status::*;

// ------------------------------------------------------------------------------------------ mock world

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
fn originals() -> BTreeMap<Facet, FacetValue> {
    let mut v = BTreeMap::new();
    v.insert(Facet::Pose, FacetValue::Pose(pose(100.0)));
    v.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 8, minute: 30, second: 0 });
    v.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
    v.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
    v.insert(Facet::Input, FacetValue::Input { blocked: false });
    v.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
    v
}
fn cfg() -> StudioConfig {
    StudioConfig {
        weather_clear_id: Some(0),
        studio_pose: Some(Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }),
        camera: Some(CameraMode::Studio { pos: [1.0, 2.0, 3.0], target: [4.0, 5.0, 6.0], fov_deg: 40.0 }),
        availability: |_| Availability::Available,
    }
}
const MOVE: Environment = Environment::CharacterStudio;
const HERE: Environment = Environment::CurrentLocation;
const MAXAGE: u64 = 60_000;

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    not_ready: bool,
    fault_reads: bool,
    refuse_writes: bool,
    gates: GateInfo,
}
impl W {
    fn new() -> W {
        W { vals: originals(), not_ready: false, fault_reads: false, refuse_writes: false, gates: calm() }
    }
}
impl World for W {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 })
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        if self.fault_reads {
            return Err(WorldError::Fault("boom"));
        }
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        if self.refuse_writes {
            return Err(WorldError::Refused("no"));
        }
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(self.gates.clone())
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
    fn input(&mut self, i: WorldInput) {
        self.t += 100;
        let t = self.t;
        self.m.input(i, &mut self.w, &mut self.s, t);
    }
    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.input(WorldInput::Tick);
        }
    }
    fn active(env: Environment) -> Rig {
        let mut r = Rig::new();
        r.input(WorldInput::Open(env));
        r.ticks(14);
        assert_eq!(r.m.phase(), WorldPhase::Active);
        r
    }
    /// The process died mid-session: the world and the record remain, the machine is new.
    fn crashed(env: Environment) -> Rig {
        let mut r = Rig::active(env);
        r.m = StudioWorld::new(cfg());
        r
    }
    fn recover(&mut self) -> RecoverOutcome {
        self.t += 1000;
        let t = self.t;
        self.m.recover(&mut self.w, &mut self.s, t, MAXAGE).outcome
    }
}

fn facet_of(v: &WorldStatusView, f: FacetName) -> &FacetStatusView {
    v.facets.iter().find(|x| x.facet == f).unwrap_or_else(|| panic!("{f:?} missing in {:?}", v.facets))
}

// ------------------------------------------------------------------------------------------ studio phases

#[test]
fn studio_closed_and_entering_and_active() {
    let mut r = Rig::new();
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::Closed);
    assert!(v.facets.is_empty() && v.recovery.is_none());
    r.input(WorldInput::Open(MOVE));
    let v = studio_status(&r.m);
    assert_eq!(r.m.phase(), WorldPhase::Entering);
    assert_eq!(v.phase, PhaseView::Entering);
    r.ticks(14);
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::Active);
    // every session facet: ORIGINAL recorded, STUDIO recorded, ACTUAL only because core read it back
    let c = facet_of(&v, FacetName::Clock);
    assert_eq!(c.original.as_deref(), Some("8:30:00 AM, running"));
    assert_eq!(c.studio.as_deref(), Some("12:00:00 PM, frozen"));
    assert_eq!(c.read_back, ReadBack::Matches);
    assert_eq!(c.verdict(), Verdict::Matches);
    assert!(v.facets.iter().any(|f| f.facet == FacetName::Pose) && v.facets.iter().any(|f| f.facet == FacetName::Camera));
    // availability is never claimed on this path
    assert!(matches!(c.availability, FacetAvail::Unverified(_)));
}

#[test]
fn studio_active_drift_is_differs_not_matches() {
    let mut r = Rig::active(MOVE);
    r.w.vals.insert(Facet::Input, FacetValue::Input { blocked: false });
    // a drifted read-back that core has not corrected yet: report the machine's last read
    let v = studio_status(&r.m);
    for f in &v.facets {
        // no assumption: Matches only with an actual value that was read
        if f.read_back == ReadBack::Matches {
            assert!(f.actual.is_some() && f.studio.is_some(), "{f:?}");
        }
    }
    let rep = r.m.report();
    for fr in rep {
        let fv = facet_of(&v, facet_name(fr.facet));
        assert_eq!(fv.read_back == ReadBack::Differs, fr.drifted, "{:?}", fr.facet);
        if fr.actual.is_none() {
            assert_eq!(fv.read_back, ReadBack::NotRead);
            assert_eq!(fv.actual_text(), NOT_VERIFIED);
        }
    }
}

#[test]
fn studio_yielded_leaving_failed_off() {
    // Yielded
    let mut r = Rig::active(HERE);
    r.input(WorldInput::Interrupt(WorldInterrupt::LoadingScreen));
    let v = studio_status(&r.m);
    assert_eq!((r.m.phase(), v.phase), (WorldPhase::Yielded, PhaseView::Yielded));
    assert!(v.notes[0].starts_with("Paused:"), "{:?}", v.notes);
    // Leaving: the game is not ready, so the restore waits
    let mut r = Rig::active(HERE);
    r.w.not_ready = true;
    r.input(WorldInput::Close);
    let v = studio_status(&r.m);
    assert_eq!((r.m.phase(), v.phase), (WorldPhase::Leaving, PhaseView::Leaving));
    // Failed: the game refuses the restore writes
    let mut r = Rig::active(HERE);
    r.w.refuse_writes = true;
    r.input(WorldInput::Close);
    r.ticks(20);
    let v = studio_status(&r.m);
    assert_eq!((r.m.phase(), v.phase), (WorldPhase::Failed, PhaseView::Failed));
    // the failure reason is the structured field now (the panel makes it the first note), not a repeated status note
    assert_eq!(v.fail_reason.as_deref(), Some(r.m.fail_reason()), "{:?}", v.notes);
    assert!(!r.m.fail_reason().is_empty());
    assert!(v.phase.can_retry_close());
    // Off after a clean fault
    let mut r = Rig::active(HERE);
    r.input(WorldInput::Interrupt(WorldInterrupt::Fault));
    let v = studio_status(&r.m);
    assert_eq!((r.m.phase(), r.m.record_kept(), v.phase), (WorldPhase::Off, false, PhaseView::Off));
    assert!(v.recovery.is_none());
}

#[test]
fn studio_recovery_required_from_real_recovery_with_unresolved_facet() {
    let mut r = Rig::crashed(MOVE);
    // the game changed entities to a value that is neither original nor studio
    let drifted = FacetValue::Entities { frozen: true, population_stopped: false };
    r.w.vals.insert(Facet::Entities, drifted);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    assert!(matches!(r.recover(), RecoverOutcome::RecoveryRequired(_)));
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::RecoveryRequired);
    let rec = v.recovery.as_ref().unwrap();
    assert_eq!(rec.unresolved, vec![FacetName::Pose, FacetName::Entities]);
    assert_eq!(rec.message, r.m.recovery().unwrap().message);
    assert!(rec.can_retry && rec.can_discard);
    // unresolved Pose: original and studio recorded, actual present but not a studio match -> Differs
    let p = facet_of(&v, FacetName::Pose);
    assert_eq!(p.original.as_deref(), Some("x 100.0, y 200.0, z 30.0, heading 1.00"));
    assert_eq!(p.read_back, ReadBack::Differs);
    let e = facet_of(&v, FacetName::Entities);
    assert_eq!(e.actual.as_deref(), Some("frozen, population not stopped"));
    assert_eq!(e.read_back, ReadBack::Differs);
    // a resolved facet (clock restored to original): the actual no longer equals the studio value, and a recovery row
    // is compared with the ORIGINAL, so it matches
    let c = facet_of(&v, FacetName::Clock);
    assert_eq!(c.read_back, ReadBack::Matches);
    assert_eq!(c.compared_to, CompareTo::Original);
    assert_ne!(c.actual, c.studio);
    // camera is carried too
    assert!(v.facets.iter().any(|f| f.facet == FacetName::Camera));
    // the panel can act on it: retry and discard are offered
    let n = v.normalized();
    assert!(n.recovery_pending());
}

#[test]
fn studio_off_with_kept_record_is_recovery_required_not_restored() {
    let mut r = Rig::crashed(HERE);
    r.w.fault_reads = true;
    let out = r.recover();
    assert!(matches!(out, RecoverOutcome::Deferred(_)), "{out:?}");
    assert_eq!((r.m.phase(), r.m.record_kept()), (WorldPhase::Off, true));
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::RecoveryRequired);
    let rec = v.recovery.as_ref().expect("Retry / Discard card");
    assert!(rec.message.contains("NOT restored"), "{}", rec.message);
    assert!(rec.can_retry && rec.can_discard);
    assert!(!v.phase.can_enter());
    // never shows "put back"
    assert!(!rec.message.contains("was put back"));
}

// ------------------------------------------------------------------------------------------ presentation

fn pcfg() -> PresentationConfig {
    PresentationConfig::all_on()
}
struct PRig {
    p: Presentation,
    a: MockAdapter,
    s: MemoryRecordStore,
    t: u64,
}
impl PRig {
    fn new() -> PRig {
        PRig { p: Presentation::new(pcfg()), a: MockAdapter::verified(), s: MemoryRecordStore::default(), t: 1_000_000 }
    }
    fn cmd(&mut self, c: Command) {
        self.t += REASSERT_MS + 1;
        let t = self.t;
        self.p.input(c, &mut self.a, &mut self.s, t);
    }
    fn active() -> PRig {
        let mut r = PRig::new();
        r.cmd(Command::Open);
        for _ in 0..12 {
            r.cmd(Command::Tick);
        }
        assert_eq!(r.p.phase(), PPhase::Active);
        r
    }
}

#[test]
fn presentation_every_phase() {
    let mut r = PRig::new();
    let v = presentation_status(&r.p);
    assert_eq!(v.phase, PhaseView::Closed);
    r.cmd(Command::Open);
    assert_eq!((r.p.phase(), presentation_status(&r.p).phase), (PPhase::Entering, PhaseView::Entering));
    let mut r = PRig::active();
    let v = presentation_status(&r.p);
    assert_eq!(v.phase, PhaseView::Active);
    let names: Vec<_> = v.facets.iter().map(|f| f.facet).collect();
    assert_eq!(names, vec![FacetName::Clock, FacetName::Weather, FacetName::Entities, FacetName::Input]);
    for f in &v.facets {
        assert_eq!(f.availability, FacetAvail::Available, "verified mock adapter");
        // core exposes the read values now (`Presentation::report`): ACTUAL is a read-back, STUDIO a request
        assert!(f.original.is_some() && f.actual.is_some(), "{f:?}");
        assert_ne!(f.read_back, ReadBack::NotRead);
    }
    // Yielded
    r.cmd(Command::Interrupt(WorldInterrupt::LoadingScreen));
    assert_eq!((r.p.phase(), presentation_status(&r.p).phase), (PPhase::Yielded, PhaseView::Yielded));
    // Leaving
    let mut r = PRig::active();
    r.a.not_ready = true;
    r.cmd(Command::Close);
    assert_eq!((r.p.phase(), presentation_status(&r.p).phase), (PPhase::Leaving, PhaseView::Leaving));
    // Failed
    let mut r = PRig::active();
    r.a.fail_writes.insert(Facet::Input);
    r.cmd(Command::Close);
    for _ in 0..30 {
        r.cmd(Command::Tick);
    }
    let v = presentation_status(&r.p);
    assert_eq!((r.p.phase(), v.phase), (PPhase::Failed, PhaseView::Failed));
    assert_eq!(v.fail_reason.as_deref(), Some(r.p.fail_reason()), "{:?}", v.notes);
    assert!(!r.p.fail_reason().is_empty());
    let inp = facet_of(&v, FacetName::Input);
    assert!(inp.note.as_deref().unwrap().contains("Could not be put back"), "{:?}", inp.note);
    // Off (clean fault)
    let mut r = PRig::active();
    r.cmd(Command::Interrupt(WorldInterrupt::Fault));
    let v = presentation_status(&r.p);
    assert_eq!((r.p.phase(), r.p.record_kept(), v.phase), (PPhase::Off, false, PhaseView::Off));
}

fn pcrashed() -> PRig {
    let r = PRig::active();
    PRig { p: Presentation::new(pcfg()), ..r }
}

#[test]
fn presentation_recovery_required_with_unresolved_facet() {
    let mut r = pcrashed();
    let drifted = FacetValue::Entities { frozen: true, population_stopped: false };
    r.a.vals.insert(Facet::Entities, drifted);
    r.t += 1000;
    let t = r.t;
    let out = r.p.recover(&mut r.a, &mut r.s, t, 86_400_000).outcome;
    assert!(matches!(out, PresentationRecovery::RecoveryRequired(_)), "{out:?}");
    let v = presentation_status(&r.p);
    assert_eq!(v.phase, PhaseView::RecoveryRequired);
    let rec = v.recovery.as_ref().unwrap();
    assert_eq!(rec.unresolved, vec![FacetName::Entities]);
    let e = facet_of(&v, FacetName::Entities);
    assert_eq!(e.actual.as_deref(), Some("frozen, population not stopped"));
    assert_eq!(e.read_back, ReadBack::Differs);
    // a freshly booted layer has no facet status yet: availability is not claimed
    assert_eq!(e.availability, FacetAvail::Unverified(AVAILABILITY_NOT_ASSESSED.to_string()));
}

#[test]
fn presentation_off_with_kept_record() {
    let mut r = pcrashed();
    r.a.fault_on_nth_write = Some(r.a.write_count + 1);
    r.t += 1000;
    let t = r.t;
    r.p.recover(&mut r.a, &mut r.s, t, 86_400_000);
    assert_eq!((r.p.phase(), r.p.record_kept()), (PPhase::Off, true));
    let v = presentation_status(&r.p);
    assert_eq!(v.phase, PhaseView::RecoveryRequired);
    let rec = v.recovery.as_ref().unwrap();
    assert!(rec.message.contains("NOT restored") && rec.can_retry && rec.can_discard, "{rec:?}");
}

// ------------------------------------------------------------------------------------------ entry

fn gate_with(f: impl FnOnce(&mut GateInfo)) -> GateInfo {
    let mut g = calm();
    f(&mut g);
    g
}

#[test]
fn unsafe_vs_unverified_from_real_gate_info() {
    // vehicle: known unsafe, flows through verbatim
    let g = gate_with(|g| g.in_vehicle = Some(true));
    let c = check_entry(Some(&g), HERE, None, Environment::availability);
    let r = c.refusal.unwrap();
    assert_eq!(r.kind, RefusalKind::Unsafe);
    assert_eq!(r.reason, "Get out of the vehicle first");
    assert_eq!(r.headline(), "Get out of the vehicle first");
    assert!(r.signals.is_empty());
    assert_eq!(c.available, Some(false));
    // unknown: the real GateInfo::default() has every signal unknown
    let g = GateInfo::default();
    let err = check_gate_policy(&g, HERE, None).unwrap_err();
    assert_eq!(err.gate, "unverified");
    let c = check_entry(Some(&g), HERE, None, Environment::availability);
    let r = c.refusal.unwrap();
    assert_eq!(r.kind, RefusalKind::Unverified);
    assert_eq!(r.reason, UNVERIFIED_HEADLINE);
    assert_eq!(r.signals.len(), 12, "every table gate is Required or DeferredRequired");
    assert_eq!(r.signals[0].name, "player");
    assert!(r.signals.iter().all(|s| s.detail.is_some()));
    assert_eq!(c.available, Some(false));
    // only some unknown
    let g = gate_with(|g| {
        g.cutscene = None;
        g.ragdoll = None;
    });
    let r = check_entry(Some(&g), HERE, None, Environment::availability).refusal.unwrap();
    let names: Vec<_> = r.signals.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["cutscene", "ragdoll"]);
    // a known-unsafe gate wins over unknown ones
    let g = gate_with(|g| {
        g.cutscene = None;
        g.paused = Some(true);
    });
    assert_eq!(check_entry(Some(&g), HERE, None, Environment::availability).refusal.unwrap().kind, RefusalKind::Unsafe);
    // fully known and calm: available
    let c = check_entry(Some(&calm()), HERE, None, Environment::availability);
    assert_eq!((c.refusal, c.available), (None, Some(true)));
    // never sampled: refused, availability not known, no signals invented
    let c = check_entry(None, HERE, None, Environment::availability);
    assert_eq!(c.available, None);
    let r = c.refusal.unwrap();
    assert_eq!((r.kind, r.signals.len()), (RefusalKind::Unverified, 0));
}

#[test]
fn waived_gates_are_not_listed_and_only_for_current_location() {
    let g = gate_with(|g| {
        g.cutscene = None;
        g.ragdoll = None;
    });
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["cutscene"]).unwrap();
    let r = check_entry(Some(&g), HERE, Some(&ov), Environment::availability).refusal.unwrap();
    assert_eq!(r.signals.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["ragdoll"]);
    // another environment ignores the override
    let r = check_entry(Some(&g), MOVE, Some(&ov), |_| Availability::Available).refusal.unwrap();
    assert_eq!(r.signals.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["cutscene", "ragdoll"]);
}

#[test]
fn locked_environment_is_an_unsafe_refusal_with_its_reason() {
    let c = check_entry(Some(&calm()), Environment::DogIsland, None, Environment::availability);
    let r = c.refusal.unwrap();
    assert_eq!(r.kind, RefusalKind::Unsafe);
    assert_eq!(r.reason, "Its location and loading have not been verified in this build");
    assert_eq!(c.available, Some(false));
}

#[test]
fn env_availability_host_override_and_locks() {
    let v = env_availability(Environment::availability, &[]);
    assert_eq!(v.len(), 5);
    assert_eq!(v.iter().find(|(e, _)| *e == HERE).unwrap().1, None);
    assert!(v.iter().find(|(e, _)| *e == Environment::DogIsland).unwrap().1.is_some());
    // the host unlocks one and adds a lock to another
    let v = env_availability(|e| if e == MOVE { Availability::Available } else { e.availability() }, &[(HERE, "Busy".to_string())]);
    assert_eq!(v.iter().find(|(e, _)| *e == MOVE).unwrap().1, None);
    assert_eq!(v.iter().find(|(e, _)| *e == HERE).unwrap().1.as_deref(), Some("Busy"));
    // the view uses it
    let mut view = WorldStatusView::closed();
    apply_entry(&mut view, &check_entry(Some(&calm()), HERE, None, Environment::availability), v);
    assert_eq!(view.env_lock(HERE).as_deref(), Some("Busy"));
    assert_eq!(view.entry_available, Some(true));
}

// ------------------------------------------------------------------------------------------ actions

#[test]
fn action_mapping_table() {
    let ok: Result<(), EntryRefusal> = Ok(());
    let no: Result<(), EntryRefusal> = Err(EntryRefusal::unsafe_state("Get out of the vehicle first"));
    use PanelAction::*;
    // select: no world effect
    assert_eq!(map_action_world(SelectEnvironment(MOVE), HERE, &no), Mapped::Selected(MOVE));
    assert_eq!(map_action_presentation(SelectEnvironment(MOVE), HERE, &no), Mapped::Selected(MOVE));
    // enter: only when entry is available
    assert_eq!(map_action_world(Enter, MOVE, &ok), Mapped::Command(WorldInput::Open(MOVE)));
    assert_eq!(map_action_presentation(Enter, MOVE, &ok), Mapped::Command(Command::Open));
    assert_eq!(map_action_world(Enter, MOVE, &no), Mapped::Refused(EntryRefusal::unsafe_state("Get out of the vehicle first")));
    assert!(matches!(map_action_presentation(Enter, MOVE, &no), Mapped::Refused(_)));
    // the rest do not depend on the gate (a refused entry must not trap Leave / Retry / Discard)
    for e in [&ok, &no] {
        assert_eq!(map_action_world(Leave, HERE, e), Mapped::Command(WorldInput::Close));
        assert_eq!(map_action_world(RetryRecovery, HERE, e), Mapped::Command(WorldInput::RetryRecovery));
        assert_eq!(map_action_world(DiscardRecovery, HERE, e), Mapped::Command(WorldInput::DiscardRecovery));
        assert_eq!(map_action_presentation(Leave, HERE, e), Mapped::Command(Command::Close));
        assert_eq!(map_action_presentation(RetryRecovery, HERE, e), Mapped::Command(Command::RetryRecovery));
        assert_eq!(map_action_presentation(DiscardRecovery, HERE, e), Mapped::Command(Command::DiscardRecovery));
    }
}

#[test]
fn vehicle_refusal_flows_from_the_real_gate_to_a_refused_enter() {
    let g = gate_with(|g| g.in_vehicle = Some(true));
    let c = check_entry(Some(&g), HERE, None, Environment::availability);
    match map_action_world(PanelAction::Enter, HERE, &c.decision()) {
        Mapped::Refused(r) => assert_eq!((r.kind, r.reason.as_str()), (RefusalKind::Unsafe, "Get out of the vehicle first")),
        o => panic!("{o:?}"),
    }
    // and the real machine agrees: it refuses the same input
    let mut rig = Rig::new();
    rig.w.gates = g;
    rig.input(WorldInput::Open(HERE));
    assert_eq!(rig.m.phase(), WorldPhase::Closed);
}

#[test]
fn mapped_inputs_drive_the_real_machine_through_retry_and_discard() {
    // the bridge returns plain inputs; the test (the "caller") sends them
    let mut r = Rig::crashed(MOVE);
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    assert!(matches!(r.recover(), RecoverOutcome::RecoveryRequired(_)));
    let ok: Result<(), EntryRefusal> = Ok(());
    let Mapped::Command(retry) = map_action_world(PanelAction::RetryRecovery, MOVE, &ok) else { panic!() };
    r.input(retry);
    assert_eq!(studio_status(&r.m).phase, PhaseView::RecoveryRequired, "still drifted: still owed");
    let Mapped::Command(discard) = map_action_world(PanelAction::DiscardRecovery, MOVE, &ok) else { panic!() };
    r.input(discard);
    assert_eq!(studio_status(&r.m).phase, PhaseView::Closed);
    assert!(r.s.load().unwrap().is_none());
}

// ------------------------------------------------------------------------------------------ notes, invariants

#[test]
fn retry_notes_come_from_core_outcomes() {
    let mut r = Rig::crashed(MOVE);
    r.w.not_ready = true;
    let o = r.recover();
    assert!(matches!(o, RecoverOutcome::Deferred(_)), "{o:?}");
    assert!(retry_note_studio(&o).is_some());
    assert_eq!(retry_note_studio(&RecoverOutcome::NoRecord), None);
    assert_eq!(retry_note_presentation(&PresentationRecovery::Skipped), None);
}

#[test]
fn no_assumption_invariants_over_every_reachable_view() {
    let mut views = vec![];
    let mut r = Rig::new();
    views.push(studio_status(&r.m));
    r.input(WorldInput::Open(MOVE));
    views.push(studio_status(&r.m));
    r.ticks(14);
    views.push(studio_status(&r.m));
    r.w.not_ready = true;
    r.ticks(3);
    views.push(studio_status(&r.m));
    let mut k = Rig::crashed(HERE);
    k.w.fault_reads = true;
    k.recover();
    views.push(studio_status(&k.m));
    let mut p = PRig::active();
    views.push(presentation_status(&p.p));
    p.cmd(Command::Interrupt(WorldInterrupt::LoadingScreen));
    views.push(presentation_status(&p.p));
    for v in &views {
        for f in &v.facets {
            if f.read_back == ReadBack::Matches {
                assert!(f.actual.is_some() && f.studio.is_some(), "matches without a read-back: {f:?}");
            }
            if f.read_back == ReadBack::NotRead {
                assert_eq!(f.verdict(), Verdict::NotVerified);
                assert_eq!(f.actual_text(), NOT_VERIFIED);
            }
            if f.original.is_none() {
                assert_eq!(f.original_text(), NOT_RECORDED);
            }
        }
        // the panel never strands a recovery state without Retry
        if v.phase == PhaseView::RecoveryRequired {
            assert!(v.normalized().recovery.as_ref().unwrap().can_retry);
        }
    }
}

// ------------------------------------------------------------------------------------------ drawing

fn lit(cv: &Canvas) -> usize {
    cv.px.chunks(4).filter(|p| p[3] != 0 && (p[0] as u32 + p[1] as u32 + p[2] as u32) > 0).count()
}

#[test]
fn bridged_statuses_draw_through_the_studio_panel() {
    let mut tx = Text::embedded().expect("embedded font");
    let mut cv = Canvas::new(1280, 720);
    let mut panel = StudioPanel::new(Some(HERE));
    let mut hashes = vec![];
    // a real recovery-required view with a refusal banner and env locks
    let mut r = Rig::crashed(MOVE);
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    r.recover();
    let mut views = vec![studio_status(&r.m)];
    let mut active = studio_status(&Rig::active(HERE).m);
    let c = check_entry(Some(&gate_with(|g| g.in_vehicle = Some(true))), HERE, None, Environment::availability);
    apply_entry(&mut active, &c, env_availability(Environment::availability, &[]));
    views.push(active);
    for v in &views {
        let s = cv.h as f32 / DESIGN_H;
        let area = Rect::new(0.0, 0.0, cv.w as f32 / s, DESIGN_H);
        let mut g = Gfx { cv: &mut cv, tx: &mut tx, s };
        g.clear(GRAPHITE);
        panel.draw(&mut g, v, area, None);
        assert!(lit(&cv) > 1000, "panel drew nothing for {:?}", v.phase);
        hashes.push(cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)));
    }
    assert_ne!(hashes[0], hashes[1], "different statuses draw differently");
}

// ------------------------------------------------------------------------------------------ BRIDGE: gaps closed

use cac_core::presentation::FacetAvailability;
use cac_core::{GateRefusal, StudioEvent};

#[test]
fn studio_closed_lists_every_facet_availability_once_assessed_and_never_available() {
    let mut r = Rig::new();
    assert!(studio_status(&r.m).facets.is_empty(), "nothing assessed yet: nothing listed");
    r.m.assess_facets(&mut r.w);
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::Closed);
    assert_eq!(v.facets.len(), 6);
    for f in &v.facets {
        assert!(matches!(f.availability, FacetAvail::Unverified(_)), "{f:?}: a read is not write evidence");
        assert_eq!((&f.original, &f.studio, &f.actual, f.read_back), (&None, &None, &None, ReadBack::NotRead));
        assert_eq!(f.actual_text(), NOT_VERIFIED);
    }
    // an unsupported facet says so, with core's reason
    let mut m = StudioWorld::new(StudioConfig { weather_clear_id: None, ..cfg() });
    m.assess_facets(&mut r.w);
    let v = studio_status(&m);
    assert!(matches!(facet_of(&v, FacetName::Weather).availability, FacetAvail::Unsupported(_)));
}

#[test]
fn studio_closed_shows_the_refusal_of_the_last_open_as_a_note() {
    let mut r = Rig::new();
    r.w.gates = GateInfo::default();
    r.input(WorldInput::Open(HERE));
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::Closed);
    assert!(v.notes[0].contains(r.m.refusal().unwrap()), "{:?}", v.notes);
}

#[test]
fn studio_active_while_the_world_is_restored_shows_no_stale_values() {
    let mut r = Rig::active(HERE);
    r.input(WorldInput::Close);
    r.ticks(20);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    r.m.assess_facets(&mut r.w);
    let v = studio_status(&r.m);
    assert!(v.facets.iter().all(|f| f.original.is_none() && f.actual.is_none()), "{:?}", v.facets);
}

#[test]
fn studio_failed_carries_core_s_reason_in_the_structured_field() {
    let mut r = Rig::active(HERE);
    r.w.refuse_writes = true;
    r.input(WorldInput::Close);
    r.ticks(20);
    let v = studio_status(&r.m);
    assert_eq!(v.phase, PhaseView::Failed);
    assert_eq!(v.fail_reason.as_deref(), Some(r.m.fail_reason()));
    assert!(v.normalized().notes[0].contains(r.m.fail_reason()), "the panel shows it first");
    // owed facets compare with the ORIGINAL: nothing here claims the world is back
    assert!(v.facets.iter().all(|f| f.compared_to == CompareTo::Original));
    for f in &v.facets {
        if f.read_back == ReadBack::Matches {
            assert_eq!(f.actual, f.original, "Matches only when the read-back equals the original: {f:?}");
        }
    }
    assert!(!r.m.world_restored());
}

#[test]
fn studio_recovery_rows_say_which_facets_are_restorable_and_compare_with_the_original() {
    let mut r = Rig::crashed(MOVE);
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    assert!(matches!(r.recover(), RecoverOutcome::RecoveryRequired(_)));
    let v = studio_status(&r.m);
    for f in &v.facets {
        assert_eq!(f.compared_to, CompareTo::Original);
        assert!(f.restorable.is_some(), "every recovery row says whether Retry can write it: {f:?}");
        // "Matches" is only ever the read-back equal to the original, never a requested value
        if f.read_back == ReadBack::Matches {
            assert!(f.actual.is_some());
            assert!(f.restorable_text().is_empty(), "already original: nothing owed");
        }
    }
    let pose = facet_of(&v, FacetName::Pose);
    assert_eq!((pose.read_back, pose.restorable), (ReadBack::Differs, Some(false)));
    assert!(pose.restorable_text().contains("cannot"), "{}", pose.restorable_text());
    let clock = facet_of(&v, FacetName::Clock);
    assert_eq!(clock.read_back, ReadBack::Matches, "restored and read back");
    // the studio value is a request: even if it equals the actual somewhere it is not displayed as the actual
    for f in &v.facets {
        if f.studio.is_some() && f.actual.is_some() && f.read_back != ReadBack::Matches {
            assert_ne!(f.actual, f.original);
        }
    }
}

#[test]
fn studio_off_with_a_kept_record_compares_with_the_original_and_lists_what_it_remembers() {
    let mut r = Rig::active(MOVE);
    // fault during the in-session restore keeps the record
    r.w.fault_reads = true;
    r.input(WorldInput::Interrupt(WorldInterrupt::Fault));
    if r.m.record_kept() {
        let v = studio_status(&r.m);
        assert_eq!(v.phase, PhaseView::RecoveryRequired);
        assert!(v.facets.iter().all(|f| f.compared_to == CompareTo::Original), "{:?}", v.facets);
        assert!(!r.m.world_restored());
        assert!(v.recovery.as_ref().unwrap().message.contains("NOT restored"));
    }
}

#[test]
fn a_fresh_boot_presentation_lists_clock_weather_entities_input_before_anything_is_entered() {
    let mut r = PRig::new();
    assert!(presentation_status(&r.p).facets.is_empty(), "not assessed yet");
    r.p.refresh_availability(&mut r.a);
    let v = presentation_status(&r.p);
    assert_eq!(v.phase, PhaseView::Closed);
    let names: Vec<_> = v.facets.iter().map(|f| f.facet).collect();
    assert_eq!(names, vec![FacetName::Clock, FacetName::Weather, FacetName::Entities, FacetName::Input]);
    assert!(v.facets.iter().all(|f| f.availability == FacetAvail::Available && f.original.is_none() && f.actual.is_none()));
    // unsupported weather is shown as such
    let mut r = PRig::new();
    r.a.clear_id = None;
    r.p.refresh_availability(&mut r.a);
    let v = presentation_status(&r.p);
    assert!(matches!(facet_of(&v, FacetName::Weather).availability, FacetAvail::Unsupported(_)));
    assert_eq!(r.a.write_count, 0);
}

#[test]
fn presentation_values_are_shown_while_a_record_exists_and_actual_is_only_ever_read_back() {
    let mut r = PRig::active();
    let v = presentation_status(&r.p);
    for f in &v.facets {
        let actual = r.a.vals[&f.facet_core()];
        assert_eq!(f.actual.as_deref(), Some(format_value(&actual).as_str()), "ACTUAL is the game's value, {f:?}");
        assert_eq!(f.compared_to, CompareTo::Studio);
        assert_eq!(f.read_back, ReadBack::Matches, "staged and read back: {f:?}");
        assert_ne!(f.original, f.actual, "the original was recorded separately");
    }
    // the layer closes but a facet will not go back: the failed phase compares with the ORIGINAL
    r.a.fail_writes.insert(Facet::Input);
    r.cmd(Command::Close);
    for _ in 0..30 {
        r.cmd(Command::Tick);
    }
    let v = presentation_status(&r.p);
    assert_eq!(v.phase, PhaseView::Failed);
    assert_eq!(v.fail_reason.as_deref(), Some(r.p.fail_reason()));
    let inp = facet_of(&v, FacetName::Input);
    assert_eq!((inp.compared_to, inp.read_back), (CompareTo::Original, ReadBack::Differs), "still blocked: not put back");
    let clock = facet_of(&v, FacetName::Clock);
    assert_eq!((clock.compared_to, clock.read_back), (CompareTo::Original, ReadBack::Matches));
}

trait CoreFacet {
    fn facet_core(&self) -> Facet;
}
impl CoreFacet for FacetStatusView {
    fn facet_core(&self) -> Facet {
        match self.facet {
            FacetName::Clock => Facet::Clock,
            FacetName::Weather => Facet::Weather,
            FacetName::Entities => Facet::Entities,
            FacetName::Input => Facet::Input,
            FacetName::Pose => Facet::Pose,
            FacetName::Camera => Facet::Camera,
        }
    }
}

#[test]
fn presentation_clock_is_compared_by_its_frozen_flag_only() {
    // the layer never owns the time of day: after a restore the clock has moved on and is still "put back"
    let mut r = PRig::active();
    r.cmd(Command::Close);
    for _ in 0..30 {
        r.cmd(Command::Tick);
    }
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert!(presentation_status(&r.p).facets.iter().all(|f| f.original.is_none()), "restored: no stale values");
}

// ---- entry refusals: structured, not parsed

#[test]
fn unverified_refusal_lists_the_blocking_gates_from_core_s_structured_field() {
    let mut g = calm();
    g.mission = None;
    let r = check_gate_policy(&g, HERE, None).unwrap_err();
    let e = entry_refusal(&r, &g, HERE, None);
    assert_eq!(e.kind, RefusalKind::Unverified);
    assert_eq!(e.signals.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["mission"]);
    // proof it reads the field, not the sampled state or the message: a refusal that blocks on other gates
    let forged = GateRefusal { gate: "unverified", reason: "words that name nothing".into(), blocking: vec!["pause", "phone"] };
    let e = entry_refusal(&forged, &calm(), HERE, None);
    assert_eq!(e.signals.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["pause", "phone"]);
    assert!(e.signals.iter().all(|s| s.detail.is_some()), "each gate carries core's why");
    assert_eq!(e.button_reason(), "pause not verified (and 1 more)");
}

#[test]
fn unsafe_refusals_keep_the_gate_specific_reason_and_no_signal_list() {
    let mut g = calm();
    g.in_vehicle = Some(true);
    g.wanted_stars = Some(2);
    let r = check_gate_policy(&g, HERE, None).unwrap_err();
    let e = entry_refusal(&r, &g, HERE, None);
    assert_eq!((e.kind, e.signals.len()), (RefusalKind::Unsafe, 0));
    assert_eq!(e.reason, r.reason);
    assert_eq!(e.button_reason(), r.reason);
    // an old-style unverified refusal without the structured list still lists gates (derived from the sample)
    let old = GateRefusal { gate: "unverified", reason: "x".into(), blocking: vec![] };
    let mut unk = calm();
    unk.health_fraction = None;
    assert_eq!(entry_refusal(&old, &unk, HERE, None).signals.len(), 1);
}

// ---- applying panel actions

fn crashed_required() -> Rig {
    let mut r = Rig::crashed(MOVE);
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    assert!(matches!(r.recover(), RecoverOutcome::RecoveryRequired(_)));
    r
}

#[test]
fn apply_panel_actions_sends_retry_and_discard_only_and_never_open() {
    let mut r = crashed_required();
    let t = r.t;
    // Enter and Leave are not acted on: returned, nothing sent, nothing opened
    let out = apply_panel_actions(vec![PanelAction::Enter, PanelAction::Leave, PanelAction::SelectEnvironment(HERE)], &mut r.m, &mut r.w, &mut r.s, t);
    assert_eq!(out.ignored, vec![PanelAction::Enter, PanelAction::Leave]);
    assert_eq!(out.selected, Some(HERE));
    assert!((!out.retried, !out.discarded) == (true, true));
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    assert!(r.s.load().unwrap().is_some(), "record kept");
    // Retry while still drifted: sent, still owed, record kept
    let out = apply_panel_actions(vec![PanelAction::RetryRecovery], &mut r.m, &mut r.w, &mut r.s, t + 1);
    assert!(out.retried && !out.discarded);
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    assert!(r.s.load().unwrap().is_some());
    // Discard: the user's decision, logged, record cleared
    let out = apply_panel_actions(vec![PanelAction::DiscardRecovery], &mut r.m, &mut r.w, &mut r.s, t + 2);
    assert!(out.discarded);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.load().unwrap().is_none());
    assert_eq!(r.m.recovery_log().len(), 1);
}

#[test]
fn apply_panel_actions_never_opens_even_when_closed_and_entry_is_possible() {
    let mut r = Rig::new();
    let t = r.t;
    let out = apply_panel_actions(vec![PanelAction::Enter; 5], &mut r.m, &mut r.w, &mut r.s, t);
    assert_eq!(out.ignored.len(), 5);
    assert_eq!((r.m.phase(), r.m.refusal()), (WorldPhase::Closed, None), "no Open reached the machine (it would have set a phase or a refusal)");
    assert!(r.s.load().unwrap().is_none());
}

#[test]
fn retry_and_discard_without_a_kept_record_are_ignored_and_returned() {
    // Closed
    let mut r = Rig::new();
    let t = r.t;
    let out = apply_panel_actions(vec![PanelAction::RetryRecovery, PanelAction::DiscardRecovery], &mut r.m, &mut r.w, &mut r.s, t);
    assert_eq!(out.ignored, vec![PanelAction::RetryRecovery, PanelAction::DiscardRecovery]);
    // Active: a Discard must never reach a running session
    let mut r = Rig::active(HERE);
    let t = r.t;
    let out = apply_panel_actions(vec![PanelAction::DiscardRecovery, PanelAction::RetryRecovery], &mut r.m, &mut r.w, &mut r.s, t);
    assert_eq!(out.ignored.len(), 2);
    assert_eq!(r.m.phase(), WorldPhase::Active);
    assert!(r.s.load().unwrap().is_some(), "the running session's record is untouched");
}

#[test]
fn a_batch_sends_at_most_one_discard_and_a_clearing_retry_makes_a_later_discard_moot() {
    let mut r = crashed_required();
    let t = r.t;
    let out = apply_panel_actions(vec![PanelAction::DiscardRecovery, PanelAction::DiscardRecovery, PanelAction::DiscardRecovery], &mut r.m, &mut r.w, &mut r.s, t);
    assert!(out.discarded);
    assert_eq!(out.ignored, vec![PanelAction::DiscardRecovery, PanelAction::DiscardRecovery]);
    assert_eq!(r.m.recovery_log().len(), 1, "one decision, logged once");
    // retry that resolves, then a discard in the same batch
    let mut r = crashed_required();
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(100.0)));
    let t = r.t;
    let out = apply_panel_actions(vec![PanelAction::RetryRecovery, PanelAction::DiscardRecovery], &mut r.m, &mut r.w, &mut r.s, t);
    assert!(out.retried && !out.discarded, "{out:?}");
    assert_eq!(out.ignored, vec![PanelAction::DiscardRecovery]);
    assert!(r.m.recovery_log().is_empty(), "nothing was discarded: the record was resolved");
}

#[test]
fn a_retry_that_did_nothing_surfaces_core_s_sentence_for_the_card() {
    let mut r = crashed_required();
    r.w.not_ready = true;
    let t = r.t;
    let out = apply_panel_actions(vec![PanelAction::RetryRecovery], &mut r.m, &mut r.w, &mut r.s, t);
    let note = out.retry_note.clone().expect("a Retry that does nothing must say so");
    assert!(note.starts_with("Retry did nothing: "), "{note}");
    let mut v = studio_status(&r.m);
    apply_retry_note(&mut v, &out);
    assert_eq!(v.recovery.unwrap().retry_note, Some(note));
    // no card, no note, no panic
    let mut closed = WorldStatusView::closed();
    apply_retry_note(&mut closed, &out);
    assert!(closed.recovery.is_none());
}

#[test]
fn presentation_actions_use_commands_and_the_same_rules() {
    let mut r = pcrashed();
    r.a.external_set(FacetValue::Entities { frozen: true, population_stopped: false });
    r.t += 1000;
    let t = r.t;
    let out = r.p.recover(&mut r.a, &mut r.s, t, 86_400_000).outcome;
    assert!(matches!(out, PresentationRecovery::RecoveryRequired(_)));
    let out = apply_panel_actions_presentation(vec![PanelAction::Enter, PanelAction::Leave], &mut r.p, &mut r.a, &mut r.s, t + 1);
    assert_eq!(out.ignored.len(), 2);
    assert_eq!(r.p.phase(), PPhase::RecoveryRequired);
    r.a.not_ready = true;
    let out = apply_panel_actions_presentation(vec![PanelAction::RetryRecovery], &mut r.p, &mut r.a, &mut r.s, t + 2);
    assert!(out.retried && out.retry_note.as_deref().is_some_and(|n| n.starts_with("Retry did nothing")), "{out:?}");
    r.a.not_ready = false;
    let out = apply_panel_actions_presentation(vec![PanelAction::DiscardRecovery, PanelAction::DiscardRecovery], &mut r.p, &mut r.a, &mut r.s, t + 3);
    assert!(out.discarded && out.ignored.len() == 1);
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert!(r.s.rec.is_none());
    let _ = StudioEvent::Restored;
    let _ = FacetAvailability::Available;
}
