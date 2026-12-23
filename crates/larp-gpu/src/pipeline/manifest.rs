//! Opt-in hints for blob-only graphics warmup. A hint validates a scoped
//! blob on disk before releasing an unasked job without describing it.
//! Required use always computes the real description and follows normal
//! cache loading and repair. The file can hold a partial set of PSOs.
//!
//! `LARP_WARM_MANIFEST=verify` checks hints and rebuilds the normal
//! descriptions for comparison. `1` allows the early skip. Other runs
//! use the existing warmup path.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const FILE: &str = "warm-manifest-lx-v1.bin";
const MAGIC: &[u8; 8] = b"LXWMAN01";
/// The first of the identity's parts: a change of the format or of what a
/// name follows from changes it.
const VERSION: &[u8] = b"warm-manifest-lx-v1";
const MAX_ENTRIES: usize = 128 * 1024;
const MAX_FILE_BYTES: usize = HEADER + MAX_ENTRIES * RECORD + 16;
const MAX_PROBES: u64 = MAX_ENTRIES as u64;
const PROBE_BYTES: u64 = 256 << 20;
const ACTIVE_PROBES: u64 = 4;
const IDENTITY: usize = 32;
const HEADER: usize = MAGIC.len() + IDENTITY;
const RECORD: usize = 32;
/// [`load`]'s word for a manifest of another identity.
const STALE: &str = "another build's, replaced at the next save";

/// Variables of these names change nothing a blob's name follows from:
/// runtime knobs, scripted input (a path that a test harness gives each
/// run), logging, stall and crash diagnostics, and this switch itself.
const RUNTIME_ONLY: &[&str] = &[
    "LARP_OPTION_SCRIPT",
    "LARP_RT_NO_HITS",
    "LARP_SLFG_CAMERA",
    "LARP_HEAP_AHEAD",
    "LARP_SOUND_THREADS",
    "LARP_DSTORAGE_PRIORITY",
    "LARP_HOLD_MAX_S",
    "LARP_FG_MIN_FPS",
    "LARP_KEEP_LOAD_PIPELINES",
    "LARP_BOOT_POOL_GUARD",
    "LARP_CACHE_DISK_RESERVE",
    "LARP_FSR_KEEP_CONTEXT",
    "LARP_PRELOAD",
    "LARP_MESH_INDIRECT",
    "LARP_SCOPED_COPY_BARRIER",
    "LARP_STREAM_AUTO",
    "LARP_RT_SKIP_POST_UAV",
    "LARP_RT_COMPACT_PREBUILT",
    "LARP_RT_LEAF_OPAQUE",
    "LARP_MAX_ANISOTROPY",
    "LARP_VRAM_TARGET_PCT",
    "LARP_PLACE_AT_RESET",
    "LARP_BACKGROUND_FPS",
    "LARP_SOUND_PACERS",
    "LARP_RT_DYN_BLAS_THROTTLE",
    "LARP_STAGING_CARD",
    "LARP_ADAPTIVE_MIP_LIMITS",
    // Host scheduling, caches, residency priority, telemetry and movie skips:
    // no pipeline description or translation reads them (larp 545ec22c).
    "LARP_OPT_COPY_BATCH",
    "LARP_OPT_VIEW_MIRROR",
    "LARP_OPT_LIST_REUSE",
    "LARP_OPT_RELEASE_HELD",
    "LARP_OPT_FENCE_WAIT",
    "LARP_FAST_HEAP_TABLES",
    "LARP_SESSION_WATCH",
    "LARP_VRAM_TRACE",
    "LARP_RESIDENCY_BUFFER_HEAPS",
    "LARP_CARD_SPLIT",
    "LARP_GEOMETRY_SMALL_TILES",
    "LARP_GEOMETRY_CHUNK_MB",
    "LARP_CARD_RESIDENT",
    "LARP_MEM_RECOVER",
    "LARP_OOM_RETRY",
    "LARP_TEXHEAP_COMPACT_MS",
    "LARP_DSTORAGE_CATCH_UP",
    "LARP_DSTORAGE_LATE_BOOST",
    "LARP_DSTORAGE_URGENT",
    "LARP_DSTORAGE_HELPERS",
    "LARP_PIPELINE_ASK_AHEAD",
    "LARP_SUBMIT_MERGE",
    "LARP_TITLE_CAS_ADD",
    "LARP_TITLE_JOB_RING",
    "LARP_RAIN_FIX",
    "LARP_GEOMETRY_HEAP_SMALL",
    "LARP_GEOMETRY_HEAP_MB",
    "LX_DXR_BACKGROUND_SPARE_TRIM",
    "LX_DXR_STARTUP_COMPUTE_PREFETCH",
    "LX_DXR_TEXHEAP_RECLAIM",
    "LARP_RT_SCRATCH_BATCH_MB",
    "LARP_SHADOW_CARD_MOST_MB",
    "LARP_SHADOW_DEMOTE",
    "LARP_RT_COMPACT_PREBUILT_MAX",
    "LARP_RT_COMPACT_ON_PRESSURE",
    // Compaction's pace (`crate::rt`).
    "LARP_RT_COMPACT_MB_PER_S",
    // A file of switches read while the game runs (`crate::live`).
    "LARP_SWITCH_FILE",
    "LARP_PRESSURE_RELEASE_BUFFERS",
    "LARP_RESIDENCY_PRIORITY",
    "LARP_RESIDENCY_ALIAS_POOL",
    "LARP_SKIP_INTRO",
    "LARP_SKIP_BINK",
    "LARP_KEEP_GRAPHICS_PIPELINES",
    "LARP_KEEP_DRAWN_PIPELINES",
    "LARP_KEEP_WORLD_LOAD",
    // Render ordering after the window-culling dispatch and when streaming recovers.
    "LARP_WINDOW_CULL_ORDER",
    "LARP_STREAM_FULL_POOL_CALM",
    "LARP_COMMIT_PRESSURE",
    "LARP_PHOTO_LAYOUT",
    "LARP_STAGED_EXIT_RETURN",
    "LARP_UPSCALER_PAUSE_RESET",
    "LARP_FG_RESET_KEPT",
    "LARP_DRIVER_CACHE_WARM",
    "LARP_RT_TRIM_LIVE",
    // These enable GPU-removal breadcrumbs and the verified launcher activity module.
    "LARP_D3D12_DRED",
    "LX_DISCORD_RPC_DLL",
    "LARP_QUAD_PREWARM",
    "LARP_QUAD_VARIANT_WAIT",
    "LARP_PIPELINE_WAIT_MS",
    "LARP_PIPELINE_HOLD_PRIORITY",
    "LARP_PIPELINE_BLOBS_MEMORY_MB",
    "LARP_WORKER_STACK_MB",
    "LARP_LOG",
    "LARP_CARD_TIMES",
    "LARP_DSTORAGE_SIDE_BY_SIDE",
    "LARP_DSTORAGE_REUSE_MB",
    "LARP_INPUT_LIVE",
    "LARP_PRESENT_INTERVALS",
    "LARP_LIMIT_DRIVER_WORKERS",
    "LARP_HIGH_GRAPHICS_QUEUE",
    "LARP_CAPTURE_MANUAL",
    "LARP_CAPTURE_FRAMES",
    "LARP_LINEAR_MIPS",
    "LARP_STATIC_SLOTS",
    "LARP_ASYNC_FRAME_LOG",
    // Alias placement, initial discards and barriers leave PSO descriptions intact.
    "LARP_ALIAS_CLEAR_ZERO",
    "LARP_ALIAS_INIT",
    "LARP_ALIAS_OWN",
    "LARP_ALIAS_SYNC",
    // Which title memory a loose window's copy reads.
    "LARP_TAKEN_WINDOW_GUARD",
    // Which textures a file or storage write re-uploads.
    "LARP_ALIAS_TEXTURE_WRITES",
    "LARP_TRACY_FINE",
    "LARP_TRACY_WAIT",
    "LARP_INPUT_SCRIPT",
    "LARP_WARM_MANIFEST",
    "LARP_STALL_S",
    "LARP_STACKS",
    "LARP_STACKS_AT_KILL",
    "LARP_TITLE_WATCHDOG",
    // Rain height-range hooks change the title's data, never a PSO description.
    "LARP_RAIN_RANGE",
    // Population settings modify what the title spawns.
    "LARP_CROWD_DENSITY",
    "LARP_TRAFFIC_DENSITY",
    // The frame pacing, which FSR library loads, where card memory is placed
    // (alias sharing), the low-latency mode, the process's priority, its Games
    // task and the audio lock: none reaches a pipeline's description, and the
    // launcher's frame generation and pacing choices set some of them, so a
    // change there threw the warm manifest away and compiled everything again
    // (the watchdog and the frame generation backend are listed already).
    "LARP_EVEN_PACING",
    "LARP_FSR_VERSION",
    "LARP_ALIAS_SHARE",
    "LARP_ALIAS_OVERLAP_LIMIT",
    "LARP_ALIAS_PACK_PARTIAL",
    "LX_DXR_ALIAS_PACK_BEST",
    "LX_DXR_PLAY_COMPUTE_HELPER",
    "LX_DXR_PLAY_COMPUTE_DISK",
    "LX_DXR_TIGHT_CARD_HOLES",
    "LARP_ANTILAG2",
    "LARP_PRIORITY",
    "LARP_MMCSS",
    "LARP_AUDIO_LOCK",
    "LARP_KEEP_AWAKE",
    // A dedicated render-target heap preserves the pipeline description.
    crate::placedrt::SWITCH,
    // The CPU convolution reverb's bypass (`larp_hle` `dsp`) and the title's
    // recording-thread count (`apps/larp` `subrender`): neither reaches a
    // pipeline's description, so live A/B of either keeps the manifest.
    "LARP_DSP_REVERB",
    "LARP_SUBRENDER_WORKERS",
    // Keeping texture mip bytes and writing a shader dump leave pipelines unchanged.
    "LARP_COPY_SLAB",
    "LARP_KEPT_MIPS_MB",
    "LARP_SHADER_SAVE",
    // The recording threads' priority (`larp-gpu` `list`): raising them
    // changes when lists are recorded, never what a pipeline's description
    // is, so an `=ab` A/B run keeps the manifest (and its A/B segments
    // really do alternate instead of invalidating it).
    "LARP_OPT_RECORD_PRIORITY",
    // Bogdy V2.4 ports (all off or unchanged by default): empty draws and
    // dispatches not translated, the decompression workers' yield to the
    // list translators, and the startup wait's stall limit change when
    // work runs, never a pipeline's description.
    "LARP_SKIP_EMPTY_DRAWS",
    "LARP_THIN_PRIORITY",
    "LARP_DSTORAGE_YIELD_MS",
    "LARP_PIPELINE_STUCK_S",
    // Bogdy V2.4 ports, runtime only: the level a translator takes while a
    // submission waits on it, and the sampling profiler of the busiest threads.
    "LARP_THIN_BOOST",
    "LARP_PROFILE_CPU",
    "LARP_PROFILE_CPU_US",
    "LARP_PROFILE_CPU_THREADS",
    // How the copy queue's runs are sent: no pipeline description or
    // translation reads it.
    "LARP_COPY_ENHANCED_BARRIER",
    // The input mapping and button prompts, and the mouse and driving knobs
    // with them: the play launchers set different values of the first four
    // (mnk/pad, keys/xbox/playstation) and of the last two between them, and
    // all of them are read in `larp_hle`'s input module (`gameinput`) or in
    // the host's window - none reaches a pipeline's description or a
    // translation's settings. Leaving them in the identity threw the warm
    // manifest away every time a run switched between launchers (say
    // keyboard/mouse to a pad), and the whole description of the drawn
    // pipelines was then made again: a minute or more of worker time, on
    // every change of controller.
    "LARP_CONTROLS",
    "LARP_PROMPTS",
    "LARP_MOUSE_CAMERA",
    "LARP_KEYBOARD_DRIVING",
    "LARP_VEHICLE_AUTO_CENTER",
    // The view-age switch (`texevents`): whether a streamed texture's view
    // is made ahead and its slot held, or the young ones only counted. It
    // is read at record time and reaches no pipeline's description, so an
    // A/B of it keeps the manifest.
    "LARP_VIEW_AGE",
    // Host locks, submission and pacing leave pipeline descriptions intact.
    "LARP_DESCRIPTOR_STRIPES",
    "LARP_OPT_SKIP_UNTOUCHED_LISTS",
    "LARP_REFUSAL_PARK",
    "LARP_FG_MIDFRAME",
    "LARP_GPU_DETILE",
    // When upload memory is made (on a thread of ours, one maker at a time), and
    // whether a mesh pipeline made in play is used once on its worker: neither
    // changes what a pipeline is.
    "LARP_UPLOAD_AHEAD",
    "LARP_MESH_WARM",
    "LARP_DSTORAGE_SMALL_CPU",
    // The upscaler, frame generation, Reflex and the sharpener: F1's picture rows
    // run after the title's passes and name no title pipeline, so a DLSS preset
    // or frame generation changed between the preload and a run keeps every blob.
    "LARP_UPSCALER",
    "LARP_ALIAS_HEAP_MAX_MB",
    "LARP_RELEASE_SHADER_CODE",
    "LARP_HITCH_DETAIL",
    "LARP_HITCH_MS", "LARP_LOW_RAM", "LARP_MIPS_AHEAD", "LARP_STREAM_PRESSURE", "LARP_PRESSURE_PAST_BUDGET", "LARP_TEXHEAP_COMPACT", "LARP_ELASTIC_BUDGET", "LARP_HEAP_MB", "LARP_PRESSURE_PROTECT_NEAR", "LARP_STREAM_8GB_KEEP_POOL", "LARP_AMD_WORKER_CAP", "LARP_LISTED_PRIORITY",
    "LARP_UPSCALER_SCALE",
    "LARP_SERIES_S_NATIVE",
    "LARP_UPSCALE_FALLBACK",
    "LARP_DLSS_PRESET",
    "LARP_DLSS_PATH",
    "LARP_DLSS_JITTER",
    "LARP_DLSS_LOG",
    "LARP_FSR_PATH",
    "LARP_FSR4_INT8",
    "LARP_FSR_PRE_EXPOSURE",
    "LARP_FSR_AUTO_EXPOSURE",
    "LARP_DITTOSR_PATH",
    "LARP_XESS_PATH",
    "LARP_XESS_FG",
    "LARP_FRAME_GENERATION",
    "LARP_FRAME_GENERATOR",
    "LARP_FG_BACKEND",
    "LARP_FG_PACE_MADE",
    "LARP_FG_HUDLESS",
    "LARP_MVFG_OFF",
    "LARP_STREAMLINE_DIR",
    "LARP_STREAMLINE_VERIFY",
    "LARP_STREAMLINE_LOG",
    "LARP_REFLEX",
    "LARP_REFLEX_SLEEP",
    "LARP_SHARPENER",
    "LARP_SHARPENING",
    // The settings menu's start options that are set as variables from its
    // file, and the other input knobs: the performance panel (with the
    // `LARP_PANEL_` prefix below), the advisor, the picture's stretch, the
    // window's display mode (Alt+Enter keeps it for the next start), the
    // mouse and haptics options. None reaches a title pipeline (larp 729379e1).
    "LARP_PERF_OVERLAY",
    "LARP_NO_ADVISOR",
    "LARP_STRETCH",
    "LARP_DISPLAY_MODE",
    "LARP_HAPTICS_GAIN_DB",
    "LARP_DS_HAPTICS",
    "LARP_MOUSE_SENS",
    "LARP_MOUSE_INVERT_Y",
    "LARP_WHEEL_SCROLL_INVERT",
    // Where list scratch without a large BAR lies.
    "LARP_SCRATCH_ON_CARD",
    // Whether the pager keeps given-back pages committed.
    "LARP_PAGER_WARM",
    // Whether the driver's mapped shader cache files are dropped from our working set
    // (`crate::drivercache`): memory only.
    "LARP_DRIVER_CACHE_TRIM",
    // Whether kept mip levels are all dropped past the target (`crate::mips`).
    "LARP_KEPT_MIPS_DRAIN",
    // The streaming pressure's bounce window (`crate::cardmem`).
    "LARP_PRESSURE_BOUNCE_WIDE",
    // What counts against texture heap growth (`crate::cardmem`).
    "LARP_GROW_COUNTS_PLACED",
    // The samplers' secondary level bias (`crate::sampler`): made at run time.
    "LARP_SECOND_LOD_BIAS",
    // The 16-bit depth bias (`crate::pipeline::host`): changed pipelines get their own blob names.
    "LARP_D16_BIAS",
    // The most the card past its target raises the streaming pressure to (`crate::cardmem`).
    "LARP_CARD_OVER_MOST",
    // How long command allocators are kept (`crate::allocators`).
    "LARP_ALLOCATOR_RESETS",
    // Ray tracing tiles' heaps (`crate::heaps`): memory only.
    "LARP_RT_TILE_HEAP_SMALL",
    "LARP_RT_OWN_SLABS",
    "LARP_RT_DROP_CLEAR",
    "LARP_RT_HOLD_FRAMES",
    "LARP_RETIRE_HOLD_HEAPS",
    "LARP_STALL_FEEDS",
    "LARP_RT_TILE_HEAP_MB",
    "LARP_RT_SLAB_MB",
    "LX_DXR_ENTRY_COMPUTE_HELPER",
    "LX_DXR_ENTRY_COMPUTE_PAIR",
    "LX_DXR_ENTRY_COMPUTE_FLEX",
    // Kept mip levels' drop order (`crate::mips`).
    "LARP_SMART_TRIM",
    // Unseen kept mip levels age out (`crate::mips`).
    "LARP_VIEW_RESIDENCY",
    // With `LARP_VIEW_RESIDENCY`.
    "LARP_VIEW_UNSEEN_FRAMES",
    // With `LARP_VIEW_RESIDENCY`.
    "LARP_VIEW_KEEP_LEVELS",
    // A draw-time skip (`crate::draw`): no pipeline changes.
    "LARP_RAYMISS_SKIP",
    // Frame pacing (`crate::frame`).
    "LARP_EVEN_PACE",
    // Title memory's allocator and page mapping (`larp_hle`'s `xmem`).
    "LARP_XMEM_SHORTCUTS",
];
/// Nor do those with these prefixes.
const RUNTIME_ONLY_PREFIXES: [&str; 4] = ["LARP_PRELOAD_", "LARP_LOG_", "LARP_PANEL_", "LARP_DS_"];
/// Nor do these folders and files, which say where larp keeps or finds
/// things outside the title's pipelines: its data, the blobs' folder (which
/// is in the identity as the folder itself), captures, the input script,
/// controls, and the upscaler, frame generation and pad libraries. Moving
/// one, or only quoting it differently, changed the hash and kept no
/// manifest before (the paths themselves are still read by their own code,
/// with its own rules). Not
/// `LARP_SHADER_REPLACE`, whose replacements a description is made from, nor
/// `LARP_GAME_DIR`, the title itself.
const PLACES: [&str; 11] = [
    "LARP_DATA_DIR",
    "LARP_CACHE_DIR",
    "LARP_CAPTURE",
    "LARP_INPUT_SCRIPT",
    "LARP_CONTROLS_INI",
    "LARP_DLSS_PATH",
    "LARP_FSR_PATH",
    "LARP_DITTOSR_PATH",
    "LARP_STREAMLINE_DIR",
    "LARP_SDL_PATH",
    "LARP_MFG_UNLOCKER_DLL",
];

/// `LARP_WARM_MANIFEST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    On,
    Verify,
}

/// The words `LARP_WARM_MANIFEST` takes.
const WORDS: [&str; 9] = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];

fn parse_mode(value: Option<&OsStr>) -> Mode {
    match larp_core::switch::word_in("LARP_WARM_MANIFEST", value, &WORDS) {
        Some("1" | "on" | "true" | "yes") => Mode::On,
        Some("verify") => Mode::Verify,
        _ => Mode::Off,
    }
}

pub(super) fn configured() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| parse_mode(std::env::var_os("LARP_WARM_MANIFEST").as_deref()))
}

/// Pipelines passed over by the manifest, and entries `verify` found wrong.
pub(crate) static SKIPPED: AtomicU64 = AtomicU64::new(0);
pub(crate) static MISMATCHED: AtomicU64 = AtomicU64::new(0);

pub(super) struct ProbeBudget {
    attempts: AtomicU64,
    bytes: AtomicU64,
    active: AtomicU64,
}

impl ProbeBudget {
    pub(super) fn new() -> Self {
        Self { attempts: AtomicU64::new(MAX_PROBES), bytes: AtomicU64::new(PROBE_BYTES), active: AtomicU64::new(0) }
    }

    pub(super) fn enter(&self) -> Option<ProbeGuard<'_>> {
        if self.attempts.load(Ordering::Relaxed) == 0 || self.bytes.load(Ordering::Relaxed) == 0 {
            return None;
        }
        self.active.fetch_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
            (n < ACTIVE_PROBES).then_some(n + 1)
        }).ok()?;
        let guard = ProbeGuard(&self.active);
        self.attempts.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).ok()?;
        Some(guard)
    }

    pub(super) fn bytes(&self, length: u64) -> bool {
        self.bytes.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(length)
        }).is_ok()
    }
}

pub(super) struct ProbeGuard<'a>(&'a AtomicU64);

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub(super) static PROBES: std::sync::LazyLock<ProbeBudget> = std::sync::LazyLock::new(ProbeBudget::new);

#[test]
fn warm_probes_bound_disk_bytes_parallelism_and_small_attempts() {
    let budget = ProbeBudget { attempts: AtomicU64::new(5), bytes: AtomicU64::new(10), active: AtomicU64::new(0) };
    let mut lanes: Vec<_> = (0..ACTIVE_PROBES).map(|_| budget.enter().unwrap()).collect();
    assert!(budget.enter().is_none());
    lanes.pop();
    assert!(budget.enter().is_some());
    assert!(budget.enter().is_none());
    assert!(budget.bytes(8));
    assert!(!budget.bytes(3));
    assert!(budget.bytes(2));
    assert!(!budget.bytes(1));
}

type Entries = HashMap<[u8; 16], [u8; 16]>;

struct Loaded {
    mode: Mode,
    path: PathBuf,
    identity: [u8; IDENTITY],
    state: Mutex<State>,
}

struct State {
    entries: Entries,
    /// Changed since the file was read or written.
    dirty: bool,
}

static MANIFEST: OnceLock<Loaded> = OnceLock::new();
/// One save at a time, in the order their contents were taken.
static FLUSHING: Mutex<()> = Mutex::new(());

fn state(loaded: &Loaded) -> std::sync::MutexGuard<'_, State> {
    loaded.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the manifest on a startup worker after the native device exists.
pub(crate) fn load() {
    if MANIFEST.get().is_some() {
        return;
    }
    let mode = configured();
    if mode == Mode::Off || crate::host::on_wine() {
        return;
    }
    let Some(dir) = super::blobs::scoped() else {
        tracing::debug!("pipeline warm manifest: the native disk scope is unavailable");
        return;
    };
    let began = std::time::Instant::now();
    let Some(identity) = identity_now(&dir) else {
        tracing::debug!("pipeline warm manifest: a complete runtime identity is unavailable");
        return;
    };
    let path = dir.join(FILE);
    let (entries, found) = match File::open(&path).and_then(|file| super::blobs::read_capped(file, MAX_FILE_BYTES)) {
        Ok(bytes) => match bytes.as_deref().and_then(|bytes| decode(bytes, &identity)) {
            Some(entries) => (entries, "this build's"),
            None => (Entries::new(), STALE),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Entries::new(), "none"),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: not read, written anew");
            (Entries::new(), "unreadable")
        }
    };
    let count = entries.len();
    let loaded = Loaded { mode, path, identity, state: Mutex::new(State { entries, dirty: false }) };
    if MANIFEST.set(loaded).is_err() {
        return;
    }
    let ms = began.elapsed().as_millis() as u64;
    if count > 0 {
        tracing::info!(entries = count, ?mode, ms, "pipeline warm manifest: loaded");
    } else if found == STALE {
        // Every pipeline is then described again (a minute or more): say
        // so where a release build's log shows it.
        tracing::info!(
            ?mode,
            ms,
            "pipeline warm manifest: made under another build, driver or another setting a pipeline depends on; not used, written anew"
        );
    } else {
        tracing::debug!(file = found, ?mode, ms, "pipeline warm manifest: no entries");
    }
}


/// The mode once startup has published a matching, scoped manifest.
pub(super) fn mode() -> Mode {
    MANIFEST.get().map_or(Mode::Off, |loaded| loaded.mode)
}

pub(super) fn dirty() -> bool {
    MANIFEST.get().is_some_and(|loaded| state(loaded).dirty)
}

pub(super) fn expected(key: [u8; 16]) -> Option<String> {
    let loaded = MANIFEST.get()?;
    let name = *state(loaded).entries.get(&key)?;
    Some(to_hex(&name))
}

/// Only completed, durable blob operations provide a new hint.
pub(super) fn note(key: [u8; 16], name: &str) {
    let (Some(loaded), Some(name)) = (MANIFEST.get(), hex16(name)) else { return };
    let mut state = state(loaded);
    if note_into(&mut state.entries, key, name) {
        state.dirty = true;
    }
}

fn note_into(entries: &mut Entries, key: [u8; 16], name: [u8; 16]) -> bool {
    if entries.len() == MAX_ENTRIES && !entries.contains_key(&key) {
        return false;
    }
    entries.insert(key, name) != Some(name)
}

/// Drop only the stale hint observed by this attempt. A writer may have fixed it.
pub(super) fn forget(key: [u8; 16], expected: &str) {
    let (Some(loaded), Some(name)) = (MANIFEST.get(), hex16(expected)) else { return };
    let mut state = state(loaded);
    if forget_from(&mut state.entries, key, name) {
        state.dirty = true;
    }
}

fn forget_from(entries: &mut Entries, key: [u8; 16], expected: [u8; 16]) -> bool {
    entries.get(&key) == Some(&expected) && entries.remove(&key).is_some()
}

/// `verify`: whether the name the pipeline with `key` was described under
/// (`actual`) is the one the manifest has; a mismatch is counted and said.
pub(crate) fn verified(key: &str, expected: &str, actual: Option<&str>) -> bool {
    if actual == Some(expected) {
        return true;
    }
    let n = MISMATCHED.fetch_add(1, Ordering::Relaxed);
    if n < 16 {
        tracing::warn!(
            pipeline = key,
            expected,
            actual = actual.unwrap_or("none"),
            "pipeline warm manifest: an entry names another blob than the pipeline's (LARP_WARM_MANIFEST=verify), it is replaced"
        );
    }
    false
}

/// Writes the manifest if it changed (`blobs::save_created`): the number of
/// entries written, `None` without a manifest or a change. A failed write
/// is tried again at the next save.
pub(crate) fn flush() -> Option<io::Result<usize>> {
    let loaded = MANIFEST.get()?;
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let entries: Vec<([u8; 16], [u8; 16])> = {
        let mut state = state(loaded);
        if !state.dirty {
            return None;
        }
        state.dirty = false;
        state.entries.iter().map(|(k, v)| (*k, *v)).collect()
    };
    let count = entries.len();
    let bytes = encode(&loaded.identity, entries);
    match write_whole(&loaded.path, &bytes) {
        Ok(()) => {
            tracing::debug!(
                entries = count,
                skipped = SKIPPED.load(Ordering::Relaxed),
                mismatched = MISMATCHED.load(Ordering::Relaxed),
                "pipeline warm manifest: written"
            );
            Some(Ok(count))
        }
        Err(e) => {
            state(loaded).dirty = true;
            Some(Err(e))
        }
    }
}

/// Read only a complete, checksummed manifest of the current identity.
fn decode(bytes: &[u8], identity: &[u8; IDENTITY]) -> Option<Entries> {
    if bytes.len() < HEADER + 16 || bytes.len() > MAX_FILE_BYTES {
        return None;
    }
    let (body, checksum) = bytes.split_at(bytes.len() - 16);
    if &body[..MAGIC.len()] != MAGIC
        || body[MAGIC.len()..HEADER] != identity[..]
        || !(body.len() - HEADER).is_multiple_of(RECORD)
        || &blake3::hash(body).as_bytes()[..16] != checksum
    {
        return None;
    }
    let mut entries = Entries::with_capacity((body.len() - HEADER) / RECORD);
    for record in body[HEADER..].chunks_exact(RECORD) {
        let (key, name) = record.split_at(16);
        if entries.insert(key.try_into().ok()?, name.try_into().ok()?).is_some() {
            return None;
        }
    }
    Some(entries)
}

/// The file of `entries` (in sorted order, so that one content is one file).
fn encode(identity: &[u8; IDENTITY], mut entries: Vec<([u8; 16], [u8; 16])>) -> Vec<u8> {
    entries.sort_unstable();
    let mut bytes = Vec::with_capacity(HEADER + entries.len() * RECORD + 16);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(identity);
    for (key, name) in entries {
        bytes.extend_from_slice(&key);
        bytes.extend_from_slice(&name);
    }
    let checksum = blake3::hash(&bytes);
    bytes.extend_from_slice(&checksum.as_bytes()[..16]);
    bytes
}

/// Writes `bytes` to a temporary name beside `path`, renamed over it when
/// whole: the file under `path` is always a whole one.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_data()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// 32 lower-case hex digits as 16 bytes; `None` for anything else.
pub(super) fn hex16(text: &str) -> Option<[u8; 16]> {
    let digits = text.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0u8; 16];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(bytes)
}

pub(super) fn to_hex(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(32), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// What a blob's name follows from, beyond the title pipeline's key.
#[derive(Clone)]
struct Parts {
    /// The native adapter, driver and PIX scope.
    dir: Vec<u8>,
    /// The executable's hash: the translator, the host's description of a
    /// pipeline and every other compiled part.
    exe: [u8; 32],
    /// The translation's settings ([`translation_settings`]); its sources
    /// are in [`Parts::exe`].
    translation: [u8; 32],
    diagnostics: bool,
    /// The shader replacements (`crate::shader_replace::identity`).
    replacements: [u8; 32],
    /// The NVIDIA driver's version and whether the GPU is a Blackwell
    /// (they choose a replacement's variant).
    driver: Option<u32>,
    blackwell: bool,
    /// Stable static sampler layout and effective host feature flags.
    host_caps: Vec<u8>,
    /// The loaded D3D12 modules: path and file contents.
    modules: [Vec<u8>; 2],
    /// The `LARP_` and `VKD3D_` variables that may change a description.
    env: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Parts {
    fn identity(&self) -> [u8; IDENTITY] {
        let mut hash = blake3::Hasher::new();
        let mut part = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(VERSION);
        part(&self.dir);
        part(&self.exe);
        part(&self.translation);
        part(&[u8::from(self.diagnostics)]);
        part(&self.replacements);
        let mut driver = vec![u8::from(self.driver.is_some())];
        driver.extend_from_slice(&self.driver.unwrap_or(0).to_le_bytes());
        driver.push(u8::from(self.blackwell));
        part(&driver);
        part(&self.host_caps);
        for module in &self.modules {
            part(module);
        }
        part(&(self.env.len() as u64).to_le_bytes());
        for (key, value) in &self.env {
            part(key);
            part(value);
        }
        *hash.finalize().as_bytes()
    }
}

/// This run's identity, `None` (no manifest) if the executable cannot be read.
fn identity_now(dir: &Path) -> Option<[u8; IDENTITY]> {
    let exe = match exe_hash() {
        Ok(exe) => exe,
        Err(e) => {
            tracing::warn!(error = %e, "pipeline warm manifest: off, the executable cannot be read");
            return None;
        }
    };
    let host = crate::host::existing_host()?;
    let samplers = super::samplers::manifest_layout()?;
    let runtime = module("d3d12.dll")?;
    let core = module("D3D12Core.dll")?;
    let parts = Parts {
        dir: dir.as_os_str().as_encoded_bytes().to_vec(),
        exe,
        translation: translation_settings(),
        diagnostics: cfg!(feature = "diagnostics"),
        replacements: crate::shader_replace::manifest_identity()?,
        driver: host.nvidia_driver_version(),
        blackwell: host.is_nvidia_blackwell(),
        host_caps: vec![
            samplers,
            u8::from(host.mesh_shaders()),
            u8::from(host.depth_bounds()),
            crate::host::native_16bit_ops().map_or(0, |native| if native { 2 } else { 1 }),
        ],
        modules: [runtime, core],
        env: blob_env(std::env::vars_os()),
    };
    Some(parts.identity())
}

/// Effective settings after the host has set its translation capabilities.
fn translation_settings() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&larp_shader::emit::loop_limit().to_le_bytes());
    // The view heap's limits follow from the host's regions, known once
    // they are probed (as the shader cache's identity probes them).
    crate::descriptor::host::probe_view_limit();
    hash.update(&larp_shader::emit::view_heap_limit().to_le_bytes());
    hash.update(&larp_shader::emit::view_title_limit().to_le_bytes());
    hash.update(&[u8::from(larp_shader::emit::host_uses_wave32())]);
    hash.update(&[
        u8::from(larp_shader::emit::bvh_fences_enabled()),
        larp_shader::emit::rdna2_heap_fix_flags(),
        u8::from(larp_shader::emit::loop_exit()),
        u8::from(larp_shader::emit::join_edges()),
        u8::from(larp_shader::emit::clamp_hdr_enabled()),
    ]);
    hash.update(&larp_shader::emit::rt_tmin().to_bits().to_le_bytes());
    if let Some(value) = larp_shader::emit::no_live_quads_key() {
        hash.update(&(value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    } else {
        hash.update(&0u64.to_le_bytes());
    }
    // Only when set: unset, a manifest made before this switch stays good.
    if let Some(value) = larp_shader::emit::kills_go_on_key() {
        hash.update(b"LARP_KILLS_GO_ON=");
        hash.update(value.as_bytes());
    }
    hash.update(&larp_shader::emit::shader_opt().to_le_bytes());
    hash.update(&(larp_shader::SWITCHES.len() as u64).to_le_bytes());
    for name in larp_shader::SWITCHES {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        match std::env::var_os(name) {
            Some(value) => {
                let value = value.as_encoded_bytes();
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value);
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    // The later switches only when set, as the shader cache keys on them.
    for name in larp_shader::LATER_SWITCHES {
        if let Some(value) = std::env::var_os(name) {
            let value = value.as_encoded_bytes();
            hash.update(&(name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value);
        }
    }
    if larp_shader::emit::rt_omm() {
        hash.update(b"LARP_RT_OMM=1\0");
    }
    if larp_shader::emit::memory_pages() != larp_shader::emit::MEMORY_PAGES {
        hash.update(b"LARP_MEMORY_40BIT=1\0");
    }
    for name in larp_shader::emit::active_lowering_switches() {
        hash.update(name.as_bytes());
        hash.update(b"=1\0");
    }
    *hash.finalize().as_bytes()
}

fn exe_hash() -> io::Result<[u8; 32]> {
    let file = File::open(std::env::current_exe()?)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)?;
    Ok(*hash.finalize().as_bytes())
}

/// The loaded module `name`: its path and the bytes of its file, or that it
/// is not loaded.
fn module(name: &str) -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    const ROOM: usize = 32_768;
    let mut out = name.as_bytes().to_vec();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken.
    let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if handle.is_null() {
        out.extend_from_slice(b": not loaded");
        return Some(out);
    }
    let mut path = vec![0u16; ROOM];
    // SAFETY: a module's handle and a buffer of the length given.
    let length = unsafe { GetModuleFileNameW(handle, path.as_mut_ptr(), ROOM as u32) } as usize;
    let path = path.get(..length).filter(|p| !p.is_empty() && p.len() < ROOM)?;
    let path = PathBuf::from(OsString::from_wide(path));
    out.extend_from_slice(b": ");
    out.extend_from_slice(path.as_os_str().as_encoded_bytes());
    out.extend_from_slice(&module_bytes(&path).ok()?);
    Some(out)
}

/// The bytes of the file at `path`, hashed: a replaced module changes this
/// even when its size and modification time are put back.
fn module_bytes(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(&mut file)?;
    Ok(*hash.finalize().as_bytes())
}

/// Whether the variable `key` may change what a pipeline is described as.
pub(super) fn affects_blobs(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    (key.starts_with("LARP_") || key.starts_with("LX_") || key.starts_with("VKD3D_")
        || key.starts_with("CLANCY_") || key.starts_with("DARNER_") || key.starts_with("VICTORY_"))
        // These are already keyed by their effective values.
        && key != larp_shader::emit::HOST_FLOAT_MINMAX_SWITCH
        && key != larp_shader::emit::DYNAMIC_MESH_ALLOC_SWITCH
        && key != larp_shader::emit::SCALAR_UINT_TILES_SWITCH
        && key != larp_shader::emit::PACKED_TABLE_SHIFT_SWITCH
        && !RUNTIME_ONLY.contains(&key.as_str())
        && !PLACES.contains(&key.as_str())
        && !RUNTIME_ONLY_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

/// Those of `vars` that [`affects_blobs`], sorted by name and value.
fn blob_env(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut env: Vec<_> = vars
        .filter(|(key, _)| affects_blobs(key))
        .map(|(key, value)| (key.as_encoded_bytes().to_vec(), value.as_encoded_bytes().to_vec()))
        .collect();
    env.sort();
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts() -> Parts {
        Parts {
            dir: b"C:/cache/pipelines/blobs-windows-v1-x".to_vec(),
            exe: [1; 32],
            translation: [2; 32],
            diagnostics: false,
            replacements: [3; 32],
            driver: Some(61664),
            blackwell: false,
            host_caps: vec![1, 1, 0, 2],
            modules: [b"d3d12.dll: C:/w/d3d12.dll".to_vec(), b"D3D12Core.dll: not loaded".to_vec()],
            env: vec![(b"LARP_X".to_vec(), b"1".to_vec())],
        }
    }

    #[test]
    fn a_module_is_identified_by_its_bytes() {
        // A replaced module with the same size and time must change this.
        let dir = std::env::temp_dir().join(format!("larp-module-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("module.dll");
        std::fs::write(&path, b"abcd").unwrap();
        let first = module_bytes(&path).unwrap();
        let before = std::fs::metadata(&path).unwrap();
        std::fs::write(&path, b"abce").unwrap();
        // The point of the test: the bytes change, the size and the time do
        // not, so the old path/size/mtime identity would not see it.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        let second = module_bytes(&path).unwrap();
        assert_ne!(first, second);
        std::fs::write(&path, b"abcd").unwrap();
        assert_eq!(first, module_bytes(&path).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_part_changes_the_identity() {
        type Flip = fn(&mut Parts);
        let flips: [(&str, Flip); 15] = [
            ("dir", |p| p.dir.push(b'2')),
            ("exe", |p| p.exe[31] ^= 1),
            ("translation settings", |p| p.translation[0] ^= 1),
            ("diagnostics", |p| p.diagnostics = true),
            ("replacements", |p| p.replacements[5] ^= 1),
            ("driver version", |p| p.driver = Some(61665)),
            ("driver unknown", |p| p.driver = None),
            ("blackwell", |p| p.blackwell = true),
            // The host capability or static sampler layout changed.
            ("samplers in part", |p| {
                p.host_caps.extend(25u32.to_le_bytes())
            }),
            ("samplers unordered", |p| p.host_caps = b"unordered".to_vec()),
            ("d3d12", |p| p.modules[0].push(b'!')),
            ("d3d12core", |p| p.modules[1] = b"D3D12Core.dll: C:/w/D3D12Core.dll".to_vec()),
            ("env value", |p| p.env[0].1 = b"2".to_vec()),
            ("env added", |p| p.env.push((b"VKD3D_CONFIG".to_vec(), b"fault".to_vec()))),
            // Length prefixes: moving a byte between parts is a change.
            ("env split", |p| p.env[0] = (b"LARP_X1".to_vec(), Vec::new())),
        ];
        let base = parts().identity();
        assert_eq!(base, parts().identity(), "deterministic");
        let mut seen = std::collections::HashSet::from([base]);
        for (name, flip) in flips {
            let mut p = parts();
            flip(&mut p);
            assert!(seen.insert(p.identity()), "{name} did not change the identity");
        }
    }

    #[test]
    fn the_environment_leaves_out_runtime_knobs() {
        let vars = [
            "LARP_PRELOAD", "LARP_PRELOAD_FLUSH_S", "LARP_KEEP_GRAPHICS_PIPELINES", "LARP_KEEP_DRAWN_PIPELINES",
            "LARP_KEEP_WORLD_LOAD", "LARP_QUAD_PREWARM", "LARP_QUAD_VARIANT_WAIT", "LARP_PIPELINE_BLOBS_MEMORY_MB",
            "LARP_PIPELINE_WAIT_MS", "LARP_PIPELINE_HOLD_PRIORITY", "LARP_WORKER_STACK_MB", "LARP_LOG",
            "LARP_LOG_FILE", "LARP_CARD_TIMES", "LARP_INPUT_SCRIPT", "LARP_WARM_MANIFEST", "LARP_DSP_REVERB",
            "LARP_SUBRENDER_WORKERS", "LARP_COPY_SLAB", "LARP_KEPT_MIPS_MB", "LARP_SHADER_SAVE", "larp_log", "PATH", "LARPX",
            "LARP_SHADER_REPLACE", "VKD3D_CONFIG", "LARP_PRELOADX", "Larp_Pipeline_Blobs",
        ];
        let env = blob_env(vars.iter().rev().map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<&[u8]> = env.iter().map(|(k, _)| k.as_slice()).collect();
        assert_eq!(names, [&b"LARP_PRELOADX"[..], b"LARP_SHADER_REPLACE", b"Larp_Pipeline_Blobs", b"VKD3D_CONFIG"]);
    }

    #[test]
    fn changing_runtime_knobs_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("LARP_TRACY_FINE", "1"),
            ("LARP_ALIAS_HEAP_MAX_MB", "256"),
            ("LARP_HITCH_DETAIL", "1"),
            ("LARP_RELEASE_SHADER_CODE", "0"),
            ("LARP_TRACY_WAIT", "10"),
            ("LARP_DSP_REVERB", "0"),
            ("LARP_SUBRENDER_WORKERS", "6"),
            ("LARP_COPY_SLAB", "0"),
            ("LARP_KEPT_MIPS_MB", "48"),
            ("LARP_COPY_ENHANCED_BARRIER", "0"),
            ("LARP_COPY_ENHANCED_BARRIER", "1"),
            ("LARP_SHADER_SAVE", "shader-dumps"),
            ("LARP_CROWD_DENSITY", "50"),
            ("LARP_TRAFFIC_DENSITY", "50"),
            ("LARP_DESCRIPTOR_STRIPES", "0"),
            ("LARP_DESCRIPTOR_STRIPES", "1"),
            ("LARP_OPT_SKIP_UNTOUCHED_LISTS", "0"),
            ("LARP_OPT_SKIP_UNTOUCHED_LISTS", "1"),
            ("LARP_REFUSAL_PARK", "1"),
            ("LARP_FG_MIDFRAME", "0"),
            ("LARP_XESS_PATH", "runtime-intel"),
            ("LARP_XESS_FG", "2"),
            ("LARP_ALIAS_INIT", "1"),
            ("LARP_ALIAS_OWN", "9,10,23,24,26,27,90"),
            ("LARP_ALIAS_SYNC", "1"),
            ("LARP_CAPTURE_FRAMES", "80"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
    }

    #[test]
    fn placedrt_switch_keeps_the_warm_manifest() {
        let base = parts();
        let identity = base.identity();
        let bytes = encode(&identity, vec![(name(1), name(2))]);
        for value in ["0", "1"] {
            let mut run = base.clone();
            let key = crate::placedrt::SWITCH;
            run.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            assert_eq!(run.identity(), identity, "{key}={value}");
            let entries = decode(&bytes, &run.identity()).expect("placed RTs reuse the warm manifest");
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
    }

    /// The launchers' input mapping and button prompts (and the mouse and
    /// driving knobs they also set) are read only by `larp_hle`'s input
    /// module and the host's window, so switching launcher - keyboard/mouse
    /// to a pad, keys to xbox prompts - keeps the warm manifest, where it
    /// used to throw it away and describe every drawn pipeline again.
    #[test]
    fn input_mapping_and_prompts_keep_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("LARP_CONTROLS", "mnk"),
            ("LARP_CONTROLS", "pad"),
            ("LARP_PROMPTS", "keys"),
            ("LARP_PROMPTS", "xbox"),
            ("LARP_PROMPTS", "playstation"),
            ("LARP_MOUSE_CAMERA", "direct"),
            ("LARP_KEYBOARD_DRIVING", "1"),
            ("LARP_VEHICLE_AUTO_CENTER", "0"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key}={value} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
        // A description input still changes the identity.
        let mut changed = base.clone();
        changed.env.extend(blob_env(
            [("LARP_SHADER_REPLACE", "1")].into_iter().map(|(k, v)| (OsString::from(k), OsString::from(v))),
        ));
        assert!(decode(&bytes, &changed.identity()).is_none());
    }

    /// The stall, stack-dump and watchdog switches only change what a run
    /// reports or whether the title's watchdog may end it, so turning one on
    /// for a diagnostic run keeps the normal run's manifest, and the other
    /// way round. A description input still changes the identity.
    #[test]
    fn diagnostic_switches_keep_the_warm_manifest() {
        let with = |extra: Option<(&str, &str)>| {
            let mut p = parts();
            let vars = [("LARP_SHADER_REPLACE", "1")].into_iter().chain(extra);
            p.env = blob_env(vars.map(|(k, v)| (OsString::from(k), OsString::from(v))));
            p.identity()
        };
        let base = with(None);
        for (key, value) in [
            ("LARP_STALL_S", "20"),
            ("LARP_STALL_S", "0"),
            ("LARP_STACKS", "10,60"),
            ("LARP_STACKS_AT_KILL", "1"),
            ("LARP_DS_HAPTICS", "0"),
            ("LARP_DS_HAPTICS", "1"),
            ("LARP_TITLE_WATCHDOG", "0"),
            ("LARP_DSTORAGE_SIDE_BY_SIDE", "0"),
            ("LARP_RAIN_RANGE", "0"),
            ("LARP_RAIN_RANGE", "1"),
        ] {
            assert_eq!(with(Some((key, value))), base, "{key}={value} changed the identity");
        }
        assert_ne!(with(Some(("LARP_RESOLUTION", "3840x2160"))), base);
    }

    /// A test harness gives each run its own script file; the path is no input
    /// of a blob's name, so a run with another path still reads the manifest.
    /// Only that name is left out: a longer one still changes the identity.
    #[test]
    fn changing_the_input_script_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for key in ["LARP_INPUT_SCRIPT", "Larp_Input_Script"] {
            for path in ["C:/runs/a/input.route", "C:/runs/b/input.route", ""] {
                let mut scripted = base.clone();
                scripted.env.extend(blob_env([(OsString::from(key), OsString::from(path))].into_iter()));
                let entries = decode(&bytes, &scripted.identity())
                    .unwrap_or_else(|| panic!("{key}={path:?} invalidated the manifest"));
                assert_eq!(entries.get(&name(1)), Some(&name(2)));
            }
        }
        let mut longer = base.clone();
        longer
            .env
            .extend(blob_env([(OsString::from("LARP_INPUT_SCRIPT_2"), OsString::from("x"))].into_iter()));
        assert!(decode(&bytes, &longer.identity()).is_none(), "a longer name changes the identity");
    }

    /// No runtime knob, by name or prefix, leaves out of the identity a
    /// variable a blob's name follows from: the translator's switches, the
    /// shader replacements, or the blobs' own switch.
    #[test]
    fn runtime_knobs_never_name_a_description_input() {
        let inputs = larp_shader::SWITCHES
            .iter()
            .chain(larp_shader::LATER_SWITCHES)
            .copied()
            .chain(["LARP_SHADER_REPLACE", "LARP_PIPELINE_BLOBS"]);
        for input in inputs {
            assert!(affects_blobs(OsStr::new(input)), "{input} is left out of the identity");
            assert!(!RUNTIME_ONLY.contains(&input), "{input} is listed as runtime-only");
        }
        for &knob in RUNTIME_ONLY {
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
        for place in PLACES {
            assert!(!affects_blobs(OsStr::new(place)), "{place}");
        }
        // Whole names only: a longer name that starts with one still counts.
        assert!(affects_blobs(OsStr::new("LARP_INPUT_SCRIPT_2")));
        assert!(affects_blobs(OsStr::new("LARP_CAPTURE_WORLD")));
    }

    /// A run with its data, captures and input script somewhere else (as a
    /// test harness or a second install does) keeps the manifest.
    #[test]
    fn moving_larps_own_folders_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let mut moved = base.clone();
        moved.env.extend(blob_env(
            [
                ("LARP_DATA_DIR", "D:\\runs\\a\\data"),
                ("LARP_CAPTURE", "\"D:\\runs\\a\\cap\""),
                ("LARP_INPUT_SCRIPT", "0:A;3:A"),
                ("LARP_DLSS_PATH", "D:\\dlss"),
            ]
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
        ));
        let entries = decode(&bytes, &moved.identity()).expect("a folder invalidated the manifest");
        assert_eq!(entries.get(&name(1)), Some(&name(2)));
        // A shader replacement folder still does.
        let mut replaced = base.clone();
        replaced.env.extend(blob_env([(OsString::from("LARP_SHADER_REPLACE"), OsString::from("D:\\r"))].into_iter()));
        assert!(decode(&bytes, &replaced.identity()).is_none());
    }

    fn name(n: u8) -> [u8; 16] {
        [n; 16]
    }


    #[test]
    fn the_file_round_trips_and_rejects_torn_or_wrong_contents() {
        let identity = [7u8; IDENTITY];
        let entries = vec![(name(1), name(2)), (name(3), name(4)), (name(5), name(6))];
        let bytes = encode(&identity, entries.clone());
        assert_eq!(bytes.len(), HEADER + 3 * RECORD + 16);
        assert_eq!(decode(&bytes, &identity), Some(entries.iter().copied().collect()));
        assert_eq!(bytes, encode(&identity, entries.iter().rev().copied().collect()));
        assert_eq!(decode(&bytes, &[8u8; IDENTITY]), None);
        assert_eq!(decode(&bytes[..bytes.len() - 1], &identity), None);
        assert_eq!(decode(&[0; HEADER], &identity), None);
        assert_eq!(decode(&vec![0; MAX_FILE_BYTES + 1], &identity), None);
        let mut damaged = bytes.clone();
        damaged[HEADER + 21] ^= 1;
        assert_eq!(decode(&damaged, &identity), None);
        assert_eq!(decode(&encode(&identity, vec![entries[0]; 2]), &identity), None);

        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-manifest-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        write_whole(&path, &bytes).unwrap();
        let empty = encode(&identity, Vec::new());
        write_whole(&path, &empty).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), empty);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stale_probe_cannot_remove_a_newer_hint() {
        let blob = "fedcba9876543210fedcba9876543210";
        assert_eq!(hex16(blob).map(|b| to_hex(&b)).as_deref(), Some(blob));
        assert_eq!(hex16("fedcba9876543210FEDCBA9876543210"), None);
        let mut entries = Entries::new();
        assert!(note_into(&mut entries, name(1), name(2)));
        assert!(!note_into(&mut entries, name(1), name(2)));
        assert!(note_into(&mut entries, name(1), name(3)));
        assert!(!forget_from(&mut entries, name(1), name(2)));
        assert!(forget_from(&mut entries, name(1), name(3)));
        assert!(entries.is_empty());
    }

    #[test]
    fn the_switch_reads_off_verify_and_on() {
        let mode = |value: Option<&str>| parse_mode(value.map(OsStr::new));
        for off in ["0", "off", "OFF", " false ", "no", "No", "0\r"] {
            assert_eq!(mode(Some(off)), Mode::Off, "{off:?}");
        }
        assert_eq!(mode(Some("verify")), Mode::Verify);
        assert_eq!(mode(Some(" Verify")), Mode::Verify);
        for on in ["1", "on", "TRUE", "yes"] {
            assert_eq!(mode(Some(on)), Mode::On, "{on:?}");
        }
        for off in [None, Some(""), Some(" "), Some("2"), Some("disabled"), Some("verify-all")] {
            assert_eq!(mode(off), Mode::Off, "{off:?}");
        }
    }
}
