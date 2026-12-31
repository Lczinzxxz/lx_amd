//! Gate feed: READ-ONLY sampler that turns the Experiment 1 signals into `StudioWorld` inputs (loading interrupt,
//! resume, clock re-assertion) through `cac_core::GateFeed`. All decisions are in the core crate (host-tested); this
//! file only reads plain game memory with `mem::*` (an unreadable address is a failed read, never a fault) about ten
//! times a second. It installs no hook, writes no game memory, calls no game function and touches no input. It is
//! started only by `gate_feed = on` in villain-wear-render.txt (default off).
//!
//! The `World` handed to the machine is `SignalWorld`: it answers `Unsupported` to every read and write and has no
//! subject, so no studio session can open yet (the real adapter does not exist); the gate it reports is the feed's.
//! Until one exists this only proves the signal path (edges, debounce, interrupt/resume decisions) in the log.
//! RVAs are the ones `probe.rs` reads (findings AB2, AB3); nothing is assumed beyond them.

use std::sync::atomic::AtomicBool;

/// Set by DllMain on process detach (or PengVIn shutdown). Polled across live modules to stop cleanly.
pub static SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "testkit")]
mod imp {
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use cac_core::{decode_position, Facet, FacetValue, GateFeed, GateInfo, MemoryRecordStore, RawSignals, RecordStore, StudioConfig, StudioWorld, World, WorldError, WorldSubject};

use crate::live_world::{LazyFileStore, LiveWorld, Notice, Reader, StudioAdapter};
use crate::mem;
use crate::wears_logic::{LogBudget, LogStep};
use super::SHUTDOWN;

const PLAYER_PED_PTR: usize = 0x0ab5_6e38;
const VEHICLE_PTR: usize = 0x0ab7_60c8;
const GAME_PAUSED_BYTE: usize = 0x0744_6278;
/// Offset of the packed position (f32 lx, f32 ly, f32 z, i16 sector x, i16 sector y) from the ped pointer.
const PED_POS_PACKED: usize = 0x70;

/// Log lines allowed per run. The cap stops LOGGING only (`wears_logic::LogBudget`): the pump, the interrupt/resume
/// routing and the restore routing (shutdown, fault) keep running after it, so a long session can never strand a restore.
const MAX_LINES: usize = 5_000;

/// Logs `msg()` while the budget lasts, one "logging stopped" notice when it runs out, nothing after. Never returns
/// control flow to the caller: the caller's loop is unaffected by the cap.
fn emit(budget: &mut LogBudget, who: &str, msg: impl FnOnce() -> String) {
    match budget.next() {
        LogStep::Log => crate::log(&msg()),
        LogStep::LimitNotice => crate::log(&format!("{who}: log line limit reached, logging stopped (the pump keeps running)")),
        LogStep::Skip => {}
    }
}

/// The machine's `World`: nothing readable or writable, only the feed's gate.
struct SignalWorld {
    gate: GateInfo,
}

impl World for SignalWorld {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        Err(WorldError::Unsupported)
    }
    fn read(&mut self, _: Facet) -> Result<FacetValue, WorldError> {
        Err(WorldError::Unsupported)
    }
    fn write(&mut self, _: FacetValue) -> Result<(), WorldError> {
        Err(WorldError::Unsupported)
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(self.gate.clone())
    }
}

/// One read-only sample. Unreadable stays `None`; an implausible ped pointer (below 0x10000) is "no ped", like `probe`.
fn read_raw(base: usize) -> RawSignals {
    let ped = mem::u64(base + PLAYER_PED_PTR).map(|p| if p < 0x1_0000 { 0 } else { p });
    let position = match ped {
        Some(p) if p != 0 => {
            let mut b = [0u8; 16];
            if mem::bytes(p as usize + PED_POS_PACKED, &mut b) { decode_position(&b) } else { None }
        }
        _ => None,
    };
    RawSignals { pause_byte: mem::u8(base + GAME_PAUSED_BYTE), vehicle_ptr: mem::u64(base + VEHICLE_PTR), ped_ptr: ped, position }
}

/// Starts the sampler thread. Never installs, writes or calls anything in the game.
pub fn start(base: usize) {
    let spawned = std::thread::Builder::new().name("villain-wear-gate-feed".into()).spawn(move || {
        if std::panic::catch_unwind(|| run(base)).is_err() {
            crate::log("gate_feed: the sampler PANICKED and stopped (read-only; nothing in the game was changed)");
        }
    });
    if let Err(e) = spawned {
        crate::log(&format!("gate_feed: not started ({e})"));
    }
}

fn run(base: usize) {
    crate::log("gate_feed: READ-ONLY sampler running: no hooks, no writes, no game calls; ~10 samples a second, changes logged");
    let mut feed = GateFeed::new();
    let mut sw = StudioWorld::new(StudioConfig::default());
    let mut store = MemoryRecordStore::default();
    let mut world = SignalWorld { gate: GateInfo::default() };
    let start = Instant::now();
    let (mut budget, mut last_loading, mut last_gate) = (LogBudget::new(MAX_LINES), false, GateInfo::default());
    while !crate::stopping() {
        std::thread::sleep(Duration::from_millis(100));
        if crate::stopping() {
            return;
        }
        let now_ms = start.elapsed().as_millis() as u64;
        let events = feed.pump(read_raw(base), now_ms, &mut sw, &mut world, &mut store);
        world.gate = feed.gate().clone();
        if feed.loading() != last_loading {
            last_loading = feed.loading();
            emit(&mut budget, "gate_feed", || format!("gate_feed: loading {} (clock stale {})", if last_loading { "STARTED" } else { "ENDED after the quiet window" }, feed.clock_stale()));
        }
        if *feed.gate() != last_gate {
            last_gate = feed.gate().clone();
            emit(&mut budget, "gate_feed", || format!("gate_feed: gate {:?}; entry {:?}", last_gate, feed.entry_check().map_err(|r| r.gate)));
        }
        for e in events {
            emit(&mut budget, "gate_feed", || format!("gate_feed: studio event {e:?} (phase {:?})", sw.phase()));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// `studio_adapter = on`: the READ-ONLY adapter pump (`live_world::StudioAdapter`). Same sampler idea as above, but the
// machine's `World` is the `LiveWorld` (reads: pause, vehicle, ped, position, clock, model key; every write answers
// `Unsupported` while `LIVE_WRITES_ENABLED` is false). Config: every environment except Current Location is Locked.
// This code sends NO `Open` input: the studio never opens by itself. The restore record (`villain-wear-world.rec`
// beside the DLL) is built lazily and is only ever written by a session that opens, which cannot happen here.

/// The memory reader: `mem::bytes` (ReadProcessMemory; unreadable = false).
struct MemReader;

impl Reader for MemReader {
    fn bytes(&self, address: usize, out: &mut [u8]) -> bool {
        mem::bytes(address, out)
    }
}

/// The running adapter, shared with the UI thread (`studio_ui = on`) through `with_studio`. Set once by `run_adapter`.
static SHARED: OnceLock<Arc<Mutex<StudioAdapter<MemReader>>>> = OnceLock::new();

/// The pump's own lock: a poisoned mutex (a panic while it was held) must not stop the shutdown or fault restore routing.
fn lock_adapter(m: &Mutex<StudioAdapter<MemReader>>) -> MutexGuard<'_, StudioAdapter<MemReader>> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Runs `f` on the read-only adapter's machine, world and record store (for the UI thread's bridge, `studio_ui = on`).
/// Never blocks and never waits for the pump: `None` when no adapter is running (`studio_adapter` is off), when the
/// pump holds the lock for its few reads right now, or when the lock was poisoned. The adapter's `World` answers every
/// write with `Unsupported` while `LIVE_WRITES_ENABLED` is false, so nothing `f` is handed can change the game.
pub fn with_studio<T>(f: impl FnOnce(&mut StudioWorld, &mut dyn World, &mut dyn RecordStore) -> T) -> Option<T> {
    let shared = SHARED.get()?;
    let mut guard = shared.try_lock().ok()?;
    let a = &mut *guard;
    Some(f(&mut a.sw, &mut a.world, &mut a.store))
}

/// Whether a read-only adapter is running (so the UI can tell "no adapter" from "adapter busy this tick").
pub fn studio_running() -> bool {
    SHARED.get().is_some()
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Starts the read-only adapter pump. Never installs, writes or calls anything in the game.
pub fn start_adapter(base: usize) {
    let spawned = std::thread::Builder::new().name("villain-wear-studio-adapter".into()).spawn(move || run_adapter(base));
    if let Err(e) = spawned {
        crate::log(&format!("studio_adapter: not started ({e})"));
    }
}

fn run_adapter(base: usize) {
    crate::log("studio_adapter: READ-ONLY adapter running: reads only, every world write answers Unsupported, no Open is ever sent, only Current Location is not Locked");
    let boot_id = wall_ms() ^ ((std::process::id() as u64) << 40);
    let shared = Arc::new(Mutex::new(StudioAdapter::new(LiveWorld::new(MemReader, base), LazyFileStore::new(crate::beside("villain-wear-world.rec"), boot_id))));
    let _ = SHARED.set(shared.clone());
    let mut budget = LogBudget::new(MAX_LINES);
    while !crate::stopping() {
        std::thread::sleep(Duration::from_millis(100));
        if crate::stopping() {
            return;
        }
        if SHUTDOWN.load(Ordering::Relaxed) || crate::stopping() {
            let ev = {
                let mut a = lock_adapter(&shared);
                a.shutdown(wall_ms())
            };
            crate::log(&format!("studio_adapter: shutdown routed to the machine ({ev:?}); stopped"));
            return;
        }
        let notices = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut a = lock_adapter(&shared);
            a.step(wall_ms())
        })) {
            Ok(n) => n,
            Err(_) => {
                // A fault in the adapter itself: the machine's own restore path, then stop.
                let ev = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut a = lock_adapter(&shared);
                    a.fault(wall_ms())
                })).unwrap_or_default();
                crate::log(&format!("studio_adapter: the pump PANICKED; fault routed to the machine ({ev:?}); stopped (read-only; nothing in the game was changed)"));
                return;
            }
        };
        for n in notices {
            // The cap stops LOGGING only; the loop (step, shutdown, fault routing) never stops because of it.
            emit(&mut budget, "studio_adapter", || match n {
                Notice::Loading(on) => format!("studio_adapter: loading {}", if on { "STARTED" } else { "ENDED after the quiet window" }),
                Notice::Gate(g) => format!("studio_adapter: gate {g:?}"),
                Notice::Model(from, to) => format!("studio_adapter: model key changed {from:#x} -> {to:#x}"),
                Notice::Event(e) => format!("studio_adapter: studio event {e:?}"),
            });
        }
    }
}
}

#[cfg(feature = "testkit")]
pub use imp::{start, start_adapter, studio_running, with_studio};
