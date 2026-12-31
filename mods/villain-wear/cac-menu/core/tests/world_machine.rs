//! Host tests of the world state machine against a mock world and a mock record store.

use std::collections::{BTreeMap, BTreeSet};

use cac_core::world_machine::*;
use cac_core::world::{Availability, CameraMode, Environment, Facet, FacetValue, GateInfo, Pose, Subject, World, WorldError, NOON};

const MOVE_ENV: Environment = Environment::DogIsland; // moves the player; unlocked by the test config
const HERE: Environment = Environment::CurrentLocation;

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Read(Facet),
    Write(FacetValue),
    Subject,
    Gate,
}

struct MockWorld {
    vals: BTreeMap<Facet, FacetValue>,
    unsupported: BTreeSet<Facet>,
    fail_write: BTreeMap<Facet, u32>,
    not_ready_write: BTreeMap<Facet, u32>,
    fault_write: Option<Facet>,
    fault_next_read: bool,
    subject: Result<Subject, WorldError>,
    gates: GateInfo,
    gate_err: Option<WorldError>,
    log: Vec<Call>,
    /// (value written, value it replaced)
    write_prev: Vec<(FacetValue, FacetValue)>,
}

fn pose(x: f32) -> Pose {
    Pose { pos: [x, 200.0, 30.0], heading: 1.0 }
}
fn studio_pose() -> Pose {
    Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }
}
fn known_gates() -> GateInfo {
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

impl MockWorld {
    fn new() -> MockWorld {
        let mut vals = BTreeMap::new();
        vals.insert(Facet::Pose, FacetValue::Pose(pose(100.0)));
        vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 8, minute: 30, second: 0 });
        vals.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
        vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        vals.insert(Facet::Input, FacetValue::Input { blocked: false });
        vals.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
        MockWorld {
            vals,
            unsupported: BTreeSet::new(),
            fail_write: BTreeMap::new(),
            not_ready_write: BTreeMap::new(),
            fault_write: None,
            fault_next_read: false,
            subject: Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 }),
            gates: known_gates(),
            gate_err: None,
            log: Vec::new(),
            write_prev: Vec::new(),
        }
    }
    fn writes(&self) -> Vec<FacetValue> {
        self.log.iter().filter_map(|c| if let Call::Write(v) = c { Some(*v) } else { None }).collect()
    }
    fn write_facets(&self) -> Vec<Facet> {
        self.writes().iter().map(|v| v.facet()).collect()
    }
    fn snapshot(&self) -> BTreeMap<Facet, FacetValue> {
        self.vals.clone()
    }
}

impl World for MockWorld {
    fn subject(&mut self) -> Result<Subject, WorldError> {
        self.log.push(Call::Subject);
        self.subject.clone()
    }
    fn read(&mut self, facet: Facet) -> Result<FacetValue, WorldError> {
        self.log.push(Call::Read(facet));
        if self.fault_next_read {
            self.fault_next_read = false;
            return Err(WorldError::Fault("boom"));
        }
        if self.unsupported.contains(&facet) {
            return Err(WorldError::Unsupported);
        }
        Ok(self.vals[&facet])
    }
    fn write(&mut self, value: FacetValue) -> Result<(), WorldError> {
        self.log.push(Call::Write(value));
        let f = value.facet();
        if self.fault_write == Some(f) {
            self.fault_write = None;
            return Err(WorldError::Fault("boom"));
        }
        if self.unsupported.contains(&f) {
            return Err(WorldError::Unsupported);
        }
        if let Some(n) = self.not_ready_write.get_mut(&f) {
            if *n > 0 {
                *n -= 1;
                return Err(WorldError::NotReady);
            }
        }
        if let Some(n) = self.fail_write.get_mut(&f) {
            if *n > 0 {
                *n -= 1;
                return Err(WorldError::Refused("no"));
            }
        }
        let prev = self.vals[&f];
        self.write_prev.push((value, prev));
        self.vals.insert(f, value);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        self.log.push(Call::Gate);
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
    w: MockWorld,
    s: MemoryRecordStore,
    t: u64,
}

impl Rig {
    fn new() -> Rig {
        Rig { m: StudioWorld::new(cfg()), w: MockWorld::new(), s: MemoryRecordStore::default(), t: 10_000 }
    }
    fn input(&mut self, i: Input) -> Vec<StudioEvent> {
        self.t += 100;
        self.m.input(i, &mut self.w, &mut self.s, self.t)
    }
    fn tick(&mut self) -> Vec<StudioEvent> {
        self.input(Input::Tick)
    }
    fn open(&mut self, env: Environment) -> Vec<StudioEvent> {
        self.input(Input::Open(env))
    }
    fn irq(&mut self, i: Interrupt) -> Vec<StudioEvent> {
        self.input(Input::Interrupt(i))
    }
    fn enter(&mut self, env: Environment) {
        let e = self.open(env);
        assert_eq!(self.m.phase(), Phase::Entering, "open failed: {:?}", e);
        for _ in 0..20 {
            if self.m.phase() == Phase::Active {
                return;
            }
            self.tick();
        }
        panic!("never became active");
    }
}

fn original_world() -> BTreeMap<Facet, FacetValue> {
    MockWorld::new().vals
}
fn assert_world_original(w: &MockWorld, except: &[Facet]) {
    let o = original_world();
    for f in Facet::ALL {
        if except.contains(&f) {
            continue;
        }
        assert!(values_match(&w.vals[&f], &o[&f]), "{:?}: {:?} != {:?}", f, w.vals[&f], o[&f]);
    }
}

// ------------------------------------------------------------------ gates

#[test]
fn gate_table_blocks_known_true_only() {
    let blockers: Vec<(&str, fn(&mut GateInfo))> = vec![
        ("player", |g| g.player_present = Some(false)),
        ("pause", |g| g.paused = Some(true)),
        ("vehicle", |g| g.in_vehicle = Some(true)),
        ("wanted level", |g| g.wanted_stars = Some(2)),
        ("health", |g| g.health_fraction = Some(MIN_HEALTH_FRACTION - 0.01)),
        ("loading", |g| g.loading = Some(true)),
        ("cutscene", |g| g.cutscene = Some(true)),
        ("mission", |g| g.mission = Some(true)),
        ("interior transition", |g| g.interior_transition = Some(true)),
        ("phone", |g| g.phone_open = Some(true)),
        ("swimming", |g| g.swimming = Some(true)),
        ("ragdoll", |g| g.ragdoll = Some(true)),
    ];
    assert!(check_gate(&known_gates(), HERE).is_ok());
    for (name, f) in blockers {
        let mut g = known_gates();
        f(&mut g);
        let r = check_gate(&g, HERE).unwrap_err();
        assert_eq!(r.gate, name);
        assert!(!r.reason.is_empty());
        let mut rig = Rig::new();
        rig.w.gates = g;
        let ev = rig.open(HERE);
        assert!(matches!(ev[0], StudioEvent::Refused(_)), "{name}");
        assert_eq!(rig.m.phase(), Phase::Closed);
        assert!(rig.w.writes().is_empty());
        assert!(rig.s.rec.is_none());
    }
}

// Was `unknown_gates_do_not_block_but_are_reported`. Reason for the change: unknown gates used to be treated as
// non-blocking, which contradicted "unknown conditions must never be assumed safe". Unknown required gates now refuse
// entry (GATE-POLICY.md); only the explicit development override waives deferred ones, and says so in the notes.
#[test]
fn unknown_gates_refuse_entry_unless_explicitly_waived_and_are_reported() {
    use cac_core::{DevOverride, DEV_OVERRIDE_ACK};
    // vehicle known, everything else unknown: refused, naming what could not be verified
    let mut rig = Rig::new();
    rig.w.gates = GateInfo { in_vehicle: Some(false), ..GateInfo::default() };
    let ev = rig.open(HERE);
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert!(matches!(&ev[0], StudioEvent::Refused(m) if m.starts_with("Unable to enter Wardrobe Studio: game state could not be verified.") && m.contains("mission") && !m.contains("vehicle")));
    // with the explicit override: enters, deferred gates reported as unverified, override noted
    let mut rig = Rig::new();
    rig.w.gates = GateInfo { player_present: Some(true), paused: Some(false), in_vehicle: Some(false), loading: Some(false), ..GateInfo::default() };
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["wanted level", "health", "cutscene", "mission", "interior transition", "swimming", "ragdoll", "phone"]).unwrap();
    rig.m.set_dev_override(Some(ov));
    rig.enter(HERE);
    assert!(rig.m.unknown_gates().contains(&"mission"));
    assert!(rig.m.unknown_gates().contains(&"phone"));
    assert!(!rig.m.unknown_gates().contains(&"vehicle"));
    assert!(rig.m.notes().iter().any(|n| n.contains("Could not check") && n.contains("swimming")));
    assert!(rig.m.notes().iter().any(|n| n.contains("DEVELOPMENT OVERRIDE") && n.contains("swimming")));
    // gates cannot be asked at all: every gate unknown, entry REFUSED
    let mut rig = Rig::new();
    rig.w.gate_err = Some(WorldError::Unsupported);
    assert!(matches!(&rig.open(HERE)[0], StudioEvent::Refused(m) if m.contains("could not be verified")));
    assert_eq!(rig.m.phase(), Phase::Closed);
    // not ready: refuse
    let mut rig = Rig::new();
    rig.w.gate_err = Some(WorldError::NotReady);
    assert!(matches!(rig.open(HERE)[0], StudioEvent::Refused(_)));
}

#[test]
fn health_threshold_edge() {
    let mut g = known_gates();
    g.health_fraction = Some(MIN_HEALTH_FRACTION);
    assert!(check_gate_info(&g).is_ok());
}

#[test]
fn locked_environment_refused_with_its_reason() {
    let mut m = StudioWorld::new(StudioConfig { availability: |e| e.availability(), ..cfg() });
    let mut w = MockWorld::new();
    let mut s = MemoryRecordStore::default();
    let ev = m.input(Input::Open(Environment::DressingRoom), &mut w, &mut s, 1);
    match &ev[0] {
        StudioEvent::Refused(r) => assert!(r.contains("interior"), "{r}"),
        e => panic!("{e:?}"),
    }
    assert!(w.log.is_empty(), "no game call at all");
    assert!(m.status().label().contains("not opened"));
    let g = check_gate(&known_gates(), Environment::DogIsland).unwrap_err();
    assert_eq!(g.gate, "environment");
    // CurrentLocation is allowed
    let ev = m.input(Input::Open(HERE), &mut w, &mut s, 2);
    assert!(ev.is_empty());
    assert_eq!(m.phase(), Phase::Entering);
}

#[test]
fn moving_environment_needs_a_studio_pose() {
    let mut rig = Rig::new();
    rig.m = StudioWorld::new(StudioConfig { studio_pose: None, ..cfg() });
    assert!(matches!(rig.open(MOVE_ENV)[0], StudioEvent::Refused(_)));
    assert!(rig.w.writes().is_empty() && rig.s.rec.is_none());
}

// ------------------------------------------------------------------ entry

#[test]
fn entry_order_and_values() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    assert_eq!(rig.w.write_facets(), vec![Facet::Pose, Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input, Facet::Camera]);
    let w = rig.w.writes();
    assert_eq!(w[0], FacetValue::Pose(studio_pose()));
    assert_eq!(w[1], FacetValue::Clock { frozen: true, hour: NOON.0, minute: NOON.1, second: NOON.2 });
    assert_eq!(w[2], FacetValue::Weather { id: 0, locked: true });
    assert_eq!(rig.m.environment(), Some(MOVE_ENV));
    assert!(rig.m.drift().is_empty());
    assert!(!rig.m.save_allowed());
    assert_eq!(rig.m.status().label(), "Studio active");
}

#[test]
fn current_location_does_not_move_the_player() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    assert!(!rig.w.write_facets().contains(&Facet::Pose));
    assert_eq!(rig.s.rec.as_ref().unwrap().studio_pose, None);
    assert!(!rig.s.rec.as_ref().unwrap().ledger.contains(&Facet::Pose));
    // but the original pose is still captured
    assert!(rig.m.originals().iter().any(|v| v.facet() == Facet::Pose));
}

#[test]
fn weather_none_is_skipped_and_said() {
    let mut rig = Rig::new();
    rig.m = StudioWorld::new(StudioConfig { weather_clear_id: None, ..cfg() });
    rig.enter(MOVE_ENV);
    assert!(!rig.w.write_facets().contains(&Facet::Weather));
    assert!(rig.m.notes().iter().any(|n| n.contains("Weather left unchanged")));
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Closed);
}

#[test]
fn unsupported_facets_are_skipped_and_remembered() {
    let mut rig = Rig::new();
    rig.w.unsupported.insert(Facet::Entities);
    rig.w.unsupported.insert(Facet::Camera);
    rig.enter(MOVE_ENV);
    assert!(!rig.w.write_facets().contains(&Facet::Entities));
    assert!(!rig.w.write_facets().contains(&Facet::Camera));
    assert!(rig.m.notes().iter().any(|n| n.contains("Entities") && n.contains("not supported")));
    assert!(!rig.s.rec.as_ref().unwrap().ledger.contains(&Facet::Entities));
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert!(!rig.w.write_facets().iter().any(|f| *f == Facet::Entities));
}

#[test]
fn moving_environment_refused_when_position_unreadable() {
    let mut rig = Rig::new();
    rig.w.unsupported.insert(Facet::Pose);
    assert!(matches!(rig.open(MOVE_ENV)[0], StudioEvent::Refused(_)));
    assert!(rig.w.writes().is_empty());
}

#[test]
fn record_is_persisted_before_the_first_write() {
    let mut rig = Rig::new();
    rig.open(MOVE_ENV);
    assert!(rig.w.writes().is_empty(), "open does no world write");
    let rec = rig.s.rec.clone().expect("record after open, before any write");
    assert_eq!(rec.version, RECORD_VERSION);
    assert_eq!(rec.environment, MOVE_ENV);
    assert_eq!(rec.studio_pose, Some(studio_pose()));
    assert_eq!(rec.subject, Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
    assert_eq!(rec.ledger.len(), 6);
    assert_eq!(rec.originals.len(), 6);
    assert_eq!(rec.originals[0], FacetValue::Pose(pose(100.0)));
}

#[test]
fn first_save_fails_refuse_and_write_nothing() {
    let mut rig = Rig::new();
    rig.s.fail_save = 1;
    let ev = rig.open(MOVE_ENV);
    assert!(matches!(&ev[0], StudioEvent::Refused(r) if r.contains("nothing was changed")));
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert!(rig.w.writes().is_empty());
    for _ in 0..5 {
        rig.tick();
    }
    assert!(rig.w.writes().is_empty());
    assert!(rig.m.save_allowed());
    // later open works
    rig.enter(MOVE_ENV);
}

#[test]
fn interrupted_entry_at_every_write_index() {
    for k in 0..=6 {
        for env in [MOVE_ENV, HERE] {
            let mut rig = Rig::new();
            rig.open(env);
            for _ in 0..k {
                rig.tick();
            }
            let written = rig.w.write_facets();
            let ev = rig.input(Input::Close);
            assert_eq!(rig.m.phase(), Phase::Closed, "k={k} {ev:?}");
            assert!(ev.contains(&StudioEvent::Restored));
            assert_world_original(&rig.w, &[]);
            assert!(rig.s.rec.is_none());
            // restore writes only facets that were written during entry
            let all = rig.w.write_facets();
            for f in &all[written.len()..] {
                assert!(written.contains(f), "k={k}: restore wrote {f:?} which was never written ({written:?})");
            }
            // and every facet that was written got exactly one restore write (it differed)
            assert_eq!(all.len(), written.len() * 2, "k={k} {env:?}");
        }
    }
}

#[test]
fn failed_entry_write_goes_to_leaving_and_restores() {
    let mut rig = Rig::new();
    rig.w.fail_write.insert(Facet::Input, 1);
    rig.open(MOVE_ENV);
    let mut evs = Vec::new();
    for _ in 0..8 {
        evs.extend(rig.tick());
    }
    assert!(evs.iter().any(|e| matches!(e, StudioEvent::Refused(r) if r.contains("Input"))));
    assert!(evs.contains(&StudioEvent::Restored));
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none());
}

#[test]
fn not_ready_write_is_retried_then_succeeds_or_gives_up() {
    let mut rig = Rig::new();
    rig.w.not_ready_write.insert(Facet::Clock, 2);
    rig.enter(MOVE_ENV);
    assert_eq!(rig.m.phase(), Phase::Active);
    let mut rig = Rig::new();
    rig.w.not_ready_write.insert(Facet::Clock, 100);
    rig.open(MOVE_ENV);
    for _ in 0..12 {
        rig.tick();
    }
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_world_original(&rig.w, &[]);
}

// ------------------------------------------------------------------ restore

#[test]
fn restore_order_position_first() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let n = rig.w.log.len();
    rig.input(Input::Close);
    let tail: Vec<Facet> = rig.w.log[n..].iter().filter_map(|c| if let Call::Write(v) = c { Some(v.facet()) } else { None }).collect();
    assert_eq!(tail, vec![Facet::Pose, Facet::Camera, Facet::Input, Facet::Entities, Facet::Clock, Facet::Weather]);
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none());
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert!(rig.m.save_allowed());
}

#[test]
fn one_failing_facet_does_not_stop_the_others_then_retry_succeeds() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Entities, 2);
    rig.w.fail_write.insert(Facet::Pose, 1);
    let ev = rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Leaving, "{ev:?}");
    // everything else was restored in the first pass
    assert!(values_match(&rig.w.vals[&Facet::Clock], &original_world()[&Facet::Clock]));
    assert!(values_match(&rig.w.vals[&Facet::Weather], &original_world()[&Facet::Weather]));
    assert!(values_match(&rig.w.vals[&Facet::Camera], &original_world()[&Facet::Camera]));
    assert_ne!(rig.w.vals[&Facet::Entities], original_world()[&Facet::Entities]);
    assert!(rig.s.rec.is_some(), "record stays until restored");
    assert!(!rig.m.save_allowed());
    assert_eq!(rig.m.failed_facets().len(), 2);
    rig.tick(); // pose now ok, entities 2nd failure
    assert_eq!(rig.m.phase(), Phase::Leaving);
    let ev = rig.tick();
    assert_eq!(rig.m.phase(), Phase::Closed, "{ev:?}");
    assert!(ev.contains(&StudioEvent::Restored));
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none());
}

#[test]
fn restore_gives_up_after_bounded_tries_and_reports_facets() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Clock, u32::MAX);
    rig.w.fail_write.insert(Facet::Weather, u32::MAX);
    let mut evs = rig.input(Input::Close);
    for _ in 0..10 {
        evs.extend(rig.tick());
    }
    assert_eq!(rig.m.phase(), Phase::Failed);
    let failed: Vec<_> = evs.iter().filter_map(|e| if let StudioEvent::RestoreFailed(f) = e { Some(f.clone()) } else { None }).collect();
    assert_eq!(failed, vec![vec![Facet::Clock, Facet::Weather]]);
    assert!(rig.s.rec.is_some());
    assert!(!rig.m.save_allowed());
    assert!(rig.m.status().label().contains("clock"));
    // others were restored
    assert!(values_match(&rig.w.vals[&Facet::Pose], &original_world()[&Facet::Pose]));
    // ticks in Failed do nothing
    let n = rig.w.log.len();
    rig.tick();
    assert_eq!(rig.w.log.len(), n);
    // open refused while failed
    assert!(matches!(rig.open(HERE)[0], StudioEvent::Refused(_)));
    // healed: Close retries and finishes
    rig.w.fail_write.clear();
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none());
}

#[test]
fn clear_failure_is_retried_then_failed_with_world_restored() {
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.s.fail_clear = 2;
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Leaving);
    assert!(rig.m.save_allowed() == false);
    rig.tick();
    rig.tick();
    assert_eq!(rig.m.phase(), Phase::Closed);
    // forever failing
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.s.fail_clear = u32::MAX;
    rig.input(Input::Close);
    for _ in 0..8 {
        rig.tick();
    }
    assert_eq!(rig.m.phase(), Phase::Failed);
    assert!(rig.m.failed_facets().is_empty());
    assert_world_original(&rig.w, &[]);
}

#[test]
fn double_close_and_close_when_closed() {
    let mut rig = Rig::new();
    assert!(rig.input(Input::Close).is_empty());
    assert!(rig.w.log.is_empty());
    rig.enter(MOVE_ENV);
    rig.input(Input::Close);
    let n = rig.w.log.len();
    let saves = rig.s.clears;
    assert!(rig.input(Input::Close).is_empty());
    rig.tick();
    assert_eq!(rig.w.log.len(), n, "second close and ticks make no game call");
    assert_eq!(rig.s.clears, saves);
}

#[test]
fn close_while_entering_restores_only_what_was_written() {
    let mut rig = Rig::new();
    rig.open(MOVE_ENV);
    rig.tick();
    rig.tick(); // pose, clock written
    let ev = rig.input(Input::Close);
    assert!(ev.contains(&StudioEvent::Restored));
    assert_world_original(&rig.w, &[]);
    assert_eq!(rig.w.write_facets(), vec![Facet::Pose, Facet::Clock, Facet::Pose, Facet::Clock]);
}

#[test]
fn restore_when_actual_equals_original_makes_no_writes() {
    let mut rig = Rig::new();
    rig.open(MOVE_ENV);
    let ev = rig.input(Input::Close); // nothing written yet
    assert!(ev.contains(&StudioEvent::Restored));
    assert!(rig.w.writes().is_empty());
    // active, then something else puts clock and weather back
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let o = original_world();
    rig.w.vals.insert(Facet::Clock, o[&Facet::Clock]);
    rig.w.vals.insert(Facet::Weather, o[&Facet::Weather]);
    let n = rig.w.writes().len();
    rig.input(Input::Close);
    let tail = &rig.w.write_facets()[n..];
    assert_eq!(tail, &[Facet::Pose, Facet::Camera, Facet::Input, Facet::Entities]);
}

#[test]
fn restore_is_idempotent() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Camera, 1);
    rig.input(Input::Close);
    rig.tick();
    assert_eq!(rig.m.phase(), Phase::Closed);
    let n = rig.w.log.len();
    for _ in 0..3 {
        rig.input(Input::Close);
        rig.tick();
        rig.input(Input::Interrupt(Interrupt::MenuShutdown));
        rig.input(Input::Interrupt(Interrupt::SaveStarting));
    }
    assert_eq!(rig.w.log.len(), n);
    // a leave pass on an already-original world is read-only
    let mut rig = Rig::new();
    rig.enter(HERE);
    rig.input(Input::Close);
    let log = rig.w.log.clone();
    rig.enter(HERE);
    let before = rig.w.log.len();
    rig.input(Input::Close);
    let tail: Vec<_> = rig.w.log[before..].to_vec();
    let first_tail: Vec<_> = log.iter().filter(|c| matches!(c, Call::Write(_))).cloned().collect();
    assert_eq!(tail.iter().filter(|c| matches!(c, Call::Write(_))).count(), first_tail.len() / 2);
}

// ------------------------------------------------------------------ drift and taken

#[test]
fn drift_is_reasserted_rate_limited_and_reported() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let studio_clock = FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 };
    rig.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 12, minute: 5, second: 0 });
    // within REASSERT_MS no check happens
    let n = rig.w.log.len();
    let mut m_t = rig.t;
    let ev = rig.m.input(Input::Tick, &mut rig.w, &mut rig.s, m_t + 10);
    assert!(ev.is_empty());
    assert!(!rig.w.log[n..].iter().any(|c| matches!(c, Call::Write(_))));
    m_t += REASSERT_MS + 20;
    let ev = rig.m.input(Input::Tick, &mut rig.w, &mut rig.s, m_t);
    assert_eq!(ev, vec![StudioEvent::DriftReasserted(Facet::Clock)]);
    assert_eq!(rig.w.vals[&Facet::Clock], studio_clock);
    assert!(rig.m.drift().is_empty());
    let r = rig.m.report();
    let c = r.iter().find(|x| x.facet == Facet::Clock).unwrap();
    assert_eq!(c.original, Some(original_world()[&Facet::Clock]));
    assert_eq!(c.studio, Some(studio_clock));
    assert_eq!(c.actual, Some(studio_clock));
}

#[test]
fn drift_that_cannot_be_fixed_is_bounded_then_leaves() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Weather, 1000);
    rig.w.vals.insert(Facet::Weather, FacetValue::Weather { id: 9, locked: false });
    let mut t = rig.t;
    let mut left = false;
    for _ in 0..(REASSERT_MAX + 3) {
        t += REASSERT_MS + 1;
        let ev = rig.m.input(Input::Tick, &mut rig.w, &mut rig.s, t);
        if ev.iter().any(|e| matches!(e, StudioEvent::Yielded(r) if r.contains("keeps changing"))) {
            left = true;
            break;
        }
    }
    assert!(left);
    // leaving: weather was never ours to restore if it still fails, but others are restored
    // premise update: a weather value the game changed to something that is neither original nor studio is left alone (unresolved)
    assert!(matches!(rig.m.phase(), Phase::Leaving | Phase::Failed | Phase::Closed | Phase::RecoveryRequired));
    let reasserts = rig.w.writes().iter().filter(|v| v.facet() == Facet::Weather && matches!(v, FacetValue::Weather { id: 0, .. })).count();
    assert_eq!(reasserts as u32, REASSERT_MAX + 1, "one entry write plus the bounded re-asserts");
}

#[test]
fn drift_shown_in_status_between_checks() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Clock, 1000);
    rig.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 12, minute: 5, second: 0 });
    let t = rig.t + REASSERT_MS + 1;
    rig.m.input(Input::Tick, &mut rig.w, &mut rig.s, t);
    assert_eq!(rig.m.drift(), vec![Facet::Clock]);
    assert!(rig.m.status().label().contains("clock"));
}

#[test]
fn world_taken_pose_far_yields_and_restore_skips_position() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let far = FacetValue::Pose(Pose { pos: [-900.0, 0.0, 10.0], heading: 0.0 });
    rig.w.vals.insert(Facet::Pose, far);
    let ev = rig.tick();
    assert_eq!(rig.m.phase(), Phase::Yielded);
    assert!(matches!(&ev[0], StudioEvent::Yielded(r) if r.contains("moved")));
    // nothing written while yielded without a restore
    assert!(rig.m.status().label().starts_with("Paused"));
    let ev = rig.tick();
    // premise update: the skipped position is unresolved: reported, record kept (no silent "restored")
    assert!(!ev.contains(&StudioEvent::Restored));
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryRequired(_))));
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    assert_eq!(rig.m.recovery().unwrap().unresolved, vec![Facet::Pose]);
    assert_eq!(rig.w.vals[&Facet::Pose], far, "never teleport a player the game moved");
    assert_world_original(&rig.w, &[Facet::Pose]);
    assert!(rig.s.rec.is_some());
    assert!(!rig.m.save_allowed());
}

#[test]
fn taken_pose_near_studio_is_not_taken_in_place_and_restored() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [501.0, 500.0, 50.0], heading: 0.2 }));
    rig.tick();
    assert_eq!(rig.m.phase(), Phase::Active);
    rig.input(Input::Close);
    assert_world_original(&rig.w, &[]);
}

#[test]
fn subject_change_detected_in_tick_yields_and_reports() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 11 });
    let ev = rig.tick();
    assert_eq!(rig.m.phase(), Phase::Yielded);
    assert!(ev.contains(&StudioEvent::SubjectChanged));
    let ev = rig.tick();
    assert!(ev.contains(&StudioEvent::Restored));
    assert_world_original(&rig.w, &[]); // same protagonist: position still undone
    // different protagonist: position left alone
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 10 });
    rig.tick();
    rig.tick();
    // premise update: the skipped position is unresolved: record kept, no silent "restored"
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(studio_pose()));
    assert_world_original(&rig.w, &[Facet::Pose]);
}

#[test]
fn close_in_yielded_restores_at_once() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 12 });
    rig.tick();
    assert_eq!(rig.m.phase(), Phase::Yielded);
    let ev = rig.input(Input::Close);
    assert!(ev.contains(&StudioEvent::Restored));
}

// ------------------------------------------------------------------ interrupts

#[test]
fn loading_screen_then_resume_with_reset_clock_reasserts() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let ev = rig.irq(Interrupt::LoadingScreen);
    assert_eq!(rig.m.phase(), Phase::Yielded);
    assert!(matches!(&ev[0], StudioEvent::Yielded(_)));
    assert!(rig.s.rec.is_some(), "record kept");
    // the game reset the clock bit after the load
    rig.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 7, minute: 0, second: 0 });
    let n = rig.w.log.len();
    for _ in 0..5 {
        rig.tick();
    }
    rig.input(Input::Close);
    assert!(!rig.w.log[n..].iter().any(|c| matches!(c, Call::Write(_) | Call::Read(_))), "nothing touched while loading, even on Close");
    assert_eq!(rig.m.phase(), Phase::Yielded);
    // new test: resume without close
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    rig.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 7, minute: 0, second: 0 });
    let ev = rig.input(Input::Resume);
    assert_eq!(rig.m.phase(), Phase::Active);
    assert!(ev.contains(&StudioEvent::DriftReasserted(Facet::Clock)));
    assert_eq!(rig.w.vals[&Facet::Clock], FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
}

#[test]
fn resume_after_close_during_loading_restores() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    rig.input(Input::Close);
    let ev = rig.input(Input::Resume);
    assert!(ev.contains(&StudioEvent::Restored));
    assert_world_original(&rig.w, &[]);
}

#[test]
fn resume_with_other_subject_or_moved_player_restores_without_teleport() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 10 });
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-300.0)));
    let ev = rig.input(Input::Resume);
    assert!(ev.contains(&StudioEvent::SubjectChanged));
    // premise update: a skipped, unrestored position keeps the record (RecoveryRequired), never a silent Closed
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(pose(-300.0)));
    // same subject, player moved by the load
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-300.0)));
    rig.input(Input::Resume);
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired); // premise update (see above)
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(pose(-300.0)));
    assert_world_original(&rig.w, &[Facet::Pose]);
    // not ready on resume: stays yielded
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    rig.w.subject = Err(WorldError::NotReady);
    rig.input(Input::Resume);
    assert_eq!(rig.m.phase(), Phase::Yielded);
    rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
    rig.input(Input::Resume);
    assert_eq!(rig.m.phase(), Phase::Active);
}

#[test]
fn loading_during_entering_resume_restores() {
    let mut rig = Rig::new();
    rig.open(MOVE_ENV);
    rig.tick();
    rig.tick();
    rig.irq(Interrupt::LoadingScreen);
    assert_eq!(rig.m.phase(), Phase::Yielded);
    let ev = rig.input(Input::Resume);
    assert!(ev.contains(&StudioEvent::Restored));
    assert_world_original(&rig.w, &[]);
}

#[test]
fn model_change_restores_and_tells_the_appearance_side() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let ev = rig.irq(Interrupt::ModelChanged);
    assert!(ev.contains(&StudioEvent::SubjectChanged));
    assert!(ev.contains(&StudioEvent::Restored));
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_world_original(&rig.w, &[]);
    // while closed: nothing
    assert!(rig.irq(Interrupt::ModelChanged).is_empty());
}

#[test]
fn save_is_blocked_until_the_world_is_restored() {
    let mut rig = Rig::new();
    assert!(rig.m.save_allowed());
    rig.enter(MOVE_ENV);
    assert!(!rig.m.save_allowed());
    rig.w.fail_write.insert(Facet::Camera, 1);
    rig.irq(Interrupt::SaveStarting);
    assert!(!rig.m.save_allowed(), "camera not yet restored");
    rig.tick();
    assert!(rig.m.save_allowed());
    assert_world_original(&rig.w, &[]);
    // also false during Failed
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Camera, u32::MAX);
    rig.irq(Interrupt::SaveStarting);
    for _ in 0..8 {
        rig.tick();
    }
    assert_eq!(rig.m.phase(), Phase::Failed);
    assert!(!rig.m.save_allowed());
    // a later save signal retries
    rig.w.fail_write.clear();
    rig.irq(Interrupt::SaveStarting);
    assert!(rig.m.save_allowed());
}

#[test]
fn mission_cutscene_death_restore_immediately_without_teleport() {
    for i in [Interrupt::MissionStarted, Interrupt::CutsceneStarted, Interrupt::Death] {
        let mut rig = Rig::new();
        rig.enter(MOVE_ENV);
        // player still at the studio pose: even so the position is the game's now
        let ev = rig.irq(i);
        assert!(matches!(&ev[0], StudioEvent::Yielded(_)), "{i:?}");
        // premise update: the position was left alone, so it is unresolved: record kept, no "Restored"
        assert!(!ev.contains(&StudioEvent::Restored), "{i:?}");
        assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryRequired(_))), "{i:?}");
        assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
        assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(studio_pose()));
        assert_world_original(&rig.w, &[Facet::Pose]);
        assert!(rig.s.rec.is_some());
    }
}

#[test]
fn game_state_polled_in_tick_acts_like_the_interrupts() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.gates.cutscene = Some(true);
    let ev = rig.tick();
    // premise update: the game owns the position: left alone = unresolved, record kept (everything else restored)
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryRequired(_))));
    assert_world_original(&rig.w, &[Facet::Pose]);
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.gates.health_fraction = Some(0.0);
    let ev = rig.tick();
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::RecoveryRequired(_))));
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(studio_pose()));
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.gates.loading = Some(true);
    rig.tick();
    assert_eq!(rig.m.phase(), Phase::Yielded);
}

#[test]
fn menu_shutdown_and_game_exit_restore() {
    for i in [Interrupt::MenuShutdown, Interrupt::GameExit] {
        let mut rig = Rig::new();
        rig.enter(MOVE_ENV);
        let ev = rig.irq(i);
        assert!(ev.contains(&StudioEvent::Restored));
        assert_world_original(&rig.w, &[]);
    }
}

#[test]
fn fault_goes_off_with_one_best_effort_restore() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    let n = rig.w.writes().len();
    let ev = rig.irq(Interrupt::Fault);
    assert!(matches!(ev.last(), Some(StudioEvent::Off(_))));
    assert_eq!(rig.m.phase(), Phase::Off);
    assert_eq!(rig.w.writes().len() - n, 6, "exactly one restore pass");
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none(), "verified restore clears the record");
    assert!(rig.m.save_allowed());
    // no more game calls
    let log = rig.w.log.len();
    rig.tick();
    rig.input(Input::Close);
    rig.input(Input::Resume);
    rig.irq(Interrupt::SaveStarting);
    assert!(matches!(rig.open(HERE)[0], StudioEvent::Refused(_)));
    assert_eq!(rig.w.log.len(), log);
    assert!(rig.m.status().label().contains("switched off"));
}

#[test]
fn fault_with_failing_restore_keeps_the_record() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fail_write.insert(Facet::Clock, 1);
    rig.irq(Interrupt::Fault);
    assert_eq!(rig.m.phase(), Phase::Off);
    assert!(rig.s.rec.is_some());
    assert!(!rig.m.save_allowed());
    // premise update: a fault with a restore that failed keeps the record and says so plainly
    assert!(rig.m.status().label().contains("NOT restored"));
    assert!(rig.m.record_kept());
}

#[test]
fn fault_raised_by_the_world_itself() {
    // during entry write
    let mut rig = Rig::new();
    rig.w.fault_write = Some(Facet::Weather);
    rig.open(MOVE_ENV);
    for _ in 0..4 {
        rig.tick();
    }
    assert_eq!(rig.m.phase(), Phase::Off);
    assert_world_original(&rig.w, &[]);
    // during open (read fault): nothing written, off
    let mut rig = Rig::new();
    rig.w.fault_next_read = true;
    rig.open(MOVE_ENV);
    assert_eq!(rig.m.phase(), Phase::Off);
    assert!(rig.w.writes().is_empty());
    // during restore: a single fault stops the pass, no repeated pass
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.fault_write = Some(Facet::Input);
    rig.input(Input::Close);
    assert_eq!(rig.m.phase(), Phase::Off);
    let log = rig.w.log.len();
    rig.tick();
    assert_eq!(rig.w.log.len(), log);
}

// ------------------------------------------------------------------ recovery

fn crashed_rig(env: Environment, k: usize) -> Rig {
    let mut rig = Rig::new();
    rig.open(env);
    for _ in 0..k {
        rig.tick();
    }
    // process dies: the machine is dropped, world and record remain
    rig.m = StudioWorld::new(cfg());
    rig
}

#[test]
fn recover_restores_ledger_and_clears() {
    let mut rig = crashed_rig(MOVE_ENV, 6);
    let t = rig.t + 5_000;
    let n = rig.w.log.len();
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(ref l) if l.len() == 6), "{:?}", r.outcome);
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none());
    assert_eq!(rig.m.phase(), Phase::Closed);
    assert_eq!(rig.w.write_facets()[6..], [Facet::Pose, Facet::Camera, Facet::Input, Facet::Entities, Facet::Clock, Facet::Weather]);
    let _ = n;
    // second recover: nothing
    let n = rig.w.log.len();
    assert_eq!(rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000).outcome, RecoverOutcome::NoRecord);
    assert_eq!(rig.w.log.len(), n);
}

#[test]
fn recover_only_touches_facets_in_the_ledger() {
    let mut rig = crashed_rig(MOVE_ENV, 6);
    // a record whose ledger is a subset: only Clock
    let mut rec = rig.s.rec.clone().unwrap();
    rec.ledger = vec![Facet::Clock];
    rig.s.rec = Some(rec);
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert_eq!(r.outcome, RecoverOutcome::Restored(vec![Facet::Clock]));
    assert_eq!(rig.w.write_facets()[6..], [Facet::Clock]);
    assert!(values_match(&rig.w.vals[&Facet::Clock], &original_world()[&Facet::Clock]));
    assert_eq!(rig.w.vals[&Facet::Input], FacetValue::Input { blocked: true }, "not in the ledger: untouched");
}

#[test]
fn recover_with_record_naming_facets_never_written() {
    // crash after only 2 writes: record names all 6, four were never written
    let mut rig = crashed_rig(MOVE_ENV, 2);
    let t = rig.t + 1;
    let before = rig.w.writes().len();
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(_)));
    assert_eq!(rig.w.write_facets()[before..], [Facet::Pose, Facet::Clock], "only the two that differ are written");
    assert_world_original(&rig.w, &[]);
}

#[test]
fn recover_stale_record_is_kept_without_writes() {
    // premise update: a stale record is no longer silently cleared; it is kept and RecoveryRequired is entered
    let mut rig = crashed_rig(MOVE_ENV, 6);
    let before = rig.w.writes().len();
    let t = rig.t + 100_000;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.doubt.as_deref().map_or(false, |d| d.contains("too old"))), "{:?}", r.outcome);
    assert_eq!(rig.w.writes().len(), before);
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    // record from the future (clock went backwards): also kept
    let mut rig = crashed_rig(MOVE_ENV, 6);
    let r = rig.m.recover(&mut rig.w, &mut rig.s, 5, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::RecoveryRequired(_)));
    assert!(rig.s.rec.is_some());
}

#[test]
fn recover_foreign_subject_is_kept_without_writes() {
    // premise update: another character's record is no longer silently cleared; it is kept and RecoveryRequired is entered
    for subj in [Subject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 10 }, Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 99 }] {
        let mut rig = crashed_rig(MOVE_ENV, 6);
        rig.w.subject = Ok(subj);
        let before = rig.w.writes().len();
        let t = rig.t + 1;
        let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
        assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.doubt.as_deref().map_or(false, |d| d.contains("another character"))), "{:?}", r.outcome);
        assert_eq!(rig.w.writes().len(), before);
        assert!(rig.s.rec.is_some());
        assert!(matches!(r.events[0], StudioEvent::RecoveryRequired(_)));
    }
}

#[test]
fn recover_ped_not_near_studio_pose_is_kept_without_pose_write() {
    // premise update: a player far from both poses is no longer silently cleared; the record is kept (RecoveryRequired),
    // the pose is still never written and nobody is teleported. Facets still at the studio value are restored.
    let mut rig = crashed_rig(MOVE_ENV, 6);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let before = rig.w.writes().len();
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.unresolved == vec![Facet::Pose]), "{:?}", r.outcome);
    assert!(!rig.w.write_facets()[before..].contains(&Facet::Pose), "no pose write");
    assert_eq!(rig.w.vals[&Facet::Pose], FacetValue::Pose(pose(-1000.0)));
    assert!(rig.s.rec.is_some());
    // in-place studio: reference is the original pose
    let mut rig = crashed_rig(HERE, 5);
    rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-1000.0)));
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::RecoveryRequired(_)), "{:?}", r.outcome);
    assert!(rig.s.rec.is_some());
    let mut rig = crashed_rig(HERE, 5);
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(_)));
    assert_world_original(&rig.w, &[]);
}

#[test]
fn recover_record_from_a_different_environment_is_still_restored() {
    // The record says DogIsland (moved the player); the machine that recovers has no environment of its own.
    let mut rig = crashed_rig(Environment::DogIsland, 6);
    assert_eq!(rig.s.rec.as_ref().unwrap().environment, Environment::DogIsland);
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(_)));
    assert_world_original(&rig.w, &[]);
}

#[test]
fn recover_bad_records_and_store_failures() {
    // unknown version
    let mut rig = crashed_rig(MOVE_ENV, 6);
    let mut rec = rig.s.rec.clone().unwrap();
    rec.version = 99;
    rig.s.rec = Some(rec);
    let before = rig.w.writes().len();
    let t = rig.t + 1;
    // premise update: an unknown-version record is kept (RecoveryRequired), not silently cleared
    assert!(matches!(rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000).outcome, RecoverOutcome::RecoveryRequired(_)));
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.w.writes().len(), before);
    // empty ledger
    let mut rig = crashed_rig(MOVE_ENV, 6);
    let mut rec = rig.s.rec.clone().unwrap();
    rec.ledger.clear();
    rig.s.rec = Some(rec);
    let t = rig.t + 1;
    assert!(matches!(rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000).outcome, RecoverOutcome::Cleared(_)));
    // load failure: nothing happens, record stays; the machine surfaces it as RecoveryRequired (record unreadable)
    let mut rig = crashed_rig(MOVE_ENV, 6);
    rig.s.fail_load = 1;
    let t = rig.t + 1;
    assert!(matches!(rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000).outcome, RecoverOutcome::StoreError(_)));
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    assert!(rig.m.recovery().unwrap().record_unreadable);
    // not ready: deferred, record stays, no writes
    let mut rig = crashed_rig(MOVE_ENV, 6);
    rig.w.subject = Err(WorldError::NotReady);
    let before = rig.w.writes().len();
    let t = rig.t + 1;
    assert!(matches!(rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000).outcome, RecoverOutcome::Deferred(_)));
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.w.writes().len(), before);
    // record names a facet with no original: reported as unresolved, not guessed
    // (premise update: this is RecoveryRequired now, not Failed; the record is kept either way)
    let mut rig = crashed_rig(MOVE_ENV, 6);
    let mut rec = rig.s.rec.clone().unwrap();
    rec.originals.retain(|v| v.facet() != Facet::Input);
    rig.s.rec = Some(rec);
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.unresolved == vec![Facet::Input]), "{:?}", r.outcome);
    assert!(rig.s.rec.is_some());
    assert_eq!(rig.m.phase(), Phase::RecoveryRequired);
    // recover is a no-op unless closed
    let mut rig = Rig::new();
    rig.enter(HERE);
    let t = rig.t + 1;
    assert_eq!(rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000).outcome, RecoverOutcome::Skipped);
}

#[test]
fn recover_failing_facet_is_retried_then_reported() {
    let mut rig = crashed_rig(MOVE_ENV, 6);
    rig.w.fail_write.insert(Facet::Clock, 2);
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(_)));
    let mut rig = crashed_rig(MOVE_ENV, 6);
    rig.w.fail_write.insert(Facet::Clock, u32::MAX);
    let t = rig.t + 1;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    // premise update: a facet the game will not take back is RecoveryRequired (record kept), not Failed
    assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.unresolved == vec![Facet::Clock]), "{:?}", r.outcome);
    assert!(rig.s.rec.is_some());
}

// ------------------------------------------------------------------ randomized

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn is_orig(v: &FacetValue, orig: &[FacetValue]) -> bool {
    orig.iter().any(|o| values_match(o, v))
}

#[test]
fn randomized_walk_400_seeds() {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for seed in 1..=400u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut rig = Rig::new();
        for f in Facet::ALL {
            if r.below(10) == 0 && f != Facet::Pose {
                rig.w.unsupported.insert(f);
            }
        }
        let mut touched: BTreeSet<Facet> = BTreeSet::new();
        let mut mutated: BTreeSet<Facet> = BTreeSet::new();
        let mut pose_excused = false; // the game owns the position in this session
        let mut session_orig: Vec<FacetValue> = Vec::new();
        let mut max_planned: Vec<Facet> = Vec::new();
        let mut initial = original_world();
        for step in 0..80 {
            let phase_before = rig.m.phase();
            let log_before = rig.w.log.len();
            let prev_len = rig.w.write_prev.len();
            let store_ops_before = (rig.s.saves, rig.s.clears);
            let orig_before = rig.m.originals().to_vec();
            let pose_recapturable = rig.m.phase() == Phase::Entering && rig.m.ledger().is_empty();
            let planned_before: Vec<Facet> = rig.m.studio_values().iter().map(|v| v.facet()).collect();
            // random world misbehaviour
            match r.below(14) {
                0 => {
                    mutated.insert(Facet::Clock);
                    rig.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: (r.below(24)) as u8, minute: 1, second: 2 });
                }
                1 => {
                    if r.below(3) == 0 {
                        rig.w.vals.insert(Facet::Pose, FacetValue::Pose(pose(-500.0 - r.below(100) as f32)));
                        pose_excused = true;
                        mutated.insert(Facet::Pose);
                    }
                }
                2 => {
                    let f = Facet::ALL[r.below(6) as usize];
                    *rig.w.fail_write.entry(f).or_insert(0) += if r.below(3) == 0 { 20 } else { r.below(4) as u32 };
                }
                3 => {
                    let f = Facet::ALL[r.below(6) as usize];
                    *rig.w.not_ready_write.entry(f).or_insert(0) += r.below(3) as u32;
                }
                4 => rig.s.fail_save += (r.below(5) == 0) as u32,
                5 => rig.s.fail_clear += (r.below(4) == 0) as u32,
                6 => {
                    if r.below(4) == 0 {
                        rig.w.subject = Ok(Subject { protagonist: if r.below(2) == 0 { cac_core::WorldProtagonist::Lucia } else { cac_core::WorldProtagonist::Jason }, model_key: 10 + r.below(2) });
                        // an excused pose only if the protagonist differs from the session's
                        if rig.w.subject.as_ref().unwrap().protagonist != cac_core::WorldProtagonist::Lucia {
                            pose_excused = true;
                        }
                    }
                }
                7 => {
                    if r.below(12) == 0 {
                        rig.w.fault_write = Some(Facet::ALL[r.below(6) as usize]);
                    }
                }
                _ => {}
            }
            let input = match r.below(14) {
                0 | 1 => Input::Open(if r.below(2) == 0 { MOVE_ENV } else { HERE }),
                2 => Input::Close,
                3..=7 => Input::Tick,
                8 => Input::Resume,
                9 => Input::Interrupt(Interrupt::LoadingScreen),
                10 => Input::Interrupt(Interrupt::ModelChanged),
                11 => {
                    let i = [Interrupt::SaveStarting, Interrupt::MenuShutdown, Interrupt::GameExit][r.below(3) as usize];
                    Input::Interrupt(i)
                }
                12 => {
                    let i = [Interrupt::MissionStarted, Interrupt::CutsceneStarted, Interrupt::Death][r.below(3) as usize];
                    if phase_before != Phase::Closed {
                        pose_excused = true;
                    }
                    Input::Interrupt(i)
                }
                _ => {
                    if r.below(8) == 0 {
                        Input::Interrupt(Interrupt::Fault)
                    } else {
                        Input::Tick
                    }
                }
            };
            let snap_before = rig.w.snapshot();
            let was_open_input = matches!(input, Input::Open(_));
            let t = rig.t + 100 + r.below(300);
            rig.t = t;
            let _ = rig.m.input(input, &mut rig.w, &mut rig.s, t);
            let phase_after = rig.m.phase();
            seen.insert(format!("{phase_after:?}"));
            let new_calls = rig.w.log[log_before..].to_vec();
            let new_writes: Vec<FacetValue> = new_calls.iter().filter_map(|c| if let Call::Write(v) = c { Some(*v) } else { None }).collect();
            let ctx = format!("seed {seed} step {step} {input:?} {phase_before:?}->{phase_after:?}");

            for v in &new_writes {
                touched.insert(v.facet());
            }
            // Off: no game calls and no store changes
            if phase_before == Phase::Off {
                assert!(new_calls.is_empty(), "{ctx}: game call while Off");
                assert_eq!((rig.s.saves, rig.s.clears), store_ops_before, "{ctx}");
            }
            // Writes outside Entering/Active are restore writes: they carry ORIGINAL values only
            if !matches!(phase_before, Phase::Entering | Phase::Active) {
                for v in &new_writes {
                    assert!(is_orig(v, &orig_before), "{ctx}: studio write {v:?} while {phase_before:?}");
                }
                if phase_before == Phase::Closed {
                    assert!(new_writes.is_empty(), "{ctx}");
                }
            }
            // only planned (ledger) facets are ever written
            if matches!(phase_before, Phase::Entering | Phase::Active | Phase::Leaving | Phase::Yielded | Phase::Failed) {
                for v in &new_writes {
                    assert!(planned_before.contains(&v.facet()), "{ctx}: wrote {:?} not in plan {planned_before:?}", v.facet());
                }
            }
            // restore never writes when ACTUAL already equals the value being written
            if matches!(phase_before, Phase::Leaving | Phase::Failed | Phase::Yielded) {
                for (v, prev) in &rig.w.write_prev[prev_len..] {
                    assert!(!values_match(v, prev), "{ctx}: redundant restore write {v:?}");
                }
            }
            // the original is never overwritten by studio values while a session lasts
            if phase_before != Phase::Closed && phase_after != Phase::Closed && phase_after != Phase::RecoveryRequired && !orig_before.is_empty() {
                // premise update: before the first world write the ORIGINAL pose may be re-captured (the player moved a
                // little since Open; recheck_before_teleport), never after
                let strip = |v: &[FacetValue]| v.iter().copied().filter(|x| x.facet() != Facet::Pose || !pose_recapturable).collect::<Vec<_>>();
                assert_eq!(strip(rig.m.originals()), strip(&orig_before), "{ctx}: original changed");
            }
            if was_open_input && phase_before == Phase::Closed && phase_after == Phase::Entering {
                session_orig = rig.m.originals().to_vec();
                max_planned = rig.m.studio_values().iter().map(|v| v.facet()).collect();
                pose_excused = false;
                initial = snap_before.clone();
                mutated.clear();
                touched.clear();
                // the captured originals equal what the world showed before the step (open does not write)
                for o in &session_orig {
                    assert!(values_match(o, &snap_before[&o.facet()]), "{ctx}");
                }
                assert!(new_writes.is_empty(), "{ctx}");
            }
            // the record exists whenever a session does (write-ahead), unless a fault switched us off
            if matches!(phase_after, Phase::Entering | Phase::Active | Phase::Leaving | Phase::Yielded | Phase::Failed | Phase::RecoveryRequired) {
                assert!(rig.s.rec.is_some() || false, "{ctx}: no record in {phase_after:?}");
            }
            // a completed restore: world equals ORIGINAL on every planned facet, record cleared
            if phase_after == Phase::Closed && phase_before != Phase::Closed {
                assert!(rig.s.rec.is_none(), "{ctx}: record left");
                assert!(rig.m.save_allowed(), "{ctx}");
                // (only facets a restore pass looked at in this step: after an earlier complete pass whose record removal
                // failed, later world changes by the game are not ours to undo)
                for f in max_planned.iter().filter(|f| touched.contains(*f) && new_calls.contains(&Call::Read(**f))) {
                    if *f == Facet::Pose && pose_excused {
                        continue;
                    }
                    let o = session_orig.iter().find(|v| v.facet() == *f).unwrap();
                    assert!(values_match(&rig.w.vals[f], o), "{ctx}: {f:?} = {:?}, original {o:?}", rig.w.vals[f]);
                }
                // facets outside the plan were never touched
                for f in Facet::ALL {
                    if !max_planned.contains(&f) {
                        assert!(values_match(&rig.w.vals[&f], &initial[&f]) || mutated.contains(&f), "{ctx}: unplanned {f:?} changed");
                    }
                }
            }
            if phase_after == Phase::Off {
                // keep the walk going: Off stays Off
                continue;
            }
        }
        // wind down: heal, resume, close; Off stays Off
        if rig.m.phase() == Phase::RecoveryRequired {
            // a session ended with something left alone (premise update): the record is kept until an explicit decision
            assert!(rig.s.rec.is_some(), "seed {seed}: record dropped in RecoveryRequired");
            rig.s.fail_clear = 0;
            rig.input(Input::DiscardRecovery);
            assert!(rig.s.rec.is_none(), "seed {seed}");
        }
        if rig.m.phase() != Phase::Off {
            rig.w.fail_write.clear();
            rig.w.not_ready_write.clear();
            rig.w.fault_write = None;
            rig.s.fail_clear = 0;
            rig.s.fail_save = 0;
            rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
            if rig.m.phase() == Phase::Yielded {
                rig.input(Input::Resume);
            }
            rig.input(Input::Close);
            for _ in 0..10 {
                rig.tick();
            }
            if rig.m.phase() == Phase::Yielded {
                rig.input(Input::Resume);
                rig.input(Input::Close);
                for _ in 0..10 {
                    rig.tick();
                }
            }
            if rig.m.phase() == Phase::RecoveryRequired {
                // premise update: the wind-down restore left a facet alone; only the explicit decision clears the record
                assert!(rig.s.rec.is_some(), "seed {seed}: record dropped in RecoveryRequired");
                rig.input(Input::DiscardRecovery);
            }
            assert_eq!(rig.m.phase(), Phase::Closed, "seed {seed}: wind down");
            assert!(rig.s.rec.is_none(), "seed {seed}");
        } else {
            // an Off session leaves either a verified restore or a record that start-up recovery can use
            rig.w.fail_write.clear();
            rig.w.not_ready_write.clear();
            rig.w.fault_write = None;
            rig.s.fail_clear = 0;
            rig.s.fail_load = 0;
            rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
            let mut m2 = StudioWorld::new(cfg());
            let t = rig.t + 1;
            let before: BTreeMap<_, _> = rig.w.snapshot();
            let rep = m2.recover(&mut rig.w, &mut rig.s, t, 10_000_000);
            match rep.outcome {
                RecoverOutcome::NoRecord | RecoverOutcome::Restored(_) | RecoverOutcome::Cleared(_) => assert!(rig.s.rec.is_none(), "seed {seed}"),
                // premise update: a world the game changed after the crash (player moved, clock moved on) is unresolved,
                // not silently overwritten or cleared: the record is kept, unresolved facets are untouched, and only the
                // explicit discard removes it
                RecoverOutcome::RecoveryRequired(info) => {
                    assert!(rig.s.rec.is_some(), "seed {seed}: record dropped");
                    assert_eq!(m2.phase(), Phase::RecoveryRequired, "seed {seed}");
                    for f in &info.unresolved {
                        assert_eq!(rig.w.vals[f], before[f], "seed {seed}: unresolved {f:?} was written");
                    }
                    let t = rig.t + 2;
                    m2.input(Input::DiscardRecovery, &mut rig.w, &mut rig.s, t);
                    assert!(rig.s.rec.is_none(), "seed {seed}");
                    assert_eq!(m2.phase(), Phase::Closed, "seed {seed}");
                }
                o => panic!("seed {seed}: recover {o:?}"),
            }
        }
    }
    for p in ["Closed", "Entering", "Active", "Leaving", "Yielded", "Failed", "Off"] {
        assert!(seen.contains(p), "walk never reached {p}: {seen:?}");
    }
}

#[test]
fn a_missing_resume_after_a_loading_screen_cannot_leave_the_player_staged_for_ever() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    assert_eq!(rig.m.phase(), Phase::Yielded);
    let n = rig.w.log.len();
    // no Resume ever arrives: nothing is touched while the lease runs...
    for _ in 0..(LOADING_LEASE_MS / 100 - 20) {
        rig.tick();
    }
    assert_eq!(rig.m.phase(), Phase::Yielded);
    assert!(!rig.w.log[n..].iter().any(|c| matches!(c, Call::Write(_))), "no writes before the lease ends");
    // ...then the machine resumes by itself (the world answers and the subject is the same)
    for _ in 0..60 {
        rig.tick();
    }
    assert_ne!(rig.m.phase(), Phase::Yielded, "the lease ended the yield");
}

#[test]
fn the_lease_resume_still_restores_when_the_subject_changed_during_the_loading_screen() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.irq(Interrupt::LoadingScreen);
    rig.w.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 77 });
    for _ in 0..(LOADING_LEASE_MS / 100 + 60) {
        rig.tick();
    }
    assert_eq!(rig.m.phase(), Phase::Closed, "restored and closed");
    assert!(rig.s.rec.is_none());
}

// ---- arbitrary models: WHO (protagonist, Unknown when not evidenced) is separate from WHAT (raw model key) ----

use cac_core::WorldProtagonist as WP;

const ARBITRARY: u64 = 0x1234_5678_9abc_def0;

fn subj(p: WP, k: u64) -> Subject {
    Subject { protagonist: p, model_key: k }
}

#[test]
fn studio_opens_with_an_arbitrary_model_and_unknown_protagonist() {
    let mut rig = Rig::new();
    rig.w.subject = Ok(subj(WP::Unknown, ARBITRARY));
    rig.enter(MOVE_ENV);
    assert_eq!(rig.m.phase(), Phase::Active);
    assert_eq!(rig.s.rec.as_ref().unwrap().subject, subj(WP::Unknown, ARBITRARY));
    rig.input(Input::Close);
    assert_world_original(&rig.w, &[]);
}

#[test]
fn both_protagonists_open_with_any_model_key() {
    for p in [WP::Lucia, WP::Jason] {
        let mut rig = Rig::new();
        rig.w.subject = Ok(subj(p, ARBITRARY));
        rig.enter(MOVE_ENV);
        assert_eq!(rig.s.rec.as_ref().unwrap().subject, subj(p, ARBITRARY));
        rig.input(Input::Close);
        assert_world_original(&rig.w, &[]);
    }
}

#[test]
fn model_change_mid_session_with_unknown_protagonist_ends_it_through_safe_restore() {
    let mut rig = Rig::new();
    rig.w.subject = Ok(subj(WP::Unknown, ARBITRARY));
    rig.enter(MOVE_ENV);
    rig.w.subject = Ok(subj(WP::Unknown, ARBITRARY + 1));
    let ev = rig.tick();
    assert!(ev.contains(&StudioEvent::SubjectChanged));
    assert_eq!(rig.m.phase(), Phase::Yielded);
    let ev = rig.tick();
    assert!(ev.contains(&StudioEvent::Restored), "{ev:?}");
    assert_world_original(&rig.w, &[]);
    assert!(rig.s.rec.is_none());
}

#[test]
fn protagonist_change_with_the_same_key_is_detected() {
    let mut rig = Rig::new();
    rig.w.subject = Ok(subj(WP::Unknown, ARBITRARY));
    rig.enter(MOVE_ENV);
    rig.w.subject = Ok(subj(WP::Lucia, ARBITRARY));
    let ev = rig.tick();
    assert!(ev.contains(&StudioEvent::SubjectChanged));
    assert_eq!(rig.m.phase(), Phase::Yielded);
}

#[test]
fn unidentifiable_subject_in_a_session_ends_it_safely_not_as_loading() {
    let mut rig = Rig::new();
    rig.enter(MOVE_ENV);
    rig.w.subject = Err(WorldError::Unsupported);
    let ev = rig.tick();
    assert!(ev.contains(&StudioEvent::SubjectChanged), "{ev:?}");
    let ev = rig.tick();
    assert!(ev.contains(&StudioEvent::Restored), "{ev:?}");
    assert_world_original(&rig.w, &[]);
}

#[test]
fn open_refusal_text_tells_unreadable_from_unsupported() {
    let mut rig = Rig::new();
    rig.w.subject = Err(WorldError::NotReady);
    let ev = rig.open(MOVE_ENV);
    assert!(format!("{ev:?}").contains("Could not read the character model"), "{ev:?}");
    rig.w.subject = Err(WorldError::Unsupported);
    let ev = rig.open(MOVE_ENV);
    assert!(format!("{ev:?}").contains("This character model is not supported"), "{ev:?}");
    assert!(!format!("{ev:?}").contains("not available"));
}

#[test]
fn recovery_for_an_arbitrary_model_is_not_deferred_and_compares_by_protagonist_and_key() {
    let mut rig = crashed_rig(MOVE_ENV, 6);
    // the record was written for the default subject; the same subject (arbitrary model, Unknown) restores
    let mut rec = rig.s.rec.clone().unwrap();
    rec.subject = subj(WP::Unknown, ARBITRARY);
    rig.s.rec = Some(rec);
    rig.w.subject = Ok(subj(WP::Unknown, ARBITRARY));
    let t = rig.t + 5_000;
    let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(_)), "{:?}", r.outcome);
    assert_world_original(&rig.w, &[]);
    // a different protagonist or key is kept, not restored
    for other in [subj(WP::Lucia, ARBITRARY), subj(WP::Unknown, ARBITRARY + 1)] {
        let mut rig = crashed_rig(MOVE_ENV, 6);
        let mut rec = rig.s.rec.clone().unwrap();
        rec.subject = subj(WP::Unknown, ARBITRARY);
        rig.s.rec = Some(rec);
        rig.w.subject = Ok(other);
        let t = rig.t + 1;
        let r = rig.m.recover(&mut rig.w, &mut rig.s, t, 60_000);
        assert!(matches!(r.outcome, RecoverOutcome::RecoveryRequired(_)), "{:?}", r.outcome);
        assert!(rig.s.rec.is_some());
    }
}
