//! The Wardrobe Studio's state machine over the REAL durable file store: a crash and restart, a stale or corrupt
//! record, a failing disk. The world is a mock; the files are real but live only under the temp folder.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use cac_core::{RecoverOutcome, StudioConfig, StudioWorld, WorldInput, WorldPhase};
use cac_core::{Availability, CameraMode, Environment, Facet, FacetValue, FileRecordStore, GateInfo, Pose, World, WorldError, WorldSubject};

struct Mock {
    vals: BTreeMap<Facet, FacetValue>,
    writes: Vec<FacetValue>,
    subject: WorldSubject,
}

fn pose(x: f32) -> Pose {
    Pose { pos: [x, 200.0, 30.0], heading: 1.0 }
}

fn gates() -> GateInfo {
    GateInfo { player_present: Some(true), paused: Some(false), in_vehicle: Some(false), wanted_stars: Some(0), health_fraction: Some(1.0), loading: Some(false), cutscene: Some(false), mission: Some(false), interior_transition: Some(false), phone_open: Some(false), swimming: Some(false), ragdoll: Some(false) }
}

impl Mock {
    fn new() -> Mock {
        let mut vals = BTreeMap::new();
        vals.insert(Facet::Pose, FacetValue::Pose(pose(100.0)));
        vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 7, minute: 30, second: 0 });
        vals.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
        vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        vals.insert(Facet::Input, FacetValue::Input { blocked: false });
        vals.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
        Mock { vals, writes: vec![], subject: WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 2 } }
    }
}

impl World for Mock {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        Ok(self.subject)
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        self.writes.push(v);
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(gates())
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vw-worldfile-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn config() -> StudioConfig {
    StudioConfig {
        weather_clear_id: Some(0),
        studio_pose: Some(Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }),
        camera: Some(CameraMode::Studio { pos: [0.0, 0.0, 2.0], target: [0.0, 0.0, 1.0], fov_deg: 45.0 }),
        availability: |_| Availability::Available, // the moving path is locked in the product until a place is verified
    }
}

fn run(sw: &mut StudioWorld, w: &mut Mock, s: &mut FileRecordStore, input: WorldInput, now: u64) {
    let _ = sw.input(input, w, s, now);
}

fn settle(sw: &mut StudioWorld, w: &mut Mock, s: &mut FileRecordStore, mut now: u64) -> u64 {
    for _ in 0..40 {
        now += 16;
        run(sw, w, s, WorldInput::Tick, now);
    }
    now
}

#[test]
fn entering_writes_a_durable_record_before_the_first_world_write_and_closing_removes_it() {
    let dir = tmp("enter");
    let path = dir.join("villain-wear-world.rec");
    let mut s = FileRecordStore::new(path.clone(), 0xAAAA);
    let mut w = Mock::new();
    let mut sw = StudioWorld::new(config());
    run(&mut sw, &mut w, &mut s, WorldInput::Open(Environment::CharacterStudio), 1000);
    assert!(path.exists(), "the record is on disk");
    assert!(w.writes.is_empty(), "before any world write");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("villain-wear-world 1\n") && text.contains("\nend "));
    let now = settle(&mut sw, &mut w, &mut s, 1000);
    assert_eq!(sw.phase(), WorldPhase::Active);
    assert!(path.exists());
    run(&mut sw, &mut w, &mut s, WorldInput::Close, now + 16);
    settle(&mut sw, &mut w, &mut s, now + 16);
    assert_eq!(sw.phase(), WorldPhase::Closed);
    assert!(!path.exists(), "a completed restore clears the record");
    assert_eq!(w.vals[&Facet::Pose], FacetValue::Pose(pose(100.0)));
    assert_eq!(w.vals[&Facet::Clock], FacetValue::Clock { frozen: false, hour: 7, minute: 30, second: 0 });
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_crash_mid_studio_is_recovered_at_the_next_start_but_only_from_an_earlier_run() {
    let dir = tmp("crash");
    let path = dir.join("villain-wear-world.rec");
    let mut w = Mock::new();
    {
        // run 1: enter, then the process dies (nothing is closed or dropped cleanly)
        let mut s = FileRecordStore::new(path.clone(), 0x1111);
        let mut sw = StudioWorld::new(config());
        run(&mut sw, &mut w, &mut s, WorldInput::Open(Environment::CharacterStudio), 1000);
        settle(&mut sw, &mut w, &mut s, 1000);
        assert_eq!(sw.phase(), WorldPhase::Active);
        assert_eq!(w.vals[&Facet::Pose], FacetValue::Pose(Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }));
    }
    assert!(path.exists());
    // the same run looking at its own record: not a crash, nothing is restored
    let mut same = FileRecordStore::new(path.clone(), 0x1111);
    let mut sw0 = StudioWorld::new(config());
    let r = sw0.recover(&mut w, &mut same, 5000, 3_600_000);
    assert_eq!(r.outcome, RecoverOutcome::NoRecord);
    assert!(path.exists());
    // run 2: the next start restores the world from the file
    let mut s2 = FileRecordStore::new(path.clone(), 0x2222);
    let mut sw2 = StudioWorld::new(config());
    let r = sw2.recover(&mut w, &mut s2, 5000, 3_600_000);
    assert!(matches!(r.outcome, RecoverOutcome::Restored(_)), "{:?}", r.outcome);
    assert_eq!(w.vals[&Facet::Pose], FacetValue::Pose(pose(100.0)), "the player is back where they were");
    assert_eq!(w.vals[&Facet::Clock], FacetValue::Clock { frozen: false, hour: 7, minute: 30, second: 0 });
    assert!(!path.exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_stale_record_is_kept_without_writing_anything_to_the_world() {
    // premise update: a stale record is kept (RecoveryRequired) instead of silently cleared; still no write, no teleport
    let dir = tmp("stale");
    let path = dir.join("villain-wear-world.rec");
    let mut w = Mock::new();
    {
        let mut s = FileRecordStore::new(path.clone(), 1);
        let mut sw = StudioWorld::new(config());
        run(&mut sw, &mut w, &mut s, WorldInput::Open(Environment::CharacterStudio), 1000);
        settle(&mut sw, &mut w, &mut s, 1000);
    }
    let before = w.writes.len();
    let mut s2 = FileRecordStore::new(path.clone(), 2);
    let mut sw2 = StudioWorld::new(config());
    let r = sw2.recover(&mut w, &mut s2, 1000 + 10 * 3_600_000, 3_600_000);
    assert!(matches!(r.outcome, RecoverOutcome::RecoveryRequired(_)), "{:?}", r.outcome);
    assert_eq!(w.writes.len(), before, "a stale record never teleports anyone");
    assert!(path.exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_corrupt_or_truncated_record_is_an_error_left_on_disk_and_writes_nothing() {
    let dir = tmp("corrupt");
    let path = dir.join("villain-wear-world.rec");
    let mut w = Mock::new();
    {
        let mut s = FileRecordStore::new(path.clone(), 1);
        let mut sw = StudioWorld::new(config());
        run(&mut sw, &mut w, &mut s, WorldInput::Open(Environment::CharacterStudio), 1000);
        settle(&mut sw, &mut w, &mut s, 1000);
    }
    let good = fs::read(&path).unwrap();
    for cut in [good.len() / 2, good.len() - 5, 3] {
        fs::write(&path, &good[..cut]).unwrap();
        let before = w.writes.len();
        let mut s2 = FileRecordStore::new(path.clone(), 2);
        let mut sw2 = StudioWorld::new(config());
        let r = sw2.recover(&mut w, &mut s2, 2000, 3_600_000);
        assert!(matches!(r.outcome, RecoverOutcome::StoreError(_)), "cut {cut}: {:?}", r.outcome);
        assert_eq!(w.writes.len(), before, "a damaged record is never acted on");
        assert!(path.exists(), "and not deleted");
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn if_the_record_cannot_be_written_the_studio_does_not_enter_and_nothing_is_written_to_the_world() {
    let dir = tmp("nodisk");
    // the parent folder does not exist: the atomic write fails
    let path = dir.join("missing").join("villain-wear-world.rec");
    let mut s = FileRecordStore::new(path, 1);
    let mut w = Mock::new();
    let mut sw = StudioWorld::new(config());
    run(&mut sw, &mut w, &mut s, WorldInput::Open(Environment::CharacterStudio), 1000);
    settle(&mut sw, &mut w, &mut s, 1000);
    assert!(w.writes.is_empty(), "no world write without a durable record");
    assert_ne!(sw.phase(), WorldPhase::Active);
    let _ = fs::remove_dir_all(dir);
}
