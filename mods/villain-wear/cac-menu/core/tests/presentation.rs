//! Host tests of the presentation layer: mock adapter with fault injection, adversarial restore cases.

use std::collections::BTreeMap;

use cac_core::presentation::mock::*;
use cac_core::presentation::*;
use cac_core::world::{Environment, Facet, FacetValue, Pose, Subject};
use cac_core::world_machine::{Interrupt, MemoryRecordStore, WorldRecord, LOADING_LEASE_MS, REASSERT_MAX, REASSERT_MS, RECORD_VERSION, RESTORE_TRIES};
use cac_core::FileRecordStore;

const DAY: u64 = 86_400_000;

fn cfg() -> PresentationConfig {
    PresentationConfig::all_on()
}
fn cfg_unverified() -> PresentationConfig {
    PresentationConfig { allow_unverified: true, ..PresentationConfig::all_on() }
}

struct Rig {
    p: Presentation,
    a: MockAdapter,
    s: MemoryRecordStore,
    t: u64,
    orig: BTreeMap<Facet, FacetValue>,
}

impl Rig {
    fn new(c: PresentationConfig, a: MockAdapter) -> Rig {
        let orig = a.vals.clone();
        Rig { p: Presentation::new(c), a, s: MemoryRecordStore::default(), t: 1_000, orig }
    }
    fn verified() -> Rig {
        Rig::new(cfg(), MockAdapter::verified())
    }
    fn cmd(&mut self, c: Command) -> Vec<PresentationEvent> {
        self.t += REASSERT_MS + 1;
        self.p.input(c, &mut self.a, &mut self.s, self.t)
    }
    fn ticks(&mut self, n: usize) -> Vec<PresentationEvent> {
        let mut v = Vec::new();
        for _ in 0..n {
            v.extend(self.cmd(Command::Tick));
        }
        v
    }
    fn enter(&mut self) {
        let ev = self.cmd(Command::Open);
        assert!(!ev.iter().any(|e| matches!(e, PresentationEvent::Refused(_))), "{ev:?}");
        self.ticks(12);
        assert_eq!(self.p.phase(), Phase::Active, "{:?}", self.p.facet_status());
    }
    fn settle(&mut self) {
        self.ticks(12);
    }
    fn world_is_original(&self) -> bool {
        self.a.vals == self.orig
    }
    fn assert_clean(&self) {
        assert_eq!(self.p.phase(), Phase::Closed);
        assert!(self.world_is_original(), "{:?} != {:?}", self.a.vals, self.orig);
        assert!(self.s.rec.is_none(), "record left");
        assert!(self.p.save_allowed());
        assert!(self.a.forbidden.is_empty());
        assert!(self.a.wardrobe_op_works());
    }
}

/// A facet that failed to enter is given back on its own (state Restored) and keeps the reason as its note.
fn assert_failed_alone(r: &Rig, f: Facet) {
    let st = r.p.facet_status().into_iter().find(|s| s.facet == f).unwrap();
    assert!(matches!(st.state, FacetState::Failed(_) | FacetState::Restored), "{st:?}");
    assert!(st.note.is_some(), "{st:?}");
}

fn clock(r: &Rig) -> FacetValue {
    r.a.vals[&Facet::Clock]
}

// ------------------------------------------------------------------ defaults and availability

#[test]
fn everything_defaults_off_and_writes_nothing() {
    let mut r = Rig::new(PresentationConfig::default(), MockAdapter::verified());
    let ev = r.cmd(Command::Open);
    assert!(matches!(ev[0], PresentationEvent::Refused(_)));
    // enabled but no facet requested
    let mut r = Rig::new(PresentationConfig { enabled: true, ..Default::default() }, MockAdapter::verified());
    assert!(matches!(r.cmd(Command::Open)[0], PresentationEvent::Refused(_)));
    assert_eq!(r.a.write_count, 0);
    assert_eq!(r.s.saves, 0);
}

#[test]
fn availability_is_evidence_based() {
    let mut a = MockAdapter::new();
    let av: BTreeMap<_, _> = availability(&mut a).into_iter().collect();
    assert!(matches!(av[&Facet::Clock], FacetAvailability::Unverified(_)));
    assert!(matches!(av[&Facet::Entities], FacetAvailability::Unverified(_)));
    assert!(matches!(av[&Facet::Input], FacetAvailability::Unverified(_)));
    match &av[&Facet::Weather] {
        FacetAvailability::Unsupported(r) => assert!(r.contains("clear")),
        o => panic!("{o:?}"),
    }
    let mut v = MockAdapter::verified();
    assert!(availability(&mut v).iter().all(|(_, x)| *x == FacetAvailability::Available));
    // verified support but no clear id: weather still unsupported
    v.clear_id = None;
    let av: BTreeMap<_, _> = availability(&mut v).into_iter().collect();
    assert!(matches!(av[&Facet::Weather], FacetAvailability::Unsupported(_)));
    // unreadable facet is unsupported even if the adapter claims support
    let mut v = MockAdapter::verified();
    v.unreadable.insert(Facet::Input);
    let av: BTreeMap<_, _> = availability(&mut v).into_iter().collect();
    assert!(matches!(av[&Facet::Input], FacetAvailability::Unsupported(_)));
    // read-only: no write at all
    assert_eq!(v.write_count, 0);
}

#[test]
fn unverified_facets_are_skipped_unless_allowed() {
    let mut r = Rig::new(cfg(), MockAdapter::new());
    let ev = r.cmd(Command::Open);
    assert!(matches!(ev[0], PresentationEvent::Refused(_)), "nothing verified, nothing staged");
    assert_eq!(r.a.write_count, 0);
    let mut r = Rig::new(cfg_unverified(), MockAdapter::new());
    r.enter();
    let st: BTreeMap<_, _> = r.p.facet_status().into_iter().map(|s| (s.facet, s)).collect();
    assert_eq!(st[&Facet::Clock].state, FacetState::Entered);
    assert!(matches!(st[&Facet::Clock].availability, FacetAvailability::Unverified(_)));
    // weather stays Unsupported even with allow_unverified: never written
    assert!(matches!(st[&Facet::Weather].state, FacetState::Skipped(_)));
    assert!(!r.a.writes.iter().any(|w| w.facet() == Facet::Weather));
    r.cmd(Command::Close);
    r.assert_clean();
}

// ------------------------------------------------------------------ clean paths

#[test]
fn clean_enter_and_exit_restores_everything() {
    let mut r = Rig::verified();
    r.enter();
    assert!(!r.p.save_allowed());
    assert_eq!(clock(&r), FacetValue::Clock { frozen: true, hour: 8, minute: 30, second: 0 }, "frozen at the current time, time not set");
    assert_eq!(r.a.vals[&Facet::Weather], FacetValue::Weather { id: 7, locked: true });
    assert_eq!(r.a.vals[&Facet::Entities], FacetValue::Entities { frozen: true, population_stopped: true });
    assert_eq!(r.a.vals[&Facet::Input], FacetValue::Input { blocked: true });
    // the game does not advance a frozen clock
    r.a.advance_clock(600);
    assert_eq!(clock(&r), FacetValue::Clock { frozen: true, hour: 8, minute: 30, second: 0 });
    let ev = r.cmd(Command::Close);
    assert!(ev.contains(&PresentationEvent::Restored));
    r.assert_clean();
}

#[test]
fn record_is_written_before_the_first_world_write() {
    let mut r = Rig::verified();
    r.cmd(Command::Open);
    assert_eq!(r.a.write_count, 0);
    let rec = r.s.rec.clone().expect("record");
    assert_eq!(rec.environment, Environment::CurrentLocation);
    assert!(rec.studio_pose.is_none());
    assert!(rec.ledger.iter().all(|f| may_write(*f)));
}

#[test]
fn failed_record_save_refuses_and_writes_nothing() {
    let mut r = Rig::verified();
    r.s.fail_save = 1;
    let ev = r.cmd(Command::Open);
    assert!(matches!(ev[0], PresentationEvent::Refused(_)));
    assert_eq!(r.a.write_count, 0);
    assert_eq!(r.p.phase(), Phase::Closed);
}

#[test]
fn clock_restore_keeps_current_time_and_clock_time_scale_untouched() {
    let mut r = Rig::verified();
    r.enter();
    // a load replaced the time of day while we were staged; leaving must not snap it back
    r.a.vals.insert(Facet::Clock, FacetValue::Clock { frozen: true, hour: 19, minute: 5, second: 9 });
    r.cmd(Command::Close);
    assert_eq!(clock(&r), FacetValue::Clock { frozen: false, hour: 19, minute: 5, second: 9 });
    assert_eq!(r.p.phase(), Phase::Closed);
}

#[test]
fn already_in_requested_state_is_not_touched_or_restored() {
    let mut a = MockAdapter::verified();
    a.vals.insert(Facet::Input, FacetValue::Input { blocked: true }); // someone else blocks input
    let mut r = Rig::new(cfg(), a);
    r.enter();
    assert_eq!(r.p.state_of(Facet::Input), Some(FacetState::Unchanged));
    assert!(!r.a.writes.iter().any(|w| w.facet() == Facet::Input));
    r.cmd(Command::Close);
    assert!(!r.a.writes.iter().any(|w| w.facet() == Facet::Input));
    r.assert_clean();
}

// ------------------------------------------------------------------ invariant

#[test]
fn only_owned_facets_may_be_written() {
    for f in Facet::ALL {
        assert_eq!(may_write(f), matches!(f, Facet::Clock | Facet::Weather | Facet::Entities | Facet::Input), "{f:?}");
    }
    assert!(!may_write(Facet::Pose) && !may_write(Facet::Camera));
    assert!(KEEP_RUNNING.contains(&"streaming") && KEEP_RUNNING.contains(&"wardrobe operations") && KEEP_RUNNING.contains(&"time scale"));
}

#[test]
fn rendering_streaming_and_wardrobe_stay_active_through_every_phase() {
    let mut r = Rig::verified();
    let check = |r: &Rig| {
        assert!(r.a.wardrobe_op_works(), "phase {:?}", r.p.phase());
        assert!(r.a.forbidden.is_empty());
        assert!(r.a.writes.iter().all(|w| may_write(w.facet())));
    };
    r.cmd(Command::Open);
    for _ in 0..10 {
        r.cmd(Command::Tick);
        check(&r);
    }
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    check(&r);
    r.a.load_reset();
    r.cmd(Command::Resume);
    r.ticks(8);
    check(&r);
    r.cmd(Command::Close);
    check(&r);
    // a facet failure and a drift fight keep the invariant too
    let mut r = Rig::verified();
    r.a.fight.insert(Facet::Input, FacetValue::Input { blocked: false });
    r.cmd(Command::Open);
    r.ticks(40);
    check(&r);
    r.cmd(Command::Close);
    check(&r);
}

#[test]
fn the_guard_refuses_forbidden_writes_even_from_a_record() {
    // a record naming Pose/Camera in its ledger is foreign and never restored by this layer
    let mut r = Rig::verified();
    let rec = WorldRecord {
        version: RECORD_VERSION,
        subject: Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 },
        originals: vec![FacetValue::Pose(Pose { pos: [1.0, 2.0, 3.0], heading: 0.0 })],
        ledger: vec![Facet::Pose],
        environment: Environment::CurrentLocation,
        written_at_ms: 500,
        studio_pose: None,
    };
    r.s.rec = Some(rec);
    let out = r.p.recover(&mut r.a, &mut r.s, 1_000, DAY).outcome;
    assert!(matches!(out, PresentationRecovery::Foreign(_)));
    assert_eq!(r.a.write_count, 0);
    assert!(r.s.rec.is_some());
}

// ------------------------------------------------------------------ independence

#[test]
fn facet_that_fails_to_enter_does_not_stop_the_others() {
    let mut r = Rig::verified();
    r.a.fail_writes.insert(Facet::Input);
    r.enter();
    assert_failed_alone(&r, Facet::Input);
    assert_eq!(r.p.state_of(Facet::Clock), Some(FacetState::Entered));
    assert_eq!(r.p.state_of(Facet::Entities), Some(FacetState::Entered));
    // the world input was never blocked
    assert_eq!(r.a.vals[&Facet::Input], FacetValue::Input { blocked: false });
    r.a.fail_writes.clear();
    r.cmd(Command::Close);
    r.assert_clean();
}

#[test]
fn facet_that_fails_to_restore_does_not_stop_the_others_and_retry_succeeds() {
    let mut r = Rig::verified();
    r.enter();
    r.a.fail_writes.insert(Facet::Entities);
    r.cmd(Command::Close);
    // others restored right away
    assert_eq!(r.p.state_of(Facet::Input), Some(FacetState::Restored));
    assert_eq!(r.p.state_of(Facet::Clock), Some(FacetState::Restored));
    assert_eq!(r.p.state_of(Facet::Weather), Some(FacetState::Restored));
    r.ticks(RESTORE_TRIES as usize + 2);
    assert_eq!(r.p.phase(), Phase::Failed);
    assert!(matches!(r.p.state_of(Facet::Entities), Some(FacetState::RestoreFailed(_))));
    assert!(r.s.rec.is_some(), "record kept");
    assert!(!r.p.save_allowed());
    assert!(r.p.status_text().to_lowercase().contains("entities"));
    // fault clears; Close retries
    r.a.fail_writes.clear();
    r.cmd(Command::Close);
    r.assert_clean();
}

#[test]
fn dropped_writes_are_detected_by_read_back() {
    let mut r = Rig::verified();
    r.a.drop_writes.insert(Facet::Clock);
    r.enter();
    assert_failed_alone(&r, Facet::Clock);
    assert!(matches!(r.p.state_of(Facet::Weather), Some(FacetState::Entered)));
    r.cmd(Command::Close);
    r.assert_clean();
}

#[test]
fn all_facets_failing_means_nothing_is_staged_and_the_world_is_untouched() {
    let mut r = Rig::verified();
    for f in OWNED_FACETS {
        r.a.drop_writes.insert(f);
    }
    r.cmd(Command::Open);
    let ev = r.ticks(15);
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::Refused(_))));
    r.settle();
    r.assert_clean();
}

// ------------------------------------------------------------------ error mid-entry and cancel

#[test]
fn nth_write_failure_during_entry_never_strands_the_world() {
    for n in 1..=12u64 {
        let mut r = Rig::verified();
        r.a.fail_on_nth_write = Some(n);
        r.cmd(Command::Open);
        r.ticks(20);
        r.cmd(Command::Close);
        r.settle();
        r.assert_clean();
    }
}

#[test]
fn fault_on_nth_write_switches_off_after_one_best_effort_restore() {
    for n in 1..=8u64 {
        let mut r = Rig::verified();
        r.a.fault_on_nth_write = Some(n);
        r.cmd(Command::Open);
        r.ticks(20);
        if r.p.phase() == Phase::Active {
            r.cmd(Command::Close);
        }
        r.settle();
        assert!(matches!(r.p.phase(), Phase::Off | Phase::Closed), "n={n} {:?}", r.p.phase());
        assert!(r.world_is_original(), "n={n}: {:?}", r.a.vals);
        assert!(r.p.save_allowed());
    }
}

#[test]
fn user_cancel_at_every_entry_step() {
    for steps in 0..8usize {
        let mut r = Rig::verified();
        r.cmd(Command::Open);
        r.ticks(steps);
        r.cmd(Command::Close);
        r.settle();
        r.assert_clean();
        let ev = r.cmd(Command::Close); // double exit
        assert!(ev.is_empty());
    }
}

#[test]
fn double_exit_is_a_read_only_no_op() {
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Close);
    let n = r.a.write_count;
    let saves = r.s.saves;
    for _ in 0..3 {
        assert!(r.cmd(Command::Close).is_empty());
        r.ticks(3);
    }
    assert_eq!(r.a.write_count, n);
    assert_eq!(r.s.saves, saves);
    r.assert_clean();
}

#[test]
fn exit_when_the_game_not_ready_waits_then_restores_without_burning_tries() {
    let mut r = Rig::verified();
    r.enter();
    r.a.not_ready = true;
    r.cmd(Command::Close);
    r.ticks(RESTORE_TRIES as usize * 3);
    assert_eq!(r.p.phase(), Phase::Leaving, "NotReady is not a failure");
    r.a.not_ready = false;
    r.ticks(3);
    r.assert_clean();
}

#[test]
fn record_clear_failure_is_harmless_and_retried() {
    let mut r = Rig::verified();
    r.enter();
    r.s.fail_clear = 1;
    r.cmd(Command::Close);
    assert_eq!(r.p.phase(), Phase::Closed);
    assert!(r.s.rec.is_some());
    r.ticks(2);
    r.assert_clean();
}

// ------------------------------------------------------------------ drift

#[test]
fn drift_is_reasserted() {
    let mut r = Rig::verified();
    r.enter();
    r.a.external_set(FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 });
    let ev = r.ticks(2);
    assert!(ev.contains(&PresentationEvent::DriftReasserted(Facet::Clock)));
    assert_eq!(clock(&r), FacetValue::Clock { frozen: true, hour: 9, minute: 0, second: 0 }, "refrozen where it is, time not snapped back");
    r.cmd(Command::Close);
    r.a.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 });
    assert_eq!(r.p.phase(), Phase::Closed);
}

#[test]
fn a_fighting_tool_releases_only_that_facet() {
    let mut r = Rig::verified();
    r.enter();
    r.a.fight.insert(Facet::Input, FacetValue::Input { blocked: false });
    r.a.external_set(FacetValue::Input { blocked: false });
    let ev = r.ticks(REASSERT_MAX as usize * 4 + 10);
    assert!(ev.iter().any(|e| matches!(e, PresentationEvent::FacetReleased(Facet::Input, _))), "{ev:?}");
    assert_eq!(r.p.phase(), Phase::Active);
    assert_eq!(r.p.state_of(Facet::Clock), Some(FacetState::Entered));
    assert!(matches!(r.p.state_of(Facet::Input), Some(FacetState::Restored)));
    r.a.fight.clear();
    r.cmd(Command::Close);
    r.assert_clean();
}

// ------------------------------------------------------------------ load interruption

#[test]
fn loading_screen_yields_without_writes_then_resume_reasserts_clock() {
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    assert_eq!(r.p.phase(), Phase::Yielded);
    let n = r.a.write_count;
    r.a.not_ready = true;
    r.ticks(5);
    assert_eq!(r.a.write_count, n, "no write while yielded");
    r.a.not_ready = false;
    r.a.load_reset(); // the load replaced the clock (Experiment 1) and reset the rest
    let ev = r.cmd(Command::Resume);
    assert!(ev.contains(&PresentationEvent::Resumed));
    r.ticks(6);
    assert_eq!(r.p.phase(), Phase::Active);
    assert_eq!(clock(&r), FacetValue::Clock { frozen: true, hour: 15, minute: 41, second: 23 }, "refrozen at the loaded time");
    assert_eq!(r.a.vals[&Facet::Input], FacetValue::Input { blocked: true });
    assert_eq!(r.a.vals[&Facet::Entities], FacetValue::Entities { frozen: true, population_stopped: true });
    r.cmd(Command::Close);
    // clock stays where the load put it: only unfrozen
    assert_eq!(clock(&r), FacetValue::Clock { frozen: false, hour: 15, minute: 41, second: 23 });
    assert_eq!(r.a.vals[&Facet::Input], FacetValue::Input { blocked: false });
}

#[test]
fn loading_lease_resumes_by_itself() {
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    r.a.load_reset();
    r.cmd(Command::Tick);
    r.t += LOADING_LEASE_MS;
    r.cmd(Command::Tick);
    assert_eq!(r.p.phase(), Phase::Active);
    r.ticks(6);
    assert!(matches!(clock(&r), FacetValue::Clock { frozen: true, .. }));
}

#[test]
fn exit_while_yielded_waits_for_the_load_then_restores() {
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    r.a.not_ready = true;
    let n = r.a.write_count;
    r.cmd(Command::Close);
    assert_eq!(r.p.phase(), Phase::Yielded);
    assert_eq!(r.a.write_count, n);
    r.a.not_ready = false;
    r.a.load_reset();
    r.cmd(Command::Resume);
    r.settle();
    assert_eq!(r.p.phase(), Phase::Closed);
    assert!(!matches!(r.a.vals[&Facet::Input], FacetValue::Input { blocked: true }));
    assert!(matches!(clock(&r), FacetValue::Clock { frozen: false, .. }));
    assert!(r.s.rec.is_none());
}

#[test]
fn exit_while_yielded_with_a_dead_resume_is_bounded_by_the_lease() {
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    r.cmd(Command::Close);
    r.cmd(Command::Tick);
    r.t += LOADING_LEASE_MS;
    r.settle();
    r.assert_clean();
}

#[test]
fn urgent_interrupts_restore_from_yield_at_once() {
    for i in [Interrupt::GameExit, Interrupt::SaveStarting, Interrupt::MenuShutdown, Interrupt::MissionStarted, Interrupt::CutsceneStarted, Interrupt::Death] {
        let mut r = Rig::verified();
        r.enter();
        r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
        r.cmd(Command::Interrupt(i));
        r.settle();
        r.assert_clean();
    }
}

#[test]
fn loading_during_entry_continues_entry_after_resume() {
    let mut r = Rig::verified();
    r.cmd(Command::Open);
    r.ticks(2);
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    r.a.load_reset();
    r.cmd(Command::Resume);
    r.ticks(15);
    assert_eq!(r.p.phase(), Phase::Active);
    assert!(matches!(clock(&r), FacetValue::Clock { frozen: true, .. }));
    r.cmd(Command::Close);
    r.settle();
    assert_eq!(r.p.phase(), Phase::Closed);
}

#[test]
fn model_change_restores_and_tells_the_appearance_side() {
    let mut r = Rig::verified();
    r.enter();
    r.a.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 99 });
    let ev = r.cmd(Command::Tick);
    assert!(ev.contains(&PresentationEvent::SubjectChanged));
    r.settle();
    assert_eq!(r.p.phase(), Phase::Closed);
    assert!(r.s.rec.is_none());
    // subject changed across a load: Resume restores instead of reasserting
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
    r.a.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 20 });
    let ev = r.cmd(Command::Resume);
    assert!(ev.contains(&PresentationEvent::SubjectChanged));
    r.settle();
    assert_eq!(r.p.phase(), Phase::Closed);
    assert!(r.s.rec.is_none());
}

#[test]
fn save_is_not_allowed_until_restored() {
    let mut r = Rig::verified();
    assert!(r.p.save_allowed());
    r.enter();
    assert!(!r.p.save_allowed());
    r.cmd(Command::Interrupt(Interrupt::SaveStarting));
    assert!(r.p.save_allowed());
}

#[test]
fn fault_interrupt_goes_off_after_one_restore_pass() {
    let mut r = Rig::verified();
    r.enter();
    r.cmd(Command::Interrupt(Interrupt::Fault));
    assert_eq!(r.p.phase(), Phase::Off);
    assert!(r.world_is_original());
    let n = r.a.write_count;
    r.ticks(5);
    r.cmd(Command::Close);
    assert_eq!(r.a.write_count, n, "no more game calls once off");
    assert!(matches!(r.cmd(Command::Open)[0], PresentationEvent::Refused(_)));
}

// ------------------------------------------------------------------ crash recovery

fn crash_rig(extra: impl FnOnce(&mut Rig)) -> Rig {
    let mut r = Rig::verified();
    r.enter();
    extra(&mut r);
    r
}

fn reboot(r: Rig) -> (Presentation, MockAdapter, MemoryRecordStore, BTreeMap<Facet, FacetValue>, u64) {
    // the Presentation object dies; the world and the durable record survive
    (Presentation::new(cfg()), r.a, r.s, r.orig, r.t)
}

#[test]
fn crash_recovery_restores_from_the_record_in_a_later_boot() {
    let r = crash_rig(|_| {});
    let (mut p, mut a, mut s, orig, t) = reboot(r);
    assert_ne!(a.vals, orig, "staged world survived the crash");
    let rep = p.recover(&mut a, &mut s, t + 5_000, DAY);
    assert!(matches!(rep.outcome, PresentationRecovery::Restored(_)), "{:?}", rep.outcome);
    assert_eq!(a.vals, orig);
    assert!(s.rec.is_none());
    assert!(a.forbidden.is_empty());
    // second recovery: nothing to do, nothing written
    let n = a.write_count;
    assert_eq!(p.recover(&mut a, &mut s, t + 6_000, DAY).outcome, PresentationRecovery::NoRecord);
    assert_eq!(a.write_count, n);
}

#[test]
fn crash_after_partial_entry_restores_only_what_differs() {
    for steps in 0..5usize {
        let mut r = Rig::verified();
        r.cmd(Command::Open);
        r.ticks(steps);
        let (mut p, mut a, mut s, orig, t) = reboot(r);
        let rep = p.recover(&mut a, &mut s, t + 1_000, DAY);
        assert!(matches!(rep.outcome, PresentationRecovery::Restored(_)));
        assert_eq!(a.vals, orig, "steps={steps}");
        assert!(s.rec.is_none());
    }
}

#[test]
fn recovery_after_a_load_keeps_the_loaded_time() {
    let r = crash_rig(|r| r.a.load_reset());
    let (mut p, mut a, mut s, _orig, t) = reboot(r);
    p.recover(&mut a, &mut s, t + 1_000, DAY);
    assert_eq!(a.vals[&Facet::Clock], FacetValue::Clock { frozen: false, hour: 15, minute: 41, second: 23 });
}

#[test]
fn stale_and_foreign_subject_records_are_kept_without_writing() {
    // premise update: stale / other-character / future-dated records are kept (RecoveryRequired), not silently cleared
    let r = crash_rig(|_| {});
    let (mut p, mut a, mut s, _o, t) = reboot(r);
    let n = a.write_count;
    let rep = p.recover(&mut a, &mut s, t + DAY + 10, DAY);
    assert!(matches!(rep.outcome, PresentationRecovery::RecoveryRequired(_)), "{:?}", rep.outcome);
    assert_eq!(a.write_count, n);
    assert!(s.rec.is_some());
    assert_eq!(p.phase(), Phase::RecoveryRequired);
    let r = crash_rig(|r| r.a.subject = Ok(Subject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 50 }));
    let (mut p, mut a, mut s, _o, t) = reboot(r);
    let n = a.write_count;
    assert!(matches!(p.recover(&mut a, &mut s, t + 100, DAY).outcome, PresentationRecovery::RecoveryRequired(_)));
    assert_eq!(a.write_count, n);
    assert!(s.rec.is_some());
    // a record from the future (wall clock moved back)
    let r = crash_rig(|_| {});
    let (mut p, mut a, mut s, _o, _t) = reboot(r);
    assert!(matches!(p.recover(&mut a, &mut s, 1, DAY).outcome, PresentationRecovery::RecoveryRequired(_)));
    assert!(s.rec.is_some());
}

#[test]
fn recovery_not_ready_defers_and_keeps_the_record() {
    let r = crash_rig(|r| r.a.not_ready = true);
    let (mut p, mut a, mut s, orig, t) = reboot(r);
    let rep = p.recover(&mut a, &mut s, t + 100, DAY);
    assert!(matches!(rep.outcome, PresentationRecovery::Deferred(_)));
    assert!(s.rec.is_some());
    // game answers for the subject but not the facets: bounded, record kept
    a.not_ready = false;
    a.fail_writes.insert(Facet::Entities);
    let rep = p.recover(&mut a, &mut s, t + 200, DAY);
    // premise update: a facet the game will not take back is RecoveryRequired (record kept), not Failed
    assert!(matches!(rep.outcome, PresentationRecovery::RecoveryRequired(ref i) if i.unresolved == vec![Facet::Entities]), "{:?}", rep.outcome);
    assert!(s.rec.is_some());
    assert_eq!(p.phase(), Phase::RecoveryRequired);
    // later: the fault is gone, an explicit RetryRecovery finishes (Close and ticks do nothing)
    a.fail_writes.clear();
    p.input(Command::Close, &mut a, &mut s, t + 300);
    p.input(Command::Tick, &mut a, &mut s, t + 400);
    assert_eq!(p.phase(), Phase::RecoveryRequired);
    p.input(Command::RetryRecovery, &mut a, &mut s, t + 500);
    assert_eq!(p.phase(), Phase::Closed);
    assert_eq!(a.vals, orig);
    assert!(s.rec.is_none());
}

#[test]
fn unreadable_record_store_writes_nothing() {
    let r = crash_rig(|r| r.s.fail_load = 1);
    let (mut p, mut a, mut s, _o, t) = reboot(r);
    let n = a.write_count;
    assert!(matches!(p.recover(&mut a, &mut s, t + 100, DAY).outcome, PresentationRecovery::StoreError(_)));
    assert_eq!(a.write_count, n);
    assert!(s.rec.is_some());
}

#[test]
fn recover_is_only_for_closed() {
    let mut r = Rig::verified();
    r.enter();
    assert_eq!(r.p.recover(&mut r.a, &mut r.s, r.t, DAY).outcome, PresentationRecovery::Skipped);
}

#[test]
fn crash_recovery_through_the_file_store_across_boots() {
    let dir = std::env::temp_dir().join(format!("villain-presentation-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("world.rec");
    let _ = std::fs::remove_file(&path);
    let wall = 1_700_000_000_000u64;
    let mut a = MockAdapter::verified();
    let orig = a.vals.clone();
    {
        let mut store = FileRecordStore::new(path.clone(), 111);
        let mut p = Presentation::new(cfg());
        p.input(Command::Open, &mut a, &mut store, wall);
        for i in 0..8 {
            p.input(Command::Tick, &mut a, &mut store, wall + 1000 + i * 300);
        }
        assert_eq!(p.phase(), Phase::Active);
        // same boot: the record is a live session, not a crash
        let mut p2 = Presentation::new(cfg());
        assert_eq!(p2.recover(&mut a, &mut store, wall + 5000, DAY).outcome, PresentationRecovery::NoRecord);
        assert_ne!(a.vals, orig);
    } // crash: p and its store vanish
    let mut store = FileRecordStore::new(path.clone(), 222); // next boot
    let mut p = Presentation::new(cfg());
    let rep = p.recover(&mut a, &mut store, wall + 60_000, DAY);
    assert!(matches!(rep.outcome, PresentationRecovery::Restored(_)), "{:?}", rep.outcome);
    assert_eq!(a.vals, orig);
    assert!(!path.exists());
    // a corrupt file is kept and nothing is written
    std::fs::write(&path, b"garbage").unwrap();
    let n = a.write_count;
    assert!(matches!(Presentation::new(cfg()).recover(&mut a, &mut store, wall, DAY).outcome, PresentationRecovery::StoreError(_)));
    assert_eq!(a.write_count, n);
    assert!(path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ randomized adversarial walk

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

#[test]
fn random_walk_with_faults_always_ends_restored_once_faults_clear() {
    let mut reached_failed = false;
    for seed in 1..=300u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut r = Rig::new(cfg(), MockAdapter::verified());
        r.cmd(Command::Open);
        for _ in 0..60 {
            match rng.below(14) {
                0 => {
                    r.cmd(Command::Close);
                }
                1 => {
                    r.cmd(Command::Open);
                }
                2 => {
                    r.cmd(Command::Interrupt(Interrupt::LoadingScreen));
                }
                3 => {
                    r.a.load_reset();
                    r.cmd(Command::Resume);
                }
                4 => {
                    r.a.fail_on_nth_write = Some(r.a.write_count + 1 + rng.below(3));
                }
                5 => {
                    let f = OWNED_FACETS[rng.below(4) as usize];
                    if rng.below(2) == 0 { r.a.drop_writes.insert(f) } else { r.a.fail_writes.insert(f) };
                }
                6 => {
                    r.a.drop_writes.clear();
                    r.a.fail_writes.clear();
                }
                7 => {
                    r.a.not_ready = rng.below(2) == 0;
                }
                8 => {
                    r.a.external_set(FacetValue::Input { blocked: rng.below(2) == 0 });
                }
                9 => {
                    r.cmd(Command::Interrupt([Interrupt::SaveStarting, Interrupt::MissionStarted, Interrupt::Death][rng.below(3) as usize]));
                }
                10 => {
                    let f = OWNED_FACETS[rng.below(4) as usize];
                    r.a.fight.insert(f, r.orig[&f]);
                }
                _ => {
                    r.ticks(1 + rng.below(3) as usize);
                }
            }
            assert!(r.a.forbidden.is_empty(), "seed {seed}");
            assert!(r.a.wardrobe_op_works());
        }
        // faults clear, the load ends, the user leaves: the world must come back
        r.a.drop_writes.clear();
        r.a.fail_writes.clear();
        r.a.fight.clear();
        r.a.not_ready = false;
        r.a.fail_on_nth_write = None;
        r.cmd(Command::Resume);
        r.t += LOADING_LEASE_MS;
        for _ in 0..4 {
            r.cmd(Command::Close);
            r.ticks(10);
        }
        reached_failed |= r.p.phase() == Phase::Failed;
        assert_eq!(r.p.phase(), Phase::Closed, "seed {seed}");
        // the user-controlled input may have been set by "other" code; compare owned facets we never touched
        r.a.vals.insert(Facet::Input, r.orig[&Facet::Input]);
        let mut now = r.a.vals.clone();
        // clock time may legitimately differ (a load replaced it) but must be unfrozen
        if let Some(FacetValue::Clock { frozen, .. }) = now.get(&Facet::Clock) {
            assert!(!frozen, "seed {seed}");
        }
        now.remove(&Facet::Clock);
        let mut want = r.orig.clone();
        want.remove(&Facet::Clock);
        // weather and entities: restored unless a load reset them (then they equal the defaults anyway)
        assert_eq!(now, want, "seed {seed}");
        assert!(r.s.rec.is_none(), "seed {seed}");
    }
    let _ = reached_failed;
}
