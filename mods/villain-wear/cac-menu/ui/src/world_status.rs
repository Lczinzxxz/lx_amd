//! Plain input types for the WORLD STATUS section of the Studio panel (UI-SPEC 10b, 10c), and the wording rules.
//!
//! Nothing here depends on game code or on how the world machine decides. The caller maps what the presentation
//! layer reports into these structs. The one rule of this module: an ACTUAL value is shown only when the input
//! says it was read back; otherwise it reads "not verified". A studio value is only ever a request, and is never
//! called achieved unless the read-back matches.

use std::borrow::Cow;

use cac_core::Environment;

use crate::canvas::Color;
use crate::environment::EntryRefusal;
use crate::theme::*;

/// The world facets the studio may change or restore (Pose and Camera can be left unresolved by a restore).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FacetName {
    Clock,
    Weather,
    Entities,
    Input,
    Pose,
    Camera,
}

impl FacetName {
    pub const ALL: [FacetName; 6] = [FacetName::Clock, FacetName::Weather, FacetName::Entities, FacetName::Input, FacetName::Pose, FacetName::Camera];
    pub fn label(self) -> &'static str {
        match self {
            FacetName::Clock => "Clock",
            FacetName::Weather => "Weather",
            FacetName::Entities => "Entities",
            FacetName::Input => "Input",
            FacetName::Pose => "Player position",
            FacetName::Camera => "Camera",
        }
    }
}

/// Whether this build can change the facet, with the plain reason when it cannot or has not been proven.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FacetAvail {
    Available,
    Unsupported(String),
    Unverified(String),
}

impl FacetAvail {
    pub fn label(&self) -> &'static str {
        match self {
            FacetAvail::Available => "Available",
            FacetAvail::Unsupported(_) => "Unsupported",
            FacetAvail::Unverified(_) => "Unverified",
        }
    }
    pub fn reason(&self) -> Option<&str> {
        match self {
            FacetAvail::Available => None,
            FacetAvail::Unsupported(r) | FacetAvail::Unverified(r) => Some(r),
        }
    }
    pub fn colour(&self) -> Color {
        match self {
            FacetAvail::Available => SUCCESS,
            FacetAvail::Unsupported(_) => DANGER,
            FacetAvail::Unverified(_) => WARNING,
        }
    }
}

/// What the caller knows about reading the actual value back from the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadBack {
    /// The actual value was not read (or could not be).
    NotRead,
    /// It was read and equals the studio value.
    Matches,
    /// It was read and differs from the studio value.
    Differs,
}

/// What `ReadBack` compares the actual value with: the STUDIO value while a session runs, the ORIGINAL value for a
/// facet that is owed back (recovery, a failed restore). "Matches" against the original is the only thing that means
/// the world was put back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompareTo {
    #[default]
    Studio,
    Original,
}

/// How a facet's actual value is presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    NotVerified,
    Matches,
    Differs,
}

pub const NOT_VERIFIED: &str = "not verified";
pub const NOT_RECORDED: &str = "not recorded";
pub const NOT_SET: &str = "not set";

/// One facet, three ways: ORIGINAL (recorded on entry), STUDIO (what the studio asked for) and ACTUAL (what the
/// game reported when last read). Values are the caller's own display strings (for example "12:00 PM").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacetStatusView {
    pub facet: FacetName,
    pub availability: FacetAvail,
    pub original: Option<String>,
    pub studio: Option<String>,
    pub actual: Option<String>,
    pub read_back: ReadBack,
    pub note: Option<String>,
    /// What `read_back` was compared with (default: the studio value).
    pub compared_to: CompareTo,
    /// Recovery only: `Some(true)` = a Retry can write the original back now (the read-back equals the studio
    /// value); `Some(false)` = it cannot (changed by the game or the player, unreadable, record in doubt);
    /// `None` = not a recovery row. A facet already verified original is not owed: see `read_back`.
    pub restorable: Option<bool>,
}

impl FacetStatusView {
    pub fn new(facet: FacetName, availability: FacetAvail) -> FacetStatusView {
        FacetStatusView { facet, availability, original: None, studio: None, actual: None, read_back: ReadBack::NotRead, note: None, compared_to: CompareTo::Studio, restorable: None }
    }

    /// What may be claimed: a verdict needs an actual value AND a read-back flag; anything else is not verified.
    pub fn verdict(&self) -> Verdict {
        match (&self.actual, self.read_back) {
            (Some(_), ReadBack::Matches) => Verdict::Matches,
            (Some(_), ReadBack::Differs) => Verdict::Differs,
            _ => Verdict::NotVerified,
        }
    }

    pub fn original_text(&self) -> String {
        self.original.clone().unwrap_or_else(|| NOT_RECORDED.to_string())
    }
    pub fn studio_text(&self) -> String {
        self.studio.clone().unwrap_or_else(|| NOT_SET.to_string())
    }
    /// The actual value, or "not verified" unless it was read back.
    pub fn actual_text(&self) -> String {
        match self.verdict() {
            Verdict::NotVerified => NOT_VERIFIED.to_string(),
            _ => self.actual.clone().unwrap_or_default(),
        }
    }
    pub fn verdict_text(&self) -> &'static str {
        match (self.verdict(), self.compared_to) {
            (Verdict::Matches, CompareTo::Studio) => "Read back: matches the studio value",
            (Verdict::Differs, CompareTo::Studio) => "Read back: DIFFERS from the studio value",
            // the clock is compared by its frozen flag only (core never owns the time of day), so it may not claim more; the
            // line is short on purpose (the facet row ellipsizes it to its width)
            (Verdict::Matches, CompareTo::Original) if self.facet == FacetName::Clock => "Frozen state matches the original; time of day not compared",
            (Verdict::Matches, CompareTo::Original) => "Read back: matches the original (put back)",
            (Verdict::Differs, CompareTo::Original) => "Read back: DIFFERS from the original (not put back)",
            (Verdict::NotVerified, _) => "Not read back: the actual value is not verified",
        }
    }
    /// Recovery rows: whether Retry can write this facet back, in words (empty when not a recovery row or when the
    /// facet is already verified original).
    pub fn restorable_text(&self) -> &'static str {
        match (self.restorable, self.verdict(), self.compared_to) {
            (_, Verdict::Matches, CompareTo::Original) => "",
            (Some(true), _, _) => "Retry can put this back",
            (Some(false), _, _) => "Retry cannot put this back by itself",
            (None, _, _) => "",
        }
    }
}

/// The studio's phase as shown to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseView {
    Closed,
    Entering,
    Active,
    /// Paused for a loading screen; no world write is made.
    Yielded,
    Leaving,
    Failed,
    RecoveryRequired,
    Off,
}

impl PhaseView {
    pub const ALL: [PhaseView; 8] = [
        PhaseView::Closed,
        PhaseView::Entering,
        PhaseView::Active,
        PhaseView::Yielded,
        PhaseView::Leaving,
        PhaseView::Failed,
        PhaseView::RecoveryRequired,
        PhaseView::Off,
    ];
    pub fn label(self) -> &'static str {
        match self {
            PhaseView::Closed => "Closed",
            PhaseView::Entering => "Entering",
            PhaseView::Active => "Active",
            PhaseView::Yielded => "Yielded for loading",
            PhaseView::Leaving => "Leaving",
            PhaseView::Failed => "Failed",
            PhaseView::RecoveryRequired => "Recovery required",
            PhaseView::Off => "Off",
        }
    }
    pub fn colour(self) -> Color {
        match self {
            PhaseView::Closed | PhaseView::Off => MIST_DIM,
            PhaseView::Active => SUCCESS,
            PhaseView::Entering | PhaseView::Leaving | PhaseView::Yielded => CHAMPAGNE,
            PhaseView::Failed | PhaseView::RecoveryRequired => DANGER,
        }
    }
    /// The studio may be entered from here.
    pub fn can_enter(self) -> bool {
        self == PhaseView::Closed
    }
    /// The studio failed to put the world back: closing it again is the retry (offered as its own action).
    pub fn can_retry_close(self) -> bool {
        self == PhaseView::Failed
    }
    /// The studio may be left from here.
    pub fn can_leave(self) -> bool {
        matches!(self, PhaseView::Entering | PhaseView::Active | PhaseView::Yielded)
    }
    /// A different environment may be chosen here.
    pub fn can_select(self) -> bool {
        matches!(self, PhaseView::Closed | PhaseView::Off)
    }
    /// The world needs the player's decision or attention here, so a closed panel is offered again by the focus key
    /// (V / L3): recovery, a failed restore, an active session (to leave it) and a leave in progress.
    pub fn needs_attention(self) -> bool {
        matches!(self, PhaseView::RecoveryRequired | PhaseView::Failed | PhaseView::Active | PhaseView::Leaving)
    }
}

/// World settings that could not be put back. The panel only shows this and returns an action; it never acts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryView {
    pub message: String,
    pub unresolved: Vec<FacetName>,
    pub can_retry: bool,
    pub can_discard: bool,
    /// What the last Retry said when it did nothing (for example "The game is not ready. Try again in a moment.").
    pub retry_note: Option<String>,
}

impl Default for RecoveryView {
    /// A record the host could not describe: retry is offered, discard is not.
    fn default() -> Self {
        RecoveryView { message: "The saved world record needs attention.".into(), unresolved: vec![], can_retry: true, can_discard: false, retry_note: None }
    }
}

impl RecoveryView {
    /// "Some world settings could not be restored: Clock, Input." With nothing listed the record could not be
    /// checked, so no settings are claimed.
    pub fn headline(&self) -> String {
        if self.unresolved.is_empty() {
            "The saved world record could not be checked.".to_string()
        } else {
            let names: Vec<&str> = self.unresolved.iter().map(|f| f.label()).collect();
            format!("Some world settings could not be restored: {}.", names.join(", "))
        }
    }
}

/// Everything the WORLD STATUS section and the action buttons are drawn from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldStatusView {
    pub phase: PhaseView,
    pub facets: Vec<FacetStatusView>,
    pub notes: Vec<String>,
    pub refusal: Option<EntryRefusal>,
    pub recovery: Option<RecoveryView>,
    /// Why the restore failed (phase Failed), shown as a note.
    pub fail_reason: Option<String>,
    /// Host knowledge of whether entering the selected environment is expected to work: `None` = game state not
    /// verified (shown as such), `Some(false)` = Enter will be refused until it can be verified.
    pub entry_available: Option<bool>,
    /// The host's own availability per environment: `None` = available, `Some(reason)` = locked. Environments not
    /// listed fall back to core's static table.
    pub env_availability: Vec<(Environment, Option<String>)>,
}

impl Default for WorldStatusView {
    fn default() -> Self {
        WorldStatusView::closed()
    }
}

impl WorldStatusView {
    pub fn closed() -> WorldStatusView {
        WorldStatusView { phase: PhaseView::Closed, facets: vec![], notes: vec![], refusal: None, recovery: None, fail_reason: None, entry_available: None, env_availability: vec![] }
    }
    pub fn with_phase(phase: PhaseView) -> WorldStatusView {
        WorldStatusView { phase, ..WorldStatusView::closed() }
    }
    /// The player must act (Retry, or Keep / Discard the record) before the panel may be dismissed with Back.
    pub fn blocks_panel_close(&self) -> bool {
        matches!(self.phase, PhaseView::RecoveryRequired | PhaseView::Failed) || (self.phase == PhaseView::Off && self.recovery.is_some())
    }

    /// A closed panel should be offered again by the focus key: `PhaseView::needs_attention`, or a kept record.
    pub fn needs_attention(&self) -> bool {
        self.phase.needs_attention() || self.recovery.is_some()
    }

    /// Entry is blocked while world settings are owed back.
    pub fn recovery_pending(&self) -> bool {
        self.recovery.is_some() || matches!(self.phase, PhaseView::RecoveryRequired)
    }

    /// The view the panel actually uses: RecoveryRequired always has a recovery card (so the player is never
    /// stranded without Retry), and a failure reason becomes the first note.
    pub fn normalized(&self) -> Cow<'_, WorldStatusView> {
        let need_rec = self.phase == PhaseView::RecoveryRequired && self.recovery.is_none();
        let need_note = self.phase == PhaseView::Failed && self.fail_reason.as_deref().is_some_and(|r| !r.is_empty());
        if !need_rec && !need_note {
            return Cow::Borrowed(self);
        }
        let mut v = self.clone();
        if need_rec {
            v.recovery = Some(RecoveryView::default());
        }
        if need_note {
            v.notes.insert(0, format!("Why putting the world back failed: {}", self.fail_reason.as_deref().unwrap_or("")));
        }
        Cow::Owned(v)
    }

    /// The host's availability of `e`: `None` = available, `Some(reason)` = locked. Core's table when not overridden.
    pub fn env_lock(&self, e: Environment) -> Option<String> {
        match self.env_availability.iter().find(|(x, _)| *x == e) {
            Some((_, r)) => r.clone().map(|r| if r.is_empty() { "Not available".to_string() } else { r }),
            None => match e.availability() {
                cac_core::Availability::Available => None,
                cac_core::Availability::Locked(r) => Some(r.to_string()),
            },
        }
    }
}
