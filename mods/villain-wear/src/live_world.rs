//! The DLL-side `World` / `PresentationAdapter` for the Wardrobe Studio, READ-ONLY.
//!
//! This file is deliberately free of game access: it is generic over a `Reader` (the DLL supplies `mem::bytes`, the
//! host tests supply a fake) and uses nothing from the DLL crate, so `wears-pure` compiles and tests it on the host.
//! It contains no `unsafe`, no memory write, no hook, no game call and no file write other than the restoration
//! record, which is created lazily and only when a studio session saves one (see `LazyFileStore`).
//!
//! `LIVE_WRITES_ENABLED` is `false` and stays false until a separate authorization: while it is false EVERY
//! `World::write` answers `WorldError::Unsupported` and every facet reports `Support::Unsupported`. Even when
//! flipped, no write route exists in this file (a LiveGame write layer would have to be added and audited).
//!
//! Evidence levels used in the comments below:
//!   OBSERVED   seen in our own Experiment 1 run (DESIGN.md "Experiment 1 result", findings/exp1-probe.log)
//!   SOURCE     confirmed in code we ship or audited (wears.rs, findings AB2/AD), not observed live for this use
//!   THIRD      third-party source claim only (findings AC2 Modmee), never read by us in the game
//! Nothing here assumes more than that. Anything without evidence is `None` / `Unsupported` / `NotReady`.
//!
//! The adapter NEVER sends `Input::Open`: no studio session can start from this file. The interrupts it routes to
//! the machine are the existing `Interrupt` variants: `LoadingScreen` (through `GateFeed`), `ModelChanged` (the
//! subject read changed), `Fault` (a caught panic) and `GameExit` (shutdown). `SaveStarting` is NOT connected: no
//! save signal exists (DESIGN.md "Experiment 1 result", autosave). It is listed in `SAVE_SIGNAL_CONNECTED`.
//!
//! Names assumed from `cac_core` (merge notes): `StudioWorld::{new, input, tick, phase}`, `StudioConfig {
//! weather_clear_id, studio_pose, camera, availability }`, `WorldInput::{Interrupt, Tick}`, `WorldInterrupt::{
//! ModelChanged, Fault, GameExit}`, `RecordStore::{save, load, clear}`, `FileRecordStore::new(path, boot_id)`,
//! `GateFeed::{new, pump, gate, loading, entry_check}`, `presentation::{PresentationAdapter, Support}`.

use std::path::PathBuf;

use cac_core::presentation::{PresentationAdapter, Support};
use cac_core::{
    decode_position, Availability, Environment, Facet, FacetValue, FileRecordStore, GateFeed, GateInfo, MachineRecord, RawSignals, RecordStore, StudioConfig, StudioEvent,
    StudioWorld, World, WorldError, WorldInput, WorldInterrupt, WorldProtagonist, WorldSubject,
};

/// The master switch for every write to the game's world. FALSE. Flipping it is a separate, authorized change.
pub const LIVE_WRITES_ENABLED: bool = false;
/// `Interrupt::SaveStarting` has no signal to hang on (the game autosaves unannounced), so it is not connected.
pub const SAVE_SIGNAL_CONNECTED: bool = false;
/// What every facet reports while writes are off.
pub const WRITES_OFF: &str = "Live world writes are disabled in this build";

// ---- RVAs (offsets from the image base). All are the ones probe.rs / gate_feed.rs already read. ----
/// Pointer to the player ped, 0 until a load. OBSERVED (Exp. 1).
pub const PLAYER_PED_PTR: usize = 0x0ab5_6e38;
/// Pointer to the vehicle, nonzero exactly while seated. OBSERVED (Exp. 1).
pub const VEHICLE_PTR: usize = 0x0ab7_60c8;
/// Pause byte: 0 running, 1 menu or phone, 2 load or menu transition. OBSERVED (Exp. 1).
pub const GAME_PAUSED_BYTE: usize = 0x0744_6278;
/// Packed position at ped+0x70 (f32 lx, f32 ly, f32 z, i16 sector x, i16 sector y). OBSERVED (Exp. 1: continuous coordinates).
pub const PED_POS_PACKED: usize = 0x70;
/// ped+0x20 = model record pointer. SOURCE (wears.rs and findings AD compare it to the lead's record; the run logged it as
/// a pointer that changes when the placeholder ped is replaced).
pub const PED_MODEL_RECORD: usize = 0x20;
/// [record+0x60] = the 64-bit model key. THIRD (Modmee, findings AC2: "a live ped's model = qword at [ped+0x20]+0x60").
/// Never read by us in the game; the read is plain and fails closed (unreadable or 0 is `NotReady`).
pub const RECORD_MODEL_KEY: usize = 0x60;
/// Clock pause byte, bit 0 = clock frozen. SOURCE (Menyoo `direct_set_clock_paused`, findings AB2); the byte itself read 0 in Exp. 1.
pub const CLOCK_PAUSE_BYTE: usize = 0x0800_4560;
/// Hour, minute, second as i32 at 0xab5cdc0 + 0x10 / 0x14 / 0x18. OBSERVED (running, overwritten by a load); meaning SOURCE (AB2).
pub const CLOCK_HMS: usize = 0x0ab5_cdd0;

/// Plain reads of the game's memory. An unreadable address is `false`, never a fault.
pub trait Reader {
    fn bytes(&self, address: usize, out: &mut [u8]) -> bool;
}

fn rd_u8<R: Reader>(r: &R, a: usize) -> Option<u8> {
    let mut b = [0u8; 1];
    r.bytes(a, &mut b).then(|| b[0])
}

fn rd_u32<R: Reader>(r: &R, a: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    r.bytes(a, &mut b).then(|| u32::from_le_bytes(b))
}

fn rd_u64<R: Reader>(r: &R, a: usize) -> Option<u64> {
    let mut b = [0u8; 8];
    r.bytes(a, &mut b).then(|| u64::from_le_bytes(b))
}

/// Which protagonist a model key stands for. The only reads of "who is played" that have evidence are the two leads'
/// own keys (models.rs); any other model (an appearance replacement, an entity swap) gives `Unknown`: the protagonist
/// is NOT guessed. `Unknown` never blocks the subject read.
pub fn protagonist_of(model: u64) -> WorldProtagonist {
    WorldProtagonist::from_model_key(model)
}

/// The read-only world. `gate` is set from `GateFeed::gate()` by the pump; `gate_info()` hands it out unchanged.
pub struct LiveWorld<R: Reader> {
    r: R,
    base: usize,
    gate: GateInfo,
}

impl<R: Reader> LiveWorld<R> {
    pub fn new(r: R, base: usize) -> LiveWorld<R> {
        LiveWorld { r, base, gate: GateInfo::default() }
    }

    pub fn set_gate(&mut self, g: &GateInfo) {
        self.gate = g.clone();
    }

    /// The player ped pointer; below 0x10000 counts as "no ped" (as probe.rs does). `None`: unreadable.
    fn ped(&self) -> Option<u64> {
        rd_u64(&self.r, self.base + PLAYER_PED_PTR).map(|p| if p < 0x1_0000 { 0 } else { p })
    }

    /// One read-only sample of the Experiment 1 signals.
    pub fn read_raw(&self) -> RawSignals {
        let ped = self.ped();
        let position = match ped {
            Some(p) if p != 0 => {
                let mut b = [0u8; 16];
                if self.r.bytes(p as usize + PED_POS_PACKED, &mut b) { decode_position(&b) } else { None }
            }
            _ => None,
        };
        RawSignals {
            pause_byte: rd_u8(&self.r, self.base + GAME_PAUSED_BYTE),
            vehicle_ptr: rd_u64(&self.r, self.base + VEHICLE_PTR),
            ped_ptr: ped,
            position,
        }
    }

    /// The model the player ped is, as a key: [[ped+0x20]+0x60] (THIRD evidence). Arbitrary models are returned as read.
    pub fn model_key(&self) -> Result<u64, WorldError> {
        let ped = self.ped().ok_or(WorldError::NotReady)?;
        if ped == 0 {
            return Err(WorldError::NotReady);
        }
        let rec = rd_u64(&self.r, ped as usize + PED_MODEL_RECORD).ok_or(WorldError::NotReady)?;
        if rec < 0x1_0000 {
            return Err(WorldError::NotReady);
        }
        match rd_u64(&self.r, rec as usize + RECORD_MODEL_KEY) {
            Some(k) if k != 0 => Ok(k),
            _ => Err(WorldError::NotReady),
        }
    }
}

impl<R: Reader> World for LiveWorld<R> {
    /// `Ok` whenever the key chain reads (any key): protagonist = the lead whose own key it is, else `Unknown`; the
    /// model key is the raw value read (so a model change is always detected, whatever the model). `NotReady` only
    /// when the chain is unreadable or the key is 0. Never `Unsupported`: an unsupported MODEL is a compatibility
    /// verdict (`cac_core::verdict_for`), not a failure to read who is staged.
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        let model = self.model_key()?;
        Ok(WorldSubject { protagonist: protagonist_of(model), model_key: model })
    }

    fn read(&mut self, facet: Facet) -> Result<FacetValue, WorldError> {
        match facet {
            Facet::Clock => {
                let flags = rd_u8(&self.r, self.base + CLOCK_PAUSE_BYTE).ok_or(WorldError::NotReady)?;
                let h = rd_u32(&self.r, self.base + CLOCK_HMS).ok_or(WorldError::NotReady)?;
                let m = rd_u32(&self.r, self.base + CLOCK_HMS + 4).ok_or(WorldError::NotReady)?;
                let s = rd_u32(&self.r, self.base + CLOCK_HMS + 8).ok_or(WorldError::NotReady)?;
                if h >= 24 || m >= 60 || s >= 60 {
                    return Err(WorldError::NotReady); // not a time of day (mid-load): never guessed
                }
                Ok(FacetValue::Clock { frozen: flags & 1 != 0, hour: h as u8, minute: m as u8, second: s as u8 })
            }
            // Position is OBSERVED but the heading encoding is UNPROVEN (ped+0x50 is about -1..1, not degrees): no `Pose`.
            Facet::Pose => Err(WorldError::Unsupported),
            // No evidenced read: the weather id of the CURRENT weather, the entity-freeze state, the input block, the camera.
            Facet::Weather | Facet::Entities | Facet::Input | Facet::Camera => Err(WorldError::Unsupported),
        }
    }

    fn write(&mut self, _value: FacetValue) -> Result<(), WorldError> {
        if !LIVE_WRITES_ENABLED {
            return Err(WorldError::Unsupported);
        }
        // No write route exists in this file. Adding one is a separately authorized change.
        Err(WorldError::Unsupported)
    }

    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(self.gate.clone())
    }
}

impl<R: Reader> PresentationAdapter for LiveWorld<R> {
    fn support(&mut self, _facet: Facet) -> Support {
        Support::Unsupported(WRITES_OFF.into())
    }
    fn clear_weather_id(&mut self) -> Option<u32> {
        None
    }
}

/// Every environment except Current Location is locked in this stage.
pub fn only_current_location(e: Environment) -> Availability {
    if e == Environment::CurrentLocation { e.availability() } else { Availability::Locked("Not enabled in this stage") }
}

pub fn studio_config() -> StudioConfig {
    StudioConfig { weather_clear_id: None, studio_pose: None, camera: None, availability: only_current_location }
}

/// The restoration record: a `FileRecordStore` made on first use. `clear` before any save touches nothing (no file is
/// created or removed); `save` is the only call that creates the file, and a session that saves cannot be opened by
/// this adapter. `load` builds the store and reads (never writes).
pub struct LazyFileStore {
    path: Option<PathBuf>,
    boot_id: u64,
    inner: Option<FileRecordStore>,
}

impl LazyFileStore {
    pub fn new(path: Option<PathBuf>, boot_id: u64) -> LazyFileStore {
        LazyFileStore { path, boot_id, inner: None }
    }

    /// Whether the file-backed store has been built (it is not until a save or load).
    pub fn constructed(&self) -> bool {
        self.inner.is_some()
    }

    fn store(&mut self) -> Result<&mut FileRecordStore, String> {
        if self.inner.is_none() {
            let p = self.path.clone().ok_or_else(|| "no place for the restore record is known".to_string())?;
            self.inner = Some(FileRecordStore::new(p, self.boot_id));
        }
        Ok(self.inner.as_mut().expect("just built"))
    }
}

impl RecordStore for LazyFileStore {
    fn save(&mut self, rec: &MachineRecord) -> Result<(), String> {
        self.store()?.save(rec)
    }
    fn load(&mut self) -> Result<Option<MachineRecord>, String> {
        self.store()?.load()
    }
    // Must forward: the trait default falls back to `load`, which hides a record written by this same run.
    fn has_record(&mut self) -> Result<bool, String> {
        self.store()?.has_record()
    }
    fn clear(&mut self) -> Result<(), String> {
        match self.inner.as_mut() {
            Some(s) => s.clear(),
            None => Ok(()),
        }
    }
}

/// Outside events the adapter routes to the machine's restore path (`Loading` goes through `GateFeed`, not here).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The subject read changed (model or protagonist).
    ModelChanged,
    /// A fault (a caught panic) in the adapter's own thread.
    Fault,
    /// The DLL is shutting down (process detach).
    Shutdown,
}

pub fn interrupt_for(t: Trigger) -> WorldInterrupt {
    match t {
        Trigger::ModelChanged => WorldInterrupt::ModelChanged,
        Trigger::Fault => WorldInterrupt::Fault,
        Trigger::Shutdown => WorldInterrupt::GameExit,
    }
}

/// Hands a trigger to the machine as an interrupt. No other input is ever built by this file.
pub fn route(t: Trigger, sw: &mut StudioWorld, world: &mut dyn World, store: &mut dyn RecordStore, now_ms: u64) -> Vec<StudioEvent> {
    sw.input(WorldInput::Interrupt(interrupt_for(t)), world, store, now_ms)
}

/// What a step noticed, for the caller's log.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Loading(bool),
    Gate(GateInfo),
    /// The model key read changed from the first to the second.
    Model(u64, u64),
    Event(StudioEvent),
}

/// The read-only pump: samples the signals, feeds `GateFeed` (loading interrupt and resume), watches the subject, ticks
/// the machine. It never opens a studio session.
pub struct StudioAdapter<R: Reader> {
    pub world: LiveWorld<R>,
    pub sw: StudioWorld,
    pub store: LazyFileStore,
    feed: GateFeed,
    last_model: Option<u64>,
    last_loading: bool,
    last_gate: GateInfo,
}

impl<R: Reader> StudioAdapter<R> {
    pub fn new(world: LiveWorld<R>, store: LazyFileStore) -> StudioAdapter<R> {
        StudioAdapter {
            world,
            sw: StudioWorld::new(studio_config()),
            store,
            feed: GateFeed::new(),
            last_model: None,
            last_loading: false,
            last_gate: GateInfo::default(),
        }
    }

    pub fn feed(&self) -> &GateFeed {
        &self.feed
    }

    /// One sample. `now_ms` should be a wall clock (the machine stamps records with it).
    pub fn step(&mut self, now_ms: u64) -> Vec<Notice> {
        let mut out = Vec::new();
        let raw = self.world.read_raw();
        let mut events = self.feed.pump(raw, now_ms, &mut self.sw, &mut self.world, &mut self.store);
        self.world.set_gate(self.feed.gate());
        // Model change is judged from the raw model key as read (any model).
        if let Ok(key) = self.world.model_key() {
            if let Some(prev) = self.last_model {
                if prev != key {
                    out.push(Notice::Model(prev, key));
                    events.extend(route(Trigger::ModelChanged, &mut self.sw, &mut self.world, &mut self.store, now_ms));
                }
            }
            self.last_model = Some(key);
        }
        events.extend(self.sw.tick(&mut self.world, &mut self.store, now_ms));
        if self.feed.loading() != self.last_loading {
            self.last_loading = self.feed.loading();
            out.push(Notice::Loading(self.last_loading));
        }
        if *self.feed.gate() != self.last_gate {
            self.last_gate = self.feed.gate().clone();
            out.push(Notice::Gate(self.last_gate.clone()));
        }
        out.extend(events.into_iter().map(Notice::Event));
        out
    }

    /// A fault was caught: the machine's own best-effort restore, then it is off.
    pub fn fault(&mut self, now_ms: u64) -> Vec<StudioEvent> {
        route(Trigger::Fault, &mut self.sw, &mut self.world, &mut self.store, now_ms)
    }

    /// Shutdown: the machine restores through its normal leave path.
    pub fn shutdown(&mut self, now_ms: u64) -> Vec<StudioEvent> {
        route(Trigger::Shutdown, &mut self.sw, &mut self.world, &mut self.store, now_ms)
    }
}
