//! The Wardrobe Studio's world state machine: enter a staged world (clock frozen at noon, weather clear, nearby
//! entities frozen, player input blocked, studio camera, and for environments that move the player, a new
//! position), keep it staged, and put EVERYTHING back, whatever happens. Pure: it never touches the game. Game
//! operations arrive as `&mut dyn World`, the durable restore record as `&mut dyn RecordStore`, time as `now_ms`;
//! the host (DLL or tests' mock) supplies them, like `Studio::frame` takes `&mut dyn Game`.
//!
//! # Three world states (never interchangeable)
//! - ORIGINAL: read from the game before our first write; immutable until the studio closes; the only authority
//!   for "give back".
//! - STUDIO: what we want while active (`studio_values`), computed from the request, never from the game.
//! - ACTUAL: what the last read-back said (`report`). The machine only believes a facet from a read, never from
//!   "I wrote it". Drift = ACTUAL differs from STUDIO while active.
//!
//! # Phases
//! `Closed` -> `Entering` (one world write per `Tick`, so an interrupt can land between any two writes) ->
//! `Active` -> `Leaving` (restore passes, bounded) -> `Closed`. Side states: `Yielded` (no studio write is
//! made; the game or the player took the world, or a loading screen is running; restore is pending and runs on the
//! next Tick/Close/Resume), `Failed` (restore did not complete after `RESTORE_TRIES` passes: record kept, plain
//! reason, `Close` or a save/shutdown interrupt tries again), `Off` (a fault: no more game calls, after exactly one
//! best-effort restore pass), `RecoveryRequired` (crash recovery could not verify the record or some facets: record
//! kept, `Open` refused, left only by `Input::RetryRecovery` / `Input::DiscardRecovery`; see "Crash recovery").
//!
//! # Write-ahead record
//! Before the first world write the record (ORIGINALs, planned ledger, environment, studio pose, subject, time) is
//! persisted; a failed save refuses entry and nothing is written. The persisted ledger is the PLANNED set (a
//! superset of what was actually written). Chosen over a per-facet re-save because a crash between "write issued"
//! and "record updated" would otherwise leave a written facet unrecorded; a superset is always safe because
//! restore is diff-based (a facet we never wrote still equals its ORIGINAL and is not touched). The in-memory ledger
//! is the set of facets whose write was ATTEMPTED (a failed write may have partly applied).
//!
//! # Restore: diff-based, idempotent, per-facet independent
//! Only ledger facets whose ACTUAL differs from ORIGINAL are written. Order: position FIRST, then camera, input,
//! entities, then clock and weather. One facet failing never stops the others; failures are retried by later
//! Ticks, then reported as `Failed` with the list. Position is written back only if the player is still near the
//! studio pose (never teleport someone the game moved), and never after a death, mission, cutscene or a change of
//! protagonist (the game owns the position then). A completed restore clears the record. Restoring twice is a
//! read-only no-op.
//!
//! # Coordination contract with the appearance side
//! The machine never touches appearance. Output is a plain `StudioEvent` list. A coordinator must:
//! - on `SubjectChanged` (a model or protagonist change was seen), tell the appearance side to revalidate;
//! - treat `Restored` and `save_allowed()` as independent of any clothing operation: a failed or stuck clothing job
//!   cannot block world restore, and a failed teleport/camera write cannot touch the appearance;
//! - forward the same loading/save/shutdown/fault signals to both sides (`Interrupt` here, tryon's there);
//! - ask `save_allowed()` before letting a save proceed (true only when the world is restored).
//!
//! # Crash recovery: ONE decision function, never a silent discard
//! `plan_recovery` (record + `RecoverySnapshot` of the current world + now + subject -> `RecoveryPlan`) is the single
//! authority on what a crash-recovery may do. `StudioWorld::recover` and `presentation::Presentation::recover` both
//! call `evaluate_recovery` and only execute its per-facet actions with their own write machinery; neither has a second
//! copy of the rules. `worldrec::assess` is a lower-level, store-side helper and is NOT consulted by recovery.
//! - Per facet: ORIGINAL (record), STUDIO (what the studio staged it to) and ACTUAL (read now) are compared. ACTUAL ==
//!   ORIGINAL: resolved, nothing to write. ACTUAL == STUDIO: restored to ORIGINAL (a write, read back). ACTUAL matches
//!   neither (the game or the player changed it since, or it cannot be read, or the record has no original): left alone
//!   and reported UNRESOLVED. The pose is only ever written back when the player is near the STUDIO pose
//!   (`POSE_NEAR`); near the ORIGINAL pose it is resolved; elsewhere, or unreadable/NaN, it is unresolved.
//! - Record-level doubt (unknown version, dated in the future, too old, another character) disables every write (the
//!   originals themselves cannot be trusted); every facet is only reported.
//! - Anything unresolved (or any record-level doubt) PRESERVES the record on the store, writes nothing unrelated, and
//!   enters `Phase::RecoveryRequired` with a `RecoveryRequired` (message, unresolved facets, the three states per
//!   facet). A record the store cannot read (corrupt) stays on disk too and enters the same state ("record
//!   unreadable"). The only exits are explicit: `Input::RetryRecovery` (re-evaluates; clears the record only when every
//!   facet is verified) or `Input::DiscardRecovery` (the user's decision to forget the record: the only path that
//!   clears an unverifiable record, logged in `recovery_log`). While `RecoveryRequired`, `Open` is refused.
//! - A record with nothing in its ledger and a trusted version holds nothing to restore and is cleared.
//!
//! # Deliberate limits
//! `Yielded` caused by a loading screen waits for an explicit `Input::Resume`; the machine has no timer for it.
//! Not-ready reads in a Tick are tolerated `NOT_READY_TICKS` times and then also count as a loading screen.

use std::collections::BTreeMap;

use crate::presentation::FacetAvailability;
use crate::world::{check_gate_policy, gate_state, GateClass, GATE_TABLE, DevOverride, Availability, CameraMode, Environment, Facet, FacetValue, GateInfo, Pose, Subject as WorldSubject, World, WorldError, NOON};

/// Version written into records; a record with another version is never acted on: it is kept and recovery reports it.
pub const RECORD_VERSION: u32 = 1;
/// Restore passes before the machine gives up and reports `Failed`.
pub const RESTORE_TRIES: u32 = 5;
/// Consecutive not-ready answers tolerated for one write or one tick read.
pub const NOT_READY_TICKS: u32 = 3;
/// How long a loading-screen yield waits for the host's `Resume` before the machine resumes by itself.
pub const LOADING_LEASE_MS: u64 = 60_000;
/// Minimum time between drift checks while active.
pub const REASSERT_MS: u64 = 250;
/// Times one facet is re-asserted before the studio gives up and leaves (another tool is fighting for it).
pub const REASSERT_MAX: u32 = 5;
/// The player counts as "still at the studio" within this distance (game units); beyond it the world was taken.
pub const POSE_NEAR: f32 = 4.0;
/// Consecutive `Active` ticks on which a REQUIRED gate (see `GATE_TABLE`) is unreadable (`None`) or `gate_info` itself
/// fails (not a fault) before the studio ends through the normal safe restore. PROVISIONAL: a design choice, not
/// evidence-based; entry is fail-closed, this keeps continuation from being fail-open for ever. A known-unsafe reading
/// ends the session at once and never waits for this bound. While a loading screen is yielded the load lease applies.
pub const GATE_UNKNOWN_TICKS: u32 = 5;
/// Below this health fraction (when known) entry is refused. A design choice, not a game constant.
pub const MIN_HEALTH_FRACTION: f32 = 0.25;

/// The durable restore record (the lead reconciles this with the worldrec parser). Plain data, all public.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldRecord {
    /// `RECORD_VERSION`.
    pub version: u32,
    /// Protagonist and model at capture time.
    pub subject: WorldSubject,
    /// ORIGINAL value of every facet that could be read (including ones never written).
    pub originals: Vec<FacetValue>,
    /// Facets the studio is allowed to write, hence the only ones recovery may restore (planned set).
    pub ledger: Vec<Facet>,
    pub environment: Environment,
    /// Wall-clock milliseconds when the record was written (the `now_ms` the machine was given at Open). It MUST be a
    /// wall clock that survives a process restart (not boot-relative or process-relative): `recover` compares it with
    /// the `now_ms` of a later process, so a clock that restarts from zero makes every record look "from the future"
    /// and be discarded. See `worldfile` / `worldrec` for the file side of the same requirement.
    pub written_at_ms: u64,
    /// Where the studio put the player (None: the environment did not move them).
    pub studio_pose: Option<Pose>,
}

/// Where the record lives (a file beside the DLL; a memory cell in tests).
pub trait RecordStore {
    fn save(&mut self, rec: &WorldRecord) -> Result<(), String>;
    fn load(&mut self) -> Result<Option<WorldRecord>, String>;
    fn clear(&mut self) -> Result<(), String>;
    /// Is ANY record in the store, whatever run wrote it? Used for the single-writer / open-refusal checks only
    /// (`recover` keeps `load`'s own rules, e.g. a same-boot record is a live session, not a crash). The default asks
    /// `load`; a store whose `load` hides some records (`FileRecordStore`: its own boot id) must override it. A
    /// record that exists but cannot be read counts as present (`Ok(true)`) when the store can tell, else `Err`.
    fn has_record(&mut self) -> Result<bool, String> {
        self.load().map(|r| r.is_some())
    }
}

/// In-memory store with failure injection (for tests and hosts without a file).
#[derive(Default, Debug)]
pub struct MemoryRecordStore {
    pub rec: Option<WorldRecord>,
    /// The next this-many calls of each kind fail.
    pub fail_save: u32,
    pub fail_load: u32,
    pub fail_clear: u32,
    pub saves: u32,
    pub clears: u32,
}

impl RecordStore for MemoryRecordStore {
    fn save(&mut self, rec: &WorldRecord) -> Result<(), String> {
        if self.fail_save > 0 {
            self.fail_save -= 1;
            return Err("disk full".into());
        }
        self.saves += 1;
        self.rec = Some(rec.clone());
        Ok(())
    }
    fn load(&mut self) -> Result<Option<WorldRecord>, String> {
        if self.fail_load > 0 {
            self.fail_load -= 1;
            return Err("cannot read record".into());
        }
        Ok(self.rec.clone())
    }
    fn clear(&mut self) -> Result<(), String> {
        if self.fail_clear > 0 {
            self.fail_clear -= 1;
            return Err("cannot remove record".into());
        }
        self.clears += 1;
        self.rec = None;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Closed,
    Entering,
    Active,
    Leaving,
    Yielded,
    Failed,
    Off,
    /// Crash recovery could not verify the record or some facets: the record is kept, nothing unrelated was written,
    /// `recovery()` says what is unresolved. Only `Input::RetryRecovery` or `Input::DiscardRecovery` leave it.
    RecoveryRequired,
}

/// Things that end or pause the studio from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    LoadingScreen,
    ModelChanged,
    SaveStarting,
    MissionStarted,
    CutsceneStarted,
    Death,
    Fault,
    MenuShutdown,
    GameExit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Open(Environment),
    Close,
    Tick,
    Interrupt(Interrupt),
    /// The loading screen is over.
    Resume,
    /// Only in `RecoveryRequired`: re-evaluate the kept record against the world as it is now (may clear it).
    RetryRecovery,
    /// Only in `RecoveryRequired`: the user's explicit decision to forget the kept record without restoring it.
    DiscardRecovery,
}

/// What a coordinator can react to.
#[derive(Clone, Debug, PartialEq)]
pub enum StudioEvent {
    EnteredStudio,
    Restored,
    RestoreFailed(Vec<Facet>),
    Refused(String),
    Yielded(String),
    DriftReasserted(Facet),
    /// Model or protagonist changed: the appearance side should revalidate.
    SubjectChanged,
    /// A fault switched the studio off.
    Off(String),
    /// Recovery could not finish; the record was kept. The user-facing message.
    RecoveryRequired(String),
    /// The user discarded the kept record (the message says what was left unresolved).
    RecoveryDiscarded(String),
}

/// Why entry is refused: which gate and a plain-language reason.
#[derive(Clone, Debug, PartialEq)]
pub struct GateRefusal {
    pub gate: &'static str,
    pub reason: String,
    /// For `gate == "unverified"`: the ids (`GATE_TABLE` names, in table order) of the gates that could not be
    /// verified and block entry. Empty for every other refusal. The same names appear in `reason`.
    pub blocking: Vec<&'static str>,
}

/// Names of the gates the game could not answer (`None`), in table order.
pub fn unknown_gates(g: &GateInfo) -> Vec<&'static str> {
    // Same rule as the gate policy (`gate_state`): a non-finite health reading is unknown, never "known".
    ["player", "pause", "vehicle", "wanted level", "health", "loading", "cutscene", "mission", "interior transition", "phone", "swimming", "ragdoll"]
        .into_iter()
        .filter(|n| gate_state(g, n).is_none())
        .collect()
}

/// The gate table on game state only, FAIL-CLOSED (see `world::check_gate_policy`, GATE-POLICY.md): a known-unsafe gate
/// refuses, and so does an unknown Required or DeferredRequired gate. No override applies here.
pub fn check_gate_info(g: &GateInfo) -> Result<(), GateRefusal> {
    check_gate_policy(g, Environment::DressingRoom, None).map(|_| ())
}

/// Availability of the environment, then the game-state gates. `CurrentLocation` is allowed (development).
pub fn check_gate(g: &GateInfo, env: Environment) -> Result<(), GateRefusal> {
    if let Availability::Locked(why) = env.availability() {
        return Err(GateRefusal { gate: "environment", reason: why.to_string(), blocking: Vec::new() });
    }
    check_gate_info(g)
}

/// Caller-provided settings.
#[derive(Clone, Copy, Debug)]
pub struct StudioConfig {
    /// Index of the "clear" weather in the game's loaded list, resolved by the caller at run time. None = weather
    /// is left alone (and the status says so).
    pub weather_clear_id: Option<u32>,
    /// Where the player is put by environments that move them (required for those, otherwise entry is refused).
    pub studio_pose: Option<Pose>,
    /// The studio camera (None = camera left alone).
    pub camera: Option<CameraMode>,
    /// Availability rule; the default is `Environment::availability`. Hosts and tests may override.
    pub availability: fn(Environment) -> Availability,
}

impl Default for StudioConfig {
    fn default() -> Self {
        StudioConfig { weather_clear_id: None, studio_pose: None, camera: None, availability: |e| e.availability() }
    }
}

/// Per-facet view of the three states.
#[derive(Clone, Debug, PartialEq)]
pub struct FacetReport {
    pub facet: Facet,
    pub original: Option<FacetValue>,
    pub studio: Option<FacetValue>,
    pub actual: Option<FacetValue>,
    /// ACTUAL is known and differs from STUDIO.
    pub drifted: bool,
}

/// Result of `recover`.
#[derive(Clone, Debug, PartialEq)]
pub enum RecoverOutcome {
    NoRecord,
    /// The ledger facets were restored (or already original) and the record cleared.
    Restored(Vec<Facet>),
    /// The record held nothing to restore (empty ledger) or was discarded by the user: removed. Plain words.
    Cleared(String),
    /// The record could not be verified (or facets are unresolved): KEPT, nothing unrelated written, the machine is in
    /// `Phase::RecoveryRequired`. Also entered (as `StoreError`) when the store cannot read the record.
    RecoveryRequired(RecoveryRequired),
    /// Restore did not complete; record kept; the facets that failed.
    Failed(Vec<Facet>),
    /// The game could not be asked yet (not ready): record kept, try again later.
    Deferred(String),
    /// The store failed. When it failed to LOAD, the machine is also in `Phase::RecoveryRequired` (record unreadable).
    StoreError(String),
    /// Not called in the Closed phase.
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecoverReport {
    pub outcome: RecoverOutcome,
    pub events: Vec<StudioEvent>,
}

// ---------------------------------------------------------------------------------------------------------------
// Crash recovery: the one shared decision (see the module doc, "Crash recovery").
// ---------------------------------------------------------------------------------------------------------------

/// What one read of the world answered, as `plan_recovery` sees it.
#[derive(Clone, Debug, PartialEq)]
pub enum Observed {
    Value(FacetValue),
    /// The game cannot be asked yet: the whole recovery is deferred (record kept, nothing written).
    NotReady,
    /// Unsupported / refused / wrong kind of value: the facet cannot be verified.
    Unreadable(String),
}

/// The current world as far as recovery needs it. Built by `snapshot_for_recovery` (or by a test).
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSnapshot {
    /// None = the game could not say who the player is yet.
    pub subject: Option<WorldSubject>,
    pub facets: BTreeMap<Facet, Observed>,
}

/// Per-facet decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FacetAction {
    /// ACTUAL already equals ORIGINAL (or, for the pose, the player stands at the original place): nothing to write.
    AlreadyOriginal,
    /// ACTUAL equals the STUDIO value: write ORIGINAL back and read it back.
    RestoreToOriginal,
    /// ACTUAL matches neither (or cannot be read, or the record cannot be trusted): left alone and reported.
    Unresolved,
}

/// ORIGINAL / STUDIO / ACTUAL of one facet and what recovery decided (and, after `apply_recovery`, achieved).
#[derive(Clone, Debug, PartialEq)]
pub struct FacetRecovery {
    pub facet: Facet,
    pub original: Option<FacetValue>,
    pub studio: Option<FacetValue>,
    pub actual: Option<FacetValue>,
    pub action: FacetAction,
    /// Verified original (a read says so). Only true for `AlreadyOriginal` and for a verified restore.
    pub resolved: bool,
    /// Plain words: why it is unresolved, or what was done.
    pub note: String,
}

/// Overall outcome of a recovery decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanOutcome {
    NoRecord,
    /// Every facet is (or will be, after the planned writes) verified original and the record can be cleared.
    Restored,
    /// Something is unresolved or the record cannot be trusted: keep the record, write nothing unrelated.
    RecoveryRequired,
    /// The game could not be asked yet.
    Deferred,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryPlan {
    pub outcome: PlanOutcome,
    pub facets: Vec<FacetRecovery>,
    /// Record-level doubt (unknown version, future-dated, too old, another character): no write is planned at all.
    pub doubt: Option<String>,
    /// The record held nothing to restore (empty ledger, trusted): it is simply cleared.
    pub nothing_to_restore: bool,
    /// Deferral reason, or the user-facing RecoveryRequired message.
    pub message: String,
}

impl RecoveryPlan {
    pub fn unresolved(&self) -> Vec<Facet> {
        self.facets.iter().filter(|f| !f.resolved && f.action == FacetAction::Unresolved).map(|f| f.facet).collect()
    }
    /// Recompute `outcome` and `message` from the facets (after `apply_recovery` changed them).
    fn settle(&mut self) {
        if self.outcome == PlanOutcome::Deferred || self.outcome == PlanOutcome::NoRecord {
            return;
        }
        let unresolved = self.unresolved();
        if unresolved.is_empty() && self.doubt.is_none() {
            self.outcome = PlanOutcome::Restored;
            self.message.clear();
            return;
        }
        self.outcome = PlanOutcome::RecoveryRequired;
        self.message = required_message(&unresolved, self.doubt.as_deref());
    }
}

/// The user-facing message of the RecoveryRequired state.
pub fn required_message(unresolved: &[Facet], doubt: Option<&str>) -> String {
    let names = unresolved.iter().map(|f| format!("{:?}", f).to_lowercase()).collect::<Vec<_>>().join(", ");
    match (unresolved.is_empty(), doubt) {
        (false, None) => format!("Some world settings could not be restored: {}.", names),
        (false, Some(d)) => format!("Some world settings could not be restored: {}. The saved record cannot be trusted: {}.", names, d),
        (true, Some(d)) => format!("The saved world record could not be verified: {}. It was kept and nothing was changed.", d),
        (true, None) => "Some world settings could not be restored.".to_string(),
    }
}

/// What a recovering layer must be asked about "STUDIO": what its staged values look like and how to put one back.
pub struct RecoveryModel<'a> {
    /// STUDIO values the layer stages (for the report only; may be partial).
    pub studio: Vec<FacetValue>,
    /// Does `v` equal what the layer stages for this facet? (Pose is decided by distance, not by this.)
    pub is_staged: Box<dyn Fn(Facet, &FacetValue) -> bool + 'a>,
    /// Does `cur` count as the ORIGINAL `orig`?
    pub is_original: Box<dyn Fn(&FacetValue, &FacetValue) -> bool + 'a>,
    /// The value to write to give `orig` back, given the current value (the presentation clock keeps the time of day).
    pub restore_value: Box<dyn Fn(&FacetValue, &FacetValue) -> FacetValue + 'a>,
    /// Write order.
    pub order: &'a [Facet],
}

fn pose_of(v: &FacetValue) -> Option<Pose> {
    if let FacetValue::Pose(p) = v {
        Some(*p)
    } else {
        None
    }
}

/// The facets recovery looks at: the ledger, plus the pose whenever the record has a pose reference (studio pose or
/// original pose), so that a player who is somewhere else is noticed.
pub fn recovery_facets(rec: &WorldRecord) -> Vec<Facet> {
    let mut v: Vec<Facet> = Facet::ALL.iter().copied().filter(|f| rec.ledger.contains(f)).collect();
    let has_ref = rec.studio_pose.is_some() || rec.originals.iter().any(|o| o.facet() == Facet::Pose);
    if has_ref && !v.contains(&Facet::Pose) {
        v.insert(0, Facet::Pose);
    }
    v
}

/// THE shared decision: record + world snapshot + now + subject (inside the snapshot) -> plan. Pure.
/// See the module doc ("Crash recovery") for the rules.
pub fn plan_recovery(rec: Option<&WorldRecord>, snap: &WorldSnapshot, now_ms: u64, max_age_ms: u64, model: &RecoveryModel) -> RecoveryPlan {
    let mk = |outcome, message: String| RecoveryPlan { outcome, facets: Vec::new(), doubt: None, nothing_to_restore: false, message };
    let Some(rec) = rec else { return mk(PlanOutcome::NoRecord, String::new()) };
    let Some(subject) = snap.subject else { return mk(PlanOutcome::Deferred, "The game is not ready yet".into()) };
    for f in recovery_facets(rec) {
        if matches!(snap.facets.get(&f), Some(Observed::NotReady)) {
            return mk(PlanOutcome::Deferred, format!("The game cannot be asked about {:?} yet", f));
        }
    }
    let doubt: Option<String> = if rec.version != RECORD_VERSION {
        Some("the record has an unknown version".into())
    } else if rec.written_at_ms > now_ms {
        Some("the record is dated in the future".into())
    } else if now_ms - rec.written_at_ms > max_age_ms {
        Some("the record is too old".into())
    } else if subject != rec.subject && !rec.ledger.is_empty() {
        Some("the record belongs to another character".into())
    } else {
        None
    };
    if doubt.is_none() && rec.ledger.is_empty() {
        let mut p = mk(PlanOutcome::Restored, String::new());
        p.nothing_to_restore = true;
        return p;
    }
    let original_of = |f: Facet| rec.originals.iter().find(|v| v.facet() == f).copied();
    let studio_of = |f: Facet| -> Option<FacetValue> {
        if f == Facet::Pose {
            return rec.studio_pose.map(FacetValue::Pose);
        }
        model.studio.iter().find(|v| v.facet() == f).copied()
    };
    let mut facets = Vec::new();
    for f in recovery_facets(rec) {
        let original = original_of(f);
        let studio = studio_of(f);
        let in_ledger = rec.ledger.contains(&f);
        let (actual, mut action, mut note) = match snap.facets.get(&f) {
            Some(Observed::Value(a)) if a.facet() == f => {
                let a = *a;
                let (act, note) = decide(f, &a, original.as_ref(), rec, in_ledger, model);
                (Some(a), act, note)
            }
            Some(Observed::Unreadable(why)) => (None, FacetAction::Unresolved, format!("it cannot be read ({})", why)),
            _ => (None, FacetAction::Unresolved, "it was not read".to_string()),
        };
        if let Some(d) = &doubt {
            if action == FacetAction::RestoreToOriginal {
                action = FacetAction::Unresolved;
                note = format!("not restored: {}", d);
            }
        }
        facets.push(FacetRecovery { facet: f, original, studio, actual, action, resolved: action == FacetAction::AlreadyOriginal, note });
    }
    let mut plan = RecoveryPlan { outcome: PlanOutcome::Restored, facets, doubt, nothing_to_restore: false, message: String::new() };
    plan.settle();
    plan
}

/// One facet: ORIGINAL / STUDIO / ACTUAL -> action.
fn decide(f: Facet, a: &FacetValue, original: Option<&FacetValue>, rec: &WorldRecord, in_ledger: bool, model: &RecoveryModel) -> (FacetAction, String) {
    if f == Facet::Pose {
        let p = pose_of(a).expect("facet() == Pose");
        if p.pos.iter().any(|c| !c.is_finite()) {
            return (FacetAction::Unresolved, "the player's position is not readable".into());
        }
        let orig = original.and_then(pose_of);
        if let Some(o) = &orig {
            if (model.is_original)(&FacetValue::Pose(*o), a) {
                return (FacetAction::AlreadyOriginal, "the player stands at the original place".into());
            }
        }
        if let Some(s) = &rec.studio_pose {
            if near(&p, s) {
                return match (orig, in_ledger) {
                    (Some(_), true) => (FacetAction::RestoreToOriginal, "the player is still at the studio pose".into()),
                    (None, true) => (FacetAction::Unresolved, "the record has no original position".into()),
                    // not ours to move: verified in place, never written
                    (_, false) => (FacetAction::AlreadyOriginal, "the player is at the studio pose; the position is not part of this record".into()),
                };
            }
        }
        if let Some(o) = &orig {
            if near(&p, o) {
                return (FacetAction::AlreadyOriginal, "the player is near the original place".into());
            }
        }
        return (FacetAction::Unresolved, "the player is not near the recorded positions; the position was left alone".into());
    }
    let Some(orig) = original else {
        return (FacetAction::Unresolved, "the record has no original value for it".into());
    };
    if (model.is_original)(orig, a) {
        (FacetAction::AlreadyOriginal, "already original".into())
    } else if (model.is_staged)(f, a) {
        (FacetAction::RestoreToOriginal, "still at the studio value".into())
    } else {
        (FacetAction::Unresolved, "it matches neither the original nor the studio value (changed since); left alone".into())
    }
}

/// Reads what `plan_recovery` needs. Err(m) = the game faulted (the caller switches its layer off).
pub fn snapshot_for_recovery(rec: &WorldRecord, world: &mut dyn World) -> Result<WorldSnapshot, String> {
    let subject = match world.subject() {
        Ok(s) => Some(s),
        Err(WorldError::Fault(m)) => return Err(m.to_string()),
        Err(_) => None,
    };
    let mut facets = BTreeMap::new();
    if subject.is_some() {
        for f in recovery_facets(rec) {
            let o = match world.read(f) {
                Ok(v) if v.facet() == f => Observed::Value(v),
                Ok(_) => Observed::Unreadable("the game returned the wrong kind of value".into()),
                Err(WorldError::NotReady) => Observed::NotReady,
                Err(WorldError::Unsupported) => Observed::Unreadable("not supported in this build".into()),
                Err(WorldError::Refused(m)) => Observed::Unreadable(format!("the game refused: {}", m)),
                Err(WorldError::Fault(m)) => return Err(m.to_string()),
            };
            facets.insert(f, o);
        }
    }
    Ok(WorldSnapshot { subject, facets })
}

/// Executes the plan's `RestoreToOriginal` actions (and only those), each read back, up to `RESTORE_TRIES` attempts per
/// facet. A facet that does not verify becomes `Unresolved`. Then `outcome`/`message` are recomputed. Err(m) = fault.
pub fn apply_recovery(plan: &mut RecoveryPlan, world: &mut dyn World, model: &RecoveryModel) -> Result<(), String> {
    for &f in model.order {
        let Some(i) = plan.facets.iter().position(|x| x.facet == f && x.action == FacetAction::RestoreToOriginal) else { continue };
        let (orig, cur) = match (plan.facets[i].original, plan.facets[i].actual) {
            (Some(o), Some(c)) => (o, c),
            _ => continue,
        };
        let mut last = "the game would not take the original value back".to_string();
        let mut done = false;
        for _ in 0..RESTORE_TRIES {
            let v = (model.restore_value)(&orig, &cur);
            match world.write(v) {
                Ok(()) => {}
                Err(WorldError::Fault(m)) => return Err(m.to_string()),
                Err(WorldError::NotReady) => {
                    last = "the game could not be asked".into();
                    continue;
                }
                Err(WorldError::Unsupported) => {
                    last = "this build cannot write it".into();
                    continue;
                }
                Err(WorldError::Refused(m)) => {
                    last = format!("the game refused: {}", m);
                    continue;
                }
            }
            match world.read(f) {
                Ok(b) if b.facet() == f => {
                    plan.facets[i].actual = Some(b);
                    if (model.is_original)(&orig, &b) {
                        done = true;
                        break;
                    }
                    last = "the game did not take the original value back".into();
                }
                Ok(_) => last = "the game returned the wrong kind of value".into(),
                Err(WorldError::Fault(m)) => return Err(m.to_string()),
                Err(_) => last = "the value could not be read back".into(),
            }
        }
        let x = &mut plan.facets[i];
        if done {
            x.resolved = true;
            x.note = "restored to the original".into();
        } else {
            x.action = FacetAction::Unresolved;
            x.note = last;
        }
    }
    plan.settle();
    Ok(())
}

/// What a RecoveryRequired state carries.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryRequired {
    /// User-facing: "Some world settings could not be restored: clock, input."
    pub message: String,
    /// Exactly the facets that are still unresolved.
    pub unresolved: Vec<Facet>,
    /// All examined facets with ORIGINAL / STUDIO / ACTUAL and resolved or not.
    pub facets: Vec<FacetRecovery>,
    /// Record-level doubt, if any.
    pub doubt: Option<String>,
    /// The store could not read the record (corrupt or unreadable); `facets` is empty.
    pub record_unreadable: bool,
}

impl RecoveryRequired {
    pub fn from_plan(p: &RecoveryPlan) -> RecoveryRequired {
        RecoveryRequired { message: p.message.clone(), unresolved: p.unresolved(), facets: p.facets.clone(), doubt: p.doubt.clone(), record_unreadable: false }
    }
    pub fn unreadable(e: &str) -> RecoveryRequired {
        RecoveryRequired {
            message: format!("The saved world record could not be read ({}); it was kept and nothing was changed.", e),
            unresolved: Vec::new(),
            facets: Vec::new(),
            doubt: None,
            record_unreadable: true,
        }
    }
}

/// UI status in plain words.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub phase: Phase,
    pub text: String,
}

impl Status {
    pub fn label(&self) -> &str {
        &self.text
    }
}

const STUDIO_ORDER: [Facet; 6] = [Facet::Pose, Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input, Facet::Camera];
const RESTORE_ORDER: [Facet; 6] = [Facet::Pose, Facet::Camera, Facet::Input, Facet::Entities, Facet::Clock, Facet::Weather];

/// Within `POSE_NEAR`. A non-finite position or distance (NaN, infinity) is never near: it is unknown, and unknown
/// counts as far (the game owns the position; nothing is moved).
fn near(a: &Pose, b: &Pose) -> bool {
    let d = dist(a, b);
    d.is_finite() && d <= POSE_NEAR
}

fn dist(a: &Pose, b: &Pose) -> f32 {
    let d = [a.pos[0] - b.pos[0], a.pos[1] - b.pos[1], a.pos[2] - b.pos[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Equality of world values (positions within a small tolerance, everything else exact).
pub fn values_match(a: &FacetValue, b: &FacetValue) -> bool {
    match (a, b) {
        (FacetValue::Pose(x), FacetValue::Pose(y)) => dist(x, y) <= 0.05 && (x.heading - y.heading).abs() <= 0.01,
        _ => a == b,
    }
}

pub struct StudioWorld {
    cfg: StudioConfig,
    phase: Phase,
    env: Option<Environment>,
    subject: Option<WorldSubject>,
    originals: Vec<FacetValue>,
    studio: Vec<FacetValue>,
    actual: BTreeMap<Facet, FacetValue>,
    /// Facets whose write was attempted.
    ledger: Vec<Facet>,
    step: usize,
    not_ready: u32,
    notes: Vec<String>,
    unknown: Vec<&'static str>,
    dev_override: Option<DevOverride>,
    refusal: Option<String>,
    // yield
    yield_reason: String,
    yield_loading: bool,
    /// When the loading yield was first seen by a tick (the lease clock). The lease starts at the first `Tick` AFTER
    /// the yield, not at the interrupt: the machine is handed `now_ms` only by inputs, and `enter_yield` has none.
    yield_since: Option<u64>,
    /// The fault restore succeeded but the record could not be removed: later ticks keep trying (Off stays terminal
    /// for world writes, never for clearing a stale record).
    clear_pending: bool,
    yield_skip_pose: bool,
    pending_leave: bool,
    was_entering: bool,
    // leave
    skip_pose: bool,
    pose_ref: Option<Pose>,
    tries: u32,
    clear_tries: u32,
    world_restored: bool,
    failed: Vec<Facet>,
    fail_reason: String,
    // drift
    last_assert_ms: u64,
    reasserts: BTreeMap<Facet, u32>,
    tick_not_ready: u32,
    // crash recovery
    recovery: Option<RecoveryRequired>,
    recovery_max_age_ms: u64,
    recovery_log: Vec<String>,
    /// A record is on the store that this machine could not resolve (a fault during recovery or during a restore):
    /// the world is NOT known to be restored, and `RetryRecovery` / `DiscardRecovery` work from `Off`.
    record_kept: bool,
    /// Consecutive `Active` ticks with an unreadable required gate (`GATE_UNKNOWN_TICKS`).
    gate_unknown_ticks: u32,
    /// Last `assess_facets` result (read-only evidence for the panel).
    facet_avail: Vec<(Facet, FacetAvailability)>,
}

impl StudioWorld {
    pub fn new(cfg: StudioConfig) -> StudioWorld {
        StudioWorld {
            cfg,
            phase: Phase::Closed,
            env: None,
            subject: None,
            originals: Vec::new(),
            studio: Vec::new(),
            actual: BTreeMap::new(),
            ledger: Vec::new(),
            step: 0,
            not_ready: 0,
            notes: Vec::new(),
            unknown: Vec::new(),
            dev_override: None,
            refusal: None,
            yield_reason: String::new(),
            yield_loading: false,
            yield_since: None,
            clear_pending: false,
            yield_skip_pose: false,
            pending_leave: false,
            was_entering: false,
            skip_pose: false,
            pose_ref: None,
            tries: 0,
            clear_tries: 0,
            world_restored: true,
            failed: Vec::new(),
            fail_reason: String::new(),
            last_assert_ms: 0,
            reasserts: BTreeMap::new(),
            tick_not_ready: 0,
            recovery: None,
            recovery_max_age_ms: 0,
            recovery_log: Vec::new(),
            record_kept: false,
            gate_unknown_ticks: 0,
            facet_avail: Vec::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
    /// The environment being staged (None when closed).
    pub fn environment(&self) -> Option<Environment> {
        self.env
    }
    /// True only when the world is restored (or was never touched): a save may proceed.
    pub fn save_allowed(&self) -> bool {
        self.world_restored && matches!(self.phase, Phase::Closed | Phase::Off)
    }
    /// Installs (or clears) the explicit development override; default none. See `world::DevOverride`.
    pub fn set_dev_override(&mut self, ov: Option<DevOverride>) {
        self.dev_override = ov;
    }
    /// Gates the game could not answer at entry (the UI says "could not check ...").
    pub fn unknown_gates(&self) -> &[&'static str] {
        &self.unknown
    }
    /// Plain-language notes about what was skipped or unknown.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
    /// Facets we have attempted to write.
    pub fn ledger(&self) -> &[Facet] {
        &self.ledger
    }
    pub fn originals(&self) -> &[FacetValue] {
        &self.originals
    }
    pub fn studio_values(&self) -> &[FacetValue] {
        &self.studio
    }
    pub fn failed_facets(&self) -> &[Facet] {
        &self.failed
    }
    /// In `Phase::RecoveryRequired`: what is unresolved (message, facets, ORIGINAL/STUDIO/ACTUAL). None otherwise.
    pub fn recovery(&self) -> Option<&RecoveryRequired> {
        self.recovery.as_ref()
    }
    /// Notes of explicit recovery decisions (a discard of an unverifiable record is logged here).
    pub fn recovery_log(&self) -> &[String] {
        &self.recovery_log
    }
    /// True when a record the machine could not resolve is on the store after a fault (phase `Off`): the world was NOT
    /// restored; `Input::RetryRecovery` and `Input::DiscardRecovery` are accepted (explicit user actions only).
    pub fn record_kept(&self) -> bool {
        self.record_kept
    }

    /// Why the last restore failed (phase `Failed`); empty when no failure is recorded.
    pub fn fail_reason(&self) -> &str {
        &self.fail_reason
    }
    /// Whether the world is known to be put back (or was never touched). False while a session or an unresolved
    /// record is outstanding. This is `save_allowed` without the phase condition.
    pub fn world_restored(&self) -> bool {
        self.world_restored
    }
    /// Why the last `Open` was refused (the sentence core shows after "Studio not opened:"), if it was.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }
    /// Per-facet availability as last assessed by `assess_facets` (empty before any assessment). Read-only evidence:
    /// never "Available" by assumption.
    pub fn facet_availability(&self) -> &[(Facet, FacetAvailability)] {
        &self.facet_avail
    }
    /// Assesses every facet with READS ONLY (no write is made) so the panel can list availability before anything
    /// is entered. A facet this build cannot read is `Unsupported`; a readable one is `Unverified` (a read is not
    /// evidence that a write is accepted; `World` carries no write evidence). Weather without a configured clear id
    /// and a camera that is not configured are `Unsupported`. Only while `Closed` or `Off` (nothing is touched while
    /// a session runs); otherwise the previous assessment is kept and returned.
    pub fn assess_facets(&mut self, world: &mut dyn World) -> &[(Facet, FacetAvailability)] {
        if !matches!(self.phase, Phase::Closed | Phase::Off) {
            return &self.facet_avail;
        }
        let mut out = Vec::new();
        for f in Facet::ALL {
            let a = if f == Facet::Weather && self.cfg.weather_clear_id.is_none() {
                FacetAvailability::Unsupported(crate::presentation::WEATHER_UNSUPPORTED.into())
            } else if f == Facet::Camera && self.cfg.camera.is_none() {
                FacetAvailability::Unsupported("No studio camera is configured".into())
            } else {
                match world.read(f) {
                    Ok(v) if v.facet() == f => FacetAvailability::Unverified("Readable; no run-time evidence yet that the game accepts a change".into()),
                    Ok(_) => FacetAvailability::Unsupported("The game returned the wrong kind of value".into()),
                    Err(WorldError::Unsupported) => FacetAvailability::Unsupported("This build cannot read it".into()),
                    Err(WorldError::Refused(m)) => FacetAvailability::Unsupported(format!("The game refused the read: {m}")),
                    Err(WorldError::NotReady) => FacetAvailability::Unverified("The game could not be asked right now".into()),
                    Err(WorldError::Fault(m)) => FacetAvailability::Unverified(format!("A fault happened while reading: {m}")),
                }
            };
            out.push((f, a));
        }
        self.facet_avail = out;
        &self.facet_avail
    }

    /// ORIGINAL / STUDIO / ACTUAL per facet that is part of the session.
    pub fn report(&self) -> Vec<FacetReport> {
        Facet::ALL
            .iter()
            .filter_map(|&f| {
                let original = self.originals.iter().find(|v| v.facet() == f).copied();
                let studio = self.studio.iter().find(|v| v.facet() == f).copied();
                if original.is_none() && studio.is_none() {
                    return None;
                }
                let actual = self.actual.get(&f).copied();
                let drifted = matches!((&studio, &actual), (Some(s), Some(a)) if !values_match(s, a));
                Some(FacetReport { facet: f, original, studio, actual, drifted })
            })
            .collect()
    }
    /// Studio facets whose last read-back differs from the studio value.
    pub fn drift(&self) -> Vec<Facet> {
        self.report().into_iter().filter(|r| r.drifted).map(|r| r.facet).collect()
    }

    pub fn status(&self) -> Status {
        let names = |v: &[Facet]| v.iter().map(|f| format!("{:?}", f).to_lowercase()).collect::<Vec<_>>().join(", ");
        let text = match self.phase {
            Phase::Closed => match &self.refusal {
                Some(r) => format!("Studio not opened: {}", r),
                None => "Studio closed".to_string(),
            },
            Phase::Entering => format!("Setting up the studio ({} of {})", self.step.min(self.studio.len()), self.studio.len()),
            Phase::Active => {
                let d = self.drift();
                if d.is_empty() {
                    "Studio active".to_string()
                } else {
                    format!("Studio active; the game changed {}, putting it back", names(&d))
                }
            }
            Phase::Leaving => "Putting the world back".to_string(),
            Phase::Yielded => format!("Paused: {}. The world is put back when it is safe", self.yield_reason),
            Phase::Failed => format!("Could not put back everything ({}): {}", names(&self.failed), self.fail_reason),
            Phase::RecoveryRequired => match &self.recovery {
                Some(r) => r.message.clone(),
                None => "Some world settings could not be restored.".to_string(),
            },
            Phase::Off => {
                if self.record_kept {
                    "Studio switched off after an error; the world was NOT restored and the saved record was kept (retry or discard it)".to_string()
                } else if self.world_restored {
                    "Studio switched off after an error; the world was put back".to_string()
                } else {
                    "Studio switched off after an error; the world may not be fully restored".to_string()
                }
            }
        };
        Status { phase: self.phase, text }
    }

    // ------------------------------------------------------------------ inputs

    pub fn tick(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64) -> Vec<StudioEvent> {
        self.input(Input::Tick, world, store, now_ms)
    }

    pub fn input(&mut self, input: Input, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64) -> Vec<StudioEvent> {
        let mut ev = Vec::new();
        match input {
            Input::Open(env) => self.open(env, world, store, now_ms, &mut ev),
            Input::Close => self.close(world, store, &mut ev),
            Input::Tick => self.on_tick(world, store, now_ms, &mut ev),
            Input::Interrupt(i) => self.on_interrupt(i, world, store, &mut ev),
            Input::Resume => self.on_resume(world, store, now_ms, &mut ev),
            Input::RetryRecovery => {
                let mut outcome = None;
                if self.phase == Phase::RecoveryRequired {
                    let max_age = self.recovery_max_age_ms;
                    outcome = Some(self.run_recovery(world, store, now_ms, max_age, &mut ev));
                } else if self.phase == Phase::Off && self.record_kept {
                    // Explicit user action after a fault: ask once more; back to Off if the record is still kept.
                    self.phase = Phase::Closed;
                    let max_age = self.recovery_max_age_ms;
                    outcome = Some(self.run_recovery(world, store, now_ms, max_age, &mut ev));
                    if self.phase == Phase::Closed && self.record_kept {
                        self.phase = Phase::Off;
                    }
                }
                // A retry that did nothing must say so (the player pressed a button): core's own sentence, as a
                // `Refused` event, only when the run produced no event of its own.
                if ev.is_empty() {
                    if let Some(RecoverOutcome::Deferred(m) | RecoverOutcome::StoreError(m)) = outcome {
                        ev.push(StudioEvent::Refused(format!("Retry did nothing: {m}")));
                    }
                }
            }
            Input::DiscardRecovery => self.discard_recovery(store, &mut ev),
        }
        ev
    }

    fn reset_session(&mut self) {
        self.env = None;
        self.subject = None;
        self.originals.clear();
        self.studio.clear();
        self.actual.clear();
        self.ledger.clear();
        self.step = 0;
        self.not_ready = 0;
        self.yield_reason.clear();
        self.yield_loading = false;
        self.yield_skip_pose = false;
        self.pending_leave = false;
        self.was_entering = false;
        self.skip_pose = false;
        self.pose_ref = None;
        self.tries = 0;
        self.clear_tries = 0;
        self.failed.clear();
        self.fail_reason.clear();
        self.reasserts.clear();
        self.tick_not_ready = 0;
        self.gate_unknown_ticks = 0;
    }

    fn refuse_open(&mut self, why: String, ev: &mut Vec<StudioEvent>) {
        self.refusal = Some(why.clone());
        ev.push(StudioEvent::Refused(why));
    }

    fn open(&mut self, env: Environment, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<StudioEvent>) {
        if self.phase != Phase::Closed {
            let why = match self.phase {
                Phase::Failed => "The world could not be fully put back yet; close the studio to retry".to_string(),
                Phase::Off => "The studio was switched off after an error".to_string(),
                Phase::RecoveryRequired => self.recovery.as_ref().map(|r| r.message.clone()).unwrap_or_else(|| "The world must be recovered first".to_string()),
                _ => "The studio is already open".to_string(),
            };
            // A refusal of a second Open must not replace the running session's status.
            ev.push(StudioEvent::Refused(why));
            return;
        }
        self.refusal = None;
        self.notes.clear();
        self.unknown.clear();
        // Single writer: a record already in the store is an unrecovered earlier session (a Deferred `recover`, a
        // crash) or another live machine on the same world. Either way the world may be staged, so what a new
        // session would capture as ORIGINAL is not original and its record would overwrite the real one.
        // `has_record`, not `load`: a record of this very run (hidden by `FileRecordStore::load`) also blocks.
        match store.has_record() {
            Ok(false) => {}
            Ok(true) => {
                return self.refuse_open("An earlier studio session has not been put back yet; the world must be restored first".into(), ev);
            }
            Err(e) => return self.refuse_open(format!("The restore record could not be checked ({}); nothing was changed", e), ev),
        }
        if let Availability::Locked(why) = (self.cfg.availability)(env) {
            return self.refuse_open(why.to_string(), ev);
        }
        let gates = match world.gate_info() {
            Ok(g) => g,
            Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), false, ev),
            Err(WorldError::NotReady) => return self.refuse_open("The game is not ready".into(), ev),
            Err(_) => GateInfo::default(), // cannot be asked at all: every gate unknown, entry refused (fail-closed)
        };
        let report = match check_gate_policy(&gates, env, self.dev_override.as_ref()) {
            Ok(r) => r,
            Err(r) => return self.refuse_open(r.reason, ev),
        };
        let unknown = unknown_gates(&gates);
        let subject = match world.subject() {
            Ok(s) => s,
            Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), false, ev),
            Err(WorldError::Unsupported) | Err(WorldError::Refused(_)) => return self.refuse_open("This character model is not supported".into(), ev),
            Err(WorldError::NotReady) => return self.refuse_open("Could not read the character model (the game is not ready)".into(), ev),
        };
        // Capture ORIGINAL for every facet the world supports.
        let mut originals = Vec::new();
        let mut notes = Vec::new();
        for f in Facet::ALL {
            match world.read(f) {
                Ok(v) if v.facet() == f => originals.push(v),
                Ok(_) => notes.push(format!("{:?} could not be read reliably, left alone", f)),
                Err(WorldError::Unsupported) => notes.push(format!("{:?} is not supported in this build, left alone", f)),
                Err(WorldError::Refused(_)) => notes.push(format!("{:?} was refused by the game, left alone", f)),
                Err(WorldError::NotReady) => return self.refuse_open("The game is not ready".into(), ev),
                Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), false, ev),
            }
        }
        let has = |f: Facet| originals.iter().any(|v| v.facet() == f);
        let moves = env.moves_player();
        // Build the STUDIO plan in apply order.
        let mut studio = Vec::new();
        for f in STUDIO_ORDER {
            if !has(f) {
                continue;
            }
            match f {
                Facet::Pose => {
                    if moves {
                        match self.cfg.studio_pose {
                            Some(p) => studio.push(FacetValue::Pose(p)),
                            None => return self.refuse_open("No studio position is known for this place".into(), ev),
                        }
                    }
                }
                Facet::Clock => studio.push(FacetValue::Clock { frozen: true, hour: NOON.0, minute: NOON.1, second: NOON.2 }),
                Facet::Weather => match self.cfg.weather_clear_id {
                    Some(id) => studio.push(FacetValue::Weather { id, locked: true }),
                    None => notes.push("Weather left unchanged: the clear weather could not be identified".into()),
                },
                Facet::Entities => studio.push(FacetValue::Entities { frozen: true, population_stopped: true }),
                Facet::Input => studio.push(FacetValue::Input { blocked: true }),
                Facet::Camera => match self.cfg.camera {
                    Some(c) => studio.push(FacetValue::Camera(c)),
                    None => notes.push("Camera left unchanged: no studio camera is set".into()),
                },
            }
        }
        if moves && !has(Facet::Pose) {
            return self.refuse_open("The player's position cannot be read in this build".into(), ev);
        }
        if studio.is_empty() {
            return self.refuse_open("Nothing can be staged in this build".into(), ev);
        }
        if !unknown.is_empty() {
            notes.push(format!("Could not check: {}", unknown.join(", ")));
        }
        // Never silent: whenever any gate was waived, independent of the unknown list.
        if !report.waived.is_empty() {
            notes.push(format!("DEVELOPMENT OVERRIDE: entered without verifying: {}", report.waived.join(", ")));
        }
        let studio_pose = if moves { self.cfg.studio_pose } else { None };
        let rec = WorldRecord {
            version: RECORD_VERSION,
            subject,
            originals: originals.clone(),
            ledger: studio.iter().map(|v| v.facet()).collect(),
            environment: env,
            written_at_ms: now_ms,
            studio_pose,
        };
        // Write-ahead: nothing in the world is written before this succeeds.
        if let Err(e) = store.save(&rec) {
            return self.refuse_open(format!("The restore record could not be saved ({}); nothing was changed", e), ev);
        }
        self.reset_session();
        self.env = Some(env);
        self.subject = Some(subject);
        self.actual = originals.iter().map(|v| (v.facet(), *v)).collect();
        self.originals = originals;
        self.studio = studio;
        self.pose_ref = studio_pose;
        self.notes = notes;
        self.unknown = unknown;
        self.world_restored = false;
        self.phase = Phase::Entering;
    }

    fn close(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        match self.phase {
            Phase::Entering | Phase::Active | Phase::Failed => self.begin_leave(world, store, false, ev),
            Phase::Yielded => {
                if self.yield_loading {
                    self.pending_leave = true;
                } else {
                    let skip = self.yield_skip_pose;
                    self.begin_leave(world, store, skip, ev);
                }
            }
            Phase::Closed | Phase::Leaving | Phase::Off | Phase::RecoveryRequired => {}
        }
    }

    // ------------------------------------------------------------------ interrupts

    fn on_interrupt(&mut self, i: Interrupt, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        use Interrupt::*;
        if self.phase == Phase::RecoveryRequired {
            return; // only RetryRecovery / DiscardRecovery leave it; nothing here is automatic
        }
        match i {
            Fault => {
                if self.phase != Phase::Off && self.phase != Phase::Closed {
                    self.fault_off(world, store, "a fault was reported".into(), true, ev);
                }
            }
            LoadingScreen => self.loading(ev),
            ModelChanged => {
                if self.is_live() {
                    ev.push(StudioEvent::SubjectChanged);
                    self.leave_on(false, world, store, ev);
                }
            }
            SaveStarting | MenuShutdown | GameExit => {
                if i == GameExit && self.phase == Phase::Yielded && self.yield_loading {
                    self.begin_leave(world, store, self.yield_skip_pose, ev);
                } else {
                    self.leave_on(false, world, store, ev);
                }
            }
            MissionStarted => self.taken_by_game("a mission started", world, store, ev),
            CutsceneStarted => self.taken_by_game("a cutscene started", world, store, ev),
            Death => self.taken_by_game("the character died", world, store, ev),
        }
    }

    /// A session exists in some form that restore must handle.
    fn is_live(&self) -> bool {
        matches!(self.phase, Phase::Entering | Phase::Active | Phase::Leaving | Phase::Yielded | Phase::Failed)
    }

    fn loading(&mut self, ev: &mut Vec<StudioEvent>) {
        match self.phase {
            Phase::Entering | Phase::Active => {
                self.was_entering = self.phase == Phase::Entering;
                self.enter_yield("a loading screen is showing".into(), true, false, ev);
            }
            Phase::Leaving => {
                self.pending_leave = true;
                self.was_entering = false;
                let skip = self.skip_pose;
                self.enter_yield("a loading screen is showing".into(), true, skip, ev);
                self.pending_leave = true;
            }
            Phase::Yielded => {
                if !self.yield_loading {
                    self.yield_loading = true;
                    self.pending_leave = true;
                }
            }
            _ => {}
        }
    }

    fn enter_yield(&mut self, reason: String, loading: bool, skip_pose: bool, ev: &mut Vec<StudioEvent>) {
        self.phase = Phase::Yielded;
        self.yield_reason = reason.clone();
        self.yield_loading = loading;
        self.yield_since = None;
        self.yield_skip_pose = skip_pose;
        if !loading {
            self.pending_leave = true;
        }
        ev.push(StudioEvent::Yielded(reason));
    }

    /// Restore now, the position left alone: the game owns it.
    fn taken_by_game(&mut self, why: &str, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        if !self.is_live() {
            return;
        }
        ev.push(StudioEvent::Yielded(why.to_string()));
        self.leave_on(true, world, store, ev);
    }

    /// Leave-class interrupt arriving in whatever phase.
    fn leave_on(&mut self, skip_pose: bool, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        match self.phase {
            Phase::Entering | Phase::Active | Phase::Failed => self.begin_leave(world, store, skip_pose, ev),
            Phase::Leaving => self.skip_pose |= skip_pose,
            Phase::Yielded => {
                self.yield_skip_pose |= skip_pose;
                if self.yield_loading {
                    self.pending_leave = true;
                } else {
                    let s = self.yield_skip_pose;
                    self.begin_leave(world, store, s, ev);
                }
            }
            Phase::Closed | Phase::Off | Phase::RecoveryRequired => {}
        }
    }

    fn on_resume(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<StudioEvent>) {
        if self.phase != Phase::Yielded || !self.yield_loading {
            return;
        }
        let subject = match world.subject() {
            Ok(s) => s,
            Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), true, ev),
            Err(_) => return, // still not ready: stay yielded
        };
        let want = self.subject.expect("session has a subject");
        if subject.protagonist != want.protagonist {
            ev.push(StudioEvent::SubjectChanged);
            let skip = true;
            return self.begin_leave(world, store, skip, ev);
        }
        if subject != want {
            ev.push(StudioEvent::SubjectChanged);
            let skip = self.yield_skip_pose;
            return self.begin_leave(world, store, skip, ev);
        }
        if self.pose_far(world) == Some(true) {
            ev.push(StudioEvent::Yielded("the game moved the player".into()));
            return self.begin_leave(world, store, true, ev);
        }
        if self.pending_leave || self.was_entering {
            let skip = self.yield_skip_pose;
            return self.begin_leave(world, store, skip, ev);
        }
        // Still ours: the game may have reset what we set (a load resets the clock): put the studio back.
        self.phase = Phase::Active;
        self.reasserts.clear();
        self.tick_not_ready = 0;
        self.assert_studio(world, store, now_ms, true, ev);
    }

    // ------------------------------------------------------------------ tick

    fn on_tick(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<StudioEvent>) {
        match self.phase {
            Phase::Closed | Phase::Failed | Phase::RecoveryRequired => {}
            Phase::Off => {
                // Terminal for world writes; a restored world must still lose its record.
                if self.clear_pending && store.clear().is_ok() {
                    self.clear_pending = false;
                }
            }
            Phase::Entering => self.enter_step(world, store, now_ms, ev),
            Phase::Active => self.active_tick(world, store, now_ms, ev),
            Phase::Leaving => self.leave_pass(world, store, ev),
            Phase::Yielded => {
                if !self.yield_loading {
                    let skip = self.yield_skip_pose;
                    self.begin_leave(world, store, skip, ev);
                } else {
                    // A missing `Resume` must never leave the player staged for ever: after the lease the machine
                    // resumes by itself as soon as the game answers (the resume checks the subject and the pose).
                    let since = *self.yield_since.get_or_insert(now_ms);
                    if now_ms.saturating_sub(since) >= LOADING_LEASE_MS {
                        self.on_resume(world, store, now_ms, ev);
                    }
                }
            }
        }
    }

    /// Subject check shared by Entering and Active. Returns false when the tick is over.
    fn check_subject(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) -> bool {
        match world.subject() {
            Ok(s) => {
                self.tick_not_ready = 0;
                let want = self.subject.expect("session has a subject");
                if s != want {
                    ev.push(StudioEvent::SubjectChanged);
                    let skip = s.protagonist != want.protagonist;
                    self.was_entering = self.phase == Phase::Entering;
                    self.enter_yield("the character changed".into(), false, skip, ev);
                    return false;
                }
                true
            }
            Err(WorldError::Fault(m)) => {
                self.fault_off(world, store, m.to_string(), true, ev);
                false
            }
            // The character can no longer be identified (not a loading screen): end the session through the same safe
            // path as a model change, never wait for it as if loading.
            Err(WorldError::Unsupported) | Err(WorldError::Refused(_)) => {
                ev.push(StudioEvent::SubjectChanged);
                self.was_entering = self.phase == Phase::Entering;
                self.enter_yield("the character can no longer be identified".into(), false, false, ev);
                false
            }
            Err(WorldError::NotReady) => {
                self.tick_not_ready += 1;
                if self.tick_not_ready >= NOT_READY_TICKS {
                    self.was_entering = self.phase == Phase::Entering;
                    self.enter_yield("the game stopped answering (loading?)".into(), true, false, ev);
                    return false;
                }
                // not ready this tick: skip it quietly
                false
            }
        }
    }

    fn enter_step(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<StudioEvent>) {
        if !self.check_subject(world, store, ev) {
            return;
        }
        let v = self.studio[self.step];
        let f = v.facet();
        if f == Facet::Pose && !self.recheck_before_teleport(world, store, now_ms, ev) {
            return;
        }
        if !self.ledger.contains(&f) {
            self.ledger.push(f);
        }
        match world.write(v) {
            Ok(()) => {
                self.not_ready = 0;
                match world.read(f) {
                    Ok(a) => {
                        self.actual.insert(f, a);
                    }
                    Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), true, ev),
                    Err(_) => {
                        self.actual.remove(&f);
                    }
                }
                self.step += 1;
                if self.step >= self.studio.len() {
                    self.phase = Phase::Active;
                    self.last_assert_ms = now_ms;
                    ev.push(StudioEvent::EnteredStudio);
                }
            }
            Err(WorldError::NotReady) => {
                self.not_ready += 1;
                if self.not_ready > NOT_READY_TICKS {
                    ev.push(StudioEvent::Refused(format!("The game was not ready to change {:?}", f)));
                    self.begin_leave(world, store, false, ev);
                }
            }
            Err(WorldError::Fault(m)) => self.fault_off(world, store, m.to_string(), true, ev),
            Err(_) => {
                ev.push(StudioEvent::Refused(format!("The game would not change {:?}; the studio was not opened", f)));
                self.begin_leave(world, store, false, ev);
            }
        }
    }

    /// Immediately before the teleport write: the gate and the player's place must still be what Open saw. Refuses and
    /// leaves through the full restore (nothing was written yet) when the gate is no longer safe or unverifiable, or
    /// the player moved more than `POSE_NEAR / 2` or cannot be read. A smaller move re-captures the ORIGINAL pose (and
    /// re-saves the record first), so restore never teleports the player back to a stale spot. False = abort.
    fn recheck_before_teleport(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<StudioEvent>) -> bool {
        let env = self.env.expect("session has an environment");
        match world.gate_info() {
            Ok(g) => {
                if let Err(r) = check_gate_policy(&g, env, self.dev_override.as_ref()) {
                    ev.push(StudioEvent::Refused(format!("The studio was not opened: {}", r.reason)));
                    self.begin_leave(world, store, false, ev);
                    return false;
                }
            }
            Err(WorldError::Fault(m)) => {
                self.fault_off(world, store, m.to_string(), true, ev);
                return false;
            }
            Err(_) => {
                ev.push(StudioEvent::Refused("The game state could not be re-checked; the studio was not opened".into()));
                self.begin_leave(world, store, false, ev);
                return false;
            }
        }
        let fresh = match world.read(Facet::Pose) {
            Ok(FacetValue::Pose(p)) => p,
            Err(WorldError::Fault(m)) => {
                self.fault_off(world, store, m.to_string(), true, ev);
                return false;
            }
            _ => {
                ev.push(StudioEvent::Refused("The player's position could not be re-read; the studio was not opened".into()));
                self.begin_leave(world, store, false, ev);
                return false;
            }
        };
        let orig = self.originals.iter().find_map(|v| match v {
            FacetValue::Pose(p) => Some(*p),
            _ => None,
        });
        let Some(orig) = orig else { return true };
        let d = dist(&fresh, &orig);
        if !d.is_finite() || fresh.pos.iter().any(|c| !c.is_finite()) || d > POSE_NEAR / 2.0 {
            ev.push(StudioEvent::Refused("The player moved before the studio could be set up; the studio was not opened".into()));
            self.begin_leave(world, store, false, ev);
            return false;
        }
        if !values_match(&FacetValue::Pose(fresh), &FacetValue::Pose(orig)) {
            for o in self.originals.iter_mut() {
                if let FacetValue::Pose(p) = o {
                    *p = fresh;
                }
            }
            self.actual.insert(Facet::Pose, FacetValue::Pose(fresh));
            let rec = WorldRecord {
                version: RECORD_VERSION,
                subject: self.subject.expect("session has a subject"),
                originals: self.originals.clone(),
                ledger: self.studio.iter().map(|v| v.facet()).collect(),
                environment: env,
                written_at_ms: now_ms,
                studio_pose: self.pose_ref,
            };
            if let Err(e) = store.save(&rec) {
                ev.push(StudioEvent::Refused(format!("The restore record could not be updated ({}); the studio was not opened", e)));
                self.begin_leave(world, store, false, ev);
                return false;
            }
        }
        true
    }

    fn pose_reference(&self) -> Option<Pose> {
        self.pose_ref.or_else(|| {
            self.originals.iter().find_map(|v| match v {
                FacetValue::Pose(p) => Some(*p),
                _ => None,
            })
        })
    }

    /// Some(true) = the player is far from where the studio keeps them; None = cannot tell.
    fn pose_far(&mut self, world: &mut dyn World) -> Option<bool> {
        let r = self.pose_reference()?;
        match world.read(Facet::Pose) {
            Ok(FacetValue::Pose(p)) => {
                self.actual.insert(Facet::Pose, FacetValue::Pose(p));
                Some(!near(&p, &r))
            }
            _ => None,
        }
    }

    fn active_tick(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, ev: &mut Vec<StudioEvent>) {
        if !self.check_subject(world, store, ev) {
            return;
        }
        // Game state the player cannot see: these end the studio like the matching interrupts.
        match world.gate_info() {
            Ok(g) => {
                if matches!(g.health_fraction, Some(h) if h <= 0.0) {
                    return self.taken_by_game("the character died", world, store, ev);
                }
                if g.loading == Some(true) {
                    return self.loading(ev);
                }
                if g.cutscene == Some(true) {
                    return self.taken_by_game("a cutscene started", world, store, ev);
                }
                if g.mission == Some(true) {
                    return self.taken_by_game("a mission started", world, store, ev);
                }
                // Vehicle occupancy and the pause/phone state are unsafe states for a staged world (a vehicle moves the
                // player and the game's own save/phone flows run in them): end the studio through the normal safe
                // restore, as an urgent interrupt. A vehicle moves the player, so the pose is left alone (the game
                // owns it). Pause byte 1 (pause menu or phone) and the phone go through the normal restore
                // (`leave_on(false)`), which writes the pose back only while the player is still near the studio pose
                // (the usual pose check), and are restored at once rather than yielded: the pause menu is where
                // saves start, and the world must be original by then. Byte 2 (load or transition) is `loading` and was handled above (it yields and
                // waits for Resume instead).
                if g.in_vehicle == Some(true) {
                    return self.taken_by_game("the player is in a vehicle", world, store, ev);
                }
                if g.paused == Some(true) {
                    ev.push(StudioEvent::Yielded("the game is paused".to_string()));
                    return self.leave_on(false, world, store, ev);
                }
                if g.phone_open == Some(true) {
                    ev.push(StudioEvent::Yielded("the phone is open".to_string()));
                    return self.leave_on(false, world, store, ev);
                }
                // Known safe so far. A REQUIRED gate that cannot be read is not "fine": count it (bounded below).
                if GATE_TABLE.iter().any(|s| s.class == GateClass::Required && gate_state(&g, s.name).is_none()) {
                    self.note_gate_unknown(world, store, ev);
                    return; // no studio write while the game state cannot be verified
                }
                self.gate_unknown_ticks = 0;
            }
            Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), true, ev),
            Err(_) => {
                self.note_gate_unknown(world, store, ev);
                return;
            }
        }
        match self.pose_far(world) {
            Some(true) => {
                self.enter_yield("the game moved the player".into(), false, true, ev);
                return;
            }
            _ => {}
        }
        if now_ms.saturating_sub(self.last_assert_ms) >= REASSERT_MS {
            self.last_assert_ms = now_ms;
            self.assert_studio(world, store, now_ms, false, ev);
        }
    }

    /// One more active tick with an unreadable required gate. At `GATE_UNKNOWN_TICKS` the studio ends through the safe
    /// restore (position left to the restore's own near-the-studio check).
    fn note_gate_unknown(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        self.gate_unknown_ticks += 1;
        if self.gate_unknown_ticks < GATE_UNKNOWN_TICKS {
            return;
        }
        self.gate_unknown_ticks = 0;
        ev.push(StudioEvent::Yielded("the game state can no longer be verified".to_string()));
        self.leave_on(false, world, store, ev);
    }

    /// Re-assert studio facets that drifted (position is never re-asserted: a moved player means the world was taken).
    fn assert_studio(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, _force: bool, ev: &mut Vec<StudioEvent>) {
        self.last_assert_ms = now_ms;
        let studio = self.studio.clone();
        for v in studio {
            let f = v.facet();
            if f == Facet::Pose || self.phase != Phase::Active {
                continue;
            }
            let a = match world.read(f) {
                Ok(a) => a,
                Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), true, ev),
                Err(_) => continue,
            };
            self.actual.insert(f, a);
            if values_match(&a, &v) {
                continue;
            }
            let n = self.reasserts.entry(f).or_insert(0);
            *n += 1;
            if *n > REASSERT_MAX {
                ev.push(StudioEvent::Yielded(format!("the game keeps changing {:?}", f)));
                return self.begin_leave(world, store, false, ev);
            }
            match world.write(v) {
                Ok(()) => {
                    ev.push(StudioEvent::DriftReasserted(f));
                    match world.read(f) {
                        Ok(a) => {
                            self.actual.insert(f, a);
                        }
                        Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), true, ev),
                        Err(_) => {}
                    }
                }
                Err(WorldError::Fault(m)) => return self.fault_off(world, store, m.to_string(), true, ev),
                Err(_) => {}
            }
        }
    }

    // ------------------------------------------------------------------ leaving

    fn begin_leave(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, skip_pose: bool, ev: &mut Vec<StudioEvent>) {
        if matches!(self.phase, Phase::Closed | Phase::Leaving | Phase::Off) {
            return;
        }
        self.phase = Phase::Leaving;
        self.skip_pose |= skip_pose;
        self.pending_leave = false;
        self.tries = 0;
        self.clear_tries = 0;
        self.failed.clear();
        self.leave_pass(world, store, ev);
    }

    /// One restore pass over the ledger, with recovery's verification (see `decide`): a facet is written back to ORIGINAL
    /// only when ACTUAL equals the STUDIO value (or the pose is still near the studio pose); already original is left;
    /// a facet that matches neither (the game or the player changed it, a load into another save), or a pose that is
    /// skipped, far, NaN or unreadable while not original, is left alone and pushed to `unresolved` with a reason
    /// (never a silent "restored"). `failed` = writes or reads that failed (retried by later passes); a fault goes to
    /// `fault`.
    fn restore_pass(&mut self, world: &mut dyn World, fault: &mut Option<String>, unresolved: &mut Vec<(Facet, String)>) -> Vec<Facet> {
        let mut failed = Vec::new();
        for f in RESTORE_ORDER {
            if !self.ledger.contains(&f) {
                continue;
            }
            let orig = match self.originals.iter().find(|v| v.facet() == f) {
                Some(o) => *o,
                None => {
                    failed.push(f);
                    continue;
                }
            };
            let actual = match world.read(f) {
                Ok(a) => a,
                Err(WorldError::Fault(m)) => {
                    *fault = Some(m.to_string());
                    return failed;
                }
                Err(_) => {
                    if f == Facet::Pose && self.skip_pose {
                        unresolved.push((f, "the player's position could not be read; it was left alone".into()));
                    } else {
                        failed.push(f);
                    }
                    continue;
                }
            };
            self.actual.insert(f, actual);
            if values_match(&actual, &orig) {
                continue; // diff-based: already original, nothing to write
            }
            if f == Facet::Pose {
                // Never move a player the game moved: only undo our own teleport.
                match (self.skip_pose, self.pose_ref, &actual) {
                    (false, Some(r), FacetValue::Pose(p)) if near(p, &r) => {}
                    (true, _, _) => {
                        unresolved.push((f, "the game owns the player's position now; it was left alone".into()));
                        continue;
                    }
                    _ => {
                        unresolved.push((f, "the player is not at the studio position (moved, or not readable); it was left alone".into()));
                        continue;
                    }
                }
            } else {
                let staged = self.studio.iter().find(|v| v.facet() == f);
                if !matches!(staged, Some(st) if values_match(&actual, st)) {
                    unresolved.push((f, "it matches neither the original nor the studio value (changed since); it was left alone".into()));
                    continue;
                }
            }
            match world.write(orig) {
                Ok(()) => {}
                Err(WorldError::Fault(m)) => {
                    *fault = Some(m.to_string());
                    return failed;
                }
                Err(_) => {
                    failed.push(f);
                    continue;
                }
            }
            match world.read(f) {
                Ok(a) => {
                    self.actual.insert(f, a);
                    if !values_match(&a, &orig) {
                        failed.push(f);
                    }
                }
                Err(WorldError::Fault(m)) => {
                    *fault = Some(m.to_string());
                    return failed;
                }
                Err(_) => failed.push(f),
            }
        }
        failed
    }

    /// Facets left alone by a restore (see `restore_pass`): the record is KEPT and the machine enters
    /// `Phase::RecoveryRequired` (explicit Retry/Discard only), with an event and a note naming each.
    fn enter_unresolved(&mut self, unresolved: Vec<(Facet, String)>, ev: &mut Vec<StudioEvent>) {
        let facets: Vec<Facet> = unresolved.iter().map(|(f, _)| *f).collect();
        let message = required_message(&facets, None);
        for (f, why) in &unresolved {
            self.notes.push(format!("{:?} left alone: {}", f, why));
        }
        let info = RecoveryRequired { message: message.clone(), unresolved: facets, facets: Vec::new(), doubt: None, record_unreadable: false };
        self.reset_session();
        self.recovery = Some(info);
        self.phase = Phase::RecoveryRequired;
        self.world_restored = false;
        ev.push(StudioEvent::RecoveryRequired(message));
    }

    fn leave_pass(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        if self.phase != Phase::Leaving {
            return;
        }
        self.tries += 1;
        if !self.world_restored {
            let mut fault = None;
            let mut unresolved = Vec::new();
            let failed = self.restore_pass(world, &mut fault, &mut unresolved);
            if let Some(m) = fault {
                return self.fault_off(world, store, m, false, ev);
            }
            if failed.is_empty() && !unresolved.is_empty() {
                // Verify-before-clear: something was left alone, so the record stays.
                return self.enter_unresolved(unresolved, ev);
            }
            if failed.is_empty() {
                self.world_restored = true;
                self.failed.clear();
            } else {
                self.failed = failed;
                if self.tries >= RESTORE_TRIES {
                    self.fail_reason = "the game would not take the original values back".into();
                    self.phase = Phase::Failed;
                    ev.push(StudioEvent::RestoreFailed(self.failed.clone()));
                }
                return;
            }
        }
        match store.clear() {
            Ok(()) => {
                self.reset_session();
                self.phase = Phase::Closed;
                self.world_restored = true;
                ev.push(StudioEvent::Restored);
            }
            Err(e) => {
                self.clear_tries += 1;
                if self.clear_tries >= RESTORE_TRIES {
                    self.fail_reason = format!("the restore record could not be removed ({})", e);
                    self.phase = Phase::Failed;
                    ev.push(StudioEvent::RestoreFailed(Vec::new()));
                }
            }
        }
    }

    /// A fault: switch off, after at most one best-effort restore pass (`attempt`), then no more game calls.
    fn fault_off(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, why: String, attempt: bool, ev: &mut Vec<StudioEvent>) {
        if self.phase == Phase::Off {
            return;
        }
        let had_session = !self.ledger.is_empty() || self.phase == Phase::Leaving;
        if attempt && had_session && !self.world_restored {
            let mut fault = None;
            let mut unresolved = Vec::new();
            let failed = self.restore_pass(world, &mut fault, &mut unresolved);
            if fault.is_none() && failed.is_empty() && unresolved.is_empty() {
                self.world_restored = true;
                // A failed clear is retried at once and then on every later tick (`clear_pending`).
                self.clear_pending = (0..RESTORE_TRIES).all(|_| store.clear().is_err());
            } else {
                self.mark_record_kept("the game faulted before the world could be put back");
            }
        } else if self.ledger.is_empty() && matches!(self.phase, Phase::Closed | Phase::Entering) && !self.record_kept {
            // Nothing was written: nothing to restore. (A saved record stays harmless: recovery clears it.)
            self.world_restored = true;
        }
        self.phase = Phase::Off;
        ev.push(StudioEvent::Off(why));
    }

    /// A record the machine could not resolve stays on the store and the machine is (about to be) `Off`: the world is
    /// NOT known to be restored. `recovery()` carries the plain reason; Retry/Discard are accepted from `Off`.
    fn mark_record_kept(&mut self, why: &str) {
        self.record_kept = true;
        self.world_restored = false;
        self.recovery = Some(RecoveryRequired {
            message: format!("The saved world record was kept and the world was not restored: {}.", why),
            unresolved: Vec::new(),
            facets: Vec::new(),
            doubt: Some(why.to_string()),
            record_unreadable: false,
        });
    }

    // ------------------------------------------------------------------ crash recovery

    /// The model of a studio staging, for the shared recovery decision.
    fn recovery_model(&self) -> RecoveryModel<'static> {
        let weather = self.cfg.weather_clear_id;
        let camera = self.cfg.camera;
        let mut studio = vec![
            FacetValue::Clock { frozen: true, hour: NOON.0, minute: NOON.1, second: NOON.2 },
            FacetValue::Entities { frozen: true, population_stopped: true },
            FacetValue::Input { blocked: true },
        ];
        if let Some(id) = weather {
            studio.push(FacetValue::Weather { id, locked: true });
        }
        if let Some(c) = camera {
            studio.push(FacetValue::Camera(c));
        }
        RecoveryModel {
            studio,
            is_staged: Box::new(move |f, v| match (f, v) {
                (Facet::Clock, FacetValue::Clock { frozen, hour, minute, second }) => *frozen && (*hour, *minute, *second) == NOON,
                (Facet::Weather, FacetValue::Weather { id, locked }) => *locked && weather.map_or(true, |w| w == *id),
                (Facet::Entities, FacetValue::Entities { frozen, population_stopped }) => *frozen && *population_stopped,
                (Facet::Input, FacetValue::Input { blocked }) => *blocked,
                (Facet::Camera, FacetValue::Camera(m)) => match camera {
                    Some(c) => values_match(&FacetValue::Camera(c), &FacetValue::Camera(*m)),
                    None => matches!(m, CameraMode::Studio { .. }),
                },
                _ => false,
            }),
            is_original: Box::new(|a, b| values_match(a, b)),
            restore_value: Box::new(|orig, _cur| *orig),
            order: &RESTORE_ORDER,
        }
    }

    /// Start-up crash recovery, decided by the shared `plan_recovery` (see the module doc): a record on the store is
    /// NEVER silently discarded. Verified facets (still at the STUDIO value) are put back to their ORIGINAL; anything
    /// that cannot be verified (player not near a recorded pose, NaN or unreadable position, a value that matches
    /// neither ORIGINAL nor STUDIO, a stale, future-dated, wrong-version or other-character record, an unreadable
    /// record) is left alone, the record is KEPT and the machine enters `Phase::RecoveryRequired`. Leaving that state
    /// needs `Input::RetryRecovery` or `Input::DiscardRecovery`. `Deferred` (the game cannot be asked yet) keeps the
    /// record and stays `Closed`. Only in `Closed`.
    pub fn recover(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, max_age_ms: u64) -> RecoverReport {
        if self.phase != Phase::Closed {
            return RecoverReport { outcome: RecoverOutcome::Skipped, events: Vec::new() };
        }
        self.recovery_max_age_ms = max_age_ms;
        let mut ev = Vec::new();
        let outcome = self.run_recovery(world, store, now_ms, max_age_ms, &mut ev);
        RecoverReport { outcome, events: ev }
    }

    /// One evaluation of the kept record (first call or retry).
    fn run_recovery(&mut self, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64, max_age_ms: u64, ev: &mut Vec<StudioEvent>) -> RecoverOutcome {
        let retrying = self.phase == Phase::RecoveryRequired;
        let rec = match store.load() {
            Ok(None) => {
                self.recovery = None;
                self.record_kept = false;
                self.phase = Phase::Closed;
                self.world_restored = true;
                return RecoverOutcome::NoRecord;
            }
            Ok(Some(r)) => r,
            Err(e) => {
                // The record stays where it is; surface it through the same explicit state.
                let info = RecoveryRequired::unreadable(&e);
                ev.push(StudioEvent::RecoveryRequired(info.message.clone()));
                self.recovery = Some(info);
                self.record_kept = false;
                self.phase = Phase::RecoveryRequired;
                self.world_restored = false;
                return RecoverOutcome::StoreError(e);
            }
        };
        let model = self.recovery_model();
        let snap = match snapshot_for_recovery(&rec, world) {
            Ok(s) => s,
            Err(m) => {
                self.mark_record_kept("the game faulted while checking it");
                self.fault_off(world, store, m, false, ev);
                return RecoverOutcome::Deferred("fault".into());
            }
        };
        let mut plan = plan_recovery(Some(&rec), &snap, now_ms, max_age_ms, &model);
        if plan.outcome == PlanOutcome::Deferred {
            return RecoverOutcome::Deferred(plan.message);
        }
        if let Err(m) = apply_recovery(&mut plan, world, &model) {
            self.mark_record_kept("the game faulted while restoring it");
            self.fault_off(world, store, m, false, ev);
            return RecoverOutcome::Deferred("fault during recovery".into());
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
                        ev.push(StudioEvent::Refused(why.clone()));
                        RecoverOutcome::Cleared(why)
                    } else {
                        ev.push(StudioEvent::Restored);
                        RecoverOutcome::Restored(rec.ledger)
                    }
                }
                // The world is back but the record could not be removed: it stays, and so does the state we were in.
                Err(e) => RecoverOutcome::StoreError(e),
            },
            _ => {
                let info = RecoveryRequired::from_plan(&plan);
                if !retrying || self.recovery.as_ref().map(|r| &r.message) != Some(&info.message) {
                    ev.push(StudioEvent::RecoveryRequired(info.message.clone()));
                }
                self.recovery = Some(info.clone());
                self.record_kept = false;
                self.phase = Phase::RecoveryRequired;
                self.world_restored = false;
                RecoverOutcome::RecoveryRequired(info)
            }
        }
    }

    /// The user's explicit decision to forget the kept record. Only in `RecoveryRequired`; the only path that removes
    /// an unverifiable record. Logged in `recovery_log`.
    fn discard_recovery(&mut self, store: &mut dyn RecordStore, ev: &mut Vec<StudioEvent>) {
        if self.phase != Phase::RecoveryRequired && !(self.phase == Phase::Off && self.record_kept) {
            return;
        }
        match store.clear() {
            Ok(()) => {
                let was = self.recovery.take().map(|r| r.message).unwrap_or_default();
                let note = format!("The user discarded the saved world record without restoring it ({})", was);
                self.recovery_log.push(note.clone());
                self.notes.push(note.clone());
                self.record_kept = false;
                self.phase = Phase::Closed;
                self.world_restored = true;
                ev.push(StudioEvent::RecoveryDiscarded(note));
            }
            Err(e) => ev.push(StudioEvent::Refused(format!("The saved world record could not be removed ({}); it was kept", e))),
        }
    }
}
