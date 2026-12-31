//! Adversarial tester 3: durable record + crash sweeps + machine lifecycle abuse. Host only, files under temp dirs.
//! Tests marked #[ignore = "BUG: ..."] are reproducers of defects in the code as it stood when written.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use cac_core::world_machine::{LOADING_LEASE_MS, POSE_NEAR, RESTORE_TRIES};
use cac_core::worldrec::{checksum, MAX_FILE};
use cac_core::{
    values_match, Availability, CameraMode, Environment, Facet, FacetValue, FileRecordStore, GateInfo, MachineRecord, MemoryRecordStore, Pose, RecordStore, RecoverOutcome, StudioConfig,
    StudioEvent, StudioWorld, World, WorldError, WorldInput, WorldInterrupt, WorldPhase, WorldSubject,
};

// ---------------------------------------------------------------------------------------------- harness

#[derive(Default)]
struct Kill {
    budget: Option<usize>,
    used: usize,
    died: bool,
}
impl Kill {
    fn effect(&mut self) -> bool {
        if let Some(b) = self.budget {
            if self.used >= b {
                self.died = true;
                return false;
            }
        }
        self.used += 1;
        true
    }
}
type K = Rc<RefCell<Kill>>;
fn kill(budget: Option<usize>) -> K {
    Rc::new(RefCell::new(Kill { budget, used: 0, died: false }))
}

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

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    subject: Result<WorldSubject, WorldError>,
    gates: GateInfo,
    gate_err: Option<WorldError>,
    fail_write: BTreeMap<Facet, u32>,
    kill: K,
    writes: Vec<FacetValue>,
}
impl W {
    fn new() -> W {
        W::with(originals(), kill(None))
    }
    fn with(vals: BTreeMap<Facet, FacetValue>, kill: K) -> W {
        W { vals, subject: Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 }), gates: calm(), gate_err: None, fail_write: BTreeMap::new(), kill, writes: vec![] }
    }
    fn set_pose_x(&mut self, x: f32) {
        self.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [x, 500.0, 50.0], heading: 0.0 }));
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
        self.subject.clone()
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        if let Some(n) = self.fail_write.get_mut(&v.facet()) {
            if *n > 0 {
                *n -= 1;
                return Err(WorldError::Refused("no"));
            }
        }
        if !self.kill.borrow_mut().effect() {
            return Ok(()); // the process is dead: this write never happened
        }
        self.writes.push(v);
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        match &self.gate_err {
            Some(e) => Err(e.clone()),
            None => Ok(self.gates.clone()),
        }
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

fn cfg() -> StudioConfig {
    StudioConfig {
        weather_clear_id: Some(0),
        studio_pose: Some(studio_pose()),
        camera: Some(CameraMode::Studio { pos: [1.0, 2.0, 3.0], target: [4.0, 5.0, 6.0], fov_deg: 40.0 }),
        availability: |_| Availability::Available,
    }
}

fn tmpdir(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("vw-adv3-{}-{}-{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

struct Sess<S: RecordStore> {
    sw: StudioWorld,
    w: W,
    s: S,
    t: u64,
}
impl<S: RecordStore> Sess<S> {
    fn input(&mut self, i: WorldInput) -> Vec<StudioEvent> {
        self.t += 100;
        self.sw.input(i, &mut self.w, &mut self.s, self.t)
    }
    fn at(&mut self, i: WorldInput, t: u64) -> Vec<StudioEvent> {
        self.t = t;
        self.sw.input(i, &mut self.w, &mut self.s, t)
    }
    fn tick(&mut self) -> Vec<StudioEvent> {
        self.input(WorldInput::Tick)
    }
    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }
    fn irq(&mut self, i: WorldInterrupt) -> Vec<StudioEvent> {
        self.input(WorldInput::Interrupt(i))
    }
    fn enter(&mut self, env: Environment) {
        let e = self.input(WorldInput::Open(env));
        assert_eq!(self.sw.phase(), WorldPhase::Entering, "open: {:?}", e);
        self.ticks(12);
        assert_eq!(self.sw.phase(), WorldPhase::Active);
    }
    fn dead(&self) -> bool {
        self.w.kill.borrow().died
    }
}
fn mem_sess() -> Sess<MemoryRecordStore> {
    Sess { sw: StudioWorld::new(cfg()), w: W::new(), s: MemoryRecordStore::default(), t: 10_000 }
}

fn refused(ev: &[StudioEvent]) -> bool {
    ev.iter().any(|e| matches!(e, StudioEvent::Refused(_)))
}

// ---------------------------------------------------------------------------------------------- crash sweeps

/// Open, optionally have the game overwrite the clock, close; killing the process after `budget` effects (world
/// writes and record save/clear). Returns (world values left behind, effects used, dir).
fn crashed_run(env: Environment, budget: Option<usize>, drift: bool, dir: &PathBuf) -> (BTreeMap<Facet, FacetValue>, usize) {
    let k = kill(budget);
    let path = dir.join("rec");
    let store = KStore { inner: FileRecordStore::new(path, 1), kill: k.clone() };
    let mut s = Sess { sw: StudioWorld::new(cfg()), w: W::with(originals(), k.clone()), s: store, t: 10_000 };
    s.input(WorldInput::Open(env));
    for _ in 0..12 {
        if s.dead() {
            break;
        }
        s.tick();
    }
    if drift && !s.dead() {
        s.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 13, minute: 0, second: 0 });
        s.w.vals.insert(Facet::Weather, FacetValue::Weather { id: 9, locked: false });
        s.tick();
        s.input(WorldInput::Tick);
    }
    if !s.dead() {
        s.input(WorldInput::Close);
    }
    for _ in 0..12 {
        if s.dead() {
            break;
        }
        s.tick();
    }
    let used = k.borrow().used;
    (s.w.vals.clone(), used)
}

fn recover_after_crash(env_vals: BTreeMap<Facet, FacetValue>, dir: &PathBuf) -> (RecoverOutcome, BTreeMap<Facet, FacetValue>, bool) {
    let mut w = W::with(env_vals, kill(None));
    let mut s = FileRecordStore::new(dir.join("rec"), 2);
    let mut sw = StudioWorld::new(cfg());
    let r = sw.recover(&mut w, &mut s, 100_000, 3_600_000);
    (r.outcome, w.vals.clone(), dir.join("rec").exists())
}

fn sweep(env: Environment, drift: bool) -> Vec<String> {
    let probe = tmpdir("probe");
    let (_, total) = crashed_run(env, None, drift, &probe);
    assert!(total >= 8, "sanity: a full session has effects");
    let mut bad = vec![];
    for k in 0..=total {
        let dir = tmpdir("k");
        let (vals, _) = crashed_run(env, Some(k), drift, &dir);
        let before_recovery = vals.clone();
        let (out, after, exists) = recover_after_crash(vals, &dir);
        let w = W::with(after.clone(), kill(None));
        let mut why = vec![];
        match &out {
            // premise update (game-drift sweeps only): a facet the GAME changed after the crash (matches neither original nor
            // studio value) is left alone and reported, never silently overwritten or dropped; the record is kept.
            RecoverOutcome::RecoveryRequired(info) if drift => {
                if !exists {
                    why.push("RecoveryRequired but the record is gone".into());
                }
                for f in &info.unresolved {
                    if !matches!(f, Facet::Clock | Facet::Weather) {
                        why.push(format!("{f:?} unresolved but it was never drifted"));
                    }
                    if after[f] != before_recovery[f] {
                        why.push(format!("unresolved {f:?} was written by recovery"));
                    }
                }
                let rest: Vec<Facet> = Facet::ALL.iter().copied().filter(|f| !info.unresolved.contains(f)).collect();
                if let Err(e) = w.is_original(&rest) {
                    why.push(format!("a verifiable facet was not restored: {e}"));
                }
            }
            _ => {
                if let Err(e) = w.is_original(&Facet::ALL) {
                    why.push(format!("world not original after recover: {e}"));
                }
                if exists && !matches!(out, RecoverOutcome::StoreError(_)) {
                    why.push("record still on disk".into());
                }
                if matches!(out, RecoverOutcome::StoreError(_) | RecoverOutcome::Failed(_) | RecoverOutcome::Deferred(_) | RecoverOutcome::RecoveryRequired(_)) {
                    why.push(format!("outcome {:?}", out));
                }
            }
        }
        if !why.is_empty() {
            bad.push(format!("kill after effect {k}/{total}: {} (outcome {:?})", why.join("; "), out));
        }
        let _ = fs::remove_dir_all(dir);
    }
    let _ = fs::remove_dir_all(probe);
    bad
}

#[test]
fn crash_at_every_effect_in_place_studio_recovers_to_original() {
    let bad = sweep(Environment::CurrentLocation, false);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn crash_at_every_effect_in_place_studio_with_game_drift_recovers_to_original() {
    let bad = sweep(Environment::CurrentLocation, true);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn crash_at_every_effect_moving_studio_recovers_to_original() {
    let bad = sweep(Environment::CharacterStudio, false);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn crash_at_every_effect_moving_studio_with_game_drift_recovers_to_original() {
    let bad = sweep(Environment::CharacterStudio, true);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn crash_mid_save_leaves_new_file_garbage_that_never_matters() {
    let dir = tmpdir("newgarbage");
    let p = dir.join("rec");
    // only a half-written temp sibling exists (crash before rename)
    fs::write(dir.join("rec.new"), b"villain-wear-world 1\nprotagonist 00").unwrap();
    let mut w = W::new();
    let mut s = FileRecordStore::new(p.clone(), 2);
    let r = StudioWorld::new(cfg()).recover(&mut w, &mut s, 1000, 3_600_000);
    assert_eq!(r.outcome, RecoverOutcome::NoRecord);
    assert!(w.writes.is_empty());
    // a later session overwrites the temp file and enters normally, and closing removes both files
    let mut ss = Sess { sw: StudioWorld::new(cfg()), w: W::new(), s: FileRecordStore::new(p.clone(), 3), t: 10_000 };
    ss.enter(Environment::CurrentLocation);
    ss.input(WorldInput::Close);
    ss.ticks(12);
    assert_eq!(ss.sw.phase(), WorldPhase::Closed);
    assert!(!p.exists() && !dir.join("rec.new").exists());
    let _ = fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------- record corruption through the file store

fn machine_record(written: u64) -> MachineRecord {
    let mut o = originals();
    let mut staged = o.clone();
    staged.insert(Facet::Clock, FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
    let _ = &mut o;
    MachineRecord {
        version: 1,
        subject: WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 },
        originals: o.values().copied().collect(),
        ledger: vec![Facet::Clock, Facet::Input],
        environment: Environment::CurrentLocation,
        written_at_ms: written,
        studio_pose: None,
    }
}
fn staged_world() -> W {
    let mut w = W::new();
    w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
    w.vals.insert(Facet::Input, FacetValue::Input { blocked: true });
    w
}
fn put_record(dir: &PathBuf, boot: u64, written: u64) -> Vec<u8> {
    let mut s = FileRecordStore::new(dir.join("rec"), boot);
    s.save(&machine_record(written)).unwrap();
    fs::read(dir.join("rec")).unwrap()
}
fn reseal(body: &str) -> Vec<u8> {
    let mut t = body.to_string();
    t.push_str(&format!("end {:016x}\n", checksum(body.as_bytes())));
    t.into_bytes()
}
fn body_of(good: &[u8]) -> String {
    let s = String::from_utf8(good.to_vec()).unwrap();
    let i = s.rfind("end ").unwrap();
    s[..i].to_string()
}
fn recover_file(dir: &PathBuf, boot: u64, now: u64, max_age: u64) -> (RecoverOutcome, W) {
    let mut w = staged_world();
    let mut s = FileRecordStore::new(dir.join("rec"), boot);
    let r = StudioWorld::new(cfg()).recover(&mut w, &mut s, now, max_age);
    (r.outcome, w)
}

#[test]
fn valid_record_from_earlier_boot_restores_only_ledger() {
    let dir = tmpdir("valid");
    put_record(&dir, 1, 10_000);
    let (o, w) = recover_file(&dir, 2, 20_000, 3_600_000);
    assert!(matches!(o, RecoverOutcome::Restored(_)), "{:?}", o);
    assert!(w.is_original(&[Facet::Clock, Facet::Input]).is_ok());
    assert!(!dir.join("rec").exists());
}

#[test]
fn damaged_records_are_errors_kept_on_disk_and_never_acted_on() {
    let dir = tmpdir("damaged");
    let good = put_record(&dir, 1, 10_000);
    let body = body_of(&good);
    let mut cases: Vec<(String, Vec<u8>)> = vec![];
    cases.push(("zero length".into(), vec![]));
    cases.push(("one newline".into(), b"\n".to_vec()));
    for cut in 0..good.len() {
        cases.push((format!("truncated at {cut}"), good[..cut].to_vec()));
    }
    for i in 0..good.len() {
        let mut g = good.clone();
        g[i] ^= 0x01;
        cases.push((format!("bit flip at byte {i}"), g));
    }
    let mut big = good.clone();
    big.resize(MAX_FILE + 1, b'#');
    cases.push(("oversize by one byte".into(), big));
    cases.push(("oversize 1 MiB".into(), vec![b'x'; 1 << 20]));
    let mut wrong = body.clone();
    wrong.push_str("end 0000000000000000\n");
    cases.push(("wrong checksum".into(), wrong.into_bytes()));
    cases.push(("trailing junk after end".into(), { let mut g = good.clone(); g.extend_from_slice(b"x"); g }));
    cases.push(("future version 2 resealed".into(), reseal(&body.replacen("villain-wear-world 1", "villain-wear-world 2", 1))));
    cases.push(("version 0 resealed".into(), reseal(&body.replacen("villain-wear-world 1", "villain-wear-world 0", 1))));
    cases.push(("version u32::MAX resealed".into(), reseal(&body.replacen("villain-wear-world 1", "villain-wear-world 4294967295", 1))));
    cases.push(("duplicate facet resealed".into(), reseal(&format!("{body}facet input 0\n"))));
    cases.push(("duplicate ledger resealed".into(), reseal(&format!("{body}ledger input\n"))));
    cases.push(("ledger facet without original resealed".into(), reseal(&body.replace("facet input 0\n", ""))));
    cases.push(("crlf resealed".into(), reseal(&body.replace('\n', "\r\n"))));
    cases.push(("nan clock hour resealed".into(), reseal(&body.replace("facet clock running 8 30 0", "facet clock running 24 30 0"))));
    for (name, bytes) in cases {
        fs::write(dir.join("rec"), &bytes).unwrap();
        let (o, w) = recover_file(&dir, 2, 20_000, 3_600_000);
        // a case that happens to still be a valid record (cannot be, by the checksum) would restore: that is the failure
        assert!(matches!(o, RecoverOutcome::StoreError(_)), "{name}: {:?}", o);
        assert!(w.writes.is_empty(), "{name}: wrote to the world");
        assert!(dir.join("rec").exists(), "{name}: damaged record was deleted");
    }
}

#[test]
fn record_path_is_a_directory_or_unreadable() {
    let dir = tmpdir("isdir");
    fs::create_dir(dir.join("rec")).unwrap();
    let (o, w) = recover_file(&dir, 2, 20_000, 3_600_000);
    assert!(matches!(o, RecoverOutcome::StoreError(_)), "{:?}", o);
    assert!(w.writes.is_empty());
    // and a session cannot be entered over it: save fails, nothing written
    let mut s = Sess { sw: StudioWorld::new(cfg()), w: W::new(), s: FileRecordStore::new(dir.join("rec"), 3), t: 10_000 };
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(refused(&e), "{:?}", e);
    s.ticks(5);
    assert!(s.w.writes.is_empty());
    assert_eq!(s.sw.phase(), WorldPhase::Closed);
}

#[test]
fn same_boot_record_is_a_live_session_not_a_crash() {
    let dir = tmpdir("sameboot");
    put_record(&dir, 7, 10_000);
    let (o, w) = recover_file(&dir, 7, 20_000, 3_600_000);
    assert_eq!(o, RecoverOutcome::NoRecord);
    assert!(w.writes.is_empty());
    assert!(dir.join("rec").exists(), "own live record must stay");
}

#[test]
fn record_age_boundaries_and_future_timestamps() {
    let max = 3_600_000u64;
    let w0 = 1_000_000u64;
    for (now, expect_restore) in [(w0 + max, true), (w0 + max + 1, false), (w0, true), (w0 - 1, false), (0, false)] {
        let dir = tmpdir("age");
        put_record(&dir, 1, w0);
        let (o, w) = recover_file(&dir, 2, now, max);
        if expect_restore {
            assert!(matches!(o, RecoverOutcome::Restored(_)), "now {now}: {:?}", o);
        } else {
            // premise update: a stale or future-dated record is kept (RecoveryRequired), never silently removed
            assert!(matches!(o, RecoverOutcome::RecoveryRequired(_)), "now {now}: {:?}", o);
            assert!(w.writes.is_empty(), "now {now}");
            assert!(dir.join("rec").exists());
        }
    }
    // u64 extremes never overflow or panic
    for (written, now) in [(u64::MAX, u64::MAX), (u64::MAX, 0), (0, u64::MAX), (0, 0)] {
        let dir = tmpdir("ageext");
        put_record(&dir, 1, written);
        let (o, _) = recover_file(&dir, 2, now, u64::MAX);
        assert!(!matches!(o, RecoverOutcome::StoreError(_)), "{written}/{now}: {:?}", o);
    }
}

#[test]
fn recover_twice_and_recover_when_not_closed_are_inert() {
    let dir = tmpdir("twice");
    put_record(&dir, 1, 10_000);
    let mut w = staged_world();
    let mut s = FileRecordStore::new(dir.join("rec"), 2);
    let mut sw = StudioWorld::new(cfg());
    assert!(matches!(sw.recover(&mut w, &mut s, 20_000, 3_600_000).outcome, RecoverOutcome::Restored(_)));
    let n = w.writes.len();
    assert_eq!(sw.recover(&mut w, &mut s, 20_000, 3_600_000).outcome, RecoverOutcome::NoRecord);
    assert_eq!(w.writes.len(), n);
    // while a session is open recover is Skipped
    let mut ss = mem_sess();
    ss.enter(Environment::CurrentLocation);
    let r = ss.sw.recover(&mut ss.w, &mut ss.s, 50_000, 3_600_000);
    assert_eq!(r.outcome, RecoverOutcome::Skipped);
}

#[test]
fn recover_with_world_drifted_after_the_record() {
    // premise update: the clock moved on by the game (running, other time) matches neither the original nor the studio value:
    // recovery leaves it alone and reports it (RecoveryRequired, record kept) instead of overwriting it with the recorded original.
    let dir = tmpdir("drift");
    put_record(&dir, 1, 10_000);
    let mut w = W::new();
    w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 22, minute: 5, second: 5 });
    w.vals.insert(Facet::Weather, FacetValue::Weather { id: 8, locked: false });
    let mut s = FileRecordStore::new(dir.join("rec"), 2);
    let mut sw = StudioWorld::new(cfg());
    let r = sw.recover(&mut w, &mut s, 20_000, 3_600_000);
    assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.unresolved == vec![Facet::Clock]), "{:?}", r.outcome);
    // weather was not in the ledger: untouched; the drifted clock is untouched too
    assert_eq!(w.vals[&Facet::Weather], FacetValue::Weather { id: 8, locked: false });
    assert_eq!(w.vals[&Facet::Clock], FacetValue::Clock { frozen: false, hour: 22, minute: 5, second: 5 });
    assert!(w.writes.is_empty());
    assert!(dir.join("rec").exists());
    assert_eq!(sw.phase(), WorldPhase::RecoveryRequired);
}

#[test]
fn recover_other_character_or_model_changes_nothing() {
    for s in [WorldSubject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 10 }, WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 11 }, WorldSubject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 0 }] {
        let dir = tmpdir("subj");
        put_record(&dir, 1, 10_000);
        let mut w = staged_world();
        w.subject = Ok(s);
        let mut st = FileRecordStore::new(dir.join("rec"), 2);
        let r = StudioWorld::new(cfg()).recover(&mut w, &mut st, 20_000, 3_600_000);
        // premise update: another character's record is kept (RecoveryRequired), not silently cleared
        assert!(matches!(r.outcome, RecoverOutcome::RecoveryRequired(_)), "{:?}", r.outcome);
        assert!(w.writes.is_empty());
        assert!(dir.join("rec").exists());
    }
}

#[test]
fn recover_deferred_keeps_record_and_open_afterwards_must_not_clobber_it() {
    // recover could not ask the game (not ready): Deferred, record kept. If the studio is then opened before recover is retried,
    // the new session's ORIGINALs are the still-staged values and the old record is overwritten.
    let dir = tmpdir("deferred");
    put_record(&dir, 1, 10_000);
    let mut w = staged_world();
    w.subject = Err(WorldError::NotReady);
    let mut st = FileRecordStore::new(dir.join("rec"), 2);
    let mut sw = StudioWorld::new(cfg());
    let r = sw.recover(&mut w, &mut st, 20_000, 3_600_000);
    assert!(matches!(r.outcome, RecoverOutcome::Deferred(_)), "{:?}", r.outcome);
    assert!(dir.join("rec").exists());
    w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
    let mut s = Sess { sw, w, s: st, t: 30_000 };
    let ev = s.input(WorldInput::Open(Environment::CurrentLocation));
    if !refused(&ev) {
        s.ticks(12);
        s.input(WorldInput::Close);
        s.ticks(12);
    } else {
        // premise update: a refused Open leaves the kept record to the retried recover (the original test never retried it)
        s.t += 1000;
        let t = s.t;
        let r = s.sw.recover(&mut s.w, &mut s.s, t, 3_600_000);
        assert!(matches!(r.outcome, RecoverOutcome::Restored(_)), "{:?}", r.outcome);
    }
    assert!(s.w.is_original(&[Facet::Clock, Facet::Input]).is_ok(), "world left staged forever: {:?} {:?}", s.w.vals[&Facet::Clock], s.w.vals[&Facet::Input]);
}

#[test]
fn recover_with_unreadable_nan_player_position_must_not_restore() {
    let dir = tmpdir("nanpose");
    let mut st = FileRecordStore::new(dir.join("rec"), 1);
    let mut m = machine_record(10_000);
    m.studio_pose = Some(studio_pose());
    m.environment = Environment::CharacterStudio;
    st.save(&m).unwrap();
    let mut w = staged_world();
    w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [f32::NAN, 500.0, 50.0], heading: 0.0 }));
    let mut st2 = FileRecordStore::new(dir.join("rec"), 2);
    let r = StudioWorld::new(cfg()).recover(&mut w, &mut st2, 20_000, 3_600_000);
    assert!(!matches!(r.outcome, RecoverOutcome::Restored(_)), "{:?}", r.outcome);
    // premise update: the unreadable position is never written and the record is kept (RecoveryRequired, pose unresolved), but the
    // independently verifiable facets (clock, input: still at the studio value) are restored
    assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.unresolved == vec![Facet::Pose]), "{:?}", r.outcome);
    assert!(!w.writes.iter().any(|v| v.facet() == Facet::Pose), "wrote the pose with an unknown player position: {:?}", w.writes);
    assert!(w.is_original(&[Facet::Clock, Facet::Input]).is_ok());
    assert!(dir.join("rec").exists());
}

#[test]
fn recover_pose_boundary_is_four_units() {
    for (dx, restore) in [(3.99f32, true), (4.0, true), (4.01, false), (-4.01, false), (1.0e6, false), (f32::INFINITY, false)] {
        let dir = tmpdir("posebound");
        let mut st = FileRecordStore::new(dir.join("rec"), 1);
        let mut m = machine_record(10_000);
        m.studio_pose = Some(studio_pose());
        m.environment = Environment::CharacterStudio;
        st.save(&m).unwrap();
        let mut w = staged_world();
        w.set_pose_x(500.0 + dx);
        let mut st2 = FileRecordStore::new(dir.join("rec"), 2);
        let r = StudioWorld::new(cfg()).recover(&mut w, &mut st2, 20_000, 3_600_000);
        if restore {
            assert!(matches!(r.outcome, RecoverOutcome::Restored(_)), "dx {dx}: {:?}", r.outcome);
        } else {
            // premise update: far from the studio pose the record is kept (RecoveryRequired); the pose is never written and nobody is
            // teleported (the clock and input, still staged, are restored on their own)
            assert!(matches!(&r.outcome, RecoverOutcome::RecoveryRequired(i) if i.unresolved == vec![Facet::Pose]), "dx {dx}: {:?}", r.outcome);
            assert!(!w.writes.iter().any(|v| v.facet() == Facet::Pose), "dx {dx}");
            assert!(dir.join("rec").exists());
        }
    }
    assert_eq!(POSE_NEAR, 4.0);
}

// ---------------------------------------------------------------------------------------------- lifecycle abuse

#[test]
fn double_enter_in_every_phase_is_refused_and_changes_nothing() {
    let mut s = mem_sess();
    s.input(WorldInput::Open(Environment::CurrentLocation));
    let saves = s.s.saves;
    let orig = s.sw.originals().to_vec();
    // Entering
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(refused(&e));
    assert_eq!(s.sw.phase(), WorldPhase::Entering);
    s.ticks(12);
    // Active
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(refused(&e));
    // Yielded
    s.irq(WorldInterrupt::LoadingScreen);
    assert_eq!(s.sw.phase(), WorldPhase::Yielded);
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(refused(&e));
    assert_eq!(s.sw.phase(), WorldPhase::Yielded);
    assert_eq!(s.s.saves, saves, "no second record, so the originals cannot be re-captured from the staged world");
    assert_eq!(s.sw.originals(), &orig[..]);
    s.input(WorldInput::Resume);
    s.input(WorldInput::Close);
    s.ticks(12);
    assert_eq!(s.sw.phase(), WorldPhase::Closed);
    assert!(s.w.is_original(&Facet::ALL).is_ok());
}

#[test]
fn double_leave_in_every_phase_clears_exactly_once() {
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    s.s.fail_clear = 2; // keep the machine in Leaving for a few passes
    s.input(WorldInput::Close);
    assert_eq!(s.sw.phase(), WorldPhase::Leaving);
    for _ in 0..3 {
        s.input(WorldInput::Close);
    }
    s.irq(WorldInterrupt::SaveStarting);
    s.irq(WorldInterrupt::MenuShutdown);
    s.irq(WorldInterrupt::GameExit);
    s.ticks(10);
    assert_eq!(s.sw.phase(), WorldPhase::Closed);
    assert_eq!(s.s.clears, 1);
    let n = s.w.writes.len();
    for _ in 0..3 {
        s.input(WorldInput::Close);
        s.irq(WorldInterrupt::SaveStarting);
    }
    assert_eq!(s.w.writes.len(), n);
}

#[test]
fn enter_during_load_is_refused_with_no_record_and_no_writes() {
    for g in [
        GateInfo { loading: Some(true), ..calm() },
        GateInfo { paused: Some(true), ..calm() },
        GateInfo { player_present: Some(false), ..calm() },
        GateInfo { interior_transition: Some(true), ..calm() },
    ] {
        let mut s = mem_sess();
        s.w.gates = g;
        let e = s.input(WorldInput::Open(Environment::CurrentLocation));
        assert!(refused(&e));
        s.ticks(5);
        assert!(s.w.writes.is_empty() && s.s.rec.is_none() && s.s.saves == 0);
        assert_eq!(s.sw.phase(), WorldPhase::Closed);
    }
    for err in [WorldError::NotReady, WorldError::Refused("x")] {
        let mut s = mem_sess();
        s.w.subject = Err(err);
        let e = s.input(WorldInput::Open(Environment::CurrentLocation));
        assert!(refused(&e));
        assert!(s.w.writes.is_empty() && s.s.rec.is_none());
    }
}

#[test]
fn load_starting_at_every_entering_step_then_resume_always_ends_original_or_staged_never_half() {
    for step in 0..6 {
        for resume_not_ready in [0u32, 3] {
            let mut s = mem_sess();
            s.input(WorldInput::Open(Environment::CharacterStudio));
            for _ in 0..step {
                s.tick();
            }
            s.irq(WorldInterrupt::LoadingScreen);
            assert_eq!(s.sw.phase(), WorldPhase::Yielded, "step {step}");
            let n = s.w.writes.len();
            s.ticks(5);
            assert_eq!(s.w.writes.len(), n, "no studio write while a load is running (step {step})");
            for _ in 0..resume_not_ready {
                s.w.subject = Err(WorldError::NotReady);
                s.input(WorldInput::Resume);
                assert_eq!(s.sw.phase(), WorldPhase::Yielded);
            }
            s.w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
            s.input(WorldInput::Resume);
            s.ticks(12);
            // an entry interrupted by a load goes back out (was_entering): the world must be original and the record gone
            assert!(matches!(s.sw.phase(), WorldPhase::Closed), "step {step}: {:?}", s.sw.phase());
            assert!(s.w.is_original(&Facet::ALL).is_ok(), "step {step}");
            assert!(s.s.rec.is_none());
        }
    }
}

#[test]
fn resume_that_never_comes_lease_boundary() {
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    s.irq(WorldInterrupt::LoadingScreen);
    let t0 = 100_000;
    s.at(WorldInput::Tick, t0); // lease clock starts at the first tick
    assert_eq!(s.sw.phase(), WorldPhase::Yielded);
    s.at(WorldInput::Tick, t0 + LOADING_LEASE_MS - 1);
    assert_eq!(s.sw.phase(), WorldPhase::Yielded);
    s.at(WorldInput::Tick, t0 + LOADING_LEASE_MS);
    assert_eq!(s.sw.phase(), WorldPhase::Active, "lease expired: machine resumed by itself");
}

#[test]
fn lease_with_game_not_answering_then_answering_and_close_meanwhile() {
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    s.irq(WorldInterrupt::LoadingScreen);
    s.w.subject = Err(WorldError::NotReady);
    s.at(WorldInput::Tick, 100_000);
    s.input(WorldInput::Close); // pending_leave
    for i in 1..=5u64 {
        s.at(WorldInput::Tick, 100_000 + i * LOADING_LEASE_MS);
        assert_eq!(s.sw.phase(), WorldPhase::Yielded, "game silent: nothing may be written");
    }
    assert!(s.w.writes.len() <= 6, "no writes while the game does not answer");
    let n = s.w.writes.len();
    s.w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 });
    s.at(WorldInput::Tick, 100_000 + 6 * LOADING_LEASE_MS);
    s.ticks(10);
    assert_eq!(s.sw.phase(), WorldPhase::Closed);
    assert!(s.w.writes.len() > n);
    assert!(s.w.is_original(&Facet::ALL).is_ok());
}

#[test]
fn leave_while_yielded_for_pose_and_character_reasons() {
    // pose moved by the game
    let mut s = mem_sess();
    s.enter(Environment::CharacterStudio);
    s.w.set_pose_x(900.0);
    s.tick();
    assert_eq!(s.sw.phase(), WorldPhase::Yielded);
    s.input(WorldInput::Close);
    s.ticks(10);
    // premise update: the skipped position is unresolved: record kept, RecoveryRequired (never a silent Closed)
    assert_eq!(s.sw.phase(), WorldPhase::RecoveryRequired);
    assert!(s.s.rec.is_some());
    assert_eq!(s.w.vals[&Facet::Pose], FacetValue::Pose(Pose { pos: [900.0, 500.0, 50.0], heading: 0.0 }), "never teleport a player the game moved");
    assert!(s.w.is_original(&[Facet::Clock, Facet::Input, Facet::Entities, Facet::Camera, Facet::Weather]).is_ok());
    // another protagonist: no teleport either
    let mut s = mem_sess();
    s.enter(Environment::CharacterStudio);
    s.w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 20 });
    s.w.set_pose_x(123.0);
    s.tick();
    s.ticks(10);
    assert_eq!(s.sw.phase(), WorldPhase::RecoveryRequired); // premise update (see above)
    assert_eq!(s.w.vals[&Facet::Pose], FacetValue::Pose(Pose { pos: [123.0, 500.0, 50.0], heading: 0.0 }));
}

#[test]
fn pose_boundary_active_and_leaving() {
    for (dx, stays) in [(3.99f32, true), (4.0, true), (4.01, false)] {
        let mut s = mem_sess();
        s.enter(Environment::CharacterStudio);
        s.w.set_pose_x(500.0 + dx);
        s.tick();
        assert_eq!(s.sw.phase() == WorldPhase::Active, stays, "dx {dx}");
    }
    for (dx, written) in [(3.9f32, true), (4.5, false)] {
        let mut s = mem_sess();
        s.enter(Environment::CharacterStudio);
        s.w.set_pose_x(500.0 + dx);
        s.input(WorldInput::Close);
        s.ticks(10);
        // premise update: a position left alone (far) is unresolved: RecoveryRequired with the record kept
        assert_eq!(s.sw.phase(), if written { WorldPhase::Closed } else { WorldPhase::RecoveryRequired }, "dx {dx}");
        let back = values_match(&s.w.vals[&Facet::Pose], &FacetValue::Pose(pose(100.0)));
        assert_eq!(back, written, "dx {dx}");
    }
}

#[test]
fn resume_with_nan_player_position_must_not_continue_the_studio() {
    let mut s = mem_sess();
    s.enter(Environment::CharacterStudio);
    s.irq(WorldInterrupt::LoadingScreen);
    s.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [f32::NAN, f32::NAN, f32::NAN], heading: 0.0 }));
    s.input(WorldInput::Resume);
    assert_ne!(s.sw.phase(), WorldPhase::Active, "continued staging with an unknown player position");
}

#[test]
fn active_tick_with_nan_player_position_must_not_stay_silently_active() {
    let mut s = mem_sess();
    s.enter(Environment::CharacterStudio);
    s.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [f32::NAN, 0.0, 0.0], heading: 0.0 }));
    s.tick();
    assert_ne!(s.sw.phase(), WorldPhase::Active);
}

#[test]
fn infinite_and_huge_positions_count_as_far() {
    for x in [f32::INFINITY, f32::NEG_INFINITY, 3.0e38, -3.0e38] {
        let mut s = mem_sess();
        s.enter(Environment::CharacterStudio);
        s.w.set_pose_x(x);
        s.tick();
        assert_eq!(s.sw.phase(), WorldPhase::Yielded, "x {x}");
        s.ticks(5);
        // premise update: the position left alone is unresolved: RecoveryRequired, record kept
        assert_eq!(s.sw.phase(), WorldPhase::RecoveryRequired);
        assert!(s.s.rec.is_some());
        assert_eq!(s.w.vals[&Facet::Pose], FacetValue::Pose(Pose { pos: [x, 500.0, 50.0], heading: 0.0 }));
    }
}

#[test]
fn load_flapping_causes_no_extra_writes_when_nothing_drifted() {
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    let n = s.w.writes.len();
    for _ in 0..40 {
        s.irq(WorldInterrupt::LoadingScreen);
        s.irq(WorldInterrupt::LoadingScreen);
        s.input(WorldInput::Resume);
        s.input(WorldInput::Resume);
        s.tick();
    }
    assert_eq!(s.sw.phase(), WorldPhase::Active);
    assert_eq!(s.w.writes.len(), n);
    // a Resume with no load, in every non-yielded phase, is inert
    s.input(WorldInput::Close);
    s.ticks(10);
    let n = s.w.writes.len();
    s.input(WorldInput::Resume);
    assert_eq!(s.w.writes.len(), n);
}

#[test]
fn placeholder_model_at_resume_leaves_without_teleport_and_real_model_resumes() {
    // the placeholder ped has another model for a moment; resuming during it ends the studio (documented), after it resumes
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    s.irq(WorldInterrupt::LoadingScreen);
    s.w.subject = Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 999 });
    let ev = s.input(WorldInput::Resume);
    assert!(ev.contains(&StudioEvent::SubjectChanged));
    s.ticks(10);
    assert_eq!(s.sw.phase(), WorldPhase::Closed);
}

#[test]
fn clock_wraparound_original_is_restored_exactly() {
    for (h, m, sec) in [(23u8, 59u8, 59u8), (0, 0, 0), (23, 59, 0), (12, 0, 0)] {
        let mut s = mem_sess();
        let orig = FacetValue::Clock { frozen: false, hour: h, minute: m, second: sec };
        s.w.vals.insert(Facet::Clock, orig);
        s.enter(Environment::CurrentLocation);
        s.irq(WorldInterrupt::LoadingScreen);
        // the game overwrote the clock across midnight during the load
        s.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 0, minute: 0, second: 1 });
        s.input(WorldInput::Resume);
        assert_eq!(s.sw.phase(), WorldPhase::Active);
        assert_eq!(s.w.vals[&Facet::Clock], FacetValue::Clock { frozen: true, hour: 12, minute: 0, second: 0 });
        s.input(WorldInput::Close);
        s.ticks(10);
        assert_eq!(s.w.vals[&Facet::Clock], orig, "{h}:{m}:{sec}");
    }
}

#[test]
fn clock_original_with_invalid_time_refuses_entry_with_file_store() {
    for (h, m, sec) in [(24u8, 0u8, 0u8), (0, 60, 0), (0, 0, 60), (255, 255, 255)] {
        let dir = tmpdir("badclock");
        let mut s = Sess { sw: StudioWorld::new(cfg()), w: W::new(), s: FileRecordStore::new(dir.join("rec"), 1), t: 10_000 };
        s.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: h, minute: m, second: sec });
        let e = s.input(WorldInput::Open(Environment::CurrentLocation));
        assert!(refused(&e), "{h}:{m}:{sec} {:?}", e);
        s.ticks(5);
        assert!(s.w.writes.is_empty());
    }
}

#[test]
fn huge_and_nan_original_pose_refuses_entry_with_file_store() {
    for x in [f32::NAN, f32::INFINITY, 1.0e9, -100_000.5] {
        let dir = tmpdir("badpose");
        let mut s = Sess { sw: StudioWorld::new(cfg()), w: W::new(), s: FileRecordStore::new(dir.join("rec"), 1), t: 10_000 };
        s.w.vals.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [x, 0.0, 0.0], heading: 0.0 }));
        let e = s.input(WorldInput::Open(Environment::CharacterStudio));
        assert!(refused(&e), "x {x}: {:?}", e);
        s.ticks(5);
        assert!(s.w.writes.is_empty(), "x {x}");
    }
}

#[test]
fn record_store_failures_at_open_and_leave() {
    // save fails at open: refused, nothing written, retry succeeds
    let mut s = mem_sess();
    s.s.fail_save = 1;
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(refused(&e));
    s.ticks(3);
    assert!(s.w.writes.is_empty());
    s.enter(Environment::CurrentLocation);
    // clear fails every time: Failed with the world restored; a Close after healing finishes
    s.s.fail_clear = 100;
    s.input(WorldInput::Close);
    s.ticks(RESTORE_TRIES as usize + 2);
    assert_eq!(s.sw.phase(), WorldPhase::Failed);
    assert!(s.w.is_original(&Facet::ALL).is_ok());
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    assert!(refused(&e));
    s.s.fail_clear = 0;
    s.input(WorldInput::Close);
    s.ticks(3);
    assert_eq!(s.sw.phase(), WorldPhase::Closed);
    assert!(s.s.rec.is_none());
}

#[test]
fn read_only_directory_refuses_entry() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmpdir("ro");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(dir.join("probe"), b"x").is_ok() {
        // running as root: cannot make a directory read-only
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let mut s = Sess { sw: StudioWorld::new(cfg()), w: W::new(), s: FileRecordStore::new(dir.join("rec"), 1), t: 10_000 };
    let e = s.input(WorldInput::Open(Environment::CurrentLocation));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refused(&e));
    s.ticks(5);
    assert!(s.w.writes.is_empty());
}

#[test]
fn fault_restore_that_succeeds_but_cannot_clear_must_not_leave_a_stale_record() {
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    s.s.fail_clear = 1;
    s.irq(WorldInterrupt::Fault);
    assert_eq!(s.sw.phase(), WorldPhase::Off);
    assert!(s.w.is_original(&Facet::ALL).is_ok());
    assert!(s.s.rec.is_none(), "stale record kept after a successful restore; the next boot would re-apply old ORIGINALs over live state");
}

#[test]
fn two_sessions_racing_the_second_must_be_refused() {
    let mut a = mem_sess();
    a.enter(Environment::CurrentLocation);
    let mut b = StudioWorld::new(cfg());
    let ev = b.input(WorldInput::Open(Environment::CurrentLocation), &mut a.w, &mut a.s, a.t + 1);
    assert!(ev.iter().any(|e| matches!(e, StudioEvent::Refused(_))), "second session entered over the first: {:?}", ev);
}

#[test]
fn two_sessions_racing_end_state_is_at_least_not_worse_than_staged_when_second_is_closed_first() {
    // documents the current outcome: both enter; closing in either order leaves what? (asserts only that no panic and the record is gone)
    let mut a = mem_sess();
    a.enter(Environment::CurrentLocation);
    let mut b = StudioWorld::new(cfg());
    for i in 0..13u64 {
        b.input(WorldInput::Open(Environment::CurrentLocation), &mut a.w, &mut a.s, a.t + i);
        b.input(WorldInput::Tick, &mut a.w, &mut a.s, a.t + i);
    }
    b.input(WorldInput::Close, &mut a.w, &mut a.s, a.t + 100);
    for i in 0..10 {
        b.input(WorldInput::Tick, &mut a.w, &mut a.s, a.t + 101 + i);
    }
    a.input(WorldInput::Close);
    a.ticks(10);
    assert!(a.s.rec.is_none());
}

#[test]
fn vehicle_appearing_mid_session_ends_the_studio() {
    let mut s = mem_sess();
    s.enter(Environment::CurrentLocation);
    s.w.gates.in_vehicle = Some(true);
    s.ticks(5);
    assert_ne!(s.sw.phase(), WorldPhase::Active);
}

#[test]
fn vehicle_appearing_mid_session_moves_the_player_so_pose_ends_it() {
    // in a moving studio the vehicle's motion is caught by the pose check, at least
    let mut s = mem_sess();
    s.enter(Environment::CharacterStudio);
    s.w.gates.in_vehicle = Some(true);
    s.w.set_pose_x(560.0);
    s.ticks(12);
    // premise update: the vehicle moved the player (position unresolved): RecoveryRequired, record kept
    assert_eq!(s.sw.phase(), WorldPhase::RecoveryRequired);
    assert!(s.s.rec.is_some());
    assert!(s.w.is_original(&[Facet::Clock, Facet::Input, Facet::Entities, Facet::Camera]).is_ok());
}

// ---------------------------------------------------------------------------------------------- randomized chaos with invariants

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn staged_dirty(w: &W) -> bool {
    w.is_original(&[Facet::Input, Facet::Entities, Facet::Camera]).is_err()
}

fn chaos(seed: u64, env: Environment) -> Result<(), String> {
    let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut s = mem_sess();
    let mut off_at: Option<usize> = None;
    let base = WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 };
    let mut t = 10_000u64;
    for step in 0..80 {
        t += [50, 200, 700, 3_000, 61_000][r.below(5) as usize];
        let input = match r.below(24) {
            0 => Some(WorldInput::Open(env)),
            1 | 2 | 3 | 4 | 5 | 6 => Some(WorldInput::Tick),
            7 => Some(WorldInput::Close),
            8 => Some(WorldInput::Resume),
            9 => Some(WorldInput::Interrupt(WorldInterrupt::LoadingScreen)),
            10 => Some(WorldInput::Interrupt([WorldInterrupt::ModelChanged, WorldInterrupt::SaveStarting, WorldInterrupt::MissionStarted, WorldInterrupt::CutsceneStarted, WorldInterrupt::Death, WorldInterrupt::MenuShutdown][r.below(6) as usize])),
            11 if r.below(6) == 0 => Some(WorldInput::Interrupt(WorldInterrupt::Fault)),
            12 => { s.w.subject = if r.below(2) == 0 { Ok(base) } else { Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 + r.below(3) }) }; None }
            13 => { s.w.subject = if r.below(2) == 0 { Err(WorldError::NotReady) } else { Ok(base) }; None }
            14 => { s.w.set_pose_x([100.0, 500.0, 503.0, 900.0, f32::NAN][r.below(5) as usize]); None }
            15 => { s.w.vals.insert(Facet::Clock, FacetValue::Clock { frozen: r.below(2) == 0, hour: r.below(24) as u8, minute: 0, second: 0 }); None }
            16 => { s.w.vals.insert(Facet::Weather, FacetValue::Weather { id: r.below(4) as u32, locked: false }); None }
            17 => { s.w.gates = GateInfo { loading: Some(r.below(3) == 0), cutscene: Some(r.below(5) == 0), mission: Some(r.below(5) == 0), health_fraction: Some([1.0, 0.0, 0.1][r.below(3) as usize]), ..calm() }; None }
            18 => { s.s.fail_clear = r.below(3) as u32; None }
            19 => { s.s.fail_save = r.below(2) as u32; None }
            20 => { s.w.fail_write.insert(Facet::ALL[r.below(6) as usize], r.below(3) as u32); None }
            _ => Some(WorldInput::Tick),
        };
        let Some(i) = input else { continue };
        let writes_before = s.w.writes.len();
        let phase_before = s.sw.phase();
        s.t = t;
        s.sw.input(i, &mut s.w, &mut s.s, t);
        if phase_before == WorldPhase::Off && s.w.writes.len() != writes_before {
            return Err(format!("seed {seed} step {step}: game write after Off"));
        }
        if s.sw.phase() == WorldPhase::Off && off_at.is_none() {
            off_at = Some(step);
        }
        // write-ahead: whenever staged facets are in the world, the record is on disk (unless Off after a clean restore)
        if staged_dirty(&s.w) && s.s.rec.is_none() {
            return Err(format!("seed {seed} step {step}: staged world without a durable record (phase {:?}, input {:?})", s.sw.phase(), i));
        }
        if s.sw.save_allowed() && staged_dirty(&s.w) {
            return Err(format!("seed {seed} step {step}: save_allowed while staged"));
        }
    }
    // heal everything and settle
    s.w.subject = Ok(base);
    s.w.gates = calm();
    s.w.fail_write.clear();
    s.s.fail_clear = 0;
    s.s.fail_save = 0;
    s.w.set_pose_x(100.0);
    for _ in 0..3 {
        t += 61_000;
        s.sw.input(WorldInput::Resume, &mut s.w, &mut s.s, t);
        t += 61_000;
        s.sw.input(WorldInput::Close, &mut s.w, &mut s.s, t);
        for _ in 0..10 {
            t += 61_000;
            s.sw.input(WorldInput::Tick, &mut s.w, &mut s.s, t);
        }
    }
    match s.sw.phase() {
        WorldPhase::Closed => {
            if staged_dirty(&s.w) {
                return Err(format!("seed {seed}: Closed but world staged"));
            }
            if s.s.rec.is_some() {
                return Err(format!("seed {seed}: Closed but record remains"));
            }
        }
        WorldPhase::Off => {
            // recovery on the next start must finish the job
            if s.s.rec.is_some() {
                let mut sw2 = StudioWorld::new(cfg());
                let rep = sw2.recover(&mut s.w, &mut s.s, t, u64::MAX);
                if matches!(rep.outcome, RecoverOutcome::Restored(_)) && staged_dirty(&s.w) {
                    return Err(format!("seed {seed}: recovered but world staged"));
                }
            } else if staged_dirty(&s.w) {
                return Err(format!("seed {seed}: Off, no record, world staged"));
            }
        }
        // premise update: a restore that left a facet alone keeps the record until an explicit decision
        WorldPhase::RecoveryRequired => {
            if s.s.rec.is_none() {
                return Err(format!("seed {seed}: RecoveryRequired but the record was dropped"));
            }
        }
        p => return Err(format!("seed {seed}: stuck in {:?} after healing and Close", p)),
    }
    Ok(())
}

fn chaos_all(env: Environment) -> Vec<String> {
    (1..=400u64).filter_map(|sd| chaos(sd, env).err()).collect()
}

#[test]
fn chaos_in_place_studio_keeps_invariants() {
    let bad = chaos_all(Environment::CurrentLocation);
    assert!(bad.is_empty(), "{} failures, first: {}", bad.len(), bad[..bad.len().min(5)].join("\n"));
}

#[test]
fn chaos_moving_studio_keeps_invariants() {
    let bad = chaos_all(Environment::CharacterStudio);
    assert!(bad.is_empty(), "{} failures, first: {}", bad.len(), bad[..bad.len().min(5)].join("\n"));
}

#[allow(dead_code)]
fn _unused(_: BTreeSet<u8>) {}
