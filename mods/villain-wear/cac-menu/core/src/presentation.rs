//! World PRESENTATION for the CURRENT LOCATION only (no teleport, no coordinates): a host-testable layer on top of the
//! `World` / `RecordStore` contracts of the Wardrobe Studio. Pure: it never touches the game; game access arrives as
//! `&mut dyn PresentationAdapter`, the durable record as `&mut dyn RecordStore`, time as `now_ms`.
//!
//! # What it owns (four INDEPENDENT facets)
//! `Clock` (frozen flag only: the time of day is never set and the time scale is never touched, Experiment 1 showed
//! the pause does not touch it), `Weather` (clear + lock, only when the adapter reports support AND a verified clear
//! id), `Entities` (nearby entities frozen, population stopped), `Input` (player input blocked). Each facet is
//! requested by a switch (all OFF by default, as is the whole layer), has its own availability
//! (`FacetAvailability`: Available / Unsupported(reason) / Unverified(reason)), enters on its own, fails on its own,
//! is reasserted on its own and is restored on its own: one facet failing never stops another.
//!
//! # Invariant: rendering, streaming, game ticks and wardrobe operations keep running
//! Nothing here can stop them: `OWNED_FACETS` is the closed set of things that may be written (`may_write`), every
//! write goes through one guard that refuses anything else (no Pose, no Camera, no pause, no time scale), and
//! `KEEP_RUNNING` documents what the layer promises never to touch. The mock adapter records any forbidden write.
//!
//! # Safety argument
//! - ORIGINAL values are read before the first write and persisted (write-ahead, planned ledger) before it; a failed
//!   save refuses entry and writes nothing. State is only believed from reads (write, then read back).
//! - Restore is diff-based and idempotent: only ledger facets whose ACTUAL differs from ORIGINAL are written; the
//!   clock restore keeps the CURRENT time of day (a load may have replaced it) and only unfreezes. Restoring twice is a
//!   read-only no-op. Each facet has its own bounded retries; a record is cleared only when every facet is restored.
//! - Loading screen: `Yielded` (no write), Resume re-reads every entered facet and reasserts what the load reset
//!   (the clock first); a lease resumes by itself. Exit while yielded waits for the load to end, interrupts do not.
//! - Crash recovery (`recover`): DELEGATES to the one shared decision of `world_machine` (`plan_recovery`; no second
//!   copy of the rules). A record of another layer (not current-location, ledger outside `OWNED_FACETS`) is `Foreign`
//!   and left untouched. Otherwise each facet still at the value this layer staged is restored to its ORIGINAL
//!   (read back; the clock keeps the current time of day); a facet that matches neither original nor staged value is
//!   left alone and reported. A stale, future-dated, wrong-version, other-character or unreadable record, or any
//!   unresolved facet, KEEPS the record and enters `Phase::RecoveryRequired` (message and per-facet
//!   ORIGINAL/STUDIO/ACTUAL in `recovery()`); only `Command::RetryRecovery` or `Command::DiscardRecovery` leave it,
//!   never a tick or an interrupt. `Open` is refused meanwhile.
//! - A fault switches the layer `Off` after exactly one best-effort restore pass.

use std::collections::{BTreeMap, BTreeSet};

use crate::world::{Environment, Facet, FacetValue, GateInfo, Subject, World, WorldError};
use crate::world_machine::{
    apply_recovery, check_gate_info, FacetReport, plan_recovery, snapshot_for_recovery, values_match, Interrupt, PlanOutcome, RecordStore, RecoveryModel, RecoveryRequired, WorldRecord,
    LOADING_LEASE_MS, NOT_READY_TICKS, REASSERT_MAX, REASSERT_MS, RECORD_VERSION, RESTORE_TRIES,
};

/// Write attempts per facet at entry (write + read back) before the facet is reported failed.
pub const ENTER_TRIES: u32 = 2;
/// Kept for compatibility: recovery is now one bounded attempt per facet (`RESTORE_TRIES`) per `recover` call.
pub const RECOVER_PASSES: u32 = 20;
/// The ONLY facets this layer may write, in entry order.
pub const OWNED_FACETS: [Facet; 4] = [Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input];
const RESTORE_ORDER: [Facet; 4] = [Facet::Input, Facet::Entities, Facet::Clock, Facet::Weather];
/// What the layer promises never to stop or touch (documentation and test vocabulary; nothing here has a code path to
/// any of them).
pub const KEEP_RUNNING: [&str; 5] = ["rendering", "game ticks", "streaming", "wardrobe operations", "time scale"];
pub const WEATHER_UNSUPPORTED: &str = "No verified 'clear' weather id exists yet (ids are indexes into the game's list)";
const UNVERIFIED: &str = "No run-time evidence yet that the game accepts this change";

/// The invariant gate: only these facets may ever be written by the presentation layer.
pub fn may_write(f: Facet) -> bool {
    OWNED_FACETS.contains(&f)
}

/// Evidence about one facet, as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FacetAvailability {
    Available,
    Unsupported(String),
    Unverified(String),
}

/// What the adapter claims about a facet's write path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Support {
    Verified,
    Unverified(String),
    Unsupported(String),
}

/// A `World` plus the evidence the presentation layer needs. Defaults claim nothing: every owned facet is
/// Unverified, weather is Unsupported and has no clear id.
pub trait PresentationAdapter: World {
    fn support(&mut self, facet: Facet) -> Support {
        match facet {
            Facet::Weather => Support::Unsupported(WEATHER_UNSUPPORTED.into()),
            _ => Support::Unverified(UNVERIFIED.into()),
        }
    }
    /// The verified index of the clear weather in the game's loaded list (resolved at run time). None = unknown.
    fn clear_weather_id(&mut self) -> Option<u32> {
        None
    }
}

/// Switches. EVERYTHING is off by default.
#[derive(Clone, Copy, Debug, Default)]
pub struct PresentationConfig {
    pub enabled: bool,
    /// Enter facets whose support is only Unverified (otherwise they are skipped with their reason).
    pub allow_unverified: bool,
    pub clock: bool,
    pub weather: bool,
    pub entities: bool,
    pub input: bool,
}

impl PresentationConfig {
    pub fn all_on() -> PresentationConfig {
        PresentationConfig { enabled: true, allow_unverified: false, clock: true, weather: true, entities: true, input: true }
    }
    fn wants(&self, f: Facet) -> bool {
        match f {
            Facet::Clock => self.clock,
            Facet::Weather => self.weather,
            Facet::Entities => self.entities,
            Facet::Input => self.input,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FacetState {
    NotRequested,
    /// Not entered, with the plain reason (unsupported, unverified and not allowed, ...).
    Skipped(String),
    Pending,
    Entered,
    /// Already in the requested state before we started: never written, never restored.
    Unchanged,
    /// Entry or reassertion failed or was given up; restore is owed if it was written.
    Failed(String),
    Restored,
    RestoreFailed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacetStatus {
    pub facet: Facet,
    pub availability: FacetAvailability,
    pub state: FacetState,
    /// Why the facet failed or was released, kept after it is restored.
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Closed,
    Entering,
    Active,
    /// A loading screen is running: no write is made.
    Yielded,
    Leaving,
    /// Some facet could not be restored after its tries; record kept; `Close` retries.
    Failed,
    Off,
    /// Crash recovery could not verify the record or some facets: record kept, `recovery()` says what. Only
    /// `Command::RetryRecovery` / `Command::DiscardRecovery` leave it.
    RecoveryRequired,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Open,
    Close,
    Tick,
    Interrupt(Interrupt),
    Resume,
    /// Only in `RecoveryRequired`: re-evaluate the kept record (may clear it when every facet is verified).
    RetryRecovery,
    /// Only in `RecoveryRequired`: the user's explicit decision to forget the kept record. Logged in `recovery_log`.
    DiscardRecovery,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PresentationEvent {
    Entered(Vec<Facet>),
    FacetEntered(Facet),
    FacetFailed(Facet, String),
    DriftReasserted(Facet),
    FacetReleased(Facet, String),
    Yielded(String),
    Resumed,
    SubjectChanged,
    FacetRestored(Facet),
    Restored,
    RestoreFailed(Vec<Facet>),
    Refused(String),
    Off(String),
    /// Recovery could not finish; the record was kept. The user-facing message.
    RecoveryRequired(String),
    /// The user discarded the kept record.
    RecoveryDiscarded(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PresentationRecovery {
    NoRecord,
    Restored(Vec<Facet>),
    /// The record held nothing to restore (empty ledger) or was discarded by the user: removed.
    Cleared(String),
    /// Unverifiable record or unresolved facets: KEPT, nothing unrelated written, `Phase::RecoveryRequired`.
    RecoveryRequired(RecoveryRequired),
    /// Not a presentation record: left untouched, nothing written.
    Foreign(String),
    /// Reserved: `recover` reports restore failures as `RecoveryRequired` now.
    Failed(Vec<Facet>),
    Deferred(String),
    /// The store failed; when it failed to LOAD the layer is also in `Phase::RecoveryRequired` (record unreadable).
    StoreError(String),
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecoverReport {
    pub outcome: PresentationRecovery,
    pub events: Vec<PresentationEvent>,
}

/// Facet availability from evidence, read-only (safe to call before opening, for the UI). Weather is Available only
/// with verified support AND a clear id; everything else needs verified support and a readable facet.
pub fn availability(a: &mut dyn PresentationAdapter) -> Vec<(Facet, FacetAvailability)> {
    OWNED_FACETS.iter().map(|&f| (f, assess(a, f))).collect()
}

fn assess(a: &mut dyn PresentationAdapter, f: Facet) -> FacetAvailability {
    let support = a.support(f);
    if let Support::Unsupported(r) = support {
        return FacetAvailability::Unsupported(r);
    }
    if f == Facet::Weather && a.clear_weather_id().is_none() {
        return FacetAvailability::Unsupported(WEATHER_UNSUPPORTED.into());
    }
    match a.read(f) {
        Ok(v) if v.facet() == f => match support {
            Support::Verified => FacetAvailability::Available,
            Support::Unverified(r) => FacetAvailability::Unverified(r),
            Support::Unsupported(_) => unreachable!(),
        },
        Ok(_) => FacetAvailability::Unsupported("The game returned the wrong kind of value".into()),
        Err(WorldError::Unsupported) => FacetAvailability::Unsupported("This build cannot read it".into()),
        Err(WorldError::Refused(m)) => FacetAvailability::Unsupported(format!("The game refused the read: {m}")),
        Err(WorldError::NotReady) => FacetAvailability::Unverified("The game could not be asked right now".into()),
        Err(WorldError::Fault(m)) => FacetAvailability::Unverified(format!("A fault happened while reading: {m}")),
    }
}

struct Slot {
    avail: FacetAvailability,
    state: FacetState,
    note: Option<String>,
    enter_tries: u32,
    not_ready: u32,
    restore_tries: u32,
}

enum Step {
    Done,
    Pending,
    Fault(&'static str),
}

/// What the layer wants of a facet; Clock only ever freezes (keeps the time of day it is given).
fn studio_value(f: Facet, cur: &FacetValue, clear: Option<u32>) -> Option<FacetValue> {
    Some(match (f, cur) {
        (Facet::Clock, FacetValue::Clock { hour, minute, second, .. }) => FacetValue::Clock { frozen: true, hour: *hour, minute: *minute, second: *second },
        (Facet::Weather, _) => FacetValue::Weather { id: clear?, locked: true },
        (Facet::Entities, _) => FacetValue::Entities { frozen: true, population_stopped: true },
        (Facet::Input, _) => FacetValue::Input { blocked: true },
        _ => return None,
    })
}

fn matches_studio(f: Facet, v: &FacetValue, clear: Option<u32>) -> bool {
    match (f, v) {
        (Facet::Clock, FacetValue::Clock { frozen, .. }) => *frozen,
        (Facet::Weather, FacetValue::Weather { id, locked }) => *locked && Some(*id) == clear,
        (Facet::Entities, FacetValue::Entities { frozen, population_stopped }) => *frozen && *population_stopped,
        (Facet::Input, FacetValue::Input { blocked }) => *blocked,
        _ => false,
    }
}

/// Clock: only the frozen flag is ours; everything else compares exactly.
fn needs_restore(orig: &FacetValue, cur: &FacetValue) -> bool {
    match (orig, cur) {
        (FacetValue::Clock { frozen: a, .. }, FacetValue::Clock { frozen: b, .. }) => a != b,
        _ => !values_match(orig, cur),
    }
}

/// The value to write back: the original, except the clock keeps the CURRENT time of day.
fn restore_value(orig: &FacetValue, cur: &FacetValue) -> FacetValue {
    match (orig, cur) {
        (FacetValue::Clock { frozen, .. }, FacetValue::Clock { hour, minute, second, .. }) => FacetValue::Clock { frozen: *frozen, hour: *hour, minute: *minute, second: *second },
        _ => *orig,
    }
}

pub struct Presentation {
    cfg: PresentationConfig,
    phase: Phase,
    subject: Option<Subject>,
    originals: Vec<FacetValue>,
    slots: BTreeMap<Facet, Slot>,
    clear_id: Option<u32>,
    /// Facets whose write was attempted.
    ledger: Vec<Facet>,
    actual: BTreeMap<Facet, FacetValue>,
    notes: Vec<String>,
    refusal: Option<String>,
    // yield
    yield_since: Option<u64>,
    pending_leave: bool,
    was_entering: bool,
    stale: Vec<Facet>,
    tick_not_ready: u32,
    last_check_ms: Option<u64>,
    reasserts: BTreeMap<Facet, u32>,
    wrote: bool,
    // leave
    world_restored: bool,
    clear_pending: bool,
    fail_reason: String,
    // crash recovery
    recovery: Option<RecoveryRequired>,
    recovery_max_age_ms: u64,
    recovery_log: Vec<String>,
    /// A record this layer could not resolve is on the store after a fault (phase `Off`): the world is NOT known to be
    /// restored; `RetryRecovery` / `DiscardRecovery` are accepted from `Off` (explicit user actions only).
    record_kept: bool,
    /// Last `refresh_availability` result: read-only evidence for a Presentation that has not been opened yet.
    boot_avail: Vec<(Facet, FacetAvailability)>,
}

impl Presentation {
    pub fn new(cfg: PresentationConfig) -> Presentation {
        Presentation {
            cfg,
            phase: Phase::Closed,
            subject: None,
            originals: Vec::new(),
            slots: BTreeMap::new(),
            clear_id: None,
            ledger: Vec::new(),
            actual: BTreeMap::new(),
            notes: Vec::new(),
            refusal: None,
            yield_since: None,
            pending_leave: false,
            was_entering: false,
            stale: Vec::new(),
            tick_not_ready: 0,
            last_check_ms: None,
            reasserts: BTreeMap::new(),
            wrote: false,
            world_restored: true,
            clear_pending: false,
            fail_reason: String::new(),
            recovery: None,
            recovery_max_age_ms: 0,
            recovery_log: Vec::new(),
            record_kept: false,
            boot_avail: Vec::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
    /// True only when the world is restored (or was never touched) and nothing is running: a save may proceed.
    pub fn save_allowed(&self) -> bool {
        self.world_restored && matches!(self.phase, Phase::Closed | Phase::Off)
    }
    pub fn ledger(&self) -> &[Facet] {
        &self.ledger
    }
    /// In `Phase::RecoveryRequired`: what is unresolved. None otherwise.
    pub fn recovery(&self) -> Option<&RecoveryRequired> {
        self.recovery.as_ref()
    }
    /// Explicit recovery decisions (a discard is logged here).
    pub fn recovery_log(&self) -> &[String] {
        &self.recovery_log
    }
    /// True when a record this layer could not resolve is on the store after a fault (phase `Off`): the world was NOT
    /// restored; `Command::RetryRecovery` and `Command::DiscardRecovery` are accepted.
    pub fn record_kept(&self) -> bool {
        self.record_kept
    }
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
    /// Why the last restore failed (phase `Failed`); empty when no failure is recorded.
    pub fn fail_reason(&self) -> &str {
        &self.fail_reason
    }
    /// Whether the world is known to be put back (or was never touched). False while a session or an unresolved
    /// record is outstanding.
    pub fn world_restored(&self) -> bool {
        self.world_restored
    }
    /// Why the last `Open` was refused, if it was.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }
    /// Per-facet availability for all four owned facets, in entry order: from the open session when there is one,
    /// else from the last `refresh_availability` (empty before any), so a fresh-boot layer can list Clock, Weather,
    /// Entities and Input before anything is entered. Never "Available" by assumption.
    pub fn facet_availability(&self) -> Vec<(Facet, FacetAvailability)> {
        if !self.slots.is_empty() {
            return OWNED_FACETS.iter().filter_map(|f| self.slots.get(f).map(|s| (*f, s.avail.clone()))).collect();
        }
        self.boot_avail.clone()
    }
    /// Assesses the owned facets by READS ONLY (the module-level `availability`) and keeps the result for
    /// `facet_availability`. Only while `Closed` or `Off`; otherwise nothing is read and the previous result is kept.
    pub fn refresh_availability(&mut self, a: &mut dyn PresentationAdapter) {
        if matches!(self.phase, Phase::Closed | Phase::Off) {
            self.boot_avail = availability(a);
        }
    }
    /// ORIGINAL / STUDIO / ACTUAL per facet while a record exists (a session is open or a fault kept it). ORIGINAL is
    /// what was read before the first write; STUDIO is what the layer asked for (a request, never an achievement);
    /// ACTUAL is the last value READ BACK from the game (before the first write it equals the original read). Empty
    /// when no record is outstanding (including after a clean restore, when `world_restored` is true). In `RecoveryRequired` use `recovery()`.
    pub fn report(&self) -> Vec<FacetReport> {
        if self.world_restored {
            return Vec::new(); // the world is back: the finished session's values are history, not state
        }
        OWNED_FACETS
            .iter()
            .filter_map(|&f| {
                let original = self.original(f)?;
                let studio = studio_value(f, &original, self.clear_id);
                let actual = self.actual.get(&f).copied();
                let drifted = matches!((&studio, &actual), (Some(s), Some(a)) if !matches_studio(f, a, self.clear_id) && !values_match(s, a));
                Some(FacetReport { facet: f, original: Some(original), studio, actual, drifted })
            })
            .collect()
    }
    /// Per-facet availability and state, for the UI.
    pub fn facet_status(&self) -> Vec<FacetStatus> {
        OWNED_FACETS
            .iter()
            .filter_map(|f| self.slots.get(f).map(|s| FacetStatus { facet: *f, availability: s.avail.clone(), state: s.state.clone(), note: s.note.clone() }))
            .collect()
    }
    pub fn state_of(&self, f: Facet) -> Option<FacetState> {
        self.slots.get(&f).map(|s| s.state.clone())
    }
    pub fn status_text(&self) -> String {
        match self.phase {
            Phase::Closed => match &self.refusal {
                Some(r) => format!("Presentation not started: {r}"),
                None => "Presentation off".into(),
            },
            Phase::Entering => "Setting up the presentation".into(),
            Phase::Active => "Presentation active".into(),
            Phase::Yielded => "Presentation paused while the game loads".into(),
            Phase::Leaving => "Putting the world back".into(),
            Phase::Failed => format!("Could not put back everything: {}", self.fail_reason),
            Phase::RecoveryRequired => self.recovery.as_ref().map(|r| r.message.clone()).unwrap_or_else(|| "Some world settings could not be restored.".into()),
            Phase::Off => {
                if self.record_kept {
                    "Presentation switched off after an error; the world was NOT restored and the saved record was kept (retry or discard it)".into()
                } else if self.world_restored {
                    "Presentation switched off after an error; the world was put back".into()
                } else {
                    "Presentation switched off after an error; the world may not be fully restored".into()
                }
            }
        }
    }

    // ------------------------------------------------------------------ inputs

    pub fn tick(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64) -> Vec<PresentationEvent> {
        self.input(Command::Tick, a, store, now_ms)
    }

    pub fn input(&mut self, c: Command, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64) -> Vec<PresentationEvent> {
        let mut ev = Vec::new();
        match c {
            Command::Open => self.open(a, store, now_ms, &mut ev),
            Command::Close => self.close(a, store, &mut ev),
            Command::Tick => self.on_tick(a, store, now_ms, &mut ev),
            Command::Interrupt(i) => self.on_interrupt(i, a, store, &mut ev),
            Command::Resume => self.on_resume(a, store, now_ms, &mut ev),
            Command::RetryRecovery => {
                let mut outcome = None;
                if self.phase == Phase::RecoveryRequired {
                    let max_age = self.recovery_max_age_ms;
                    outcome = Some(self.run_recovery(a, store, now_ms, max_age, &mut ev));
                } else if self.phase == Phase::Off && self.record_kept {
                    // Explicit user action after a fault: ask once more; back to Off if the record is still kept.
                    self.phase = Phase::Closed;
                    let max_age = self.recovery_max_age_ms;
                    outcome = Some(self.run_recovery(a, store, now_ms, max_age, &mut ev));
                    if self.phase == Phase::Closed && self.record_kept {
                        self.phase = Phase::Off;
                    }
                }
                // A retry that did nothing must say so (the player pressed a button): core's own sentence, as a
                // `Refused` event, only when the run produced no event of its own.
                if ev.is_empty() {
                    if let Some(PresentationRecovery::Deferred(m) | PresentationRecovery::StoreError(m) | PresentationRecovery::Foreign(m)) = outcome {
                        ev.push(PresentationEvent::Refused(format!("Retry did nothing: {m}")));
                    }
                }
            }
            Command::DiscardRecovery => self.discard_recovery(store, &mut ev),
        }
        ev
    }

    fn refuse(&mut self, why: String, ev: &mut Vec<PresentationEvent>) {
        self.refusal = Some(why.clone());
        ev.push(PresentationEvent::Refused(why));
    }

    fn open(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<PresentationEvent>) {
        if self.phase != Phase::Closed {
            ev.push(PresentationEvent::Refused(
                match self.phase {
                    Phase::Failed => "The world could not be fully put back yet; close to retry".to_string(),
                    Phase::Off => "The presentation was switched off after an error".to_string(),
                    Phase::RecoveryRequired => self.recovery.as_ref().map(|r| r.message.clone()).unwrap_or_else(|| "The world must be recovered first".to_string()),
                    _ => "The presentation is already open".to_string(),
                },
            ));
            return;
        }
        self.refusal = None;
        self.notes.clear();
        if !self.cfg.enabled {
            return self.refuse("The presentation is switched off".into(), ev);
        }
        // Single writer: ANY record in the store (Deferred, Foreign, an unresolved or this run's own one) means the
        // world may be staged, so what a new session would capture as ORIGINAL is not original and its record would
        // overwrite the real one. `has_record` sees what `load` hides (a same-boot record).
        if self.clear_pending && store.clear().is_ok() {
            self.clear_pending = false;
        }
        match store.has_record() {
            Ok(false) => {}
            Ok(true) => return self.refuse("An earlier session has not been put back yet; the world must be restored first".into(), ev),
            Err(e) => return self.refuse(format!("The restore record could not be checked ({e}); nothing was changed"), ev),
        }
        let gates: GateInfo = match a.gate_info() {
            Ok(g) => g,
            Err(WorldError::Fault(m)) => return self.fault_off(a, store, m.into(), ev),
            Err(WorldError::NotReady) => return self.refuse("The game is not ready".into(), ev),
            Err(_) => GateInfo::default(),
        };
        if let Err(r) = check_gate_info(&gates) {
            return self.refuse(r.reason, ev);
        }
        let subject = match a.subject() {
            Ok(s) => s,
            Err(WorldError::Fault(m)) => return self.fault_off(a, store, m.into(), ev),
            Err(WorldError::Unsupported) | Err(WorldError::Refused(_)) => return self.refuse("This character model is not supported".into(), ev),
            Err(WorldError::NotReady) => return self.refuse("Could not read the character model (the game is not ready)".into(), ev),
        };
        let clear_id = a.clear_weather_id();
        let mut slots = BTreeMap::new();
        let mut originals = Vec::new();
        let mut planned = Vec::new();
        for f in OWNED_FACETS {
            let mk = |avail: FacetAvailability, state: FacetState| Slot { avail, state, note: None, enter_tries: 0, not_ready: 0, restore_tries: 0 };
            if !self.cfg.wants(f) {
                slots.insert(f, mk(FacetAvailability::Unverified("not requested".into()), FacetState::NotRequested));
                continue;
            }
            let avail = assess(a, f);
            let usable = match &avail {
                FacetAvailability::Available => true,
                FacetAvailability::Unverified(_) => self.cfg.allow_unverified,
                FacetAvailability::Unsupported(_) => false,
            };
            if !usable {
                let why = match &avail {
                    FacetAvailability::Unsupported(r) => r.clone(),
                    FacetAvailability::Unverified(r) => format!("{r}; not allowed to use unverified facets"),
                    FacetAvailability::Available => unreachable!(),
                };
                self.notes.push(format!("{f:?} left alone: {why}"));
                slots.insert(f, mk(avail, FacetState::Skipped(why)));
                continue;
            }
            let orig = match a.read(f) {
                Ok(v) if v.facet() == f => v,
                Err(WorldError::Fault(m)) => return self.fault_off(a, store, m.into(), ev),
                Err(WorldError::NotReady) => return self.refuse("The game is not ready".into(), ev),
                _ => {
                    let why = "could not be read".to_string();
                    self.notes.push(format!("{f:?} left alone: {why}"));
                    slots.insert(f, mk(avail, FacetState::Skipped(why)));
                    continue;
                }
            };
            originals.push(orig);
            if matches_studio(f, &orig, clear_id) {
                self.notes.push(format!("{f:?} is already in the requested state; not touched"));
                slots.insert(f, mk(avail, FacetState::Unchanged));
            } else {
                planned.push(f);
                slots.insert(f, mk(avail, FacetState::Pending));
            }
        }
        if planned.is_empty() {
            let mut why: Vec<String> = slots
                .iter()
                .filter_map(|(f, s)| match &s.state {
                    FacetState::Skipped(r) => Some(format!("{f:?}: {r}")),
                    _ => None,
                })
                .collect();
            if why.is_empty() {
                why.push("nothing was requested or everything is already in the requested state".into());
            }
            return self.refuse(format!("Nothing can be staged ({})", why.join("; ")), ev);
        }
        let rec = WorldRecord {
            version: RECORD_VERSION,
            subject,
            originals: originals.clone(),
            ledger: planned,
            environment: Environment::CurrentLocation,
            written_at_ms: now_ms,
            studio_pose: None,
        };
        // Write-ahead: nothing in the world is written before this succeeds.
        if let Err(e) = store.save(&rec) {
            return self.refuse(format!("The restore record could not be saved ({e}); nothing was changed"), ev);
        }
        self.reset_session();
        self.actual = originals.iter().map(|v| (v.facet(), *v)).collect();
        self.originals = originals;
        self.slots = slots;
        self.subject = Some(subject);
        self.clear_id = clear_id;
        self.world_restored = false;
        self.phase = Phase::Entering;
    }

    fn reset_session(&mut self) {
        self.subject = None;
        self.originals.clear();
        self.slots.clear();
        self.ledger.clear();
        self.actual.clear();
        self.yield_since = None;
        self.pending_leave = false;
        self.was_entering = false;
        self.stale.clear();
        self.tick_not_ready = 0;
        self.last_check_ms = None;
        self.reasserts.clear();
        self.fail_reason.clear();
    }

    fn close(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        match self.phase {
            Phase::Entering | Phase::Active => self.begin_leave(a, store, ev),
            Phase::Failed => {
                // retry: every facet that gave up gets fresh tries
                for s in self.slots.values_mut() {
                    if let FacetState::RestoreFailed(r) = &s.state {
                        s.note.get_or_insert_with(|| r.clone());
                        s.state = FacetState::Failed("restore retried".into());
                        s.restore_tries = 0;
                    }
                }
                self.begin_leave(a, store, ev);
            }
            Phase::Yielded => self.pending_leave = true, // the load must end first (or the lease runs out)
            Phase::Closed | Phase::Leaving | Phase::Off | Phase::RecoveryRequired => {}
        }
    }

    fn on_interrupt(&mut self, i: Interrupt, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        if self.phase == Phase::RecoveryRequired {
            return; // only RetryRecovery / DiscardRecovery leave it; nothing here is automatic
        }
        let live = matches!(self.phase, Phase::Entering | Phase::Active | Phase::Yielded);
        match i {
            Interrupt::Fault => {
                if !matches!(self.phase, Phase::Off | Phase::Closed) {
                    self.fault_off(a, store, "a fault was reported".into(), ev);
                }
            }
            Interrupt::LoadingScreen => self.yield_loading("loading screen", ev),
            Interrupt::ModelChanged => {
                if live {
                    ev.push(PresentationEvent::SubjectChanged);
                    self.begin_leave(a, store, ev);
                }
            }
            // everything else gives the world back at once, also from a yield (the game or the player owns it now)
            _ => match self.phase {
                Phase::Entering | Phase::Active | Phase::Yielded => self.begin_leave(a, store, ev),
                Phase::Failed => self.close(a, store, ev),
                _ => {}
            },
        }
    }

    fn yield_loading(&mut self, why: &str, ev: &mut Vec<PresentationEvent>) {
        if matches!(self.phase, Phase::Entering | Phase::Active) {
            self.was_entering = self.phase == Phase::Entering;
            self.phase = Phase::Yielded;
            self.yield_since = None;
            self.tick_not_ready = 0;
            ev.push(PresentationEvent::Yielded(why.into()));
        }
    }

    fn on_resume(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<PresentationEvent>) {
        if self.phase != Phase::Yielded {
            return;
        }
        match a.subject() {
            Err(WorldError::Fault(m)) => return self.fault_off(a, store, m.into(), ev),
            Err(_) => return, // still not answering: the host retries, the lease is the backstop
            Ok(s) if Some(s) != self.subject => {
                ev.push(PresentationEvent::SubjectChanged);
                return self.begin_leave(a, store, ev);
            }
            Ok(_) => {}
        }
        if self.pending_leave {
            return self.begin_leave(a, store, ev);
        }
        self.phase = if self.was_entering { Phase::Entering } else { Phase::Active };
        self.yield_since = None;
        // the load may have reset any facet: reassert every entered one, clock first
        self.stale = OWNED_FACETS.iter().copied().filter(|f| self.slots.get(f).map_or(false, |s| s.state == FacetState::Entered)).collect();
        self.last_check_ms = Some(now_ms);
        ev.push(PresentationEvent::Resumed);
    }

    // ------------------------------------------------------------------ ticks

    fn on_tick(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<PresentationEvent>) {
        match self.phase {
            Phase::Closed => {
                if self.clear_pending && store.clear().is_ok() {
                    self.clear_pending = false;
                }
            }
            Phase::Entering | Phase::Active => {
                if !self.check_subject(a, store, ev) {
                    return;
                }
                if self.phase == Phase::Entering {
                    self.enter_step(a, store, ev);
                } else {
                    self.active_step(a, store, now_ms, ev);
                }
            }
            Phase::Yielded => {
                let since = *self.yield_since.get_or_insert(now_ms);
                if now_ms.saturating_sub(since) >= LOADING_LEASE_MS {
                    self.on_resume(a, store, now_ms, ev);
                }
            }
            Phase::Leaving => self.leave_pass(a, store, ev),
            Phase::Failed | Phase::Off | Phase::RecoveryRequired => {}
        }
    }

    /// False when the tick must stop (subject changed, fault, yielded).
    fn check_subject(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) -> bool {
        match a.subject() {
            Ok(s) if Some(s) == self.subject => {
                self.tick_not_ready = 0;
                true
            }
            Ok(_) => {
                ev.push(PresentationEvent::SubjectChanged);
                self.begin_leave(a, store, ev);
                false
            }
            Err(WorldError::NotReady) => {
                self.tick_not_ready += 1;
                if self.tick_not_ready >= NOT_READY_TICKS {
                    self.yield_loading("the game stopped answering", ev);
                    return false;
                }
                true
            }
            Err(WorldError::Fault(m)) => {
                self.fault_off(a, store, m.into(), ev);
                false
            }
            Err(_) => true,
        }
    }

    // ------------------------------------------------------------------ guarded access

    fn put(&mut self, a: &mut dyn PresentationAdapter, v: FacetValue) -> Result<(), WorldError> {
        if !may_write(v.facet()) {
            return Err(WorldError::Refused("not a presentation facet"));
        }
        if !self.ledger.contains(&v.facet()) {
            self.ledger.push(v.facet());
        }
        self.wrote = true;
        a.write(v)
    }

    fn read_f(&mut self, a: &mut dyn PresentationAdapter, f: Facet) -> Result<FacetValue, WorldError> {
        let v = a.read(f)?;
        if v.facet() != f {
            return Err(WorldError::Refused("the game returned the wrong kind of value"));
        }
        self.actual.insert(f, v);
        Ok(v)
    }

    /// Read; write the studio value if needed; read back. Ok(true) = the studio value is confirmed by a read.
    fn attempt_enter(&mut self, a: &mut dyn PresentationAdapter, f: Facet) -> Result<bool, WorldError> {
        let cur = self.read_f(a, f)?;
        if matches_studio(f, &cur, self.clear_id) {
            return Ok(true);
        }
        let v = studio_value(f, &cur, self.clear_id).ok_or(WorldError::Refused("no studio value"))?;
        self.put(a, v)?;
        let back = self.read_f(a, f)?;
        Ok(matches_studio(f, &back, self.clear_id))
    }

    fn fail_facet(&mut self, f: Facet, why: String, ev: &mut Vec<PresentationEvent>) {
        if let Some(s) = self.slots.get_mut(&f) {
            s.note = Some(why.clone());
            // restore is owed only if a write was attempted
            s.state = if self.ledger.contains(&f) { FacetState::Failed(why.clone()) } else { FacetState::Skipped(why.clone()) };
        }
        ev.push(PresentationEvent::FacetFailed(f, why));
    }

    fn enter_step(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        let next = OWNED_FACETS.iter().copied().find(|f| self.slots.get(f).map_or(false, |s| s.state == FacetState::Pending));
        let Some(f) = next else { return self.finish_entering(a, store, ev) };
        match self.attempt_enter(a, f) {
            Ok(true) => {
                self.slots.get_mut(&f).unwrap().state = FacetState::Entered;
                ev.push(PresentationEvent::FacetEntered(f));
            }
            Ok(false) => self.enter_retry(f, "the game ignored the change".into(), ev),
            Err(WorldError::NotReady) => {
                let s = self.slots.get_mut(&f).unwrap();
                s.not_ready += 1;
                if s.not_ready >= NOT_READY_TICKS {
                    self.fail_facet(f, "the game was not ready".into(), ev);
                }
            }
            Err(WorldError::Fault(m)) => self.fault_off(a, store, m.into(), ev),
            Err(WorldError::Unsupported) => self.fail_facet(f, "this build cannot do it".into(), ev),
            Err(WorldError::Refused(m)) => self.enter_retry(f, format!("the game refused: {m}"), ev),
        }
    }

    fn enter_retry(&mut self, f: Facet, why: String, ev: &mut Vec<PresentationEvent>) {
        let s = self.slots.get_mut(&f).unwrap();
        s.enter_tries += 1;
        if s.enter_tries >= ENTER_TRIES {
            self.fail_facet(f, why, ev);
        }
    }

    fn finish_entering(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        let entered: Vec<Facet> = OWNED_FACETS.iter().copied().filter(|f| self.slots.get(f).map_or(false, |s| s.state == FacetState::Entered)).collect();
        if entered.is_empty() {
            let why = "no facet could be staged".to_string();
            self.refusal = Some(why.clone());
            ev.push(PresentationEvent::Refused(why));
            return self.begin_leave(a, store, ev);
        }
        self.phase = Phase::Active;
        ev.push(PresentationEvent::Entered(entered));
    }

    fn active_step(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<PresentationEvent>) {
        // 1. facets given up earlier still owe a restore: retry them on their own
        for f in RESTORE_ORDER {
            if self.owed(f) && matches!(self.slots[&f].state, FacetState::Failed(_)) {
                if let Step::Fault(m) = self.restore_attempt(a, f, ev) {
                    return self.fault_off(a, store, m.into(), ev);
                }
            }
        }
        // 2. after a load: reassert one stale facet per tick (not counted against the fight limit)
        if let Some(&f) = self.stale.first() {
            self.reassert(a, store, f, false, ev);
            return;
        }
        // 3. rate-limited drift check
        if let Some(t) = self.last_check_ms {
            if now_ms.saturating_sub(t) < REASSERT_MS {
                return;
            }
        }
        self.last_check_ms = Some(now_ms);
        for f in OWNED_FACETS {
            if self.slots.get(&f).map_or(true, |s| s.state != FacetState::Entered) {
                continue;
            }
            self.wrote = false;
            self.reassert(a, store, f, true, ev);
            if self.wrote || self.phase != Phase::Active {
                return; // one write per check
            }
        }
    }

    fn reassert(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, f: Facet, counted: bool, ev: &mut Vec<PresentationEvent>) {
        let before = self.wrote;
        self.wrote = false;
        let res = self.attempt_enter(a, f);
        let wrote = self.wrote;
        self.wrote = before || wrote;
        match res {
            Ok(true) => {
                self.stale.retain(|x| *x != f);
                self.slots.get_mut(&f).unwrap().enter_tries = 0;
                if wrote {
                    if counted {
                        let n = self.reasserts.entry(f).or_insert(0);
                        *n += 1;
                    }
                    ev.push(PresentationEvent::DriftReasserted(f));
                }
            }
            Ok(false) | Err(WorldError::Refused(_)) | Err(WorldError::Unsupported) => {
                let n = self.reasserts.entry(f).or_insert(0);
                if counted {
                    *n += 1;
                }
                let s = self.slots.get_mut(&f).unwrap();
                s.enter_tries += 1;
                if s.enter_tries >= ENTER_TRIES {
                    self.release(a, store, f, "the game would not keep the change".into(), ev);
                }
            }
            Err(WorldError::NotReady) => {}
            Err(WorldError::Fault(m)) => return self.fault_off(a, store, m.into(), ev),
        }
        if counted && self.reasserts.get(&f).copied().unwrap_or(0) > REASSERT_MAX && self.slots.get(&f).map_or(false, |s| s.state == FacetState::Entered) {
            self.release(a, store, f, "another tool keeps changing it".into(), ev);
        }
    }

    /// Give one facet back on its own (the others stay staged).
    fn release(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, f: Facet, why: String, ev: &mut Vec<PresentationEvent>) {
        self.stale.retain(|x| *x != f);
        let s = self.slots.get_mut(&f).unwrap();
        s.note = Some(why.clone());
        s.state = FacetState::Failed(why.clone());
        s.restore_tries = 0;
        ev.push(PresentationEvent::FacetReleased(f, why));
        if let Step::Fault(m) = self.restore_attempt(a, f, ev) {
            self.fault_off(a, store, m.into(), ev);
        }
    }

    // ------------------------------------------------------------------ restore

    fn owed(&self, f: Facet) -> bool {
        self.ledger.contains(&f) && self.slots.get(&f).map_or(false, |s| matches!(s.state, FacetState::Pending | FacetState::Entered | FacetState::Failed(_)))
    }

    fn original(&self, f: Facet) -> Option<FacetValue> {
        self.originals.iter().find(|v| v.facet() == f).copied()
    }

    /// One restore attempt of one facet: read, write the original if different, read back.
    fn restore_attempt(&mut self, a: &mut dyn PresentationAdapter, f: Facet, ev: &mut Vec<PresentationEvent>) -> Step {
        let Some(orig) = self.original(f) else {
            self.slots.get_mut(&f).unwrap().state = FacetState::Restored;
            return Step::Done;
        };
        let res: Result<bool, WorldError> = (|| {
            let cur = self.read_f(a, f)?;
            if !needs_restore(&orig, &cur) {
                return Ok(true);
            }
            let v = restore_value(&orig, &cur);
            self.put(a, v)?;
            let back = self.read_f(a, f)?;
            Ok(!needs_restore(&orig, &back))
        })();
        let why = match res {
            Ok(true) => {
                let s = self.slots.get_mut(&f).unwrap();
                s.state = FacetState::Restored;
                ev.push(PresentationEvent::FacetRestored(f));
                return Step::Done;
            }
            Err(WorldError::NotReady) => return Step::Pending, // no try consumed: the game cannot be asked yet
            Err(WorldError::Fault(m)) => return Step::Fault(m),
            Ok(false) => "the game did not take the original value back".to_string(),
            Err(WorldError::Unsupported) => "this build cannot write it".to_string(),
            Err(WorldError::Refused(m)) => format!("the game refused: {m}"),
        };
        let s = self.slots.get_mut(&f).unwrap();
        s.restore_tries += 1;
        if s.restore_tries >= RESTORE_TRIES {
            s.state = FacetState::RestoreFailed(why);
            return Step::Done;
        }
        Step::Pending
    }

    fn begin_leave(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        self.phase = Phase::Leaving;
        self.pending_leave = false;
        self.stale.clear();
        for f in OWNED_FACETS {
            let in_ledger = self.ledger.contains(&f);
            if let Some(s) = self.slots.get_mut(&f) {
                if s.state == FacetState::Pending && !in_ledger {
                    s.state = FacetState::Skipped("closed before it was entered".into());
                }
            }
        }
        self.leave_pass(a, store, ev);
    }

    fn leave_pass(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        for f in RESTORE_ORDER {
            if !self.owed(f) {
                continue;
            }
            if let Step::Fault(m) = self.restore_attempt(a, f, ev) {
                return self.fault_off(a, store, m.into(), ev);
            }
        }
        if OWNED_FACETS.iter().any(|f| self.owed(*f)) {
            return; // still in progress: later ticks go on
        }
        let failed: Vec<Facet> = OWNED_FACETS.iter().copied().filter(|f| self.slots.get(f).map_or(false, |s| matches!(s.state, FacetState::RestoreFailed(_)))).collect();
        if !failed.is_empty() {
            self.fail_reason = failed
                .iter()
                .filter_map(|f| match &self.slots[f].state {
                    FacetState::RestoreFailed(r) => Some(format!("{f:?}: {r}")),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("; ");
            self.phase = Phase::Failed;
            ev.push(PresentationEvent::RestoreFailed(failed));
            return;
        }
        self.world_restored = true;
        match store.clear() {
            Ok(()) => self.clear_pending = false,
            Err(_) => self.clear_pending = true, // harmless: a later boot finds nothing to change and clears it
        }
        self.phase = Phase::Closed;
        ev.push(PresentationEvent::Restored);
    }

    /// A fault: no more game calls after exactly one best-effort restore pass.
    fn fault_off(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, why: String, ev: &mut Vec<PresentationEvent>) {
        let had_session = !self.world_restored;
        if self.record_kept {
            // a recovery-time fault: the record is still unresolved, the world is not known to be restored
        } else if had_session {
            for f in RESTORE_ORDER {
                if self.owed(f) {
                    if let Step::Fault(_) = self.restore_attempt(a, f, ev) {
                        break; // the game faults again: no more calls
                    }
                }
            }
            let all = !OWNED_FACETS.iter().any(|f| self.owed(*f) || matches!(self.slots.get(f).map(|s| &s.state), Some(FacetState::RestoreFailed(_))));
            if all {
                self.world_restored = true;
                if store.clear().is_err() {
                    self.clear_pending = true;
                }
            } else {
                self.mark_record_kept("the game faulted before the world could be put back");
            }
        }
        self.phase = Phase::Off;
        ev.push(PresentationEvent::Off(why));
    }

    /// A record this layer could not resolve stays on the store and the layer is (about to be) `Off`: the world is NOT
    /// known to be restored. `recovery()` carries the plain reason; Retry/Discard are accepted from `Off`.
    fn mark_record_kept(&mut self, why: &str) {
        self.record_kept = true;
        self.world_restored = false;
        self.recovery = Some(RecoveryRequired {
            message: format!("The saved world record was kept and the world was not restored: {why}."),
            unresolved: Vec::new(),
            facets: Vec::new(),
            doubt: Some(why.to_string()),
            record_unreadable: false,
        });
    }

    // ------------------------------------------------------------------ crash recovery

    /// The model of this layer's staging, for the shared recovery decision.
    fn recovery_model(clear: Option<u32>) -> RecoveryModel<'static> {
        let mut studio = vec![
            FacetValue::Entities { frozen: true, population_stopped: true },
            FacetValue::Input { blocked: true },
        ];
        if let Some(id) = clear {
            studio.push(FacetValue::Weather { id, locked: true });
        }
        RecoveryModel {
            studio,
            // Weather: with no clear id known now, "locked" is the only evidence of our staging.
            is_staged: Box::new(move |f, v| match (f, v) {
                (Facet::Weather, FacetValue::Weather { id, locked }) => *locked && clear.map_or(true, |c| c == *id),
                _ => matches_studio(f, v, clear),
            }),
            is_original: Box::new(|o, c| !needs_restore(o, c)),
            restore_value: Box::new(|o, c| restore_value(o, c)),
            order: &RESTORE_ORDER,
        }
    }

    /// Restore from the durable record of an earlier run. Only in `Closed`. `max_age_ms` bounds the record's age.
    /// The decision is the shared `world_machine::plan_recovery`; see the module doc. A record is never silently
    /// discarded: anything unverifiable keeps it and enters `Phase::RecoveryRequired`.
    pub fn recover(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64, max_age_ms: u64) -> RecoverReport {
        if self.phase != Phase::Closed {
            return RecoverReport { outcome: PresentationRecovery::Skipped, events: Vec::new() };
        }
        self.recovery_max_age_ms = max_age_ms;
        let mut ev = Vec::new();
        let outcome = self.run_recovery(a, store, now_ms, max_age_ms, &mut ev);
        RecoverReport { outcome, events: ev }
    }

    fn run_recovery(&mut self, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64, max_age_ms: u64, ev: &mut Vec<PresentationEvent>) -> PresentationRecovery {
        let retrying = self.phase == Phase::RecoveryRequired;
        let rec = match store.load() {
            Ok(None) => {
                self.recovery = None;
                self.record_kept = false;
                self.phase = Phase::Closed;
                self.world_restored = true;
                return PresentationRecovery::NoRecord;
            }
            Ok(Some(r)) => r,
            Err(e) => {
                let info = RecoveryRequired::unreadable(&e);
                ev.push(PresentationEvent::RecoveryRequired(info.message.clone()));
                self.recovery = Some(info);
                self.record_kept = false;
                self.phase = Phase::RecoveryRequired;
                self.world_restored = false;
                return PresentationRecovery::StoreError(e);
            }
        };
        if rec.environment != Environment::CurrentLocation || rec.ledger.iter().any(|f| !may_write(*f)) || rec.studio_pose.is_some() {
            return PresentationRecovery::Foreign("the record was not written by the presentation layer; left in place".into());
        }
        let model = Self::recovery_model(a.clear_weather_id());
        let snap = match snapshot_for_recovery(&rec, a) {
            Ok(s) => s,
            Err(m) => {
                self.mark_record_kept("the game faulted while checking it");
                self.fault_off(a, store, m, ev);
                return PresentationRecovery::Deferred("fault".into());
            }
        };
        let mut plan = plan_recovery(Some(&rec), &snap, now_ms, max_age_ms, &model);
        if plan.outcome == PlanOutcome::Deferred {
            return PresentationRecovery::Deferred(plan.message);
        }
        if let Err(m) = apply_recovery(&mut plan, a, &model) {
            self.mark_record_kept("the game faulted while restoring it");
            self.fault_off(a, store, m, ev);
            return PresentationRecovery::Deferred("fault during recovery".into());
        }
        for f in &plan.facets {
            if f.resolved && f.note == "restored to the original" {
                ev.push(PresentationEvent::FacetRestored(f.facet));
            }
        }
        match plan.outcome {
            PlanOutcome::Restored => match store.clear() {
                Ok(()) => {
                    self.recovery = None;
                    self.record_kept = false;
                    self.phase = Phase::Closed;
                    self.world_restored = true;
                    if plan.nothing_to_restore {
                        let why = "The saved world record listed nothing to restore; it was removed".to_string();
                        ev.push(PresentationEvent::Refused(why.clone()));
                        PresentationRecovery::Cleared(why)
                    } else {
                        ev.push(PresentationEvent::Restored);
                        PresentationRecovery::Restored(rec.ledger)
                    }
                }
                Err(e) => PresentationRecovery::StoreError(e),
            },
            _ => {
                let info = RecoveryRequired::from_plan(&plan);
                if !retrying || self.recovery.as_ref().map(|r| &r.message) != Some(&info.message) {
                    ev.push(PresentationEvent::RecoveryRequired(info.message.clone()));
                }
                self.recovery = Some(info.clone());
                self.record_kept = false;
                self.phase = Phase::RecoveryRequired;
                self.world_restored = false;
                PresentationRecovery::RecoveryRequired(info)
            }
        }
    }

    /// The user's explicit decision to forget the kept record. Only in `RecoveryRequired`.
    fn discard_recovery(&mut self, store: &mut dyn RecordStore, ev: &mut Vec<PresentationEvent>) {
        if self.phase != Phase::RecoveryRequired && !(self.phase == Phase::Off && self.record_kept) {
            return;
        }
        match store.clear() {
            Ok(()) => {
                let was = self.recovery.take().map(|r| r.message).unwrap_or_default();
                let note = format!("The user discarded the saved world record without restoring it ({was})");
                self.recovery_log.push(note.clone());
                self.notes.push(note.clone());
                self.record_kept = false;
                self.phase = Phase::Closed;
                self.world_restored = true;
                ev.push(PresentationEvent::RecoveryDiscarded(note));
            }
            Err(e) => ev.push(PresentationEvent::Refused(format!("The saved world record could not be removed ({e}); it was kept"))),
        }
    }
}

/// Mock adapter with fault injection, for host tests of this layer (and of hosts built on it).
pub mod mock {
    use super::*;

    /// What must keep running while the presentation is active.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Activity {
        pub rendering: bool,
        pub streaming: bool,
        pub wardrobe: bool,
    }

    pub struct MockAdapter {
        pub vals: BTreeMap<Facet, FacetValue>,
        pub support: BTreeMap<Facet, Support>,
        pub clear_id: Option<u32>,
        pub subject: Result<Subject, WorldError>,
        pub gates: GateInfo,
        /// Every write attempt, applied or not.
        pub writes: Vec<FacetValue>,
        pub write_count: u64,
        /// The nth (1-based) write call fails with `Refused`, once.
        pub fail_on_nth_write: Option<u64>,
        /// The nth write call is a fault, once.
        pub fault_on_nth_write: Option<u64>,
        /// Writes of these facets return Ok but change nothing.
        pub drop_writes: BTreeSet<Facet>,
        /// Writes of these facets fail with `Refused` until removed.
        pub fail_writes: BTreeSet<Facet>,
        /// After a write of the facet, an "other tool" immediately sets this value (a persistent fight).
        pub fight: BTreeMap<Facet, FacetValue>,
        /// Every call answers NotReady (a loading screen).
        pub not_ready: bool,
        pub unreadable: BTreeSet<Facet>,
        /// Writes of facets the presentation must never write.
        pub forbidden: Vec<FacetValue>,
        pub activity: Activity,
    }

    pub fn default_values() -> BTreeMap<Facet, FacetValue> {
        let mut v = BTreeMap::new();
        v.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 8, minute: 30, second: 0 });
        v.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
        v.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        v.insert(Facet::Input, FacetValue::Input { blocked: false });
        v
    }

    pub fn known_gates() -> GateInfo {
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

    impl MockAdapter {
        /// Claims nothing (the trait defaults).
        pub fn new() -> MockAdapter {
            MockAdapter {
                vals: default_values(),
                support: BTreeMap::new(),
                clear_id: None,
                subject: Ok(Subject { protagonist: crate::models::Protagonist::Lucia, model_key: 10 }),
                gates: known_gates(),
                writes: Vec::new(),
                write_count: 0,
                fail_on_nth_write: None,
                fault_on_nth_write: None,
                drop_writes: BTreeSet::new(),
                fail_writes: BTreeSet::new(),
                fight: BTreeMap::new(),
                not_ready: false,
                unreadable: BTreeSet::new(),
                forbidden: Vec::new(),
                activity: Activity { rendering: true, streaming: true, wardrobe: true },
            }
        }
        /// Every owned facet verified, clear weather id 7 known.
        pub fn verified() -> MockAdapter {
            let mut m = MockAdapter::new();
            for f in OWNED_FACETS {
                m.support.insert(f, Support::Verified);
            }
            m.clear_id = Some(7);
            m
        }
        /// The game's own time passes only while the clock is not frozen.
        pub fn advance_clock(&mut self, seconds: u32) {
            if let Some(FacetValue::Clock { frozen: false, hour, minute, second }) = self.vals.get_mut(&Facet::Clock) {
                let t = (*hour as u32 * 3600 + *minute as u32 * 60 + *second as u32 + seconds) % 86_400;
                *hour = (t / 3600) as u8;
                *minute = (t / 60 % 60) as u8;
                *second = (t % 60) as u8;
            }
        }
        /// A game load: clock replaced and unfrozen, entities and input reset, weather unlocked.
        pub fn load_reset(&mut self) {
            self.vals = default_values();
            self.vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 15, minute: 41, second: 23 });
        }
        pub fn external_set(&mut self, v: FacetValue) {
            self.vals.insert(v.facet(), v);
        }
        /// A wardrobe request, a streaming wait and a frame all need these to be alive.
        pub fn wardrobe_op_works(&self) -> bool {
            self.activity.rendering && self.activity.streaming && self.activity.wardrobe
        }
    }

    impl World for MockAdapter {
        fn subject(&mut self) -> Result<Subject, WorldError> {
            if self.not_ready {
                return Err(WorldError::NotReady);
            }
            self.subject.clone()
        }
        fn read(&mut self, facet: Facet) -> Result<FacetValue, WorldError> {
            if self.not_ready {
                return Err(WorldError::NotReady);
            }
            if self.unreadable.contains(&facet) {
                return Err(WorldError::Unsupported);
            }
            self.vals.get(&facet).copied().ok_or(WorldError::Unsupported)
        }
        fn write(&mut self, value: FacetValue) -> Result<(), WorldError> {
            self.write_count += 1;
            self.writes.push(value);
            let f = value.facet();
            if !may_write(f) {
                // writing a pose or a camera is what would break rendering and streaming of the studio
                self.forbidden.push(value);
                self.activity.streaming = false;
                self.activity.rendering = false;
            }
            if self.not_ready {
                return Err(WorldError::NotReady);
            }
            if self.fault_on_nth_write == Some(self.write_count) {
                self.fault_on_nth_write = None;
                return Err(WorldError::Fault("injected fault"));
            }
            if self.fail_on_nth_write == Some(self.write_count) {
                self.fail_on_nth_write = None;
                return Err(WorldError::Refused("injected failure"));
            }
            if self.fail_writes.contains(&f) {
                return Err(WorldError::Refused("injected failure"));
            }
            if !self.drop_writes.contains(&f) {
                self.vals.insert(f, value);
            }
            if let Some(v) = self.fight.get(&f) {
                self.vals.insert(f, *v);
            }
            Ok(())
        }
        fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
            if self.not_ready {
                return Err(WorldError::NotReady);
            }
            Ok(self.gates.clone())
        }
    }

    impl PresentationAdapter for MockAdapter {
        fn support(&mut self, facet: Facet) -> Support {
            match self.support.get(&facet) {
                Some(s) => s.clone(),
                None => match facet {
                    Facet::Weather => Support::Unsupported(WEATHER_UNSUPPORTED.into()),
                    _ => Support::Unverified(UNVERIFIED.into()),
                },
            }
        }
        fn clear_weather_id(&mut self) -> Option<u32> {
            self.clear_id
        }
    }
}
