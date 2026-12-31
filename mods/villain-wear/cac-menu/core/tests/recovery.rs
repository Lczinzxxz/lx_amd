//! Crash recovery: ONE shared decision (`world_machine::plan_recovery`), never a silent discard. Covers StudioWorld and
//! Presentation: unverifiable records enter RecoveryRequired (record kept, nothing unrelated written), verifiable facets
//! are restored on their own, only RetryRecovery / DiscardRecovery leave the state, Open is refused meanwhile.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use cac_core::presentation::mock::MockAdapter;
use cac_core::presentation::{Command, Phase as PPhase, Presentation, PresentationAdapter, PresentationConfig, PresentationEvent, PresentationRecovery, Support};
use cac_core::world_machine::{LOADING_LEASE_MS, POSE_NEAR, RECORD_VERSION, REASSERT_MS};
use cac_core::{
    plan_recovery, values_match, Availability, CameraMode, Environment, Facet, FacetAction, FacetValue, FileRecordStore, GateInfo, MachineRecord, MemoryRecordStore, Observed, PlanOutcome,
    Pose, RecordStore, RecoverOutcome, RecoveryModel, RecoveryRequired, StudioConfig, StudioEvent, StudioWorld, WorldInput, WorldInterrupt, WorldPhase, WorldSnapshot, WorldSubject, World,
    WorldError,
};

// ------------------------------------------------------------------------------------------------ kill switch

#[derive(Default)]
struct Kill {
    budget: Option<usize>,
    used: usize,
}
impl Kill {
    fn effect(&mut self) -> bool {
        if let Some(b) = self.budget {
            if self.used >= b {
                return false;
            }
        }
        self.used += 1;
        true
    }
}
type K = Rc<RefCell<Kill>>;
fn kill(budget: Option<usize>) -> K {
    Rc::new(RefCell::new(Kill { budget, used: 0 }))
}

// ------------------------------------------------------------------------------------------------ studio harness

fn pose(x: f32) -> Pose {
    Pose { pos: [x, 200.0, 30.0], heading: 1.0 }
}
fn studio_pose() -> Pose {
    Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }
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
        studio_pose: Some(studio_pose()),
        camera: Some(CameraMode::Studio { pos: [1.0, 2.0, 3.0], target: [4.0, 5.0, 6.0], fov_deg: 40.0 }),
        availability: |_| Availability::Available,
    }
}
const MOVE: Environment = Environment::CharacterStudio;
const HERE: Environment = Environment::CurrentLocation;
const SUBJ: WorldSubject = WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 };
const MAXAGE: u64 = 60_000;
const ALL: [Facet; 6] = [Facet::Pose, Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input, Facet::Camera];

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    subject: Result<WorldSubject, WorldError>,
    not_ready: bool,
    writes: Vec<FacetValue>,
    kill: K,
}
impl W {
    fn new() -> W {
        W::with(originals(), kill(None))
    }
    fn with(vals: BTreeMap<Facet, FacetValue>, kill: K) -> W {
        W { vals, subject: Ok(SUBJ), not_ready: false, writes: vec![], kill }
    }
    fn wf(&self) -> Vec<Facet> {
        self.writes.iter().map(|v| v.facet()).collect()
    }
    fn is_original(&self, which: &[Facet]) -> Result<(), String> {
        let o = originals();
        for f in which {
            if !values_match(&self.vals[f], &o[f]) {
                return Err(format!("{:?}: {:?} != original {:?}", f, self.vals[f], o[f]));
            }
        }
        Ok(())
    }
}
impl World for W {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        self.subject.clone()
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        if self.not_ready {
            return Err(WorldError::NotReady);
        }
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        if !self.kill.borrow_mut().effect() {
            return Ok(()); // the process is dead: this write never happened
        }
        self.writes.push(v);
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(calm())
    }
}

struct KStore<S: RecordStore> {
    inner: S,
    kill: K,
}
impl<S: RecordStore> RecordStore for KStore<S> {
    fn save(&mut self, r: &MachineRecord) -> Result<(), String> {
        if self.kill.borrow_mut().effect() {
            self.inner.save(r)
        } else {
            Ok(())
        }
    }
    fn load(&mut self) -> Result<Option<MachineRecord>, String> {
        self.inner.load()
    }
    fn has_record(&mut self) -> Result<bool, String> {
        self.inner.has_record()
    }
    fn clear(&mut self) -> Result<(), String> {
        if self.kill.borrow_mut().effect() {
            self.inner.clear()
        } else {
            Ok(())
        }
    }
}

fn tmpdir(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("vw-recovery-{}-{}-{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A staged studio whose process then died: the world and the memory record remain, the machine is new.
struct Rig {
    m: StudioWorld,
    w: W,
    s: MemoryRecordStore,
    t: u64,
}
impl Rig {
    fn recover(&mut self) -> RecoverOutcome {
        self.t += 1000;
        let t = self.t;
        self.m.recover(&mut self.w, &mut self.s, t, MAXAGE).outcome
    }
    fn input(&mut self, i: WorldInput) -> Vec<StudioEvent> {
        self.t += 1000;
        let t = self.t;
        self.m.input(i, &mut self.w, &mut self.s, t)
    }
    fn required(&mut self) -> RecoveryRequired {
        match self.recover() {
            RecoverOutcome::RecoveryRequired(i) => i,
            o => panic!("expected RecoveryRequired, got {o:?}"),
        }
    }
}
fn crashed(env: Environment) -> Rig {
    let mut w = W::new();
    let mut s = MemoryRecordStore::default();
    let mut m = StudioWorld::new(cfg());
    let mut t = 10_000;
    m.input(WorldInput::Open(env), &mut w, &mut s, t);
    for _ in 0..14 {
        t += 100;
        m.input(WorldInput::Tick, &mut w, &mut s, t);
    }
    assert_eq!(m.phase(), WorldPhase::Active);
    Rig { m: StudioWorld::new(cfg()), w, s, t }
}
fn facet<'a>(i: &'a RecoveryRequired, f: Facet) -> &'a cac_core::FacetRecovery {
    i.facets.iter().find(|x| x.facet == f).unwrap_or_else(|| panic!("{f:?} not reported: {:?}", i.facets))
}
fn refused(ev: &[StudioEvent]) -> Option<String> {
    ev.iter().find_map(|e| if let StudioEvent::Refused(m) = e { Some(m.clone()) } else { None })
}

// ------------------------------------------------------------------------------------------------ StudioWorld

#[test]
fn far_from_both_poses_restores_the_clock_leaves_the_drift_keeps_the_record() {
    let mut r = crashed(MOVE);
    // the player was moved far from BOTH poses; the game changed entities to a value that is neither original nor studio
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let drifted = FacetValue::Entities { frozen: true, population_stopped: false };
    r.w.vals.insert(Facet::Entities, drifted);
    let n = r.w.writes.len();
    let info = r.required();
    assert_eq!(info.unresolved, vec![Facet::Pose, Facet::Entities], "exactly the unresolved facets");
    assert_eq!(info.message, "Some world settings could not be restored: pose, entities.");
    assert!(!info.record_unreadable && info.doubt.is_none());
    // verifiable facets (still at the studio value) were put back, in restore order; pose and entities were not written
    assert_eq!(r.w.wf()[n..], [Facet::Camera, Facet::Input, Facet::Clock, Facet::Weather]);
    assert!(r.w.is_original(&[Facet::Camera, Facet::Input, Facet::Clock, Facet::Weather]).is_ok());
    assert_eq!(r.w.vals[&Facet::Pose], FacetValue::Pose(pose(-1000.0)), "nobody is teleported");
    assert_eq!(r.w.vals[&Facet::Entities], drifted, "a drifted facet is left alone");
    // ORIGINAL / STUDIO / ACTUAL per facet
    let e = facet(&info, Facet::Entities);
    assert_eq!(e.original, Some(FacetValue::Entities { frozen: false, population_stopped: false }));
    assert_eq!(e.studio, Some(FacetValue::Entities { frozen: true, population_stopped: true }));
    assert_eq!(e.actual, Some(drifted));
    assert!(!e.resolved && e.action == FacetAction::Unresolved);
    let c = facet(&info, Facet::Clock);
    assert!(c.resolved && c.action == FacetAction::RestoreToOriginal);
    assert_eq!(c.studio, Some(FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 }));
    assert!(values_match(&c.actual.unwrap(), &c.original.unwrap()), "actual is the read-back");
    let p = facet(&info, Facet::Pose);
    assert_eq!((p.original, p.studio), (Some(FacetValue::Pose(pose(100.0))), Some(FacetValue::Pose(studio_pose()))));
    assert!(!p.resolved);
    // state
    assert!(r.s.rec.is_some(), "record kept");
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    assert_eq!(r.m.status().text, info.message);
    assert!(!r.m.save_allowed());
    assert_eq!(r.m.recovery(), Some(&info));
}

#[test]
fn open_is_refused_while_recovery_required_and_only_explicit_inputs_leave_it() {
    let mut r = crashed(MOVE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let info = r.required();
    let n = r.w.writes.len();
    let saves = r.s.saves;
    let ev = r.input(WorldInput::Open(MOVE));
    assert_eq!(refused(&ev).as_deref(), Some(info.message.as_str()), "Open refused with the RecoveryRequired message");
    assert_eq!(r.s.saves, saves, "no new record was written over the kept one");
    // ticks, every interrupt, resume and close change nothing
    for _ in 0..40 {
        r.input(WorldInput::Tick);
    }
    for i in [
        WorldInterrupt::LoadingScreen,
        WorldInterrupt::ModelChanged,
        WorldInterrupt::SaveStarting,
        WorldInterrupt::MissionStarted,
        WorldInterrupt::CutsceneStarted,
        WorldInterrupt::Death,
        WorldInterrupt::Fault,
        WorldInterrupt::MenuShutdown,
        WorldInterrupt::GameExit,
    ] {
        r.input(WorldInput::Interrupt(i));
    }
    r.input(WorldInput::Resume);
    r.input(WorldInput::Close);
    r.t += LOADING_LEASE_MS * 2;
    r.input(WorldInput::Tick);
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired, "never automatic");
    assert_eq!(r.w.writes.len(), n, "no write");
    assert!(r.s.rec.is_some());
    // recover() itself is not the way out of the state
    assert_eq!(r.recover(), RecoverOutcome::Skipped);
}

#[test]
fn retry_while_still_far_changes_nothing_and_does_not_repeat_the_message() {
    let mut r = crashed(MOVE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let first = r.required();
    let n = r.w.writes.len();
    let ev = r.input(WorldInput::RetryRecovery);
    assert!(ev.is_empty(), "same state, same message: {ev:?}");
    assert_eq!(r.w.writes.len(), n);
    let now = r.m.recovery().unwrap();
    assert_eq!((&now.message, &now.unresolved), (&first.message, &first.unresolved));
    assert!(now.facets.iter().all(|f| f.resolved || f.facet == Facet::Pose), "already-restored facets now read as original");
    assert!(r.s.rec.is_some());
}

#[test]
fn retry_after_the_player_returns_near_the_studio_pose_resolves_and_clears() {
    let mut r = crashed(MOVE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    r.required();
    // the player is back at the studio pose, the other tool let go of entities
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [500.0 + POSE_NEAR - 0.01, 500.0, 50.0], heading: 0.0 }));
    r.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
    let n = r.w.writes.len();
    let ev = r.input(WorldInput::RetryRecovery);
    assert!(ev.contains(&StudioEvent::Restored), "{ev:?}");
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_none(), "record cleared only now");
    assert!(r.m.recovery().is_none() && r.m.save_allowed());
    assert_eq!(r.w.wf()[n..], [Facet::Pose], "the pose is undone because the player is near the studio pose");
    assert!(r.w.is_original(&ALL).is_ok());
    // a second retry is inert
    let n = r.w.writes.len();
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.w.writes.len(), n);
}

#[test]
fn retry_when_the_player_is_near_the_original_pose_resolves_without_a_pose_write() {
    let mut r = crashed(MOVE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    r.required();
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(102.0))); // near the ORIGINAL pose (x 100), not the studio pose
    let n = r.w.writes.len();
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_none());
    assert_eq!(r.w.writes.len(), n, "near the original pose: nothing to write");
    assert_eq!(r.w.vals[&Facet::Pose], FacetValue::Pose(pose(102.0)));
}

#[test]
fn retry_when_the_record_is_gone_closes_quietly() {
    let mut r = crashed(MOVE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    r.required();
    r.s.rec = None;
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
}

#[test]
fn discard_is_the_only_way_to_forget_an_unverifiable_record_and_it_is_logged() {
    let mut r = crashed(MOVE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let info = r.required();
    // a failing store keeps the record and the state
    r.s.fail_clear = 1;
    let ev = r.input(WorldInput::DiscardRecovery);
    assert!(refused(&ev).is_some());
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    assert!(r.s.rec.is_some());
    assert!(r.m.recovery_log().is_empty());
    let n = r.w.writes.len();
    let ev = r.input(WorldInput::DiscardRecovery);
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryDiscarded(m) if m.contains("discarded") && m.contains(&info.message))), "{ev:?}");
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_none());
    assert_eq!(r.w.writes.len(), n, "discarding writes nothing to the world");
    assert_eq!(r.m.recovery_log().len(), 1);
    assert!(r.m.recovery_log()[0].contains("discarded"));
    // Open works again
    let ev = r.input(WorldInput::Open(HERE));
    assert!(refused(&ev).is_none(), "{ev:?}");
}

#[test]
fn discard_outside_recovery_required_never_removes_a_record() {
    let mut r = crashed(MOVE);
    r.input(WorldInput::DiscardRecovery);
    assert!(r.s.rec.is_some(), "Closed machine: Discard is ignored");
    // Deferred recovery (game not ready) is not RecoveryRequired either: record kept, machine Closed
    r.w.not_ready = true;
    assert!(matches!(r.recover(), RecoverOutcome::Deferred(_)));
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    r.input(WorldInput::DiscardRecovery);
    r.input(WorldInput::RetryRecovery);
    assert!(r.s.rec.is_some());
    r.w.not_ready = false;
    assert!(matches!(r.recover(), RecoverOutcome::Restored(_)));
    assert!(r.w.is_original(&ALL).is_ok());
}

#[test]
fn record_level_doubt_keeps_the_record_writes_nothing_and_lists_every_staged_facet() {
    type Tweak = Box<dyn Fn(&mut Rig) -> u64>;
    let cases: Vec<(&str, &str, Tweak)> = vec![
        ("wrong version", "version", Box::new(|r| {
            let mut rec = r.s.rec.clone().unwrap();
            rec.version = RECORD_VERSION + 1;
            r.s.rec = Some(rec);
            r.t + 1000
        })),
        ("stale", "too old", Box::new(|r| r.t + 10 * MAXAGE)),
        ("future-dated", "future", Box::new(|_| 5)),
        ("other character", "another character", Box::new(|r| {
            r.w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 10 });
            r.t + 1000
        })),
    ];
    for (name, word, tweak) in cases {
        let mut r = crashed(MOVE);
        let now = tweak(&mut r);
        let before = r.w.vals.clone();
        let n0 = r.w.writes.len();
        let out = r.m.recover(&mut r.w, &mut r.s, now, MAXAGE).outcome;
        let RecoverOutcome::RecoveryRequired(info) = out else { panic!("{name}: {out:?}") };
        assert!(info.doubt.as_deref().unwrap().contains(word), "{name}: {:?}", info.doubt);
        assert_eq!(info.unresolved, ALL.to_vec(), "{name}: every staged facet is reported, none is trusted");
        assert!(info.message.starts_with("Some world settings could not be restored: pose, clock, weather, entities, input, camera."), "{name}: {}", info.message);
        assert_eq!(r.w.writes.len(), n0, "{name}: wrote");
        assert_eq!(r.w.vals, before, "{name}");
        assert!(r.s.rec.is_some(), "{name}: record dropped");
        assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired, "{name}");
        let ev = r.input(WorldInput::Open(MOVE));
        assert_eq!(refused(&ev).as_deref(), Some(info.message.as_str()), "{name}");
    }
}

#[test]
fn doubt_that_goes_away_lets_retry_restore() {
    // other character, then the right character comes back
    let mut r = crashed(MOVE);
    r.w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 10 });
    r.required();
    r.w.subject = Ok(SUBJ);
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_none() && r.w.is_original(&ALL).is_ok());
    // clock went backwards (future-dated), then catches up
    let mut r = crashed(MOVE);
    let written = r.s.rec.as_ref().unwrap().written_at_ms;
    assert!(matches!(r.m.recover(&mut r.w, &mut r.s, written - 1, MAXAGE).outcome, RecoverOutcome::RecoveryRequired(_)));
    r.t = written + 1;
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_none() && r.w.is_original(&ALL).is_ok());
    // unknown version: Retry keeps it, only Discard forgets it
    let mut r = crashed(MOVE);
    let mut rec = r.s.rec.clone().unwrap();
    rec.version = 99;
    r.s.rec = Some(rec);
    r.required();
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    assert!(r.s.rec.is_some());
    r.input(WorldInput::DiscardRecovery);
    assert!(r.s.rec.is_none());
}

#[test]
fn a_world_that_is_already_original_under_a_doubted_record_still_keeps_the_record() {
    let mut r = crashed(MOVE);
    r.w.vals = originals();
    let n0 = r.w.writes.len();
    let out = r.m.recover(&mut r.w, &mut r.s, r.t + 10 * MAXAGE, MAXAGE).outcome;
    let RecoverOutcome::RecoveryRequired(info) = out else { panic!("{out:?}") };
    assert!(info.unresolved.is_empty());
    assert!(info.message.contains("could not be verified") && info.message.contains("too old"), "{}", info.message);
    assert!(r.s.rec.is_some());
    assert_eq!(r.w.writes.len(), n0, "nothing written");
}

#[test]
fn nan_or_unreadable_position_is_unresolved_never_written() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut r = crashed(MOVE);
        r.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [bad, 500.0, 50.0], heading: 0.0 }));
        let n = r.w.writes.len();
        let info = r.required();
        assert_eq!(info.unresolved, vec![Facet::Pose], "{bad}");
        assert!(!r.w.wf()[n..].contains(&Facet::Pose), "{bad}: wrote the pose");
        assert!(r.w.is_original(&[Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input, Facet::Camera]).is_ok(), "{bad}: independent facets restored");
        assert!(r.s.rec.is_some());
        // the position becomes readable and is at the studio pose: retry finishes
        r.w.vals.insert(Facet::Pose, FacetValue::Pose(studio_pose()));
        r.input(WorldInput::RetryRecovery);
        assert_eq!(r.m.phase(), WorldPhase::Closed, "{bad}");
        assert!(r.s.rec.is_none() && r.w.is_original(&ALL).is_ok(), "{bad}");
    }
}

#[test]
fn pose_threshold_stays_four_units() {
    assert_eq!(POSE_NEAR, 4.0);
    for (dx, near) in [(3.99f32, true), (4.0, true), (4.01, false)] {
        let mut r = crashed(MOVE);
        r.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [500.0 + dx, 500.0, 50.0], heading: 0.0 }));
        let out = r.recover();
        assert_eq!(matches!(out, RecoverOutcome::Restored(_)), near, "dx {dx}: {out:?}");
        assert_eq!(r.s.rec.is_none(), near, "dx {dx}");
    }
}

#[test]
fn in_place_studio_far_player_keeps_the_record_other_facets_restored() {
    let mut r = crashed(HERE);
    r.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let info = r.required();
    assert_eq!(info.unresolved, vec![Facet::Pose]);
    assert!(r.w.is_original(&[Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input, Facet::Camera]).is_ok());
    assert!(!r.w.wf().contains(&Facet::Pose));
    assert!(r.s.rec.is_some());
}

#[test]
fn unreadable_record_enters_recovery_required_with_its_own_message() {
    let mut r = crashed(MOVE);
    r.s.fail_load = 2;
    let w0 = r.w.writes.len();
    let out = r.recover();
    assert!(matches!(out, RecoverOutcome::StoreError(_)), "{out:?}");
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    let info = r.m.recovery().unwrap().clone();
    assert!(info.record_unreadable && info.facets.is_empty() && info.unresolved.is_empty());
    assert!(info.message.contains("could not be read"), "{}", info.message);
    assert!(r.s.rec.is_some() && r.w.writes.len() == w0, "nothing written by recovery");
    let ev = r.input(WorldInput::Open(MOVE));
    assert_eq!(refused(&ev).as_deref(), Some(info.message.as_str()));
    // still unreadable on the first retry, readable on the second
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::RecoveryRequired);
    r.input(WorldInput::RetryRecovery);
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_none() && r.w.is_original(&ALL).is_ok());
    assert!(r.w.writes.len() > w0);
}

#[test]
fn corrupt_file_record_stays_on_disk_until_the_user_discards_it() {
    let dir = tmpdir("corrupt");
    let path = dir.join("rec");
    fs::write(&path, b"garbage that is not a record").unwrap();
    let mut w = W::new();
    let mut s = FileRecordStore::new(path.clone(), 2);
    let mut m = StudioWorld::new(cfg());
    let out = m.recover(&mut w, &mut s, 20_000, MAXAGE).outcome;
    assert!(matches!(out, RecoverOutcome::StoreError(_)), "{out:?}");
    assert_eq!(m.phase(), WorldPhase::RecoveryRequired);
    assert!(path.exists() && w.writes.is_empty());
    m.input(WorldInput::RetryRecovery, &mut w, &mut s, 20_100);
    assert_eq!(m.phase(), WorldPhase::RecoveryRequired);
    assert!(path.exists());
    m.input(WorldInput::DiscardRecovery, &mut w, &mut s, 20_200);
    assert_eq!(m.phase(), WorldPhase::Closed);
    assert!(!path.exists());
    assert!(m.recovery_log()[0].contains("discarded"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn deferred_keeps_the_record_and_is_not_recovery_required() {
    let mut r = crashed(MOVE);
    let w0 = r.w.writes.len();
    r.w.not_ready = true;
    assert!(matches!(r.recover(), RecoverOutcome::Deferred(_)));
    assert_eq!(r.m.phase(), WorldPhase::Closed);
    assert!(r.s.rec.is_some() && r.w.writes.len() == w0);
}

#[test]
fn recovery_in_place_of_a_partly_staged_world_restores_only_what_differs() {
    // crash after 3 writes of 6: the rest still equals the original
    let mut w = W::new();
    let mut s = MemoryRecordStore::default();
    let mut m = StudioWorld::new(cfg());
    m.input(WorldInput::Open(MOVE), &mut w, &mut s, 10_000);
    for i in 0..3 {
        m.input(WorldInput::Tick, &mut w, &mut s, 10_100 + i);
    }
    let n = w.writes.len();
    let mut m2 = StudioWorld::new(cfg());
    let out = m2.recover(&mut w, &mut s, 11_000, MAXAGE).outcome;
    assert!(matches!(out, RecoverOutcome::Restored(_)), "{out:?}");
    assert_eq!(w.wf()[n..], [Facet::Pose, Facet::Clock, Facet::Weather]);
    assert!(w.is_original(&ALL).is_ok());
}

// ------------------------------------------------------------------------------------------------ crash at every step: StudioWorld

fn crashed_studio_run(env: Environment, budget: Option<usize>, dir: &Path) -> (BTreeMap<Facet, FacetValue>, usize) {
    let k = kill(budget);
    let mut s = KStore { inner: FileRecordStore::new(dir.join("rec"), 1), kill: k.clone() };
    let mut w = W::with(originals(), k.clone());
    let mut m = StudioWorld::new(cfg());
    let mut t = 10_000u64;
    let mut go = |i: WorldInput, w: &mut W, s: &mut KStore<FileRecordStore>, m: &mut StudioWorld| {
        t += 100;
        m.input(i, w, s, t);
    };
    go(WorldInput::Open(env), &mut w, &mut s, &mut m);
    for _ in 0..12 {
        go(WorldInput::Tick, &mut w, &mut s, &mut m);
    }
    go(WorldInput::Close, &mut w, &mut s, &mut m);
    for _ in 0..12 {
        go(WorldInput::Tick, &mut w, &mut s, &mut m);
    }
    let used = k.borrow().used;
    (w.vals.clone(), used)
}

#[derive(Clone, Copy)]
enum After {
    Nothing,
    PlayerFar,
    EntitiesDrift,
}

fn studio_sweep(env: Environment, after: After) {
    let probe = tmpdir("probe");
    let (_, total) = crashed_studio_run(env, None, &probe);
    assert!(total >= 8);
    let mut bad = vec![];
    for k in 0..=total {
        let dir = tmpdir("k");
        let (mut vals, _) = crashed_studio_run(env, Some(k), &dir);
        match after {
            After::Nothing => {}
            After::PlayerFar => {
                vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
            }
            After::EntitiesDrift => {
                vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
            }
        }
        let tweaked: Option<Facet> = match after {
            After::Nothing => None,
            After::PlayerFar => Some(Facet::Pose),
            After::EntitiesDrift => Some(Facet::Entities),
        };
        let before = vals.clone();
        let mut w = W::with(vals, kill(None));
        let mut s = FileRecordStore::new(dir.join("rec"), 2); // the next boot
        let mut m = StudioWorld::new(cfg());
        let out = m.recover(&mut w, &mut s, 100_000, 3_600_000).outcome;
        let exists = dir.join("rec").exists();
        let mut why: Vec<String> = vec![];
        if let Some(f) = tweaked {
            if w.wf().contains(&f) && f == Facet::Pose {
                why.push("pose written".into());
            }
            if f == Facet::Entities && w.vals[&f] != before[&f] {
                why.push("drifted entities were overwritten".into());
            }
        }
        match &out {
            RecoverOutcome::NoRecord => {
                if exists {
                    why.push("NoRecord but a file exists".into());
                }
            }
            RecoverOutcome::Restored(_) => {
                if exists {
                    why.push("Restored but the record is still there".into());
                }
                if let Err(e) = w.is_original(&ALL) {
                    why.push(format!("Restored but world not original: {e}"));
                }
            }
            RecoverOutcome::RecoveryRequired(info) => {
                if !exists {
                    why.push("RecoveryRequired but the record is gone".into());
                }
                if m.phase() != WorldPhase::RecoveryRequired {
                    why.push("phase".into());
                }
                for f in &info.unresolved {
                    if Some(*f) != tweaked {
                        why.push(format!("{f:?} unresolved but not tweaked"));
                    }
                    if w.vals[f] != before[f] {
                        why.push(format!("unresolved {f:?} was written"));
                    }
                }
                let rest: Vec<Facet> = ALL.iter().copied().filter(|f| !info.unresolved.contains(f)).collect();
                if let Err(e) = w.is_original(&rest) {
                    why.push(format!("verifiable facet not restored: {e}"));
                }
                // the tweak goes away: Retry must finish the job
                match after {
                    After::PlayerFar => {
                        w.vals.insert(Facet::Pose, originals()[&Facet::Pose]);
                    }
                    After::EntitiesDrift => {
                        w.vals.insert(Facet::Entities, originals()[&Facet::Entities]);
                    }
                    After::Nothing => {}
                }
                m.input(WorldInput::RetryRecovery, &mut w, &mut s, 100_100);
                if m.phase() != WorldPhase::Closed || dir.join("rec").exists() {
                    why.push(format!("retry did not finish: {:?}", m.phase()));
                }
                if let Err(e) = w.is_original(&ALL) {
                    why.push(format!("after retry: {e}"));
                }
            }
            o => why.push(format!("outcome {o:?}")),
        }
        if matches!(after, After::Nothing) && !matches!(out, RecoverOutcome::NoRecord | RecoverOutcome::Restored(_)) {
            why.push(format!("untouched world must recover fully: {out:?}"));
        }
        if !why.is_empty() {
            bad.push(format!("kill after effect {k}/{total}: {}", why.join("; ")));
        }
        let _ = fs::remove_dir_all(dir);
    }
    let _ = fs::remove_dir_all(probe);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn studio_crash_at_every_step_recovers_in_place_and_moving() {
    studio_sweep(HERE, After::Nothing);
    studio_sweep(MOVE, After::Nothing);
}

#[test]
fn studio_crash_at_every_step_with_the_player_moved_far_keeps_or_resolves() {
    studio_sweep(MOVE, After::PlayerFar);
    studio_sweep(HERE, After::PlayerFar);
}

#[test]
fn studio_crash_at_every_step_with_a_drifted_facet_keeps_or_resolves() {
    studio_sweep(MOVE, After::EntitiesDrift);
    studio_sweep(HERE, After::EntitiesDrift);
}

// ------------------------------------------------------------------------------------------------ file store across boot ids

fn staged_on_disk(dir: &Path, boot: u64, env: Environment) -> W {
    let mut w = W::new();
    let mut s = FileRecordStore::new(dir.join("rec"), boot);
    let mut m = StudioWorld::new(cfg());
    let mut t = 10_000;
    m.input(WorldInput::Open(env), &mut w, &mut s, t);
    for _ in 0..14 {
        t += 100;
        m.input(WorldInput::Tick, &mut w, &mut s, t);
    }
    assert_eq!(m.phase(), WorldPhase::Active);
    w
}

#[test]
fn file_store_boot_ids_far_player_record_survives_a_second_restart() {
    let dir = tmpdir("boots");
    let mut w = staged_on_disk(&dir, 1, MOVE);
    // same boot: a live session, never recovery
    let mut live = FileRecordStore::new(dir.join("rec"), 1);
    assert_eq!(StudioWorld::new(cfg()).recover(&mut w, &mut live, 20_000, MAXAGE).outcome, RecoverOutcome::NoRecord);
    assert!(dir.join("rec").exists());
    // boot 2: the player is far from both poses
    w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let mut s2 = FileRecordStore::new(dir.join("rec"), 2);
    let mut m2 = StudioWorld::new(cfg());
    let out = m2.recover(&mut w, &mut s2, 20_000, MAXAGE).outcome;
    let RecoverOutcome::RecoveryRequired(info) = out else { panic!("{out:?}") };
    assert_eq!(info.unresolved, vec![Facet::Pose]);
    assert!(dir.join("rec").exists(), "record kept on disk");
    // the process dies again while RecoveryRequired: boot 3 still finds the (boot 1) record, and the pose is still far
    let mut s3 = FileRecordStore::new(dir.join("rec"), 3);
    let mut m3 = StudioWorld::new(cfg());
    let out = m3.recover(&mut w, &mut s3, 30_000, MAXAGE).outcome;
    assert!(matches!(out, RecoverOutcome::RecoveryRequired(_)), "{out:?}");
    assert!(dir.join("rec").exists());
    // the player comes back to the studio pose: retry on boot 3 resolves and removes the file
    w.vals.insert(Facet::Pose, FacetValue::Pose(studio_pose()));
    m3.input(WorldInput::RetryRecovery, &mut w, &mut s3, 30_100);
    assert_eq!(m3.phase(), WorldPhase::Closed);
    assert!(!dir.join("rec").exists());
    assert!(w.is_original(&ALL).is_ok());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn file_store_stale_record_is_kept_on_disk_until_discard() {
    let dir = tmpdir("stale");
    let mut w = staged_on_disk(&dir, 1, HERE);
    let mut s2 = FileRecordStore::new(dir.join("rec"), 2);
    let mut m = StudioWorld::new(cfg());
    let out = m.recover(&mut w, &mut s2, 10_000 + 100 * MAXAGE, MAXAGE).outcome;
    assert!(matches!(out, RecoverOutcome::RecoveryRequired(_)), "{out:?}");
    assert!(dir.join("rec").exists());
    let n = w.writes.len();
    m.input(WorldInput::DiscardRecovery, &mut w, &mut s2, 10_000 + 100 * MAXAGE);
    assert!(!dir.join("rec").exists());
    assert_eq!(w.writes.len(), n);
    let _ = fs::remove_dir_all(dir);
}

// ------------------------------------------------------------------------------------------------ the shared decision itself

fn model_for_test() -> RecoveryModel<'static> {
    RecoveryModel {
        studio: vec![FacetValue::Input { blocked: true }],
        is_staged: Box::new(|f, v| matches!((f, v), (Facet::Input, FacetValue::Input { blocked: true }))),
        is_original: Box::new(|a, b| values_match(a, b)),
        restore_value: Box::new(|o, _| *o),
        order: &[Facet::Input],
    }
}
fn input_record(subject: WorldSubject, written: u64) -> MachineRecord {
    MachineRecord {
        version: RECORD_VERSION,
        subject,
        originals: vec![FacetValue::Input { blocked: false }],
        ledger: vec![Facet::Input],
        environment: HERE,
        written_at_ms: written,
        studio_pose: None,
    }
}
fn snap(subject: Option<WorldSubject>, input: Observed) -> WorldSnapshot {
    WorldSnapshot { subject, facets: [(Facet::Input, input)].into_iter().collect() }
}

#[test]
fn plan_recovery_is_a_pure_decision_with_four_outcomes() {
    let m = model_for_test();
    let rec = input_record(SUBJ, 1000);
    let staged = Observed::Value(FacetValue::Input { blocked: true });
    assert_eq!(plan_recovery(None, &snap(Some(SUBJ), staged.clone()), 2000, MAXAGE, &m).outcome, PlanOutcome::NoRecord);
    assert_eq!(plan_recovery(Some(&rec), &snap(None, staged.clone()), 2000, MAXAGE, &m).outcome, PlanOutcome::Deferred);
    assert_eq!(plan_recovery(Some(&rec), &snap(Some(SUBJ), Observed::NotReady), 2000, MAXAGE, &m).outcome, PlanOutcome::Deferred);
    let p = plan_recovery(Some(&rec), &snap(Some(SUBJ), staged.clone()), 2000, MAXAGE, &m);
    assert_eq!(p.outcome, PlanOutcome::Restored);
    assert_eq!(p.facets[0].action, FacetAction::RestoreToOriginal);
    let p = plan_recovery(Some(&rec), &snap(Some(SUBJ), Observed::Value(FacetValue::Input { blocked: false })), 2000, MAXAGE, &m);
    assert_eq!((p.outcome, p.facets[0].action, p.facets[0].resolved), (PlanOutcome::Restored, FacetAction::AlreadyOriginal, true));
    // a value that matches neither is unresolved
    let mut odd = rec.clone();
    odd.originals = vec![FacetValue::Input { blocked: true }];
    let other = Observed::Value(FacetValue::Input { blocked: false });
    let p = plan_recovery(Some(&odd), &snap(Some(SUBJ), other), 2000, MAXAGE, &m);
    assert_eq!((p.outcome, p.facets[0].action), (PlanOutcome::RecoveryRequired, FacetAction::Unresolved), "matches neither the original (blocked) nor the staged value");
    let p = plan_recovery(Some(&rec), &snap(Some(SUBJ), Observed::Unreadable("x".into())), 2000, MAXAGE, &m);
    assert_eq!(p.outcome, PlanOutcome::RecoveryRequired);
    assert_eq!(p.unresolved(), vec![Facet::Input]);
    // record-level doubt turns every Restore into Unresolved
    for (r, now, s) in [
        (input_record(SUBJ, 1000), 1000 + MAXAGE + 1, SUBJ),
        (input_record(SUBJ, 9000), 1000, SUBJ),
        (input_record(WorldSubject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 9 }, 1000), 2000, SUBJ),
    ] {
        let p = plan_recovery(Some(&r), &snap(Some(s), staged.clone()), now, MAXAGE, &m);
        assert_eq!(p.outcome, PlanOutcome::RecoveryRequired);
        assert_eq!(p.facets[0].action, FacetAction::Unresolved);
    }
    // an empty ledger under a trusted record is nothing to restore
    let mut empty = rec.clone();
    empty.ledger.clear();
    let p = plan_recovery(Some(&empty), &snap(Some(SUBJ), staged), 2000, MAXAGE, &m);
    assert!(p.nothing_to_restore && p.outcome == PlanOutcome::Restored);
}

// ------------------------------------------------------------------------------------------------ Presentation

const DAY: u64 = 86_400_000;
fn pcfg() -> PresentationConfig {
    PresentationConfig::all_on()
}

struct KA {
    a: MockAdapter,
    kill: K,
}
impl World for KA {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        self.a.subject()
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        self.a.read(f)
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        if !self.kill.borrow_mut().effect() {
            return Ok(());
        }
        self.a.write(v)
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        self.a.gate_info()
    }
}
impl PresentationAdapter for KA {
    fn support(&mut self, f: Facet) -> Support {
        self.a.support(f)
    }
    fn clear_weather_id(&mut self) -> Option<u32> {
        self.a.clear_weather_id()
    }
}

struct PRig {
    p: Presentation,
    a: MockAdapter,
    s: MemoryRecordStore,
    t: u64,
    orig: BTreeMap<Facet, FacetValue>,
}
impl PRig {
    fn recover(&mut self) -> PresentationRecovery {
        self.t += 1000;
        let t = self.t;
        self.p.recover(&mut self.a, &mut self.s, t, DAY).outcome
    }
    fn cmd(&mut self, c: Command) -> Vec<PresentationEvent> {
        self.t += 1000;
        let t = self.t;
        self.p.input(c, &mut self.a, &mut self.s, t)
    }
    fn required(&mut self) -> RecoveryRequired {
        match self.recover() {
            PresentationRecovery::RecoveryRequired(i) => i,
            o => panic!("expected RecoveryRequired, got {o:?}"),
        }
    }
}
fn pcrashed() -> PRig {
    let mut a = MockAdapter::verified();
    let orig = a.vals.clone();
    let mut s = MemoryRecordStore::default();
    let mut p = Presentation::new(pcfg());
    let mut t = 1_000_000;
    p.input(Command::Open, &mut a, &mut s, t);
    for _ in 0..12 {
        t += REASSERT_MS + 1;
        p.input(Command::Tick, &mut a, &mut s, t);
    }
    assert_eq!(p.phase(), PPhase::Active);
    assert_ne!(a.vals, orig);
    PRig { p: Presentation::new(pcfg()), a, s, t, orig }
}
fn prefused(ev: &[PresentationEvent]) -> Option<String> {
    ev.iter().find_map(|e| if let PresentationEvent::Refused(m) = e { Some(m.clone()) } else { None })
}

#[test]
fn presentation_drifted_facet_left_alone_others_restored_record_kept() {
    let mut r = pcrashed();
    let drifted = FacetValue::Entities { frozen: true, population_stopped: false };
    r.a.vals.insert(Facet::Entities, drifted);
    let n = r.a.write_count;
    let info = r.required();
    assert_eq!(info.unresolved, vec![Facet::Entities]);
    assert_eq!(info.message, "Some world settings could not be restored: entities.");
    assert_eq!(r.a.vals[&Facet::Entities], drifted);
    for f in [Facet::Clock, Facet::Weather, Facet::Input] {
        assert!(values_match(&r.a.vals[&f], &r.orig[&f]) || f == Facet::Clock, "{f:?}");
    }
    assert_eq!(r.a.vals[&Facet::Input], r.orig[&Facet::Input]);
    assert_eq!(r.a.vals[&Facet::Weather], r.orig[&Facet::Weather]);
    assert!(matches!(r.a.vals[&Facet::Clock], FacetValue::Clock { frozen: false, .. }));
    assert_eq!(r.a.write_count - n, 3, "input, clock, weather only");
    assert!(r.a.forbidden.is_empty());
    let e = facet(&info, Facet::Entities);
    assert_eq!((e.original, e.studio, e.actual, e.resolved), (Some(r.orig[&Facet::Entities]), Some(FacetValue::Entities { frozen: true, population_stopped: true }), Some(drifted), false));
    assert!(r.s.rec.is_some());
    assert_eq!(r.p.phase(), PPhase::RecoveryRequired);
    assert_eq!(r.p.status_text(), info.message);
    assert!(!r.p.save_allowed());
    // Open is refused with the message; ticks and interrupts do nothing
    let ev = r.cmd(Command::Open);
    assert_eq!(prefused(&ev).as_deref(), Some(info.message.as_str()));
    let n = r.a.write_count;
    for _ in 0..30 {
        r.cmd(Command::Tick);
    }
    for i in [WorldInterrupt::LoadingScreen, WorldInterrupt::ModelChanged, WorldInterrupt::SaveStarting, WorldInterrupt::Fault, WorldInterrupt::GameExit] {
        r.cmd(Command::Interrupt(i));
    }
    r.cmd(Command::Resume);
    r.cmd(Command::Close);
    assert_eq!(r.p.phase(), PPhase::RecoveryRequired);
    assert_eq!(r.a.write_count, n);
    assert!(r.s.rec.is_some());
    // retry while it is still drifted: same state, nothing written
    r.cmd(Command::RetryRecovery);
    assert_eq!(r.a.write_count, n);
    assert_eq!(r.p.phase(), PPhase::RecoveryRequired);
    // the other tool lets go: retry resolves and clears
    r.a.vals.insert(Facet::Entities, r.orig[&Facet::Entities]);
    let ev = r.cmd(Command::RetryRecovery);
    assert!(ev.contains(&PresentationEvent::Restored), "{ev:?}");
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert!(r.s.rec.is_none() && r.p.save_allowed());
}

#[test]
fn presentation_doubted_records_are_kept_and_discard_is_explicit() {
    type Tweak = Box<dyn Fn(&mut PRig) -> u64>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("stale", Box::new(|r| r.t + 2 * DAY)),
        ("future", Box::new(|_| 1)),
        ("other character", Box::new(|r| {
            r.a.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 50 });
            r.t + 100
        })),
        ("wrong version", Box::new(|r| {
            let mut rec = r.s.rec.clone().unwrap();
            rec.version = RECORD_VERSION + 1;
            r.s.rec = Some(rec);
            r.t + 100
        })),
    ];
    for (name, tweak) in cases {
        let mut r = pcrashed();
        let now = tweak(&mut r);
        let before = r.a.vals.clone();
        let n = r.a.write_count;
        let out = r.p.recover(&mut r.a, &mut r.s, now, DAY).outcome;
        let PresentationRecovery::RecoveryRequired(info) = out else { panic!("{name}: {out:?}") };
        assert!(info.doubt.is_some(), "{name}");
        assert_eq!(info.unresolved, vec![Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input], "{name}");
        assert_eq!((r.a.write_count, &r.a.vals), (n, &before), "{name}: nothing written");
        assert!(r.s.rec.is_some(), "{name}");
        let ev = r.cmd(Command::Open);
        assert_eq!(prefused(&ev).as_deref(), Some(info.message.as_str()), "{name}");
        // discard: the explicit decision
        let ev = r.cmd(Command::DiscardRecovery);
        assert!(ev.iter().any(|e| matches!(e, PresentationEvent::RecoveryDiscarded(m) if m.contains("discarded"))), "{name}: {ev:?}");
        assert_eq!(r.p.phase(), PPhase::Closed, "{name}");
        assert!(r.s.rec.is_none(), "{name}");
        assert_eq!(r.a.write_count, n, "{name}: discard writes nothing");
        assert_eq!(r.p.recovery_log().len(), 1, "{name}");
    }
}

#[test]
fn presentation_discard_with_failing_store_keeps_state_and_ignored_when_closed() {
    let mut r = pcrashed();
    r.cmd(Command::DiscardRecovery);
    assert!(r.s.rec.is_some(), "Closed presentation: discard ignored");
    r.a.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 50 });
    r.required();
    r.s.fail_clear = 1;
    let ev = r.cmd(Command::DiscardRecovery);
    assert!(prefused(&ev).is_some());
    assert_eq!(r.p.phase(), PPhase::RecoveryRequired);
    assert!(r.s.rec.is_some() && r.p.recovery_log().is_empty());
    r.cmd(Command::DiscardRecovery);
    assert_eq!(r.p.phase(), PPhase::Closed);
}

#[test]
fn presentation_unreadable_record_is_recovery_required() {
    let mut r = pcrashed();
    r.s.fail_load = 1;
    assert!(matches!(r.recover(), PresentationRecovery::StoreError(_)));
    assert_eq!(r.p.phase(), PPhase::RecoveryRequired);
    let info = r.p.recovery().unwrap().clone();
    assert!(info.record_unreadable && info.message.contains("could not be read"));
    assert!(r.s.rec.is_some());
    let ev = r.cmd(Command::Open);
    assert_eq!(prefused(&ev).as_deref(), Some(info.message.as_str()));
    r.cmd(Command::RetryRecovery);
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert_eq!(r.a.vals, r.orig);
    assert!(r.s.rec.is_none());
}

#[test]
fn presentation_foreign_record_is_untouched_and_not_a_recovery_state() {
    let mut r = pcrashed();
    let mut rec = r.s.rec.clone().unwrap();
    rec.studio_pose = Some(studio_pose());
    rec.environment = MOVE;
    r.s.rec = Some(rec.clone());
    let n = r.a.write_count;
    assert!(matches!(r.recover(), PresentationRecovery::Foreign(_)));
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert_eq!((r.a.write_count, r.s.rec.clone()), (n, Some(rec)));
}

#[test]
fn presentation_deferred_when_the_game_cannot_be_asked() {
    let mut r = pcrashed();
    r.a.not_ready = true;
    assert!(matches!(r.recover(), PresentationRecovery::Deferred(_)));
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert!(r.s.rec.is_some());
    r.a.not_ready = false;
    assert!(matches!(r.recover(), PresentationRecovery::Restored(_)));
    assert_eq!(r.a.vals.len(), r.orig.len());
}

#[test]
fn presentation_write_the_game_refuses_is_unresolved_then_retry_finishes() {
    let mut r = pcrashed();
    r.a.fail_writes.insert(Facet::Entities);
    let info = r.required();
    assert_eq!(info.unresolved, vec![Facet::Entities]);
    assert!(facet(&info, Facet::Entities).note.contains("refused"));
    r.a.fail_writes.clear();
    r.cmd(Command::RetryRecovery);
    assert_eq!(r.p.phase(), PPhase::Closed);
    assert_eq!(r.a.vals, r.orig);
}

// ------------------------------------------------------------------------------------------------ crash at every step: Presentation

fn crashed_pres_run(budget: Option<usize>, dir: &Path) -> (BTreeMap<Facet, FacetValue>, usize) {
    let k = kill(budget);
    let mut s = KStore { inner: FileRecordStore::new(dir.join("rec"), 1), kill: k.clone() };
    let mut a = KA { a: MockAdapter::verified(), kill: k.clone() };
    let mut p = Presentation::new(pcfg());
    let mut t = 1_700_000_000_000u64;
    let mut go = |c: Command, a: &mut KA, s: &mut KStore<FileRecordStore>, p: &mut Presentation| {
        t += REASSERT_MS + 1;
        p.input(c, a, s, t);
    };
    go(Command::Open, &mut a, &mut s, &mut p);
    for _ in 0..12 {
        go(Command::Tick, &mut a, &mut s, &mut p);
    }
    go(Command::Close, &mut a, &mut s, &mut p);
    for _ in 0..12 {
        go(Command::Tick, &mut a, &mut s, &mut p);
    }
    let used = k.borrow().used;
    (a.a.vals.clone(), used)
}

fn presentation_sweep(drift: bool) {
    let probe = tmpdir("pprobe");
    let (_, total) = crashed_pres_run(None, &probe);
    assert!(total >= 6);
    let orig = MockAdapter::verified().vals.clone();
    let mut bad = vec![];
    for k in 0..=total {
        let dir = tmpdir("pk");
        let (mut vals, _) = crashed_pres_run(Some(k), &dir);
        if drift {
            vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
        }
        let before = vals.clone();
        let mut a = MockAdapter::verified();
        a.vals = vals;
        let mut s = FileRecordStore::new(dir.join("rec"), 2);
        let mut p = Presentation::new(pcfg());
        let out = p.recover(&mut a, &mut s, 1_700_000_000_000 + 600_000, DAY).outcome;
        let exists = dir.join("rec").exists();
        let mut why: Vec<String> = vec![];
        if !a.forbidden.is_empty() {
            why.push("forbidden write".into());
        }
        let same_but_clock = |x: &BTreeMap<Facet, FacetValue>, y: &BTreeMap<Facet, FacetValue>, skip: Option<Facet>| {
            x.iter().all(|(f, v)| Some(*f) == skip || matches!((v, &y[f]), (FacetValue::Clock { frozen: a1, .. }, FacetValue::Clock { frozen: a2, .. }) if a1 == a2) || *v == y[f])
        };
        match &out {
            PresentationRecovery::NoRecord => {
                if exists {
                    why.push("NoRecord but a file exists".into());
                }
            }
            PresentationRecovery::Restored(_) => {
                if exists {
                    why.push("record left".into());
                }
                if drift || !same_but_clock(&a.vals, &orig, None) {
                    why.push(format!("Restored but world not original: {:?}", a.vals));
                }
            }
            PresentationRecovery::RecoveryRequired(info) => {
                if !drift {
                    why.push(format!("untouched world must recover: {out:?}"));
                }
                if !exists || p.phase() != PPhase::RecoveryRequired {
                    why.push("record or state lost".into());
                }
                if info.unresolved != vec![Facet::Entities] {
                    why.push(format!("unresolved {:?}", info.unresolved));
                }
                if a.vals[&Facet::Entities] != before[&Facet::Entities] {
                    why.push("drifted facet written".into());
                }
                if !same_but_clock(&a.vals, &orig, Some(Facet::Entities)) {
                    why.push("verifiable facet not restored".into());
                }
                a.vals.insert(Facet::Entities, orig[&Facet::Entities]);
                p.input(Command::RetryRecovery, &mut a, &mut s, 1_700_000_000_000 + 700_000);
                if p.phase() != PPhase::Closed || dir.join("rec").exists() {
                    why.push("retry did not finish".into());
                }
                if !same_but_clock(&a.vals, &orig, None) {
                    why.push("after retry not original".into());
                }
            }
            o => why.push(format!("outcome {o:?}")),
        }
        if !why.is_empty() {
            bad.push(format!("kill after effect {k}/{total}: {}", why.join("; ")));
        }
        let _ = fs::remove_dir_all(dir);
    }
    let _ = fs::remove_dir_all(probe);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn presentation_crash_at_every_step_recovers_through_the_file_store() {
    presentation_sweep(false);
}

#[test]
fn presentation_crash_at_every_step_with_a_drifted_facet_keeps_or_resolves() {
    presentation_sweep(true);
}

#[test]
fn presentation_file_store_boot_ids_and_second_restart() {
    let dir = tmpdir("pboots");
    let mut a = MockAdapter::verified();
    let orig = a.vals.clone();
    let wall = 1_700_000_000_000u64;
    {
        let mut s = FileRecordStore::new(dir.join("rec"), 1);
        let mut p = Presentation::new(pcfg());
        p.input(Command::Open, &mut a, &mut s, wall);
        for i in 0..10 {
            p.input(Command::Tick, &mut a, &mut s, wall + 300 * (i + 1));
        }
        assert_eq!(p.phase(), PPhase::Active);
        // same boot: live session
        assert_eq!(Presentation::new(pcfg()).recover(&mut a, &mut s, wall + 5000, DAY).outcome, PresentationRecovery::NoRecord);
    }
    a.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    let mut s2 = FileRecordStore::new(dir.join("rec"), 2);
    let mut p2 = Presentation::new(pcfg());
    assert!(matches!(p2.recover(&mut a, &mut s2, wall + 60_000, DAY).outcome, PresentationRecovery::RecoveryRequired(_)));
    assert!(dir.join("rec").exists());
    // boot 3 finds it again
    let mut s3 = FileRecordStore::new(dir.join("rec"), 3);
    let mut p3 = Presentation::new(pcfg());
    assert!(matches!(p3.recover(&mut a, &mut s3, wall + 90_000, DAY).outcome, PresentationRecovery::RecoveryRequired(_)));
    a.vals.insert(Facet::Entities, orig[&Facet::Entities]);
    p3.input(Command::RetryRecovery, &mut a, &mut s3, wall + 95_000);
    assert_eq!(p3.phase(), PPhase::Closed);
    assert!(!dir.join("rec").exists());
    let _ = fs::remove_dir_all(dir);
}
