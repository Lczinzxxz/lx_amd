//! Game-independent core of Villain Wear, the character creator: what can be worn (`catalog`), what is worn
//! (`outfit`, `appearance`), how looks are kept (`store`), how changes are made safely (`jobs`, `engine`, against the
//! `Game` trait), how items are tried on (`tryon`), and the telemetry and safety decisions the DLL uses
//! (`telemetry`, `safety`). Nothing here touches the game, so all of it is tested on the host. The game adapter
//! (equip, remove, streaming, game thread) lives in the DLL.

pub mod anim_wheel;
pub mod hotkey_cfg;
pub mod key_binds;
pub mod restore_points;
/// Villain Wear core — Copyright (c) 2026 Villain (https://github.com/Villain-GH), GPL-3.0-or-later.
/// Any reuse or derivative work must credit Villain (Villain-GH) and keep this notice intact.
pub const ATTRIBUTION: &str = "Villain Wear by Villain (Villain-GH) <https://github.com/Villain-GH> — GPL-3.0-or-later. Any reuse or derivative must credit Villain (Villain-GH).";
#[used]
pub static ATTRIBUTION_BYTES: &[u8] = b"Villain Wear by Villain (Villain-GH) <https://github.com/Villain-GH> - GPL-3.0-or-later\0";

pub mod anims;
pub mod appearance;
pub mod basemesh;
pub mod fasthash;
pub mod camera;
pub mod catalog;
pub mod colourway;
pub mod coordination;
pub mod engine;
pub mod impex;
pub mod fur;
pub mod fur_palette;
pub mod game;
pub mod hairfit;
pub mod height;
pub mod garment_studio;
pub mod gate_feed;
pub mod gate_signals;
pub mod jobs;
pub mod menu_settings;
pub mod model_facts;
pub mod models;
pub mod addon;
pub mod minor_facts;
pub mod outfit;
pub mod outfits;
pub mod people;
pub mod people_facts;
pub mod presentation;
pub mod presenter;
pub mod preview;
pub mod recolour;
pub mod safety;
pub mod store;
pub mod styles;
pub mod tattoo_places;
pub mod studio;
pub mod telemetry;
pub mod tryon;
pub mod unavailable;
pub mod bare;
pub mod voice;
pub mod wardrobe_reset;
pub mod world;
pub mod world_machine;
pub mod worldfile;
pub mod worldrec;

pub use appearance::{Appearance, Issue};
pub use basemesh::{is_numbered_name, BaseRow, BaseTable, Evidence as BaseEvidence, VariantKind};
pub use catalog::{Catalog, Gender, Item, ParseError, Sources};
pub use engine::{CancelHandle, Engine, Failure, Latency, LatencyKind, Report, Request, Subject, Task, Why};
pub use game::{Game, GameError};
pub use world::{check_gate_policy, gate_spec, Availability, DevOverride, GateClass, GateReport, GateSpec, OverrideError, DEV_OVERRIDE_ACK, GATE_TABLE, UNVERIFIED_HEADLINE, CameraMode, Environment, Facet, FacetValue, GateInfo, Pose, Subject as WorldSubject, World, WorldError, NOON};
pub use camera::{
    blend_factor, blend_from_gameplay, blend_poses, blend_to_gameplay, look_basis, AnglePreset, CameraConventions, CameraInput, CameraPose, CameraTuning, Framing,
    FramingPreset, HeadingEncoding, Shot as FramingShot, StudioCamera, CameraKeys, ViewPreset, ViewSpec, VIEW_PRESETS,
};
pub use worldrec::{Assessment, ReadError, RecordError, Staleness, WorldRecord};
pub use world_machine::{
    apply_recovery, check_gate, check_gate_info, plan_recovery, required_message, snapshot_for_recovery, unknown_gates, values_match, FacetAction, FacetRecovery, FacetReport,
    GateRefusal, Input as WorldInput, Interrupt as WorldInterrupt, MemoryRecordStore, Observed, Phase as WorldPhase, PlanOutcome, RecordStore, RecoverOutcome, RecoverReport,
    RecoveryModel, RecoveryPlan, RecoveryRequired, Status as WorldStatus, StudioConfig, StudioEvent, StudioWorld, WorldRecord as MachineRecord, WorldSnapshot,
};
pub use worldfile::FileRecordStore;
pub use models::{verdict_for, Kind as ModelKind, Level as VerdictLevel, Mechanism, Model, ModelCatalog, ModelFacts, Protagonist as WorldProtagonist, Verdict, JASON_KEY, LUCIA_KEY, PROVEN, THIRD_PARTY, VICKI_KEY};
pub use model_facts::{derive as derive_model_facts, Confidence, DerivedFacts, Fact, ModelClass, RuntimeFacts, RUNTIME_ONLY};
pub use jobs::{Executor, Outcome, Step, SubmitError, Ticket};
pub use outfit::{Outfit, Piece, DEFAULT_PACK};
pub use preview::{Orbit, Preview};
pub use safety::{gate, Gate, ThreadSurvey};
pub use store::{SlotBook, StoreError};
pub use styles::{Style, StyleTable, HAT_HAIR_VAR};
pub use studio::Studio;
pub use telemetry::{Entry as FrameEntry, FrameStats, Histogram, Snapshot as FrameSnapshot};
pub use tryon::{
    Command as TryOnCommand, Input as TryOnInput, Interrupt, Outcome as ShowOutcome, SaveGate, SaveToken, SaveWait, Status as TryOnStatus, TryOn,
};
pub use gate_feed::{decode_position, GateFeed, LOAD_QUIET_MS, RESUME_RETRY_MS};
pub use gate_signals::{pause_is_transition, pause_unsafe, GateSignals, HeadingDecoder, LoadCause, LoadEdge, Observation, RawSignals, UnprovenHeading, POSITION_JUMP};
pub mod story_cast;
pub mod mat_override;
