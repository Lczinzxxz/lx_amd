//! Pure bridge between core's Studio state and the UI's plain views. It only TRANSLATES: it reads a machine through
//! its public getters and returns plain structs; it never calls a `World`, never sends an input and never decides.
//!
//! No value is assumed. ORIGINAL / STUDIO / ACTUAL strings come only from recorded values and read-backs in core;
//! `ReadBack::Matches` is set only when core holds an actual value AND a studio value and `values_match` says they
//! are equal. Anything core does not expose stays `None` / `NotRead` (see the gaps listed in the tests' report).

use cac_core::presentation::{Command, FacetAvailability, FacetState, FacetStatus, Phase as PPhase, Presentation, PresentationAdapter, PresentationEvent, PresentationRecovery};
use cac_core::{
    check_gate_policy, gate_spec, unknown_gates, values_match, Availability, CameraMode, DevOverride, Environment, Facet, FacetRecovery, FacetValue, GateClass, GateInfo,
    FacetAction, GateRefusal, RecordStore, RecoverOutcome, RecoveryRequired, StudioEvent, StudioWorld, World, WorldInput, WorldPhase, UNVERIFIED_HEADLINE,
};

use crate::environment::{EntryRefusal, UnverifiedSignal};
use crate::studio_panel::PanelAction;
use crate::world_status::*;

/// Shown for a facet whose availability core does not report on this path (never "Available" by assumption).
pub const AVAILABILITY_NOT_ASSESSED: &str = "Availability was not assessed here";

pub fn facet_name(f: Facet) -> FacetName {
    match f {
        Facet::Pose => FacetName::Pose,
        Facet::Clock => FacetName::Clock,
        Facet::Weather => FacetName::Weather,
        Facet::Entities => FacetName::Entities,
        Facet::Input => FacetName::Input,
        Facet::Camera => FacetName::Camera,
    }
}

fn avail(a: &FacetAvailability) -> FacetAvail {
    match a {
        FacetAvailability::Available => FacetAvail::Available,
        FacetAvailability::Unsupported(r) => FacetAvail::Unsupported(r.clone()),
        FacetAvailability::Unverified(r) => FacetAvail::Unverified(r.clone()),
    }
}

/// A recorded value as plain words (no unit or meaning beyond what the value itself holds).
pub fn format_value(v: &FacetValue) -> String {
    let yn = |b: bool, t: &'static str, f: &'static str| if b { t } else { f };
    match v {
        FacetValue::Pose(p) => format!("x {:.1}, y {:.1}, z {:.1}, heading {:.2}", p.pos[0], p.pos[1], p.pos[2], p.heading),
        FacetValue::Clock { frozen, hour, minute, second } => {
            let h12 = match hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{}:{:02}:{:02} {}, {}", h12, minute, second, if *hour % 24 < 12 { "AM" } else { "PM" }, yn(*frozen, "frozen", "running"))
        }
        FacetValue::Weather { id, locked } => format!("weather {}, {}", id, yn(*locked, "locked", "not locked")),
        FacetValue::Entities { frozen, population_stopped } => {
            format!("{}, population {}", yn(*frozen, "frozen", "running"), yn(*population_stopped, "stopped", "not stopped"))
        }
        FacetValue::Input { blocked } => yn(*blocked, "blocked", "not blocked").to_string(),
        FacetValue::Camera(CameraMode::Gameplay) => "gameplay camera".to_string(),
        FacetValue::Camera(CameraMode::Studio { pos, target, fov_deg }) => {
            format!("studio camera at ({:.1}, {:.1}, {:.1}) looking at ({:.1}, {:.1}, {:.1}), fov {:.0}", pos[0], pos[1], pos[2], target[0], target[1], target[2], fov_deg)
        }
    }
}

/// The read-back verdict: a value was read AND there is a studio value to compare it with. Otherwise NotRead.
fn compare(studio: Option<&FacetValue>, actual: Option<&FacetValue>) -> ReadBack {
    match (studio, actual) {
        (Some(s), Some(a)) if s.facet() == a.facet() => {
            if values_match(s, a) {
                ReadBack::Matches
            } else {
                ReadBack::Differs
            }
        }
        _ => ReadBack::NotRead,
    }
}

fn not_assessed() -> FacetAvail {
    FacetAvail::Unverified(AVAILABILITY_NOT_ASSESSED.to_string())
}

fn values_view(f: Facet, a: FacetAvail, original: Option<&FacetValue>, studio: Option<&FacetValue>, actual: Option<&FacetValue>, note: Option<String>) -> FacetStatusView {
    let mut v = FacetStatusView::new(facet_name(f), a);
    v.original = original.map(format_value);
    v.studio = studio.map(format_value);
    v.actual = actual.map(format_value);
    v.read_back = compare(studio, actual);
    v.note = note;
    v
}

/// Same, but the read-back is compared with the ORIGINAL (a facet that is owed back): "Matches" then means the world
/// value really is the original again, and is never claimed without a read.
fn values_view_vs_original(f: Facet, a: FacetAvail, original: Option<&FacetValue>, studio: Option<&FacetValue>, actual: Option<&FacetValue>, note: Option<String>) -> FacetStatusView {
    let mut v = values_view(f, a, original, studio, actual, note);
    v.read_back = compare(original, actual);
    v.compared_to = CompareTo::Original;
    v
}

fn recovery_facet(fr: &FacetRecovery, a: FacetAvail) -> FacetStatusView {
    let note = if fr.note.is_empty() { None } else { Some(fr.note.clone()) };
    let mut v = values_view_vs_original(fr.facet, a, fr.original.as_ref(), fr.studio.as_ref(), fr.actual.as_ref(), note);
    // core decided by a READ that the facet is original (the clock compares only its frozen flag there)
    if fr.resolved && fr.actual.is_some() {
        v.read_back = ReadBack::Matches;
    }
    v.restorable = Some(!fr.resolved && fr.action == FacetAction::RestoreToOriginal);
    v
}

fn recovery_view(message: String, rec: Option<&RecoveryRequired>) -> RecoveryView {
    RecoveryView {
        message,
        unresolved: rec.map(|r| r.unresolved.iter().map(|f| facet_name(*f)).collect()).unwrap_or_default(),
        can_retry: true,
        can_discard: true,
        retry_note: None,
    }
}

fn wphase(p: WorldPhase) -> PhaseView {
    match p {
        WorldPhase::Closed => PhaseView::Closed,
        WorldPhase::Entering => PhaseView::Entering,
        WorldPhase::Active => PhaseView::Active,
        WorldPhase::Leaving => PhaseView::Leaving,
        WorldPhase::Yielded => PhaseView::Yielded,
        WorldPhase::Failed => PhaseView::Failed,
        WorldPhase::Off => PhaseView::Off,
        WorldPhase::RecoveryRequired => PhaseView::RecoveryRequired,
    }
}

fn pphase(p: PPhase) -> PhaseView {
    match p {
        PPhase::Closed => PhaseView::Closed,
        PPhase::Entering => PhaseView::Entering,
        PPhase::Active => PhaseView::Active,
        PPhase::Leaving => PhaseView::Leaving,
        PPhase::Yielded => PhaseView::Yielded,
        PPhase::Failed => PhaseView::Failed,
        PPhase::Off => PhaseView::Off,
        PPhase::RecoveryRequired => PhaseView::RecoveryRequired,
    }
}

/// Phases whose core status sentence carries information the structured getters do not (the pause reason, the
/// failure reason, the Off outcome). The whole sentence is shown as a note; it is never parsed.
fn wants_status_note(p: PhaseView) -> bool {
    matches!(p, PhaseView::Yielded | PhaseView::Failed | PhaseView::Off)
}

/// The availability core assessed for `f` (`assess_facets` / `refresh_availability`), else "not assessed" (never
/// "Available" by assumption).
fn avail_of(list: &[(Facet, FacetAvailability)], f: Facet) -> FacetAvail {
    list.iter().find(|(x, _)| *x == f).map(|(_, a)| avail(a)).unwrap_or_else(not_assessed)
}

/// Phases in which the world is owed back: the read-back is compared with the ORIGINAL there.
fn owed_phase(p: PhaseView) -> bool {
    matches!(p, PhaseView::Leaving | PhaseView::Failed | PhaseView::RecoveryRequired | PhaseView::Off)
}

/// StudioWorld -> view. Off with a kept record is shown as RecoveryRequired (Retry / Discard, world NOT restored).
/// Every phase is mapped: Closed (with the refusal of the last Open, and per-facet availability when assessed), Entering,
/// Active (a facet the game changed shows as DIFFERS), Yielded (the pause reason), Leaving, Failed (with the reason from
/// `fail_reason`), Off, and RecoveryRequired (per facet ORIGINAL / STUDIO / ACTUAL and whether Retry can put it back).
pub fn studio_status(sw: &StudioWorld) -> WorldStatusView {
    let text = sw.status().text;
    let off_kept = sw.phase() == WorldPhase::Off && sw.record_kept();
    let phase = if off_kept { PhaseView::RecoveryRequired } else { wphase(sw.phase()) };
    let mut v = WorldStatusView::with_phase(phase);
    v.notes = sw.notes().to_vec();
    let failed_reason = (phase == PhaseView::Failed).then(|| sw.fail_reason().to_string()).filter(|r| !r.is_empty());
    let taken = phase == PhaseView::Active && !sw.drift().is_empty();
    let refused = phase == PhaseView::Closed && sw.refusal().is_some();
    // a failure reason is shown through `fail_reason` (the panel makes it the first note), not twice
    if (wants_status_note(phase) && failed_reason.is_none()) || taken || refused {
        v.notes.insert(0, text.clone());
    }
    v.fail_reason = failed_reason;
    let av = sw.facet_availability();
    if phase == PhaseView::RecoveryRequired {
        let rec = sw.recovery();
        v.recovery = Some(recovery_view(if off_kept { text } else { rec.map(|r| r.message.clone()).unwrap_or(text) }, rec));
        if let Some(r) = rec {
            v.facets = r.facets.iter().map(|f| recovery_facet(f, avail_of(av, f.facet))).collect();
            if let Some(d) = &r.doubt {
                v.notes.push(d.clone());
            }
        } else {
            // Off with a kept record: what the machine still remembers of the session, compared with the ORIGINAL
            v.facets = sw.report().iter().map(|r| values_view_vs_original(r.facet, avail_of(av, r.facet), r.original.as_ref(), r.studio.as_ref(), r.actual.as_ref(), None)).collect();
        }
    } else if !sw.world_restored() && !sw.report().is_empty() {
        let owed = owed_phase(phase);
        v.facets = sw
            .report()
            .iter()
            .map(|r| {
                let f = if owed { values_view_vs_original } else { values_view };
                let mut fv = f(r.facet, avail_of(av, r.facet), r.original.as_ref(), r.studio.as_ref(), r.actual.as_ref(), None);
                if r.drifted && !owed {
                    fv.note = Some("The game changed this; the studio is putting it back".into());
                }
                fv
            })
            .collect();
    } else {
        // nothing staged: only the availability (when assessed), no values
        v.facets = av.iter().map(|(f, a)| FacetStatusView::new(facet_name(*f), avail(a))).collect();
    }
    v
}

fn state_note(s: &FacetState) -> Option<String> {
    match s {
        FacetState::NotRequested => Some("Not requested".into()),
        FacetState::Skipped(r) => Some(format!("Not entered: {r}")),
        FacetState::Pending => Some("Pending".into()),
        FacetState::Entered => Some("Entered".into()),
        FacetState::Unchanged => Some("Already in the requested state; not written".into()),
        FacetState::Failed(r) => Some(format!("Failed: {r}")),
        FacetState::Restored => Some("Restored".into()),
        FacetState::RestoreFailed(r) => Some(format!("Could not be put back: {r}")),
    }
}

fn pfacet(s: &FacetStatus) -> FacetStatusView {
    let mut v = FacetStatusView::new(facet_name(s.facet), avail(&s.availability));
    v.note = match (state_note(&s.state), &s.note) {
        (Some(a), Some(b)) => Some(format!("{a}. {b}")),
        (a, None) => a,
        (None, b) => b.clone(),
    };
    v
}

/// A read-back of a presentation facet against `reference`. The clock is compared by its frozen flag only (the layer
/// never owns the time of day, as in core's `needs_restore`).
fn presentation_compare(reference: Option<&FacetValue>, actual: Option<&FacetValue>) -> ReadBack {
    match (reference, actual) {
        (Some(FacetValue::Clock { frozen: a, .. }), Some(FacetValue::Clock { frozen: b, .. })) => {
            if a == b {
                ReadBack::Matches
            } else {
                ReadBack::Differs
            }
        }
        _ => compare(reference, actual),
    }
}

/// Presentation -> view. States, availability (also before the first Open, once `refresh_availability` ran) and, while a
/// record exists, ORIGINAL / STUDIO / ACTUAL from `Presentation::report` (ACTUAL is a read-back only). In recovery the
/// values come from the recovery plan.
pub fn presentation_status(p: &Presentation) -> WorldStatusView {
    let text = p.status_text();
    let off_kept = p.phase() == PPhase::Off && p.record_kept();
    let phase = if off_kept { PhaseView::RecoveryRequired } else { pphase(p.phase()) };
    let mut v = WorldStatusView::with_phase(phase);
    v.notes = p.notes().to_vec();
    let failed_reason = (phase == PhaseView::Failed).then(|| p.fail_reason().to_string()).filter(|r| !r.is_empty());
    let refused = phase == PhaseView::Closed && p.refusal().is_some();
    if (wants_status_note(phase) && failed_reason.is_none()) || refused {
        v.notes.insert(0, text.clone());
    }
    v.fail_reason = failed_reason;
    let statuses = p.facet_status();
    let av = p.facet_availability();
    if phase == PhaseView::RecoveryRequired {
        let rec = p.recovery();
        v.recovery = Some(recovery_view(if off_kept { text } else { rec.map(|r| r.message.clone()).unwrap_or(text) }, rec));
        if let Some(r) = rec {
            v.facets = r
                .facets
                .iter()
                .map(|f| recovery_facet(f, statuses.iter().find(|s| s.facet == f.facet).map(|s| avail(&s.availability)).unwrap_or_else(|| avail_of(&av, f.facet))))
                .collect();
            if let Some(d) = &r.doubt {
                v.notes.push(d.clone());
            }
        }
    } else if statuses.is_empty() {
        // never opened: availability only (when assessed)
        v.facets = av.iter().map(|(f, a)| FacetStatusView::new(facet_name(*f), avail(a))).collect();
    } else {
        let owed = owed_phase(phase);
        let report = p.report();
        v.facets = statuses
            .iter()
            .map(|s| {
                let mut fv = pfacet(s);
                if let Some(r) = report.iter().find(|r| r.facet == s.facet) {
                    fv.original = r.original.as_ref().map(format_value);
                    fv.studio = r.studio.as_ref().map(format_value);
                    fv.actual = r.actual.as_ref().map(format_value);
                    if owed {
                        fv.read_back = presentation_compare(r.original.as_ref(), r.actual.as_ref());
                        fv.compared_to = CompareTo::Original;
                    } else {
                        fv.read_back = presentation_compare(r.studio.as_ref(), r.actual.as_ref());
                    }
                }
                fv
            })
            .collect();
    }
    v
}

// ------------------------------------------------------------------------------------------------ entry

/// Core's own reading of the entry gate, as the panel needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryCheck {
    /// `None` = no refusal. `Some` is fail-closed.
    pub refusal: Option<EntryRefusal>,
    /// `None` = game state not sampled yet; otherwise whether entry is expected to work.
    pub available: Option<bool>,
}

/// The signals the gate could not verify AND that block entry, from core's structured data (never from the
/// message): unknown gates that are `Required`, or `DeferredRequired` and not waived (a waiver applies only to
/// Current Location, as in core).
pub fn unverified_signals(g: &GateInfo, env: Environment, ov: Option<&DevOverride>) -> Vec<UnverifiedSignal> {
    let waived: &[&str] = if env == Environment::CurrentLocation { ov.map(|o| o.gates()).unwrap_or(&[]) } else { &[] };
    unknown_gates(g)
        .into_iter()
        .filter_map(|n| {
            let s = gate_spec(n)?;
            let blocks = match s.class {
                GateClass::Required => true,
                GateClass::DeferredRequired => !waived.contains(&n),
                GateClass::Derived => false,
            };
            blocks.then(|| UnverifiedSignal { name: n.to_string(), detail: Some(s.why.to_string()) })
        })
        .collect()
}

/// GateRefusal -> EntryRefusal. `gate == "unverified"` is the only Unverified kind; every other gate (including
/// "environment" and "vehicle": "Get out of the vehicle first") is Unsafe with core's reason.
pub fn entry_refusal(r: &GateRefusal, g: &GateInfo, env: Environment, ov: Option<&DevOverride>) -> EntryRefusal {
    if r.gate == "unverified" {
        // The blocking gates come from core's structured field; a refusal built without it falls back to the same
        // derivation from the sampled state (never from the message text).
        let signals: Vec<UnverifiedSignal> = if r.blocking.is_empty() {
            unverified_signals(g, env, ov)
        } else {
            r.blocking.iter().map(|n| UnverifiedSignal { name: n.to_string(), detail: gate_spec(n).map(|s| s.why.to_string()) }).collect()
        };
        EntryRefusal::unverified(UNVERIFIED_HEADLINE, signals)
    } else {
        EntryRefusal::unsafe_state(&r.reason)
    }
}

/// The gate decision for `env` on the last sample (`None` = never sampled: refused, nothing is claimed). A locked
/// environment (per `availability`) is an Unsafe refusal with its reason.
pub fn check_entry(g: Option<&GateInfo>, env: Environment, ov: Option<&DevOverride>, availability: impl Fn(Environment) -> Availability) -> EntryCheck {
    if let Availability::Locked(why) = availability(env) {
        return EntryCheck { refusal: Some(EntryRefusal::unsafe_state(why)), available: Some(false) };
    }
    let Some(g) = g else {
        return EntryCheck { refusal: Some(EntryRefusal::unverified(UNVERIFIED_HEADLINE, vec![])), available: None };
    };
    match check_gate_policy(g, env, ov) {
        Ok(_) => EntryCheck { refusal: None, available: Some(true) },
        Err(r) => EntryCheck { refusal: Some(entry_refusal(&r, g, env, ov)), available: Some(false) },
    }
}

/// Per-environment lock for the view: `availability` (core's table or the host's own) plus host-supplied extra
/// locks (a lock wins). `None` = available, `Some(reason)` = locked.
pub fn env_availability(availability: impl Fn(Environment) -> Availability, extra_locks: &[(Environment, String)]) -> Vec<(Environment, Option<String>)> {
    Environment::ALL
        .iter()
        .map(|&e| {
            let lock = match extra_locks.iter().find(|(x, _)| *x == e) {
                Some((_, r)) => Some(r.clone()),
                None => match availability(e) {
                    Availability::Available => None,
                    Availability::Locked(r) => Some(r.to_string()),
                },
            };
            (e, lock)
        })
        .collect()
}

/// Fills the entry fields of a status view. The refusal is shown only while the studio could be entered.
pub fn apply_entry(v: &mut WorldStatusView, c: &EntryCheck, env_lock: Vec<(Environment, Option<String>)>) {
    v.entry_available = c.available;
    v.refusal = c.refusal.clone();
    v.env_availability = env_lock;
}

// ------------------------------------------------------------------------------------------------ actions

/// What a panel action means. Plain data: the caller decides whether to act on it.
#[derive(Clone, Debug, PartialEq)]
pub enum Mapped<C> {
    /// Send this to the machine.
    Command(C),
    /// Only the remembered choice changes; the world is not touched.
    Selected(Environment),
    /// Enter was not allowed. Never silently dropped.
    Refused(EntryRefusal),
}

pub type WorldAction = Mapped<WorldInput>;
pub type PresentationAction = Mapped<Command>;

fn map<C>(a: PanelAction, selected: Environment, entry: &Result<(), EntryRefusal>, open: impl FnOnce(Environment) -> C, close: C, retry: C, discard: C) -> Mapped<C> {
    match a {
        PanelAction::SelectEnvironment(e) => Mapped::Selected(e),
        PanelAction::Enter => match entry {
            Ok(()) => Mapped::Command(open(selected)),
            Err(r) => Mapped::Refused(r.clone()),
        },
        PanelAction::Leave => Mapped::Command(close),
        PanelAction::RetryRecovery => Mapped::Command(retry),
        PanelAction::DiscardRecovery => Mapped::Command(discard),
    }
}

/// `entry` is the caller's gate decision for `selected` (`check_entry(..).refusal`, as a Result).
pub fn map_action_world(a: PanelAction, selected: Environment, entry: &Result<(), EntryRefusal>) -> WorldAction {
    map(a, selected, entry, WorldInput::Open, WorldInput::Close, WorldInput::RetryRecovery, WorldInput::DiscardRecovery)
}

pub fn map_action_presentation(a: PanelAction, selected: Environment, entry: &Result<(), EntryRefusal>) -> PresentationAction {
    map(a, selected, entry, |_| Command::Open, Command::Close, Command::RetryRecovery, Command::DiscardRecovery)
}

impl EntryCheck {
    pub fn decision(&self) -> Result<(), EntryRefusal> {
        match &self.refusal {
            None => Ok(()),
            Some(r) => Err(r.clone()),
        }
    }
}

// ------------------------------------------------------------------------------------------------ applying actions

/// What `apply_panel_actions` did with a drained batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppliedActions {
    /// The last environment selection seen (bookkeeping only; nothing was sent to the world for it).
    pub selected: Option<Environment>,
    /// A Retry was sent to the machine.
    pub retried: bool,
    /// A Discard was sent to the machine (the panel only queues it after its confirm step, default Keep).
    pub discarded: bool,
    /// What a Retry said when it did nothing (core's own sentence), for `RecoveryView::retry_note`.
    pub retry_note: Option<String>,
    /// Actions that were NOT acted on: Enter, Leave, and a Retry or Discard that arrived when no record is kept (or after
    /// a Discard in the same batch removed it). They are returned, never silently dropped.
    pub ignored: Vec<PanelAction>,
}

/// Retry and Discard mean something only while a record is kept (`RecoveryRequired`, or `Off` with a kept record).
fn studio_recovery_pending(sw: &StudioWorld) -> bool {
    sw.phase() == WorldPhase::RecoveryRequired || (sw.phase() == WorldPhase::Off && sw.record_kept())
}

fn presentation_recovery_pending(p: &Presentation) -> bool {
    p.phase() == PPhase::RecoveryRequired || (p.phase() == PPhase::Off && p.record_kept())
}

/// Turns a drained `App::take_panel_actions()` batch into machine inputs on the studio world, host-side. It sends ONLY
/// `Input::RetryRecovery` and `Input::DiscardRecovery`, and only while a record is kept; it NEVER sends `Open`, `Close` or
/// anything else (Enter and Leave are returned in `ignored`), and `SelectEnvironment` is bookkeeping only. A Discard is
/// the player's explicit decision: the panel queues it only after its confirm step (default Keep), and at most one is
/// sent per batch. Order is preserved, so a Retry that clears the record makes a following Discard moot.
pub fn apply_panel_actions(actions: Vec<PanelAction>, sw: &mut StudioWorld, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64) -> AppliedActions {
    let mut out = AppliedActions::default();
    for a in actions {
        match a {
            PanelAction::SelectEnvironment(e) => out.selected = Some(e),
            PanelAction::RetryRecovery if studio_recovery_pending(sw) => {
                let ev = sw.input(WorldInput::RetryRecovery, world, store, now_ms);
                out.retried = true;
                out.retry_note = retry_note_studio_events(&ev);
            }
            PanelAction::DiscardRecovery if studio_recovery_pending(sw) => {
                let ev = sw.input(WorldInput::DiscardRecovery, world, store, now_ms);
                out.discarded = true;
                out.retry_note = retry_note_studio_events(&ev);
            }
            other => out.ignored.push(other),
        }
    }
    out
}

/// The same for the presentation layer: `Command::RetryRecovery` and `Command::DiscardRecovery` only.
pub fn apply_panel_actions_presentation(actions: Vec<PanelAction>, p: &mut Presentation, a: &mut dyn PresentationAdapter, store: &mut dyn RecordStore, now_ms: u64) -> AppliedActions {
    let mut out = AppliedActions::default();
    for act in actions {
        match act {
            PanelAction::SelectEnvironment(e) => out.selected = Some(e),
            PanelAction::RetryRecovery if presentation_recovery_pending(p) => {
                let ev = p.input(Command::RetryRecovery, a, store, now_ms);
                out.retried = true;
                out.retry_note = retry_note_presentation_events(&ev);
            }
            PanelAction::DiscardRecovery if presentation_recovery_pending(p) => {
                let ev = p.input(Command::DiscardRecovery, a, store, now_ms);
                out.discarded = true;
                out.retry_note = retry_note_presentation_events(&ev);
            }
            other => out.ignored.push(other),
        }
    }
    out
}

/// Puts what a Retry said into the view's recovery card (nothing when there is no card or no note).
pub fn apply_retry_note(v: &mut WorldStatusView, applied: &AppliedActions) {
    if let (Some(r), Some(n)) = (v.recovery.as_mut(), applied.retry_note.as_ref()) {
        r.retry_note = Some(n.clone());
    }
}

// ------------------------------------------------------------------------------------------------ retry notes

/// What a Retry said when it did nothing, from core's own outcome text.
pub fn retry_note_studio(o: &RecoverOutcome) -> Option<String> {
    match o {
        RecoverOutcome::Deferred(m) | RecoverOutcome::StoreError(m) => Some(m.clone()),
        _ => None,
    }
}

pub fn retry_note_presentation(o: &PresentationRecovery) -> Option<String> {
    match o {
        PresentationRecovery::Deferred(m) | PresentationRecovery::StoreError(m) | PresentationRecovery::Foreign(m) => Some(m.clone()),
        _ => None,
    }
}

/// From the events of an input (a refusal during a retry or discard carries core's sentence).
pub fn retry_note_studio_events(ev: &[StudioEvent]) -> Option<String> {
    ev.iter().find_map(|e| if let StudioEvent::Refused(m) = e { Some(m.clone()) } else { None })
}

pub fn retry_note_presentation_events(ev: &[PresentationEvent]) -> Option<String> {
    ev.iter().find_map(|e| if let PresentationEvent::Refused(m) = e { Some(m.clone()) } else { None })
}
