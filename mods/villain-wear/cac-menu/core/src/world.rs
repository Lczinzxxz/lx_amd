//! The data model of the Wardrobe Studio's world handling: what can be read from and written to the game's world,
//! as independent FACETS, plus the presets. No game access: `World` is a trait (the DLL implements it with the
//! game's own routines, tests with a mock). The state machine (`world_machine`), the durable restore record
//! (`worldrec`) and the camera maths (`camera`) are built on these types.
//!
//! Three world states are kept apart, like committed / displayed / actual appearance: ORIGINAL (captured before our
//! first write), STUDIO (what we want while the studio is active) and ACTUAL (what the game reports now).
//! World restoration is independent of character (appearance) restoration: neither may block the other.

use crate::models::Protagonist;
use crate::world_machine::GateRefusal;

/// A place and heading. Positions are the game's world units; no coordinate here is a made-up value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub heading: f32,
}

/// What the world can be asked about or told, one independent piece at a time. A facet that cannot be read or
/// written in this build answers `Unsupported`; the rest still work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Facet {
    /// The player's position and heading (restored FIRST).
    Pose,
    Clock,
    Weather,
    /// Nearby entities frozen and new population stopped.
    Entities,
    /// The player's own input blocked (movement, combat, weapons).
    Input,
    Camera,
}

impl Facet {
    pub const ALL: [Facet; 6] = [Facet::Pose, Facet::Clock, Facet::Weather, Facet::Entities, Facet::Input, Facet::Camera];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraMode {
    /// The game's own gameplay camera (nothing is written).
    Gameplay,
    /// Our camera: where it is and what it looks at, and its vertical field of view in degrees.
    Studio { pos: [f32; 3], target: [f32; 3], fov_deg: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FacetValue {
    Pose(Pose),
    /// The world clock: frozen or running, and the time of day.
    Clock { frozen: bool, hour: u8, minute: u8, second: u8 },
    /// Weather: the id is an index into the game's loaded weather list (resolved at run time, never a constant),
    /// `locked` stops the game from changing it.
    Weather { id: u32, locked: bool },
    Entities { frozen: bool, population_stopped: bool },
    Input { blocked: bool },
    Camera(CameraMode),
}

impl FacetValue {
    pub fn facet(&self) -> Facet {
        match self {
            FacetValue::Pose(_) => Facet::Pose,
            FacetValue::Clock { .. } => Facet::Clock,
            FacetValue::Weather { .. } => Facet::Weather,
            FacetValue::Entities { .. } => Facet::Entities,
            FacetValue::Input { .. } => Facet::Input,
            FacetValue::Camera(_) => Facet::Camera,
        }
    }
}

/// Who is being staged: WHO the player is (`protagonist`, evidenced read only, else `Unknown`) and WHAT the ped
/// currently is (`model_key`, the raw key read from the ped record, any value). Any change of either invalidates
/// what the studio assumed (see `world_machine`): `SubjectChanged`, then a safe restore. The machine only COMPARES
/// subjects; it never requires the Lucia or Jason keys, so an arbitrary model with `Unknown` protagonist can be
/// staged. Compatibility (can an appearance be applied) is NOT decided here: see `models::verdict_for`, which
/// disables Apply unless the verdict allows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Subject {
    pub protagonist: Protagonist,
    pub model_key: u64,
}

impl Subject {
    /// A subject from a key alone: the protagonist is the lead whose own key it is, else `Unknown`.
    pub fn from_model_key(model_key: u64) -> Subject {
        Subject { protagonist: Protagonist::from_model_key(model_key), model_key }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldError {
    /// The game cannot answer now (no player, a loading screen).
    NotReady,
    /// This build cannot do it (routine not found or not proven).
    Unsupported,
    Refused(&'static str),
    /// A fault was caught while calling the game: the studio switches itself off.
    Fault(&'static str),
}

/// What the game says about its own state, for the entry gate. `None` = no way to know (never guessed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GateInfo {
    pub player_present: Option<bool>,
    pub paused: Option<bool>,
    pub in_vehicle: Option<bool>,
    pub wanted_stars: Option<u32>,
    /// 0.0 to 1.0.
    pub health_fraction: Option<f32>,
    pub loading: Option<bool>,
    pub cutscene: Option<bool>,
    pub mission: Option<bool>,
    pub interior_transition: Option<bool>,
    pub phone_open: Option<bool>,
    pub swimming: Option<bool>,
    pub ragdoll: Option<bool>,
}

/// Headline shown whenever entry is refused because a required gate is unknown.
pub const UNVERIFIED_HEADLINE: &str = "Unable to enter Wardrobe Studio: game state could not be verified.";

/// Token a caller must pass, verbatim, to build a `DevOverride`. Typing it is the explicit act; it is never a default.
pub const DEV_OVERRIDE_ACK: &str = "UNKNOWN-GATES-ARE-NOT-VERIFIED";

/// How the entry gate treats a gate whose signal is unknown (`None`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateClass {
    /// Signal exists and is evidenced. Unknown refuses entry; no override can waive it.
    Required,
    /// Required by policy but no signal exists yet. Unknown refuses entry; only a `DevOverride` (Current Location
    /// development) may downgrade it to a logged warning.
    DeferredRequired,
    /// Not a separate signal: covered by another gate's evidence. Unknown never refuses on its own; a known-true value
    /// still refuses.
    Derived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateSpec {
    /// Same names as `world_machine::unknown_gates`.
    pub name: &'static str,
    pub class: GateClass,
    /// Why it has this class (evidence or the lack of it).
    pub why: &'static str,
}

/// The explicit table of every gate, in refusal-priority order (known-unsafe reasons are reported in this order). Host-tested; docs: GATE-POLICY.md.
pub const GATE_TABLE: [GateSpec; 12] = [
    GateSpec { name: "player", class: GateClass::Required, why: "ped pointer read (ptr 0 = absent)" },
    GateSpec { name: "loading", class: GateClass::Required, why: "derived from ped and pause reads plus the load debounce" },
    GateSpec { name: "pause", class: GateClass::Required, why: "pause byte read (0 running, 1 menu or phone, 2 load)" },
    GateSpec { name: "cutscene", class: GateClass::DeferredRequired, why: "no signal located yet" },
    GateSpec { name: "mission", class: GateClass::DeferredRequired, why: "no signal located yet" },
    GateSpec { name: "interior transition", class: GateClass::DeferredRequired, why: "no signal located yet" },
    GateSpec { name: "vehicle", class: GateClass::Required, why: "vehicle pointer read (0 = on foot)" },
    GateSpec { name: "wanted level", class: GateClass::DeferredRequired, why: "no signal located yet" },
    GateSpec { name: "health", class: GateClass::DeferredRequired, why: "no signal located yet" },
    GateSpec { name: "phone", class: GateClass::DeferredRequired, why: "no own signal; pause byte 1 = pause menu or phone was seen once (Experiment 1), which is not proof the phone cannot be open with pause byte 0" },
    GateSpec { name: "swimming", class: GateClass::DeferredRequired, why: "no signal located yet" },
    GateSpec { name: "ragdoll", class: GateClass::DeferredRequired, why: "no signal located yet" },
];

pub fn gate_spec(name: &str) -> Option<&'static GateSpec> {
    GATE_TABLE.iter().find(|s| s.name == name)
}

/// Explicit, default-off development override: waives UNKNOWN (never known-unsafe) deferred gates, and only for
/// `Environment::CurrentLocation`. It cannot be built without `DEV_OVERRIDE_ACK`, only names `DeferredRequired` gates,
/// and every use is reported in `GateReport::waived` (the machine copies that into its notes; the host logs
/// `log_line`). Required gates are never waivable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevOverride {
    gates: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverrideError {
    BadAck,
    /// Not a gate name, or not `DeferredRequired`.
    NotWaivable(String),
    Empty,
}

impl DevOverride {
    pub fn acknowledge(ack: &str, gates: &[&str]) -> Result<DevOverride, OverrideError> {
        if ack != DEV_OVERRIDE_ACK {
            return Err(OverrideError::BadAck);
        }
        if gates.is_empty() {
            return Err(OverrideError::Empty);
        }
        let mut v = Vec::new();
        for g in gates {
            match gate_spec(g) {
                Some(s) if s.class == GateClass::DeferredRequired => {
                    if !v.contains(&s.name) {
                        v.push(s.name)
                    }
                }
                _ => return Err(OverrideError::NotWaivable(g.to_string())),
            }
        }
        Ok(DevOverride { gates: v })
    }
    pub fn gates(&self) -> &[&'static str] {
        &self.gates
    }
    pub fn log_line(&self) -> String {
        format!("DEV OVERRIDE ACTIVE (Current Location only): unknown gates not verified: {}", self.gates.join(", "))
    }
}

/// What a passed entry check still owes the player: gates that were unknown but waived or covered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GateReport {
    /// Unknown deferred gates waived by a `DevOverride` (never "safe", only waived).
    pub waived: Vec<&'static str>,
    /// Unknown `Derived` gates, covered by another gate's evidence.
    pub covered: Vec<&'static str>,
}

pub(crate) fn gate_state(g: &GateInfo, name: &str) -> Option<bool> {
    // Some(true) = known unsafe, Some(false) = known safe, None = unknown
    use crate::world_machine::MIN_HEALTH_FRACTION;
    match name {
        "player" => g.player_present.map(|v| !v),
        "pause" => g.paused,
        "vehicle" => g.in_vehicle,
        "wanted level" => g.wanted_stars.map(|s| s > 0),
        // a non-finite reading is no reading: unknown, never "healthy enough"
        "health" => g.health_fraction.filter(|h| h.is_finite()).map(|h| h < MIN_HEALTH_FRACTION),
        "loading" => g.loading,
        "cutscene" => g.cutscene,
        "mission" => g.mission,
        "interior transition" => g.interior_transition,
        "phone" => g.phone_open,
        "swimming" => g.swimming,
        "ragdoll" => g.ragdoll,
        _ => None,
    }
}

/// Plain-language reason for a KNOWN-unsafe gate.
fn unsafe_reason(name: &str) -> &'static str {
    match name {
        "player" => "The player character is not available",
        "loading" => "The game is loading",
        "pause" => "The game is paused",
        "cutscene" => "A cutscene is playing",
        "mission" => "A mission is running",
        "interior transition" => "The game is changing interiors",
        "vehicle" => "Get out of the vehicle first",
        "wanted level" => "The police are after you: lose the wanted level first",
        "health" => "Health is too low",
        "phone" => "Close the phone first",
        "swimming" => "Get out of the water first",
        _ => "The character is falling or ragdolling",
    }
}

/// The fail-closed entry decision. Order: any KNOWN-unsafe gate refuses (specific reason); else any unknown gate that is
/// `Required`, or `DeferredRequired` and not waived, refuses with `UNVERIFIED_HEADLINE` naming the gates (gate =
/// "unverified"); else Ok with the report of what was waived or covered. A `DevOverride` is honoured only for
/// `Environment::CurrentLocation`; for any other environment it is ignored and the refusal says so.
pub fn check_gate_policy(g: &GateInfo, env: Environment, ov: Option<&DevOverride>) -> Result<GateReport, GateRefusal> {
    let effective = if env == Environment::CurrentLocation { ov } else { None };
    for s in GATE_TABLE.iter() {
        if gate_state(g, s.name) == Some(true) {
            return Err(GateRefusal { gate: s.name, reason: unsafe_reason(s.name).to_string(), blocking: Vec::new() });
        }
    }
    let mut report = GateReport::default();
    let mut blocking: Vec<&'static str> = Vec::new();
    for s in GATE_TABLE.iter() {
        if gate_state(g, s.name).is_some() {
            continue;
        }
        match s.class {
            GateClass::Required => blocking.push(s.name),
            GateClass::DeferredRequired => {
                if effective.map_or(false, |o| o.gates.contains(&s.name)) {
                    report.waived.push(s.name)
                } else {
                    blocking.push(s.name)
                }
            }
            GateClass::Derived => report.covered.push(s.name),
        }
    }
    if blocking.is_empty() {
        return Ok(report);
    }
    let mut reason = format!("{} Could not verify: {}.", UNVERIFIED_HEADLINE, blocking.join(", "));
    if ov.is_some() && effective.is_none() {
        reason.push_str(" The development override only applies to Current Location.");
    }
    Err(GateRefusal { gate: "unverified", reason, blocking })
}

/// The game's world, as the studio needs it. Every method is called on the game thread; none may block.
pub trait World {
    fn subject(&mut self) -> Result<Subject, WorldError>;
    fn read(&mut self, facet: Facet) -> Result<FacetValue, WorldError>;
    fn write(&mut self, value: FacetValue) -> Result<(), WorldError>;
    fn gate_info(&mut self) -> Result<GateInfo, WorldError>;
}

/// The presentation environments. Order is the intended priority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Environment {
    /// The intended default: a controlled interior (mirrors, neutral walls, warm light). No suitable interior has
    /// been found yet.
    DressingRoom,
    /// The scenic daylight beach. Not found in local data; location and streaming unverified.
    DogIsland,
    /// A neutral stage with controlled lighting.
    CharacterStudio,
    /// Fallback only: an intentional studio scene, never an empty-sky workaround.
    FloatingPlatform,
    /// Development only: stage where the player stands. Not the finished experience.
    CurrentLocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// Cannot be used; the reason is shown to the player in plain words.
    Locked(&'static str),
}

impl Environment {
    pub const ALL: [Environment; 5] = [Environment::DressingRoom, Environment::DogIsland, Environment::CharacterStudio, Environment::FloatingPlatform, Environment::CurrentLocation];

    pub fn name(self) -> &'static str {
        match self {
            Environment::DressingRoom => "Dressing Room",
            Environment::DogIsland => "Dog Island, Daylight",
            Environment::CharacterStudio => "Character Studio",
            Environment::FloatingPlatform => "Presentation Platform",
            Environment::CurrentLocation => "Current Location (development)",
        }
    }

    /// What the evidence supports today. Nothing is claimed to work that has not been shown to work in the game.
    pub fn availability(self) -> Availability {
        match self {
            Environment::DressingRoom => Availability::Locked("No suitable interior has been found in this build yet"),
            Environment::DogIsland => Availability::Locked("Its location and loading have not been verified in this build"),
            Environment::CharacterStudio => Availability::Locked("Its stage has not been built yet"),
            Environment::FloatingPlatform => Availability::Locked("No platform model has been found yet"),
            Environment::CurrentLocation => Availability::Available,
        }
    }

    /// Whether the studio moves the player (everything except the in-place development option).
    pub fn moves_player(self) -> bool {
        self != Environment::CurrentLocation
    }
}

/// The time of day the presets use unless the player changes it: noon.
pub const NOON: (u8, u8, u8) = (12, 0, 0);
