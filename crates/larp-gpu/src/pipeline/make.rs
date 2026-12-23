//! Host pipelines are made by workers, from the start on: every pipeline
//! the list of an earlier run names ([`listed`], `super::created`) and
//! every one the title creates is queued at once, and the title is kept at
//! its menu until the queue is empty ([`holding_input`]), with the count
//! across the top of the picture ([`progress`]). Translating a shader and
//! the host driver's compile take from milliseconds to seconds each, and
//! the title draws with any of its 84,000 pipelines with no word before:
//! made at the first draw, each held the title's thread for its making
//! (one run: 1,050 first uses in 19 minutes of driving, 809 made by
//! title threads).
//!
//! A draw or dispatch whose pipeline is still not made (a first run has no
//! list, and the title creates its second batch 23 s before its world)
//! asks for it ahead of the queue and waits ([`ready`]).
//!
//! By default, a graphics pipeline made before any draw asked for it is released as
//! soon as it is made ([`Pending::make`]): what its making leaves is its
//! cached blob on disk (`super::blobs`), compiled if the host had none or
//! refused the one it had, and the first draw with it makes it again from
//! that blob, in milliseconds, on the thread that asks ([`claim`]). Kept
//! alive, each of the 95,000 held its own cache of the driver's code and
//! its SPIR-V in the host's memory for the whole run (11.7 GB resident in
//! one run, the size of the blobs on disk), for the few thousand a
//! session draws with. Set `keep_graphics_pipelines = on` or
//! `LARP_KEEP_GRAPHICS_PIPELINES=1` to retain those pipelines through first use.
//!
//! A compute pipeline is kept from its making on, as the title holds its
//! own: it creates each of its few thousand before its world. They are the
//! slowest to make again from a blob, a thread that dispatches with one not
//! made makes it itself, and a dispatch dropped meanwhile loses what later
//! passes and frames read ([`Pending::lasting`]). With `LARP_DEFER_CACHED_COMPUTE=1`
//! and a supported title watchdog, an existing cached compute pipeline is
//! loaded on first dispatch. Newly compiled compute pipelines stay resident.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    graphics: Option<Arc<GraphicsState>>,
    queue_state: AtomicU8,
    made: OnceLock<Option<HostPipeline>>,
    /// Whether a shader belongs to a culling chain, scanned once: [`Pending::culls`] runs per draw.
    culls: OnceLock<bool>,
    /// What identifies it across runs (shader containers and state).
    key: String,
    /// The frame a draw or dispatch first asked for it in ([`first_ask`]).
    asked: AtomicU64,
    /// One past the latest frame that timed out in the graphics wait budget.
    /// A later frame gets its own budget. Compute, bakes and culling still wait.
    budget_dropped_through: AtomicU64,
    /// Time of the title's first creation, for the opt-in wait trace.
    created_ms: AtomicU64,
    /// It was made with nothing asking for it and released
    /// ([`Pending::make`]): the title's creation of it queues it no more
    /// ([`queue`]), the first draw or dispatch with it does.
    warmed: AtomicBool,
    /// A list bound it before any draw or dispatch with it asked ([`ask_ahead`]): kept once
    /// made, as an asked one is.
    ahead: AtomicBool,
    /// This compute pipeline occupies an unused lookahead slot.
    compute_lookahead: AtomicBool,
    /// A bounded gameplay preparation ticket, released by the thread that makes it.
    measured_play_disk: AtomicBool,
    /// A compute dependency observed in a previous map entry.
    entry_compute: AtomicU16,
    /// This post-gameplay graphics pipeline occupies an unused lookahead slot.
    graphics_lookahead: AtomicBool,
    /// The startup lookahead may load a cached PSO only until asked.
    startup_cached_shadow: AtomicBool,
    offered_for_lookahead: AtomicBool,
    /// Draws and dispatches dropped while it was being made: how many, the
    /// first and the last frame ([`note_dropped`]).
    #[cfg(feature = "diagnostics")]
    dropped: Mutex<Option<(u64, u64, u64)>>,
    /// The quad mask variant of this one's pipeline ([`Pending::quad_of`]),
    /// made with its graphics state.
    base: Option<Arc<Pending>>,
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let description = graphics.as_deref().map(GraphicsState::describe);
        let key = key_for_description(
            shaders.iter().map(|s| (s.stage, s.hash.as_str())),
            description.as_deref().unwrap_or_default(),
        );
        let graphics = graphics.zip(description)
            .map(|(state, description)| GraphicsState::share(state, &description));
        Pending {
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            culls: OnceLock::new(),
            key,
            asked: AtomicU64::new(u64::MAX),
            budget_dropped_through: AtomicU64::new(0),
            created_ms: AtomicU64::new(0),
            warmed: AtomicBool::new(false),
            ahead: AtomicBool::new(false),
            compute_lookahead: AtomicBool::new(false),
            measured_play_disk: AtomicBool::new(false),
            entry_compute: AtomicU16::new(0),
            graphics_lookahead: AtomicBool::new(false),
            startup_cached_shadow: AtomicBool::new(false),
            offered_for_lookahead: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            base: None,
        }
    }

    /// What the quad mask variant of `base`'s host pipeline is made from
    /// (`super::quad_pipeline`): the same shaders and graphics state, and a key
    /// of its own.
    pub(crate) fn quad_of(base: &Arc<Pending>) -> Pending {
        Pending {
            shaders: base.shaders.clone(),
            graphics: None,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            culls: OnceLock::new(),
            key: quad_key(&base.key),
            asked: AtomicU64::new(u64::MAX),
            budget_dropped_through: AtomicU64::new(0),
            created_ms: AtomicU64::new(0),
            warmed: AtomicBool::new(false),
            ahead: AtomicBool::new(false),
            compute_lookahead: AtomicBool::new(false),
            measured_play_disk: AtomicBool::new(false),
            entry_compute: AtomicU16::new(0),
            graphics_lookahead: AtomicBool::new(false),
            startup_cached_shadow: AtomicBool::new(false),
            offered_for_lookahead: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            base: Some(base.clone()),
        }
    }

    /// What identifies it across runs ([`key_of`]).
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Makes the host pipeline, and keeps it if it is a compute pipeline,
    /// if a draw has asked for it or if it cannot be made (which is kept
    /// as the answer); a graphics pipeline nothing has asked for is
    /// released, its blob on disk, and stands as not queued again. That
    /// choice is made under the queue's lock, where a first ask queues it
    /// ([`start`]): an ask before the choice is seen by it, and one after
    /// finds the pipeline not queued.
    fn make(&self, may_defer: bool) {
        let disk_ticket = self.measured_play_disk.swap(false, Ordering::AcqRel);
        self.catch_make(disk_ticket, || self.make_inner(may_defer, disk_ticket));
        if disk_ticket {
            MEASURED_PLAY_DISK_ACTIVE.store(false, Ordering::Release);
            tracing::info!(
                pipeline = %self.key,
                disk_ready = self.warmed.load(Ordering::Relaxed),
                resident = self.made.get().is_some_and(Option::is_some),
                "LX pipelines: measured gameplay disk job completed",
            );
            if let Some(progress) = COMPUTE_PROGRESS_THREAD.get() {
                progress.unpark();
            }
        }
        if crate::shader_cache::prepare::active()
            && match self.made.get() {
                Some(made) => made.is_none(),
                None => !self.warmed.load(Ordering::Relaxed),
            }
        {
            crate::shader_cache::prepare::failed();
        }
    }

    /// A translator panic must not kill a worker or leave WAITING permanently elevated.
    /// The caller still accounts for this pipeline after this returns.
    fn catch_make(&self, retry_unasked: bool, make: impl FnOnce()) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).is_ok() {
            return;
        }
        if retry_unasked && self.defer_compile_if_unasked() {
            tracing::warn!(pipeline = %self.key, "LX pipelines: optional disk job panicked, retry on demand");
            return;
        }
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let unavailable = if self.made.get().is_some() {
            matches!(self.made.get(), Some(None))
        } else {
            self.made.set(None).is_ok()
        };
        done.notify_all();
        tracing::error!(pipeline = %self.key, unavailable, "pipeline: making panicked");
    }

    fn make_inner(&self, may_defer: bool, disk_ticket: bool) {
        if self.made.get().is_some() {
            return;
        }
        if let Some(why) = left_out(&self.shaders) {
            tracing::info!(pipeline = %self.key, reason = why, "pipeline: left out");
            let _ = self.made.set(None);
            trace_replay(self, "excluded");
            self.release_compute_lookahead();
            self.release_graphics_lookahead();
            std::sync::atomic::fence(Ordering::SeqCst);
            notify_done();
            return;
        }
        let host = || match &self.base {
            None => HostPipeline::new(&self.shaders, self.graphics.as_deref(), false),
            Some(base) => {
                let made = HostPipeline::new(&self.shaders, base.graphics.as_deref(), true);
                if let Some(p) = &made {
                    tracing::debug!(shaders = ?self.shaders, pixel_stage_added = p.quad_stage, "quad mask variant: made");
                    #[cfg(feature = "diagnostics")]
                    crate::draw::quad_variant_made(p.quad_stage);
                }
                made
            }
        };
        // A graphics pipeline nothing has asked for is made only for its
        // blob (released below), so not at all when its blob is there
        // already: at a start after the
        // first, the listed ones were all read and created from their blobs
        // and released again, 102,687 in 43 to 47 s of the menu's hold
        // (two runs: 17 GB of blobs read). A draw asking for it
        // since makes it now; one asking later finds it released.
        let compute = self.computes();
        let keep_drawn = keep_drawn_pipeline(self);
        let keep_resident = compute
            || keep_graphics_pipelines()
            || keep_drawn
            || self.graphics_lookahead.load(Ordering::Acquire);
        // A cached compute pipeline can be deferred only when dispatch waits for it.
        static DEFER_COMPUTE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            std::env::var("LARP_DEFER_CACHED_COMPUTE").as_deref() == Ok("1")
        });
        let defer_cached_compute = compute
            && !keep_drawn
            && !self.compute_lookahead.load(Ordering::Acquire)
            && *DEFER_COMPUTE
            && HEARTBEAT.load(Ordering::Relaxed) != 0
            && waits_for_all();
        let disk_only = disk_ticket && self.unasked();
        let keep_when_cached = keep_resident && !defer_cached_compute && !disk_only;
        let warming = self.needs_blob_only(keep_when_cached);
        let speculative = may_defer
            && self.unasked()
            && self.shaders.iter().map(|s| s.container.len()).sum::<usize>() >= HEAVY_CONTAINER_BYTES;
        use super::blobs::{BuildSkip, with_build_options, with_manifest_build};
        use super::blobs::WarmBlob;
        use super::manifest::Mode;
        let mode = if warming && !compute && self.base.is_none() {
            super::manifest::mode()
        } else {
            Mode::Off
        };
        let manifest_key = (mode != Mode::Off).then(|| self.warm_manifest_key());
        let mut probe = None;
        let mut raced_valid_hint = false;
        if let Some(key) = manifest_key
            && let Some(expected) = super::manifest::expected(key)
        {
            let status = super::blobs::check_warm_blob(&expected);
            match status {
                WarmBlob::Valid => {
                    if self.release_warm_hint(keep_when_cached, mode, WarmBlob::Valid) {
                        super::manifest::SKIPPED.fetch_add(1, Ordering::Relaxed);
                        super::blobs::PASSED_OVER.fetch_add(1, Ordering::Relaxed);
                        trace_replay(self, "manifest-on-disk");
                        notify_done();
                        return;
                    }
                    raced_valid_hint = mode == Mode::On;
                }
                WarmBlob::Missing | WarmBlob::Damaged => super::manifest::forget(key, &expected),
                WarmBlob::Unchecked => {}
            }
            probe = Some((expected, status));
        }
        let cached_shadow = self.startup_cached_shadow.load(Ordering::Acquire)
            && self.unasked();
        let (mut made, skipped) = if cached_shadow {
            let made = if startup_shadow_has_headroom(avail_memory_headroom()) {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::blobs::with_cached_blob(host)))
                    .unwrap_or_else(|_| {
                        tracing::warn!(pipeline = %self.key, "pipelines: startup cache load panicked");
                        None
                    })
            } else {
                None
            };
            (made, Some(BuildSkip::CacheOnly))
        } else if let Some(key) = manifest_key {
            // A manifest hit that raced first use goes through the required build policy.
            let unused = self.unasked() && !raced_valid_hint;
            let observed = probe.as_ref().map(|(name, status)| (name.as_str(), *status));
            let (made, skipped, described) =
                with_manifest_build(warming && unused, speculative && unused, key, observed, host);
            if mode == Mode::Verify
                && let Some((expected, WarmBlob::Valid)) = probe
                && !super::manifest::verified(&self.key, &expected, described.as_deref())
            {
                super::manifest::forget(key, &expected);
            }
            (made, skipped)
        } else {
            with_build_options(warming, speculative, host)
        };
        if made.is_none() {
            match skipped {
                Some(BuildSkip::BlobOnDisk) if self.release_if_unasked(keep_when_cached) => {
                    trace_replay(self, "disk-only");
                    notify_done();
                    return;
                }
                Some(BuildSkip::CommitBudget) if self.defer_compile_if_unasked() => {
                    let count = SPECULATIVE_DEFERRED.fetch_add(1, Ordering::Relaxed) + 1;
                    if count.is_power_of_two() {
                        tracing::info!(count, "host pipelines: expensive background compile deferred for commit headroom");
                    }
                    return;
                }
                Some(BuildSkip::CacheOnly) if self.defer_compile_if_unasked() => return,
                // First use raced the skip. This worker already owns the job.
                Some(_) => made = with_build_options(false, false, host).0,
                None => {}
            }
        }
        if made.is_none() {
            if disk_only && self.defer_compile_if_unasked() {
                return;
            }
            self.release_compute_lookahead();
            self.release_graphics_lookahead();
        }
        // A worker or the progress thread can pause retention while the driver builds.
        // A draw that asked meanwhile still wins under the queue lock in release_if_unasked.
        let always_keep = compute
            || keep_graphics_pipelines()
            || (!warming && in_world_load() && world_load_place())
            || self.graphics_lookahead.load(Ordering::Acquire);
        let keep_finished = !disk_only && retain_finished(OFFLINE_PREPARE.get().is_some(), always_keep, || {
            made.is_some()
                && retain_built_graphics(keep_drawn, &GUARDED_BUILDS, &DRAWN_COMMIT_LOW, refresh_drawn_commit_guard)
        });
        if made.is_none() || !self.release_if_unasked(keep_finished) {
            // Before it is published: a draw that finds it made then finds the
            // driver's work on it done too ([`warm_mesh`], LARP_MESH_WARM).
            if let Some(p) = made.as_ref()
                && mesh_warm_wanted(p.mesh, on_worker(), holding_input(), mesh_warm())
            {
                warm_mesh(p);
            }
            let kept = if compute { &KEPT_COMPUTE } else { &KEPT_FOR_DRAWS };
            kept.fetch_add(u64::from(made.is_some()), Ordering::Relaxed);
            let _ = self.made.set(made);
            trace_replay(self, "host-completed");
            // Full fence before reading `DONE_WAITERS` in `notify_done` so a waiter
            // that increments `DONE_WAITERS` before re-checking `self.made.get()`
            // can never miss a wakeup.
            std::sync::atomic::fence(Ordering::SeqCst);
        } else {
            RELEASED.fetch_add(1, Ordering::Relaxed);
            drop(made);
            trace_replay(self, "host-released");
        }
        notify_done();
        #[cfg(feature = "diagnostics")]
        if let Some((count, first, last)) = self.dropped.lock().unwrap_or_else(|e| e.into_inner()).take() {
            tracing::debug!(
                count,
                first,
                last,
                shaders = %self.named(),
                "pipeline: made after draws or dispatches with it were dropped while it was being made"
            );
        }
    }

    fn warm_manifest_key(&self) -> [u8; 16] {
        manifest_key(&self.key, self.shaders.iter().map(|shader| (shader.stage, shader.content_hash)))
    }

    fn release_warm_hint(&self, keep_resident: bool, mode: super::manifest::Mode, blob: super::blobs::WarmBlob) -> bool {
        mode == super::manifest::Mode::On
            && blob == super::blobs::WarmBlob::Valid
            && self.release_if_unasked(keep_resident)
    }

    /// Leaves a disk-warmed pipeline available to be queued by its first
    /// draw. An ask racing the warmup observes this change under QUEUE.
    pub(super) fn release_if_unasked(&self, keep_resident: bool) -> bool {
        if keep_resident {
            return false;
        }
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if !self.unasked() {
            return false;
        }
        self.warmed.store(true, Ordering::Relaxed);
        self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
        true
    }

    /// Retire an optional job until first use. QUEUE serializes this with
    /// requests: one that already reached the queue needs a compile here,
    /// and a later request can put this pipeline straight into REQUESTED.
    fn defer_compile_if_unasked(&self) -> bool {
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if !self.unasked() {
            return false;
        }
        self.release_compute_lookahead();
        self.release_graphics_lookahead();
        self.queue_state.store(DEFERRED_COMPILE, Ordering::Relaxed);
        true
    }

    /// No draw or dispatch asked for it, and no list bound it ahead of one.
    fn unasked(&self) -> bool {
        self.asked.load(Ordering::Relaxed) == u64::MAX && !self.ahead.load(Ordering::Relaxed)
    }

    pub(super) fn needs_blob_only(&self, keep_resident: bool) -> bool {
        !keep_resident && self.unasked()
    }

    fn release_compute_lookahead(&self) -> bool {
        if !self.compute_lookahead.swap(false, Ordering::AcqRel) {
            return false;
        }
        let occupied = COMPUTE_LOOKAHEAD_UNUSED.fetch_sub(1, Ordering::AcqRel);
        // A real dispatch made room for another candidate. Wake only at the
        // full-to-available transition, so a burst does not wake us per PSO.
        if occupied == COMPUTE_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
            && let Some(progress) = COMPUTE_PROGRESS_THREAD.get()
        {
            progress.unpark();
        }
        true
    }

    fn release_graphics_lookahead(&self) -> bool {
        if !self.graphics_lookahead.swap(false, Ordering::AcqRel) {
            return false;
        }
        let occupied = GRAPHICS_LOOKAHEAD_UNUSED.fetch_sub(1, Ordering::AcqRel);
        if occupied == GRAPHICS_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
            && let Some(progress) = COMPUTE_PROGRESS_THREAD.get()
        {
            progress.unpark();
        }
        true
    }

    /// Whether it is a compute pipeline.
    fn computes(&self) -> bool {
        matches!(self.shaders.as_slice(), [only] if only.stage == "compute")
    }

    /// Shared shader containers stay alive in the registry. Quad-mask
    /// variants use a separate pixel program from the same container.
    fn stage_keys(&self) -> impl Iterator<Item = usize> + '_ {
        let quad = self.base.is_some();
        self.shaders.iter().map(move |shader|
            Arc::as_ptr(shader) as usize | usize::from(quad && shader.stage == "pixel")
        )
    }


    /// Whether what a draw or dispatch with it would have written can be
    /// lost for good when it is dropped ([`wait_lasting`]): a dispatch's
    /// results are read by later passes and frames, and the title's
    /// decoration bake draws its characters' skin once, while it loads.
    fn lasting(&self) -> bool {
        self.computes()
            || self.shaders.iter().any(|s| crate::draw::BAKE_PIXEL_SHADERS.contains(&s.hash.as_str()))
    }

    /// Whether a draw with it feeds the title's culling chain, so it is not
    /// left to the opt-in wait budget (its dispatches are [`Pending::lasting`]
    /// already). A quad variant keeps the budget: its base draws meanwhile.
    fn culls(&self) -> bool {
        self.base.is_none() && *self.culls.get_or_init(|| self.shaders.iter().any(|s| in_culling_chain(s.stage, &s.container)))
    }

    /// Its shaders with the title's names for them, from their containers
    /// (diagnostics).
    #[cfg(feature = "diagnostics")]
    fn named(&self) -> String {
        let named: Vec<String> = self
            .shaders
            .iter()
            .map(|s| format!("{} {} {}", s.stage, s.hash, entry_name(&s.container).unwrap_or("?")))
            .collect();
        named.join(", ")
    }
}

/// What identifies a title pipeline across runs: its shaders, by stage and
/// container hash, and all its graphics state holds.
pub(crate) fn key_of<'a>(shaders: impl Iterator<Item = (&'a str, &'a str)>, graphics: Option<&GraphicsState>) -> String {
    let description = graphics.map(GraphicsState::describe);
    key_for_description(shaders, description.as_deref().unwrap_or_default())
}

fn key_for_description<'a>(shaders: impl Iterator<Item = (&'a str, &'a str)>, description: &str) -> String {
    let mut key = blake3::Hasher::new();
    for (stage, hash) in shaders {
        key.update(stage.as_bytes());
        key.update(hash.as_bytes());
    }
    key.update(description.as_bytes());
    key.finalize().to_hex()[..32].to_owned()
}

/// Extend the recipe's key with the full container digests without changing
/// the catalogue or the normal PSO cache's key.
fn manifest_key(recipe: &str, shaders: impl Iterator<Item = (&'static str, blake3::Hash)>) -> [u8; 16] {
    let mut hash = blake3::Hasher::new();
    hash.update(&(recipe.len() as u64).to_le_bytes());
    hash.update(recipe.as_bytes());
    for (stage, content) in shaders {
        hash.update(&(stage.len() as u64).to_le_bytes());
        hash.update(stage.as_bytes());
        hash.update(content.as_bytes());
    }
    hash.finalize().as_bytes()[..16].try_into().expect("a 128-bit prefix")
}

/// The title's name of a shader (`PS_<name>_<hash>_Wrapped`), as its
/// container holds it.
fn entry_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = container.windows(END.len()).position(|w| w == END)? + END.len();
    let start = container[..end]
        .iter()
        .rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&container[start..end]).ok()
}

/// Whether a compute or pixel program builds the depth pyramid, resets the
/// culling counts or writes the visibility that indirect mesh dispatches
/// read: a draw dropped from that chain leaves another frame's counts.
fn in_culling_chain(stage: &str, container: &[u8]) -> bool {
    const PARTS: [&str; 10] = [
        "DepthPyramid",
        "DownsampleMinDepth",
        "HiZ",
        "Hiz",
        "BatchCull",
        "CullMeshlets",
        "CulledMeshlet",
        "BatchCSCull",
        "BatchNoCull",
        "CullMaskPass",
    ];
    // Only these stages can match; the others' containers are not scanned.
    if !matches!(stage, "compute" | "pixel") {
        return false;
    }
    let Some(name) = entry_name(container).and_then(|n| n.strip_suffix("_Wrapped")) else { return false };
    let bare = match name.rsplit_once('_') {
        Some((head, hash)) if hash.len() == 8 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => head,
        _ => name,
    };
    matches!(stage, "compute" | "pixel") && (bare == "CS_Visibility" || PARTS.iter().any(|part| bare.contains(part)))
}

/// A draw or dispatch with `p` was dropped while it was being made
/// (diagnostics): its first such drop is said at once, with the shaders'
/// names; how many there were, and in which frames, when it is made. (The
/// frame lines' counts of drops by reason cover one second in five.)
#[cfg(feature = "diagnostics")]
pub(crate) fn note_dropped(p: &Pending) {
    let frame = crate::frame::current();
    let mut dropped = p.dropped.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((count, _, last)) = dropped.as_mut() {
        *count += 1;
        *last = frame;
        return;
    }
    *dropped = Some((1, frame, frame));
    drop(dropped);
    tracing::debug!(
        frame,
        lasting = p.lasting(),
        shaders = %p.named(),
        "pipeline: a draw or dispatch dropped while it is being made (the first with this pipeline)"
    );
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

static KEEP_GRAPHICS_PIPELINES: OnceLock<bool> = OnceLock::new();

// The resident gameplay run reached about 65 GiB of process private commit.
// Warn about comparable workloads at startup without imposing a hard limit.
const STARTUP_COMMIT_HEADROOM_BYTES: u64 = 64 << 30;
const LOW_COMMIT_HEADROOM_BYTES: u64 = 8 << 30;
/// Stop retaining additional previously-drawn graphics pipelines once Windows
/// commit headroom drops below 4 GiB so 16-32 GiB PCs cannot OOM.
const DRAWN_LOW_COMMIT_HEADROOM_BYTES: u64 = 4 << 30;
const DRAWN_COMMIT_CHECK_STRIDE: u64 = 64;
const COMMIT_SAMPLE_INTERVAL: Duration = Duration::from_secs(30);

static GUARDED_BUILDS: AtomicU64 = AtomicU64::new(0);
static DRAWN_COMMIT_LOW: AtomicBool = AtomicBool::new(false);
static DRAWN_COMMIT_WARNED: AtomicBool = AtomicBool::new(false);

fn parse_keep_drawn_pipelines(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    })
}

static KEEP_DRAWN_ENABLED: OnceLock<bool> = OnceLock::new();

fn keep_drawn_pipelines_enabled() -> bool {
    *KEEP_DRAWN_ENABLED.get_or_init(|| {
        let preload = preload_asked(std::env::var("LARP_PRELOAD").ok().as_deref());
        let drawn = preload_drawn(std::env::var("LARP_PRELOAD").ok().as_deref());
        (!preload || drawn) && parse_keep_drawn_pipelines(std::env::var("LARP_KEEP_DRAWN_PIPELINES").ok().as_deref())
    })
}

const EXTRA_STALL_MIN_RAM_BYTES: u64 = 8 << 30;
const EXTRA_STALL_MIN_VRAM_BYTES: u64 = 1536 << 20;
const EXTRA_STALL_MIN_COMMIT_BYTES: u64 = 8 << 30;

fn extra_stall_prefetch_slots_for(
    on_demand: bool,
    available_ram: Option<u64>,
    vram_headroom: Option<u64>,
    commit_headroom: Option<u64>,
) -> usize {
    let roomy = on_demand
        && available_ram.is_some_and(|bytes| bytes >= EXTRA_STALL_MIN_RAM_BYTES)
        && vram_headroom.is_some_and(|bytes| bytes >= EXTRA_STALL_MIN_VRAM_BYTES)
        && commit_headroom.is_some_and(|bytes| bytes >= EXTRA_STALL_MIN_COMMIT_BYTES);
    if roomy { 64 } else { 0 }
}

pub(super) fn extra_stall_prefetch_slots() -> usize {
    static EXTRA: OnceLock<usize> = OnceLock::new();
    *EXTRA.get_or_init(|| {
        extra_stall_prefetch_slots_for(
            play_on_demand(),
            crate::host::available_physical_ram(),
            crate::host::host()
                .and_then(crate::host::Host::video_memory)
                .map(|[budget, used, ..]| budget.saturating_sub(used)),
            SystemCommit::sample().map(|commit| commit.headroom()),
        )
    })
}

/// Below this much Windows commit headroom (RAM and page file left) the extra
/// pipeline workers, all but the first two, take no more work until it is
/// back over [`COMMIT_RESUME_BYTES`]: each compile takes the driver's memory,
/// and a PC with a small page file ran out of it at the menu (AURA, 11/12).
const COMMIT_PAUSE_BYTES: u64 = 2 << 30;
const COMMIT_RESUME_BYTES: u64 = 3 << 30;
/// How often the extra workers look at the headroom: the sample walks the
/// system's processes, too slow for every pipeline.
const COMMIT_PAUSE_SAMPLE: Duration = Duration::from_millis(250);

static COMMIT_PAUSED: AtomicBool = AtomicBool::new(false);

/// Whether the extra workers wait now ([`COMMIT_PAUSE_BYTES`]).
fn commit_paused() -> bool {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let paused = COMMIT_PAUSED.load(Ordering::Relaxed);
    {
        let Ok(mut last) = LAST.try_lock() else { return paused };
        if last.is_some_and(|at| at.elapsed() < COMMIT_PAUSE_SAMPLE) {
            return paused;
        }
        *last = Some(Instant::now());
    }
    let Some(commit) = SystemCommit::sample() else { return paused };
    let now = commit_pause_next(paused, commit.headroom());
    if now != paused {
        COMMIT_PAUSED.store(now, Ordering::Relaxed);
        tracing::info!(
            paused = now,
            headroom_mib = commit.headroom() >> 20,
            limit_mib = commit.limit >> 20,
            "pipelines: the extra workers {} (Windows commit headroom; raise the page file if this repeats)",
            if now { "wait, under 2 GiB of RAM and page file left" } else { "go on, over 3 GiB left again" }
        );
    }
    now
}

/// [`commit_paused`]'s step: paused below 2 GiB, going on again over 3 GiB.
fn commit_pause_next(paused: bool, headroom: u64) -> bool {
    if paused { headroom < COMMIT_RESUME_BYTES } else { headroom < COMMIT_PAUSE_BYTES }
}

fn drawn_commit_headroom_low(headroom_bytes: u64) -> bool {
    headroom_bytes < DRAWN_LOW_COMMIT_HEADROOM_BYTES
}

/// Count only candidates subject to the commit guard. An ordinary draw on every
/// stride boundary of the overall graphics counter used to suppress every sample.
fn retain_built_graphics(
    guarded: bool,
    builds: &AtomicU64,
    low: &AtomicBool,
    refresh: impl FnOnce(),
) -> bool {
    if !guarded || low.load(Ordering::Relaxed) {
        return false;
    }
    let previous = builds.fetch_add(1, Ordering::Relaxed);
    if previous % DRAWN_COMMIT_CHECK_STRIDE == DRAWN_COMMIT_CHECK_STRIDE - 1 {
        refresh();
    }
    !low.load(Ordering::Relaxed)
}

/// Explicit preparation only needs the blobs. A concurrent draw still
/// keeps its PSO through the queue-locked first-use check.
fn retain_finished(preparing: bool, always_keep: bool, keep_drawn: impl FnOnce() -> bool) -> bool {
    !preparing && (always_keep || keep_drawn())
}

fn refresh_drawn_commit_guard() {
    if DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        return;
    }
    if let Some(commit) = SystemCommit::sample()
        && drawn_commit_headroom_low(commit.headroom())
    {
        DRAWN_COMMIT_LOW.store(true, Ordering::Relaxed);
        if !DRAWN_COMMIT_WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                used_mib = commit.used >> 20,
                limit_mib = commit.limit >> 20,
                headroom_mib = commit.headroom() >> 20,
                floor_mib = DRAWN_LOW_COMMIT_HEADROOM_BYTES >> 20,
                "pipelines: Windows commit headroom fell below 4 GiB; pausing drawn-pipeline retention to avoid OOM"
            );
        }
    }
}

// Leave a gap between pausing and resuming so the policy does not flap.
const DRAWN_COMMIT_RESUME_BYTES: u64 = DRAWN_LOW_COMMIT_HEADROOM_BYTES + (2 << 30);

fn can_resume_drawn_pipeline_retention(headroom: u64) -> bool {
    headroom >= DRAWN_COMMIT_RESUME_BYTES
}

/// Recheck once per frame report while the early-retention guard is set.
pub(crate) fn recover_drawn_pipeline_retention() {
    if DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        && let Some(commit) = SystemCommit::sample()
        && can_resume_drawn_pipeline_retention(commit.headroom())
        && DRAWN_COMMIT_LOW.swap(false, Ordering::Relaxed)
    {
        tracing::info!(
            headroom_mib = commit.headroom() >> 20,
            "pipelines: Windows commit headroom recovered; drawn-pipeline retention resumes"
        );
    }
}

fn drawn_before(key: &str) -> bool {
    static DRAWN: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    DRAWN
        .get_or_init(|| {
            let (drawn, prioritized) = super::created::drawn(play_on_demand());
            if prioritized != 0 {
                tracing::info!(prioritized, "LX pipelines: slow graphics prioritized within the existing cap");
            }
            tracing::info!(
                count = drawn.len(),
                "LX pipelines: bounded prefetch for previously drawn graphics pipelines (LARP_KEEP_DRAWN_PIPELINES=0 to disable)"
            );
            drawn
        })
        .contains(key)
}

fn keep_drawn_pipeline(p: &Pending) -> bool {
    if !keep_drawn_pipelines_enabled() {
        return false;
    }
    static SAMPLED: std::sync::Once = std::sync::Once::new();
    SAMPLED.call_once(refresh_drawn_commit_guard);
    if DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        return false;
    }
    if p.computes() {
        super::used::slow_compute_wanted(p.key())
    } else {
        drawn_before(p.key()) || super::used::wanted(p.key())
    }
}

/// Sets the startup policy before any host pipelines are created.
pub fn configure_graphics_pipeline_residency(keep: bool) {
    if KEEP_GRAPHICS_PIPELINES.set(keep).is_ok() {
        tracing::info!(keep_graphics_pipelines = keep, "pipelines: graphics pipeline residency");
        if keep {
            if let Some(commit) = SystemCommit::sample() {
                commit.report(STARTUP_COMMIT_HEADROOM_BYTES, "startup");
            } else {
                tracing::warn!("resident graphics pipelines: could not read Windows system commit");
            }
        }
    }
}

fn keep_graphics_pipelines() -> bool {
    KEEP_GRAPHICS_PIPELINES.get().copied().unwrap_or(false)
}

pub(crate) struct SystemCommit {
    used: u64,
    limit: u64,
}

impl SystemCommit {
    pub(crate) fn sample() -> Option<Self> {
        let (used, limit) = crate::host::system_commit()?;
        Some(Self { used, limit })
    }

    pub(crate) fn headroom(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    fn report(&self, threshold: u64, phase: &str) {
        let used_mib = self.used >> 20;
        let limit_mib = self.limit >> 20;
        let headroom_mib = self.headroom() >> 20;
        if self.headroom() < threshold {
            tracing::warn!(
                phase, used_mib, limit_mib, headroom_mib,
                warning_below_mib = threshold >> 20,
                "resident graphics pipelines: Windows commit headroom is low. Close other apps, check the Windows page file, or disable pipeline retention and restart."
            );
        } else {
            tracing::info!(phase, used_mib, limit_mib, headroom_mib, "resident graphics pipelines: Windows system commit");
        }
    }
}

/// Graphics pipelines kept for draws, including those retained at warmup, compute
/// pipelines (all kept), and the graphics pipelines released as soon as
/// made because nothing had asked ([`Pending::make`]).
static KEPT_FOR_DRAWS: AtomicU64 = AtomicU64::new(0);
static KEPT_COMPUTE: AtomicU64 = AtomicU64::new(0);

pub(super) fn kept() -> u64 {
    KEPT_COMPUTE.load(Ordering::Relaxed) + KEPT_FOR_DRAWS.load(Ordering::Relaxed)
}
static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());
/// Active waiters sleeping on [`DONE`], updated with `SeqCst` so
/// [`notify_done`] skips locking [`DONE`] when 0 without losing a wakeup
/// (`larpcity/larp#4037`, as `skuza-oss/vodka`).
static DONE_WAITERS: AtomicUsize = AtomicUsize::new(0);

struct DoneWaiter;
impl DoneWaiter {
    fn enter() -> Self {
        DONE_WAITERS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for DoneWaiter {
    fn drop(&mut self) {
        DONE_WAITERS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn notify_done() {
    if DONE_WAITERS.load(Ordering::SeqCst) != 0 {
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        done.notify_all();
    }
}

/// Waiting allowed per title frame, over all threads.
const WAIT_BUDGET: Duration = Duration::from_millis(500);

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    let frame = crate::frame::current();
    if p.asked.load(Ordering::Relaxed) == u64::MAX
        && p.asked.compare_exchange(u64::MAX, frame, Ordering::Relaxed, Ordering::Relaxed).is_ok()
    {
        if p.compute_lookahead.load(Ordering::Acquire) {
            let prepared = p.made.get().is_some_and(Option::is_some);
            if p.release_compute_lookahead() && prepared {
                let hits = COMPUTE_LOOKAHEAD_READY.fetch_add(1, Ordering::Relaxed) + 1;
                if hits == 1 || hits.is_multiple_of(32) {
                    tracing::info!(hits, "LX pipelines: compute ready before first dispatch");
                }
            }
        }
        if p.graphics_lookahead.load(Ordering::Acquire) {
            let prepared = p.made.get().is_some_and(Option::is_some);
            if p.release_graphics_lookahead() && prepared {
                let hits = GRAPHICS_LOOKAHEAD_READY.fetch_add(1, Ordering::Relaxed) + 1;
                if hits == 1 || hits.is_multiple_of(32) {
                    tracing::info!(hits, "LX pipelines: graphics ready before first draw");
                }
            }
        }
        if let Some(base) = &p.base {
            // The next start makes the variant with its pipeline ([`listed`]).
            super::created::note_quad(&base.key);
        }
        if !p.computes() {
            // The next start keeps it resident once made ([`drawn_before`]).
            super::created::note_drawn(&p.key);
            super::used::note(&p.key);
        }
        trace_replay(p, "first-use");
    }
    if graphics_wait_skipped(p, frame) {
        return None;
    }
    if p.made.get().is_none() {
        start(p, REQUESTED);
        if !p.lasting()
            && let Some(budget) = pipeline_wait_budget()
            && !p.culls()
        {
            wait_budgeted(p, frame, budget);
            if p.made.get().is_none() {
                skip_graphics_wait(p, frame);
            }
        } else if waits_for_all() {
            wait_for(p, frame);
        } else {
            wait(p, frame);
            if p.made.get().is_none() && p.lasting() && p.asked.load(Ordering::Relaxed) == frame {
                wait_lasting(p, frame);
            }
        }
    }
    if graphics_wait_skipped(p, frame) {
        return None;
    }
    p.made.get()?.as_ref()
}

fn graphics_wait_skipped(p: &Pending, frame: u64) -> bool {
    p.budget_dropped_through.load(Ordering::Relaxed) > frame
}

fn skip_graphics_wait(p: &Pending, frame: u64) {
    p.budget_dropped_through.fetch_max(frame.saturating_add(1), Ordering::Relaxed);
}

fn parse_wait_budget(raw: Option<&str>) -> Option<Duration> {
    let ms = raw?.trim().parse::<u64>().ok()?;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// Opt-in per-frame wait budget (`LARP_PIPELINE_WAIT_MS=<ms>`) for
/// non-lasting graphics pipelines. Unset or 0 keeps the default wait path.
fn pipeline_wait_budget() -> Option<Duration> {
    static BUDGET: OnceLock<Option<Duration>> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let budget = parse_wait_budget(std::env::var("LARP_PIPELINE_WAIT_MS").ok().as_deref());
        if let Some(d) = budget {
            tracing::info!(
                budget_ms = d.as_millis() as u64,
                "pipelines: graphics pipelines use opt-in per-frame wait budget (LARP_PIPELINE_WAIT_MS)"
            );
        }
        budget
    })
}

/// Whether a draw or dispatch whose pipeline is being made waits for it,
/// however long that takes: nothing is dropped for a pipeline that is
/// being made. On where the title's watchdog can be fed
/// ([`feed_watchdog_at`]: this build of the title); otherwise the frame's
/// budget ([`wait`]) and the waits past it ([`wait_lasting`]).
///
/// Two cold runs dropped the first frames of work the title
/// sets up once and then carries from frame to frame (hair strands, the
/// sky's and the lights' caches), and stayed wrong minutes after every
/// pipeline was made (hair broken, the scene darker); a warm run,
/// same build, dropped almost nothing and was right. A warm run's late
/// pipeline is rare (18 first drops in all of it) and costs one load or
/// compile (a tenth of a second mostly; graphics ones are made on the
/// waiting thread), so it is waited for too.
fn waits_for_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = HEARTBEAT.load(Ordering::Relaxed) != 0;
        tracing::info!(
            on,
            "pipelines: draws and dispatches wait for every pipeline being made, however long (where the title's \
             watchdog is fed)"
        );
        on
    })
}

/// The title's watchdog heartbeat (0: not known for this build).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);

/// The title's watchdog heartbeat is at `at` (`larp_loader::watchdog_heartbeat`).
pub(crate) fn feed_watchdog_at(at: usize) {
    HEARTBEAT.store(at, Ordering::Relaxed);
    feeder();
}

/// Whether the watchdog is fed for the whole run and not only while a title
/// thread waits for a pipeline: with GPU-based validation on
/// (`LARP_D3D12_GBV` with the debug layer; `crate::host`). Validation
/// patches every shader, a pipeline's first use then takes a third of a
/// second to a second with no title thread in [`wait_for`], and the
/// world's first frame outlasts the watchdog's 30 seconds (one run
/// was ended by the watchdog). A frame's time under validation
/// says nothing the watchdog should judge.
fn feeds_always() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LARP_D3D12_DEBUG").is_some()
            && std::env::var_os("LARP_D3D12_GBV").is_some()
    })
}

/// Title threads waiting in [`wait_for`] now.
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// A stretch of time in which title threads waited for pipelines
/// ([`wait_for`]), from the first wait to the last one's end with less
/// than a second between waits.
struct Episode {
    began: Instant,
    frame: u64,
    /// Library loads and compiles so far when it began, and those made by
    /// title threads ([`MADE_HERE`]).
    made: u64,
    here: u64,
    waits: u64,
    longest: Duration,
    /// When the last wait ended (`None` while one is under way).
    ended: Option<Instant>,
    /// When it was last said while under way ([`tell_episode`]).
    told: Option<Instant>,
}

static EPISODE: Mutex<Option<Episode>> = Mutex::new(None);

/// Library loads and compiles so far.
fn made_so_far() -> u64 {
    super::blobs::MADE.load(Ordering::Relaxed) + super::blobs::LOADED.load(Ordering::Relaxed)
}

/// Episodes under a second, and their milliseconds (said in the
/// "host pipelines: all made" line).
static SHORT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` until it is made: on this thread if no worker has taken
/// it, else until the worker is done. The watchdog is fed meanwhile
/// ([`feeder`]).
///
/// A compute pipeline is made here too, not put at the front of the queue
/// for a worker: in one cold run a thread that waited hid the title's next
/// dispatch, so one pipeline was made at a time (240 compute
/// pipelines, one or two in flight, 7 of the 8 workers idle). With every
/// pipeline queued at creation ([`created`]) the workers are all busy, and
/// a pipeline put at the front waited for one of them to come free; made
/// here, the title's next need is a compiler of its own beside the
/// workers. (The budgeted waits leave compute to the workers: a compile
/// can take many seconds, and those waits can end.)
fn wait_for(p: &Arc<Pending>, frame: u64) {
    let _zone = larp_tracy::zone!("pipeline: wait until made");
    feeder();
    if IN_WAIT.fetch_add(1, Ordering::Relaxed) == 0 {
        let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
        match episode.as_mut() {
            Some(e) => e.ended = None,
            None => {
                *episode = Some(Episode {
                    began: Instant::now(),
                    frame,
                    made: made_so_far(),
                    here: MADE_HERE.load(Ordering::Relaxed),
                    waits: 0,
                    longest: Duration::ZERO,
                    ended: None,
                    told: None,
                })
            }
        }
    }
    let started = Instant::now();
    let trace_lead = if *TRACE_LX_WAITS {
        let created = p.created_ms.load(Ordering::Relaxed);
        (created != 0).then(|| crate::host::now_ms().saturating_sub(created))
    } else {
        None
    };
    let claimed = claim(p);
    let here = claimed.is_some();
    if let Some(guard) = claimed {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineMake, frame);
        make_here(p, guard);
    } else if p.made.get().is_none() {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineWait, frame);
        let _waiter = DoneWaiter::enter();
        let (lock, done) = &DONE;
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut said = Duration::from_secs(60);
        while p.made.get().is_none() {
            held = done.wait_timeout(held, Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner()).0;
            if started.elapsed() >= said {
                said *= 2;
                tracing::warn!(
                    s = started.elapsed().as_secs(),
                    being_made = waiting(),
                    shaders = ?p.shaders,
                    "pipeline: a draw or dispatch is still waiting for it"
                );
            }
        }
    }
    let waited = started.elapsed();
    let entering = is_map_entry_wait(started);
    if *TRACE_LX_WAITS && !holding_input() && waited >= Duration::from_millis(20) {
        tracing::info!(
            frame,
            pipeline = %p.key(),
            ms = waited.as_millis() as u64,
            compute = p.computes(),
            made_by_this_thread = here,
            creation_lead_ms = ?trace_lead,
            entering,
            "LX pipelines: title wait sample"
        );
    }
    let holding = holding_input();
    if !holding && waited >= REPLAY_WAIT_MIN && p.made.get().is_some_and(Option::is_some)
        && play_on_demand() && keep_drawn_pipelines_enabled()
    {
        super::used::note_stall(p.key(), p.computes(), entering, waited);
        if waited >= LONG_WAIT {
            super::used::note_critical(p.key(), p.computes());
            remember_slow(p.key(), p.computes(), entering);
        }
        remember_frame_burst(p, frame, started, waited, entering);
    }
    if long_in_play(waited, holding) {
        // Said for the first 16 and then at each power of two: which pipeline
        // a frame of the world stood for, and whether this thread made it.
        static SAID: AtomicU64 = AtomicU64::new(0);
        let nth = SAID.fetch_add(1, Ordering::Relaxed) + 1;
        if nth <= 16 || nth.is_power_of_two() || waited >= Duration::from_millis(500) {
            tracing::info!(
                ms = waited.as_millis() as u64,
                made_by_this_thread = here,
                compute = p.computes(),
                lasting = p.lasting(),
                shaders = ?p.shaders,
                nth,
                "pipeline: a draw or dispatch waited for its pipeline in play"
            );
        }
    }
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = episode.as_mut() {
        e.waits += 1;
        e.longest = e.longest.max(waited);
        if IN_WAIT.fetch_sub(1, Ordering::Relaxed) == 1 {
            e.ended = Some(Instant::now());
        }
    } else {
        IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    }
}


/// A batch of individually short waits can stall one presented frame.
/// During play, count only actual wait time before learning its cold requests.
const REPLAY_WAIT_MIN: Duration = Duration::from_millis(20);
const ENTRY_BURST_KEYS: usize = 4;
const PLAY_BURST_KEYS: usize = 3;
const PLAY_BURST_WAIT: Duration = Duration::from_millis(125);
const REPLAY_BURST_LIMIT: usize = 192;
const ENTRY_HISTORY_WINDOW: Duration = Duration::from_secs(35);
const ENTRY_UNPRESENTED_LIMIT: Duration = Duration::from_secs(240);
static FIRST_RENDER_PHASES: OnceLock<Instant> = OnceLock::new();
static RENDER_PHASES_PENDING: AtomicBool = AtomicBool::new(false);

pub fn set_render_phases_pending(pending: bool) {
    RENDER_PHASES_PENDING.store(pending, Ordering::Release);
}

pub(crate) fn render_phases_ready() -> bool {
    !RENDER_PHASES_PENDING.load(Ordering::Acquire)
}
static TRACE_LX_WAITS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
    std::env::var_os("LX_DXR_TRACE_PIPELINE_WAITS").is_some_and(|value| value == "1")
});
static TRACE_REPLAY_KEYS: std::sync::LazyLock<HashSet<String>> = std::sync::LazyLock::new(|| {
    std::env::var("LX_DXR_TRACE_PIPELINE_KEYS").unwrap_or_default().split(',')
        .map(str::trim).filter(|key| key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .take(32).map(str::to_ascii_lowercase).collect()
});

fn trace_replay(p: &Pending, event: &str) {
    if TRACE_REPLAY_KEYS.contains(p.key()) {
        tracing::info!(
            pipeline = %p.key(), event, quad = p.base.is_some(),
            ready = p.made.get().is_some_and(Option::is_some), "LX pipelines: replay trace"
        );
    }
}

static GAMEPLAY_TICK_TRACKED: AtomicBool = AtomicBool::new(false);
static FIRST_GAMEPLAY_TICK: OnceLock<Instant> = OnceLock::new();

/// The title's simulation hook was installed for this exact build.
pub fn track_gameplay_tick() {
    GAMEPLAY_TICK_TRACKED.store(true, Ordering::Relaxed);
}

/// The world started its first simulation tick, even if the menu was open
/// longer than the old render-phase timer.
pub fn note_gameplay_tick() {
    FIRST_GAMEPLAY_TICK.get_or_init(|| {
        tracing::debug!("LX pipelines: the game's first world tick started");
        Instant::now()
    });
}

fn map_entry_window(
    started: Instant,
    phase: Instant,
    gameplay: Option<Instant>,
    first_world_frame: Option<Instant>,
    tracked: bool,
) -> bool {
    if started < phase {
        return false;
    }
    if let Some(presented) = first_world_frame.filter(|presented| *presented >= phase) {
        // The first simulation tick can be dozens of seconds before the
        // first rendered frame while its compute pipelines are compiled.
        let anchor = gameplay.map_or(presented, |tick| presented.max(tick));
        return started.saturating_duration_since(anchor) < ENTRY_HISTORY_WINDOW;
    }
    if tracked {
        return gameplay.is_none_or(|tick| {
            started.saturating_duration_since(phase.max(tick)) < ENTRY_UNPRESENTED_LIMIT
        });
    }
    started.duration_since(phase) < ENTRY_HISTORY_WINDOW
}

fn is_map_entry_wait(started: Instant) -> bool {
    FIRST_RENDER_PHASES.get().is_some_and(|&phase| {
        map_entry_window(
            started,
            phase,
            FIRST_GAMEPLAY_TICK.get().copied(),
            crate::world::world_since(),
            GAMEPLAY_TICK_TRACKED.load(Ordering::Relaxed),
        )
    })
}

#[test]
fn map_entry_history_includes_a_world_started_after_a_long_menu_wait() {
    let phase = Instant::now();
    let after_menu = phase + Duration::from_secs(120);
    let first_tick = phase + Duration::from_secs(125);
    assert!(map_entry_window(after_menu, phase, None, None, true));
    assert!(map_entry_window(after_menu, phase, Some(first_tick), None, true));
    assert!(!map_entry_window(after_menu, phase, None, None, false));
    assert!(!map_entry_window(phase, after_menu, Some(first_tick), None, true));
}

#[test]
fn map_entry_history_starts_its_play_window_at_the_first_presented_world_frame() {
    let phase = Instant::now();
    let tick = phase + Duration::from_secs(10);
    let presented = tick + Duration::from_secs(50);
    let long_wait = tick + Duration::from_secs(40);
    let past_entry = presented + ENTRY_HISTORY_WINDOW;
    assert!(map_entry_window(long_wait, phase, Some(tick), None, true));
    assert!(map_entry_window(long_wait, phase, Some(tick), Some(presented), true));
    assert!(map_entry_window(past_entry - Duration::from_millis(1), phase, Some(tick), Some(presented), true));
    assert!(!map_entry_window(past_entry, phase, Some(tick), Some(presented), true));
    assert!(!map_entry_window(tick + ENTRY_UNPRESENTED_LIMIT, phase, Some(tick), None, true));
    assert!(!map_entry_window(phase + ENTRY_HISTORY_WINDOW, phase, None, Some(phase - Duration::from_secs(1)), false));
}

struct WaitBurst {
    frame: u64,
    began: Instant,
    ended: Instant,
    keys: Vec<(String, bool, bool)>,
    intervals: Vec<(Instant, Instant)>,
    confirmed: bool,
}

static WAIT_BURST: Mutex<Option<WaitBurst>> = Mutex::new(None);

fn remember_slow(key: &str, compute: bool, entering: bool) {
    if compute {
        super::used::note_slow_compute(key, entering);
    } else {
        super::used::note_slow_graphics(key, entering);
    }
}

/// Count overlapping waits once and exclude gaps between them.
fn covered_wait(intervals: &mut [(Instant, Instant)]) -> Duration {
    intervals.sort_unstable_by_key(|&(start, _)| start);
    let mut elapsed = Duration::ZERO;
    let mut covered_until = None::<Instant>;
    for &(start, end) in intervals.iter() {
        let first_uncovered = covered_until.map_or(start, |through| through.max(start));
        elapsed += end.saturating_duration_since(first_uncovered);
        covered_until = Some(end.max(first_uncovered));
    }
    elapsed
}

impl WaitBurst {
    fn replay_cost(&mut self, span: Duration, entering: bool) -> Option<Duration> {
        if entering {
            return (self.keys.len() >= ENTRY_BURST_KEYS && span >= LONG_WAIT).then_some(span);
        }
        if self.keys.len() < PLAY_BURST_KEYS || span < PLAY_BURST_WAIT {
            return None;
        }
        let cost = covered_wait(&mut self.intervals);
        (cost >= PLAY_BURST_WAIT).then_some(cost)
    }
}

fn remember_frame_burst(p: &Pending, frame: u64, began: Instant, waited: Duration, entering: bool) {
    let mut current = WAIT_BURST.lock().unwrap_or_else(|e| e.into_inner());
    if current.as_ref().is_some_and(|burst| burst.frame > frame) {
        return;
    }
    let ended = began + waited;
    if current.as_ref().is_none_or(|burst| burst.frame != frame) {
        *current = Some(WaitBurst { frame, began, ended, keys: Vec::new(), intervals: Vec::new(), confirmed: false });
    }
    let burst = current.as_mut().expect("the current frame has a wait burst");
    if burst.confirmed {
        drop(current);
        remember_slow(p.key(), p.computes(), entering);
        return;
    }
    burst.began = burst.began.min(began);
    burst.ended = burst.ended.max(ended);
    if burst.keys.len() < REPLAY_BURST_LIMIT && !burst.keys.iter().any(|(key, _, _)| key == p.key()) {
        burst.keys.push((p.key().to_owned(), p.computes(), entering));
    }
    if burst.intervals.len() < REPLAY_BURST_LIMIT {
        burst.intervals.push((began, ended));
    }
    let span = burst.ended.saturating_duration_since(burst.began);
    if let Some(cost) = burst.replay_cost(span, entering) {
        burst.confirmed = true;
        let keys = std::mem::take(&mut burst.keys);
        drop(current);
        for (key, compute, entering) in keys {
            remember_slow(&key, compute, entering);
        }
        tracing::debug!(frame, ms = cost.as_millis() as u64, "LX pipelines: remembered a frame's clustered waits");
    }
}

#[test]
fn three_sequential_gameplay_waits_are_learned_without_counting_overlap_or_gaps() {
    let origin = Instant::now();
    let at = |ms| origin + Duration::from_millis(ms);
    let pairs = |times: [(u64, u64); 3]| times.map(|(start, end)| (at(start), at(end))).to_vec();
    let mut burst = WaitBurst {
        frame: 9087,
        began: origin,
        ended: at(157),
        keys: ["quad-a", "quad-b", "quad-c"].map(|key| (key.to_owned(), false, false)).to_vec(),
        intervals: pairs([(97, 157), (0, 66), (66, 97)]),
        confirmed: false,
    };
    assert_eq!(burst.replay_cost(Duration::from_millis(157), false), Some(Duration::from_millis(157)));
    assert_eq!(burst.replay_cost(Duration::from_millis(157), true), None);
    burst.intervals = pairs([(0, 66), (10, 41), (100, 129)]);
    assert_eq!(burst.replay_cost(Duration::from_millis(129), false), None);
}

/// A wait for a pipeline long enough to be seen as a hitch.
const LONG_WAIT: Duration = Duration::from_millis(250);

/// Whether a wait of `waited` is said in the log ([`wait_for`]): a long one
/// once the title has its input (while it is held at its menu every draw
/// waits for the pipelines being made, and the count across the top says so).
fn long_in_play(waited: Duration, holding: bool) -> bool {
    !holding && waited >= LONG_WAIT
}

/// Ends the episode if no wait is under way and the last ended a second
/// ago or more: said in a line if it took a second or more.
fn end_episode() {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_ref() else { return };
    let Some(ended) = e.ended else { return };
    if IN_WAIT.load(Ordering::Relaxed) != 0 || ended.elapsed() < Duration::from_secs(1) {
        return;
    }
    let took = ended.duration_since(e.began);
    if took >= Duration::from_secs(1) {
        tracing::debug!(
            frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
            first_frame = e.frame,
            s = format_args!("{:.1}", took.as_secs_f64()),
            pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
            waits = e.waits,
            longest_s = format_args!("{:.1}", e.longest.as_secs_f64()),
            still_being_made = waiting(),
            "pipelines: title threads waited for pipelines being made"
        );
    } else {
        SHORT[0].fetch_add(1, Ordering::Relaxed);
        SHORT[1].fetch_add(took.as_millis() as u64, Ordering::Relaxed);
    }
    *episode = None;
}

/// Says an episode under way every 30 s (its end is said by
/// [`end_episode`]; in one run it never ended, and no single wait reached
/// the minute that [`wait_for`] warns at): how long so far, the pipelines
/// made meanwhile (by anyone: loaded or compiled), and who is making what.
fn tell_episode() {
    const EVERY: Duration = Duration::from_secs(30);
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_mut() else { return };
    if e.told.unwrap_or(e.began).elapsed() < EVERY {
        return;
    }
    e.told = Some(Instant::now());
    let workers = WORKERS.load(Ordering::Relaxed);
    let busy = BUSY.load(Ordering::Relaxed);
    tracing::debug!(
        s = e.began.elapsed().as_secs(),
        first_frame = e.frame,
        frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
        pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
        made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
        waits_ended = e.waits,
        title_threads_waiting = IN_WAIT.load(Ordering::Relaxed),
        title_threads_making = HERE_NOW.load(Ordering::Relaxed),
        workers_making = busy,
        workers_idle = workers.saturating_sub(busy),
        being_made = waiting(),
        "pipelines: title threads are waiting for pipelines being made (every 30 s while it lasts)"
    );
}

/// Starts, once, the thread that feeds the title's watchdog twice a second
/// while pipelines are queued or being made ([`WAITING`]) or a title thread
/// waits for one, or all the time ([`feeds_always`]) (its heartbeat changes,
/// as when the title advances: the watchdog ends the title after 30 seconds
/// without a change), and ends the wait episodes ([`end_episode`]).
///
/// While the queue is not empty, and not only while a title thread waits
/// in here: at its start the title maps its memory pool for some hundred
/// frames' worth of time without ending a frame, in no call of ours, and
/// that stretch grows with what the workers compile beside it (2.3 s with
/// every pipeline loaded from its blob in one run; with the blobs refused
/// and compiled anew, 88 s in another, and three more were ended by
/// the watchdog 30 s into it with no wait of ours under way).
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("larp-watchdog-feed".into()).spawn(|| {
            let mut fed = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0
                    && (WAITING.load(Ordering::Relaxed) != 0
                        || IN_WAIT.load(Ordering::Relaxed) != 0
                        || CARD_WAITS.load(Ordering::Relaxed) != 0
                        || crate::host::now_ms() < CARD_STALL_UNTIL.load(Ordering::Relaxed)
                        || AT_PHASES.load(Ordering::Relaxed)
                        || feeds_always())
                {
                    // SAFETY: the heartbeat of this build of the title
                    // (`larp_loader::watchdog_heartbeat`), an aligned
                    // 8-byte value in its mapped data; the title only
                    // stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    FEEDS.fetch_add(1, Ordering::Relaxed);
                    if !fed {
                        fed = true;
                        if feeds_always() {
                            tracing::info!("title's watchdog: fed for the whole run (GPU-based validation is on)");
                        } else {
                            tracing::info!("title's watchdog: fed while pipelines are being made");
                        }
                    }
                }
                end_episode();
                tell_episode();
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Until when (`crate::host::now_ms`) the card's stall feeds the watchdog
/// ([`card_stall_feeds_until`]).
static CARD_STALL_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Feeds the title's watchdog until `ms` (`crate::host::now_ms`) for a stall of
/// the card (`crate::stall`'s card watch); `false` where its heartbeat is not
/// known for this build. A deadline and not a guard: the thread that renews it
/// asks the card each time, and if that ever holds it the feeding ends of itself
/// within the deadline, and the watchdog's 30 s then run as before.
pub(crate) fn card_stall_feeds_until(ms: u64) -> bool {
    if HEARTBEAT.load(Ordering::Relaxed) == 0 {
        return false;
    }
    CARD_STALL_UNTIL.fetch_max(ms, Ordering::Relaxed);
    feeder();
    true
}


/// Times the watchdog was fed ([`feeder`]).
static FEEDS: AtomicU64 = AtomicU64::new(0);

/// Waits for the card ([`card_wait_feeds`]) that feed the watchdog now ([`feeder`]).
static CARD_WAITS: AtomicU64 = AtomicU64::new(0);

/// The watchdog is fed while this lives ([`card_wait_feeds`]).
pub(crate) struct CardWaitFeed(());

impl Drop for CardWaitFeed {
    fn drop(&mut self) {
        CARD_WAITS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Feeds the title's watchdog while a wait for the card lasts (`host::wait_long`); `None`
/// where its heartbeat is not known for this build.
pub(crate) fn card_wait_feeds() -> Option<CardWaitFeed> {
    if HEARTBEAT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    CARD_WAITS.fetch_add(1, Ordering::Relaxed);
    feeder();
    Some(CardWaitFeed(()))
}

/// The waits past the frame's budget ([`wait_lasting`]) go only to work
/// the title asks for once (as first made they did not):
///
/// - Only in the frame a pipeline is first asked for. A program the title
///   runs every frame asks again in the next one and loses one frame's
///   output; one it runs once has no next frame. At world entry in one cold run
///   753 pipelines' lasting work and 562 others
///   were dropped in one frame; "made after drops" showed most of them
///   running every frame (CS_ComputeImposterTransform: 16,294 dispatches
///   dropped over 54 frames), and 15 of the 17 waits were lost, at
///   4 s a frame, until the 60 s the run had were gone.
/// - The pipeline waited for goes to the front of the queue: it waited
///   behind the 1,145 asked for before it, which a 4 s wait cannot outlast.
/// - In place of 60 s per run: waits bank a quarter of the time that
///   passes, up to this, so later once-work (a character baked as it
///   streams in) still finds some, and frames are held for no more than a
///   quarter of any long stretch.
const LASTING_BANK: Duration = Duration::from_secs(8);

/// Puts `p`, asked for and not taken by a worker yet, at the front of the queue.
fn bump(p: &Arc<Pending>) {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if p.queue_state.load(Ordering::Relaxed) == REQUESTED {
        // The entry further back is passed over once a worker has taken it.
        queue.requested.push_front(p.clone());
    }
}

/// A draw or dispatch keeps what it would write when its pipeline is still
/// being made:
///
/// - A graphics pipeline no worker has taken yet is made by the title's
///   thread that waits for it, within the frame's wait ([`wait`]), not
///   behind the queued ones. In one run the workers were
///   at the compute programs a change had made new (1,757 queued), and the
///   decoration bake's first draw (`PS_BakeDecorations`) waited
///   its 500 ms for one of them to come free and was dropped: its pipeline
///   was made 0.8 s after its first bind, the driver's part in 11 ms.
///   Graphics pipelines took a driver at most 2.1 s in those runs
///   (90% under 0.45 s); compute pipelines up to 14 s (90% under 2.6 s),
///   and are left to the workers.
/// - A draw or dispatch whose loss lasts ([`Pending::lasting`]) waits on
///   past the frame's wait ([`wait_lasting`]).
///
/// The title has claimed a pipeline. Ordinary background work waits
/// until the last such build leaves.
struct HereGuard;

impl Drop for HereGuard {
    fn drop(&mut self) {
        if HERE_NOW.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            AVAILABLE.notify_all();
        }
    }
}

/// Claims queued work for the title. Publish the requested-only gate under
/// the same lock workers hold when they pick a job.
fn claim(p: &Pending) -> Option<HereGuard> {
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let state = p.queue_state.load(Ordering::Relaxed);
    if state != QUEUED && state != REQUESTED {
        return None;
    }
    let already_making = HERE_NOW.fetch_add(1, Ordering::AcqRel);
    p.queue_state.store(MAKING, Ordering::Relaxed);
    // A request normally wakes one worker. While the title handles the
    // first request itself, wake the sleepers for the single optional slot.
    if already_making == 0 && entry_helper_min_cost(2, true).is_some() {
        AVAILABLE.notify_all();
    }
    Some(HereGuard)
}

/// Counts a title build against the queue the same way a worker does.
fn make_here(p: &Pending, guard: HereGuard) {
    p.make(false);
    drop(guard);
    MADE_HERE.fetch_add(1, Ordering::Relaxed);
    finished();
}

/// Pipelines made by the title's threads that waited for them ([`claim`]).
static MADE_HERE: AtomicU64 = AtomicU64::new(0);
/// Title threads making a pipeline now ([`make_here`]), workers making one
/// now, and workers started ([`workers`]).
static HERE_NOW: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static WORKERS: AtomicU64 = AtomicU64::new(0);

/// Pipelines being made now, by workers and by title threads.
pub(crate) fn making_now() -> u64 {
    BUSY.load(Ordering::Relaxed) + HERE_NOW.load(Ordering::Relaxed)
}

/// What all of a frame's waits past its budget may take ([`wait_lasting`]).
const LASTING_FRAME: Duration = Duration::from_secs(4);

/// Waits on for `p` after the frame's budget ([`wait`]) when what its draw
/// or dispatch writes would be lost for good: up to [`LASTING_FRAME`] for
/// all of a frame's such waits together, and what is banked
/// ([`LASTING_BANK`]), so no frame is held anywhere near the title's watchdog (about 30 s
/// without its main thread advancing, `larp-loader` `hooks`). A compute
/// pipeline is waited for, not made here: one can take a driver many
/// seconds, and a wait can end.
fn wait_lasting(p: &Arc<Pending>, frame: u64) {
    let _wait = crate::hitch::measure_wait(crate::hitch::WaitKind::Pipeline);
    let _zone = larp_tracy::zone!("pipeline: wait past the frame's budget");
    /// The frame `frame_spent` is of; what was taken of it; what is
    /// banked ([`LASTING_BANK`]) and when that was last counted.
    struct Spent {
        frame: u64,
        frame_spent: Duration,
        bank: Option<(Duration, Instant)>,
    }
    static SPENT: Mutex<Spent> = Mutex::new(Spent {
        frame: u64::MAX,
        frame_spent: Duration::ZERO,
        bank: None,
    });
    let left = {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame != frame {
            (spent.frame, spent.frame_spent) = (frame, Duration::ZERO);
        }
        let now = Instant::now();
        let (banked, at) = spent.bank.unwrap_or((LASTING_BANK, now));
        let room = (banked + now.duration_since(at) / 4).min(LASTING_BANK);
        spent.bank = Some((room, now));
        let left = LASTING_FRAME.saturating_sub(spent.frame_spent).min(room);
        spent.frame_spent += left;
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = banked.saturating_sub(left);
        }
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    if !p.computes() && let Some(guard) = claim(p) {
        make_here(p, guard);
    } else {
        bump(p);
        until_made(p, left);
    }
    let waited = started.elapsed().min(left);
    {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame == frame {
            spent.frame_spent = spent.frame_spent.saturating_sub(left - waited);
        }
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = (*banked + (left - waited)).min(LASTING_BANK);
        }
    }
    let kept = p.made.get().is_some();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            frame,
            ms = waited.as_millis() as u64,
            kept,
            "pipeline: a draw or dispatch whose loss would last waited for it past the frame's budget (the first)"
        );
    });
    KEPT[usize::from(!kept)].fetch_add(1, Ordering::Relaxed);
    KEPT_MS.fetch_add(waited.as_millis() as u64, Ordering::Relaxed);
}

/// Waits past the frames' budgets ([`wait_lasting`]) that ended with the
/// pipeline made, and those that did not; and their milliseconds.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static KEPT_MS: AtomicU64 = AtomicU64::new(0);

/// Waits until `p` is made or `left` has passed.
fn until_made(p: &Pending, left: Duration) {
    if p.made.get().is_some() {
        return;
    }
    let started = Instant::now();
    let _waiter = DoneWaiter::enter();
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    while p.made.get().is_none() {
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        held = done.wait_timeout(held, rest).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// The key of the quad mask variant of the pipeline with `key`.
pub(super) fn quad_key(key: &str) -> String {
    blake3::hash(format!("{key} quad mask").as_bytes()).to_hex()[..32].to_owned()
}

/// Title pipelines by key: the title's creation of one the list named
/// gets the one queued or made already, and so does a second creation of
/// the same.
static SHARED: Mutex<Option<HashMap<String, Arc<Pending>>>> = Mutex::new(None);

/// The one pipeline with `p`'s key.
pub(crate) fn shared(p: Pending) -> Arc<Pending> {
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    let map = shared.get_or_insert_with(HashMap::new);
    if let Some(existing) = map.get(&p.key) {
        return Arc::clone(existing);
    }
    let pending = Arc::new(p);
    map.insert(pending.key.clone(), Arc::clone(&pending));
    pending
}

/// Hands `p` to the workers unless it is queued or made, or one of its
/// shaders is skipped (`LARP_SKIP_PIPELINES`).
fn queue(p: &Arc<Pending>) {
    // One made and released already has its blob: its first draw makes it.
    if p.warmed.load(Ordering::Relaxed) {
        return;
    }
    if p.computes() && entry_helper_enabled() {
        p.entry_compute.store(super::used::entry_compute_cost(p.key()), Ordering::Relaxed);
    }
    if super::skipped_shader(&p.shaders).is_none() && !p.shaders.is_empty() {
        start(p, QUEUED);
    }
}

/// In direct play, an opted-in session can defer unused pipelines to their
/// first draw or dispatch. Requires watchdog feeding so lasting and second-ask
/// pipelines can wait in full; opt-in `LARP_PIPELINE_WAIT_MS` remains bounded
/// to non-lasting graphics pipelines and at most one drop per pipeline.
fn play_on_demand() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LX_DXR_DIRECT_PLAY").is_some_and(|value| value == "1")
            && std::env::var_os("LX_DXR_PIPELINES_ON_DEMAND").is_some_and(|value| value == "1")
            && HEARTBEAT.load(Ordering::Relaxed) != 0
            && waits_for_all()
    })
}

/// The large-container cutoff from 989eefcf. Container size only selects
/// candidates. Driver commit still varies by compile.
const HEAVY_CONTAINER_BYTES: usize = 48 << 10;

/// Direct play with watchdog feeding already resolves required work on
/// first use. The ordinary startup hold and explicit preload expect the
/// full queue to warm. On Wine the Windows commit reading is emulated.
fn background_compile_may_defer() -> bool {
    static NATIVE_PLAY: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        !crate::host::on_wine() && !preload_asked(std::env::var("LARP_PRELOAD").ok().as_deref())
    });
    play_on_demand() && *NATIVE_PLAY
}

/// At the title's creation of a pipeline: the one with its key, queued for
/// the workers. The first creation starts the listed ones ([`listed`]).
pub(crate) fn created(p: Pending) -> Arc<Pending> {
    static LISTED: std::sync::Once = std::sync::Once::new();
    LISTED.call_once(|| {
        if std::env::var_os("LX_DXR_DIRECT_PLAY").is_some_and(|v| v == "1") {
            // Play queues what this title session actually creates. The
            // explicit prepare action handles all of the historical catalog.
            progress();
            tracing::info!(
                on_demand = play_on_demand(),
                "LX pipelines: direct play, the historical catalog is prepared separately"
            );
            if play_on_demand() && keep_drawn_pipelines_enabled() {
                prefetch_slow();
            }
            if super::manifest::configured() != super::manifest::Mode::Off {
                let spawned = std::thread::Builder::new()
                    .name("larp-warm-manifest".into())
                    .spawn(super::manifest::load);
                if let Err(error) = spawned {
                    tracing::debug!(%error, "pipeline warm manifest: could not start loading");
                }
            }
        } else {
            listed(None, true);
        }
    });
    CREATED[usize::from(p.computes())].fetch_add(1, Ordering::Relaxed);
    let p = shared(p);
    if *TRACE_LX_WAITS && p.created_ms.load(Ordering::Relaxed) == 0 {
        let now = crate::host::now_ms().max(1);
        let _ = p.created_ms.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
    }
    // On-demand play still warms the small set requested in an earlier run.
    // Unlike the full catalog, this starts only when the title creates the PSO.
    if !play_on_demand() || keep_drawn_pipeline(&p) {
        queue(&p);
    } else if p.computes() {
        if !measured_play_enabled() || !super::used::measured_play_compute().iter().any(|key| key == p.key()) {
            offer_compute_lookahead(&p);
        }
    } else if FIRST_GAMEPLAY_TICK.get().is_none() {
        offer_startup_cached_shadow(&p);
    } else {
        offer_graphics_lookahead(&p);
    }
    p
}

const COMPUTE_LOOKAHEAD_BACKLOG: u64 = 2;
const COMPUTE_LOOKAHEAD_CANDIDATE_LIMIT: usize = 1024;
static COMPUTE_LOOKAHEAD_CANDIDATES: Mutex<VecDeque<Weak<Pending>>> = Mutex::new(VecDeque::new());
static COMPUTE_LOOKAHEAD_UNUSED: AtomicU64 = AtomicU64::new(0);
static COMPUTE_LOOKAHEAD_LIMIT: AtomicU64 = AtomicU64::new(0);
static COMPUTE_LOOKAHEAD_QUEUED: AtomicU64 = AtomicU64::new(0);
static COMPUTE_LOOKAHEAD_READY: AtomicU64 = AtomicU64::new(0);
static COMPUTE_PROGRESS_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

const GRAPHICS_LOOKAHEAD_CANDIDATE_LIMIT: usize = 1024;
static GRAPHICS_LOOKAHEAD_CANDIDATES: Mutex<VecDeque<Weak<Pending>>> = Mutex::new(VecDeque::new());
static GRAPHICS_LOOKAHEAD_UNUSED: AtomicU64 = AtomicU64::new(0);
static GRAPHICS_LOOKAHEAD_LIMIT: AtomicU64 = AtomicU64::new(0);
static GRAPHICS_LOOKAHEAD_QUEUED: AtomicU64 = AtomicU64::new(0);
static GRAPHICS_LOOKAHEAD_READY: AtomicU64 = AtomicU64::new(0);

/// One startup can offer at most eight extra PSOs, within the existing
/// graphics lookahead credit and shared queue backlog.
const STARTUP_SHADOW_LIMIT: u64 = 8;
static STARTUP_SHADOW_QUEUED: AtomicU64 = AtomicU64::new(0);

fn startup_shadow_room(gameplay_started: bool, queued: u64) -> bool {
    !gameplay_started && queued < STARTUP_SHADOW_LIMIT
}

fn startup_shadow_has_headroom(memory: Option<(u64, u64)>) -> bool {
    memory.is_some_and(|(commit, physical)| commit >= 6 << 30 && physical >= 2 << 30)
}

fn compute_lookahead_slots(physical: u64, vram: Option<u64>, commit: Option<u64>) -> u64 {
    const MIB: u64 = 1 << 20;
    if vram.is_none_or(|bytes| bytes < 512 * MIB)
        || commit.is_none_or(|bytes| bytes < 6144 * MIB)
    {
        return 0;
    }
    match physical / MIB {
        6144.. => 48,
        4096.. => 32,
        2048.. => 16,
        1024.. => 4,
        _ => 0,
    }
}

fn graphics_lookahead_slots(physical: u64, vram: Option<u64>, commit: Option<u64>) -> u64 {
    const MIB: u64 = 1 << 20;
    if vram.is_none_or(|bytes| bytes < 512 * MIB)
        || commit.is_none_or(|bytes| bytes < 6144 * MIB)
    {
        return 0;
    }
    match physical / MIB {
        6144.. => 64,
        4096.. => 32,
        2048.. => 12,
        _ => 0,
    }
}

#[test]
fn compute_lookahead_respects_physical_vram_and_commit_headroom() {
    const MIB: u64 = 1 << 20;
    let vram = Some(512 * MIB);
    let commit = Some(6144 * MIB);
    assert_eq!(compute_lookahead_slots(1023 * MIB, vram, commit), 0);
    assert_eq!(compute_lookahead_slots(1024 * MIB, vram, commit), 4);
    assert_eq!(compute_lookahead_slots(2048 * MIB, vram, commit), 16);
    assert_eq!(compute_lookahead_slots(4096 * MIB, vram, commit), 32);
    assert_eq!(compute_lookahead_slots(6144 * MIB, vram, commit), 48);
    assert_eq!(compute_lookahead_slots(4096 * MIB, None, commit), 0);
    assert_eq!(compute_lookahead_slots(4096 * MIB, Some(511 * MIB), commit), 0);
    assert_eq!(compute_lookahead_slots(4096 * MIB, vram, Some(6143 * MIB)), 0);

    assert_eq!(graphics_lookahead_slots(2047 * MIB, vram, commit), 0);
    assert_eq!(graphics_lookahead_slots(2048 * MIB, vram, commit), 12);
    assert_eq!(graphics_lookahead_slots(4096 * MIB, vram, commit), 32);
    assert_eq!(graphics_lookahead_slots(6144 * MIB, vram, commit), 64);
    assert_eq!(graphics_lookahead_slots(6144 * MIB, None, commit), 0);
}

fn parse_lookahead_flag(value: Option<&str>, on_demand: bool) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => true,
        Some("0" | "off" | "false" | "no") => false,
        _ => on_demand,
    }
}

fn compute_lookahead_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        parse_lookahead_flag(std::env::var("LX_DXR_COMPUTE_LOOKAHEAD").ok().as_deref(), play_on_demand())
    })
}

fn graphics_lookahead_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        parse_lookahead_flag(std::env::var("LX_DXR_GRAPHICS_LOOKAHEAD").ok().as_deref(), play_on_demand())
    })
}

/// This opt-in uses title creations whose shaders are already translated.
/// The shared queue handles them only while it has room for optional work.
fn offer_startup_cached_shadow(p: &Arc<Pending>) {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var_os("LX_DXR_PRELOAD_CACHED_SHADOWS").is_some_and(|value| value == "1")
    });
    if !*ENABLED
        || !background_compile_may_defer()
        || !graphics_lookahead_enabled()
        || DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        || !startup_shadow_room(FIRST_GAMEPLAY_TICK.get().is_some(), STARTUP_SHADOW_QUEUED.load(Ordering::Relaxed))
        || WORKERS.load(Ordering::Relaxed) == 0
        || GRAPHICS_LOOKAHEAD_UNUSED.load(Ordering::Acquire) >= GRAPHICS_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        || !p.graphics.as_deref().is_some_and(GraphicsState::writes_depth_without_color)
        || !p.shaders.iter().any(|shader| shader.stage == "vertex")
        || !p.shaders.iter().all(|shader| {
            matches!(shader.stage, "vertex" | "pixel") && shader.translated.get().is_some_and(Option::is_some)
        })
    {
        return;
    }
    queue_graphics_lookahead(p, true);
}

fn offer_graphics_lookahead(p: &Arc<Pending>) {
    if !graphics_lookahead_enabled()
        || p.computes()
        || FIRST_GAMEPLAY_TICK.get().is_none()
        || DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        || p.asked.load(Ordering::Relaxed) != u64::MAX
        || p.offered_for_lookahead.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let mut candidates = GRAPHICS_LOOKAHEAD_CANDIDATES.lock().unwrap_or_else(|e| e.into_inner());
    if candidates.len() == GRAPHICS_LOOKAHEAD_CANDIDATE_LIMIT {
        candidates.pop_front();
    }
    let first = candidates.is_empty();
    candidates.push_back(Arc::downgrade(p));
    drop(candidates);
    if first
        && HERE_NOW.load(Ordering::Acquire) == 0
        && waiting() < COMPUTE_LOOKAHEAD_BACKLOG
        && GRAPHICS_LOOKAHEAD_UNUSED.load(Ordering::Acquire) < GRAPHICS_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        && let Some(thread) = COMPUTE_PROGRESS_THREAD.get()
    {
        thread.unpark();
    }
}

fn service_graphics_lookahead() {
    if FIRST_GAMEPLAY_TICK.get().is_none() || DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        return;
    }
    for _ in 0..16 {
        if WORKERS.load(Ordering::Relaxed) == 0
            || HERE_NOW.load(Ordering::Acquire) > 0
            || waiting() >= COMPUTE_LOOKAHEAD_BACKLOG
            || GRAPHICS_LOOKAHEAD_UNUSED.load(Ordering::Acquire) >= GRAPHICS_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        {
            return;
        }
        let next = GRAPHICS_LOOKAHEAD_CANDIDATES.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some(next) = next else { return };
        if let Some(pending) = next.upgrade()
            && !queue_graphics_lookahead(&pending, false)
        {
            let mut candidates = GRAPHICS_LOOKAHEAD_CANDIDATES.lock().unwrap_or_else(|e| e.into_inner());
            if candidates.len() == GRAPHICS_LOOKAHEAD_CANDIDATE_LIMIT {
                candidates.pop_back();
            }
            candidates.push_front(next);
            return;
        }
    }
}

fn queue_graphics_lookahead(p: &Arc<Pending>, cached_shadow: bool) -> bool {
    if p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
        || p.asked.load(Ordering::Relaxed) != u64::MAX
        || p.warmed.load(Ordering::Relaxed)
        || super::skipped_shader(&p.shaders).is_some()
    {
        return true;
    }

    let queued = {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
            || p.asked.load(Ordering::Relaxed) != u64::MAX
        {
            return true;
        }
        if cached_shadow && !startup_shadow_room(
            FIRST_GAMEPLAY_TICK.get().is_some(), STARTUP_SHADOW_QUEUED.load(Ordering::Relaxed),
        ) {
            return true;
        }
        if !queue.requested.is_empty()
            || HERE_NOW.load(Ordering::Acquire) > 0
            || waiting() >= COMPUTE_LOOKAHEAD_BACKLOG
            || GRAPHICS_LOOKAHEAD_UNUSED.load(Ordering::Acquire) >= GRAPHICS_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        {
            return false;
        }

        GRAPHICS_LOOKAHEAD_UNUSED.fetch_add(1, Ordering::AcqRel);
        p.graphics_lookahead.store(true, Ordering::Release);
        if queue.push(p, QUEUED) != Some(true) {
            p.release_graphics_lookahead();
            return true;
        }
        if cached_shadow {
            p.startup_cached_shadow.store(true, Ordering::Release);
            STARTUP_SHADOW_QUEUED.fetch_add(1, Ordering::Relaxed);
        }
        if p.asked.load(Ordering::Relaxed) != u64::MAX {
            p.release_graphics_lookahead();
        }
        PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        AVAILABLE.notify_one();
        GRAPHICS_LOOKAHEAD_QUEUED.fetch_add(1, Ordering::Relaxed) + 1
    };
    if queued == 1 || queued.is_multiple_of(64) {
        tracing::info!(queued, cached_shadow, "LX pipelines: queued graphics before first draw");
    }
    true
}

/// Keep announcements even when the workers or memory are temporarily busy.
/// The weak references do not extend the lifetime of the title's shaders.
fn offer_compute_lookahead(p: &Arc<Pending>) {
    if !compute_lookahead_enabled()
        || !p.computes()
        || p.asked.load(Ordering::Relaxed) != u64::MAX
        || p.offered_for_lookahead.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let mut candidates = COMPUTE_LOOKAHEAD_CANDIDATES.lock().unwrap_or_else(|e| e.into_inner());
    if candidates.len() == COMPUTE_LOOKAHEAD_CANDIDATE_LIMIT {
        candidates.pop_front();
    }
    let first = candidates.is_empty();
    candidates.push_back(Arc::downgrade(p));
    drop(candidates);
    // Wake the worker for a new burst instead of waiting for its status poll.
    if first
        && waiting() < COMPUTE_LOOKAHEAD_BACKLOG
        && COMPUTE_LOOKAHEAD_UNUSED.load(Ordering::Acquire) < COMPUTE_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        && let Some(thread) = COMPUTE_PROGRESS_THREAD.get()
    {
        thread.unpark();
    }
}

/// Service a small amount from the progress thread when the real work queue
/// is free. The title's creation thread only records the announcement.
fn service_compute_lookahead() {
    if service_measured_play_compute() {
        return;
    }
    for _ in 0..32 {
        if WORKERS.load(Ordering::Relaxed) == 0
            || waiting() >= COMPUTE_LOOKAHEAD_BACKLOG
            || COMPUTE_LOOKAHEAD_UNUSED.load(Ordering::Acquire) >= COMPUTE_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        {
            return;
        }
        let next = COMPUTE_LOOKAHEAD_CANDIDATES.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some(next) = next else { return };
        if let Some(pending) = next.upgrade()
            && !queue_compute_lookahead(&pending, false)
        {
            let mut candidates = COMPUTE_LOOKAHEAD_CANDIDATES.lock().unwrap_or_else(|e| e.into_inner());
            if candidates.len() == COMPUTE_LOOKAHEAD_CANDIDATE_LIMIT {
                candidates.pop_back();
            }
            candidates.push_front(next);
            return;
        }
    }
}

pub(super) fn measured_play_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LX_DXR_PLAY_COMPUTE_HELPER").is_some_and(|value| value == "1"))
        && compute_lookahead_enabled()
}

pub(super) fn measured_play_disk_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LX_DXR_PLAY_COMPUTE_DISK").is_some_and(|value| value == "1"))
}

static MEASURED_PLAY_DISK_ACTIVE: AtomicBool = AtomicBool::new(false);
static MEASURED_PLAY_DISK_ROOM: AtomicBool = AtomicBool::new(false);

fn measured_play_disk_room(physical: u64, video_memory: Option<[u64; 4]>, commit: Option<u64>) -> bool {
    const MIB: u64 = 1 << 20;
    physical >= 1536 * MIB
        && commit.is_some_and(|bytes| bytes >= 8192 * MIB)
        && video_memory.is_some_and(|[budget, used, ..]| budget != 0 && used.saturating_sub(budget) <= 384 * MIB)
}

/// Use one observed gameplay dependency at a time after the first world frame.
/// A disk job may advance past speculative work, without reserving a resident PSO.
fn service_measured_play_compute() -> bool {
    if !measured_play_enabled()
        || WORKERS.load(Ordering::Relaxed) == 0
        || HERE_NOW.load(Ordering::Acquire) > 0
        || DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
    {
        return false;
    }
    let disk = measured_play_disk_enabled();
    let window = if disk { 105 } else { 50 };
    if !crate::world::world_since().is_some_and(|world| world.elapsed() < Duration::from_secs(window)) {
        return false;
    }
    if disk {
        if !MEASURED_PLAY_DISK_ROOM.load(Ordering::Acquire)
            || MEASURED_PLAY_DISK_ACTIVE.load(Ordering::Acquire)
            || waiting() > 64
        {
            return false;
        }
    } else if waiting() != 0
        || COMPUTE_LOOKAHEAD_UNUSED.load(Ordering::Acquire) >= COMPUTE_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
    {
        return false;
    }
    let keys = super::used::measured_play_compute();
    if keys.is_empty() {
        return false;
    }
    let pending = {
        let shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        let Some(shared) = shared.as_ref() else { return false };
        keys.iter().filter_map(|key| shared.get(key)).find(|p| {
            p.queue_state.load(Ordering::Relaxed) == NOT_QUEUED
                && p.asked.load(Ordering::Relaxed) == u64::MAX
                && !p.warmed.load(Ordering::Relaxed)
                && super::skipped_shader(&p.shaders).is_none()
        }).cloned()
    };
    pending.is_some_and(|p| if disk { queue_measured_play_disk(&p) } else { queue_compute_lookahead(&p, true) })
}

fn queue_measured_play_disk(p: &Arc<Pending>) -> bool {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
        || p.asked.load(Ordering::Relaxed) != u64::MAX
        || p.warmed.load(Ordering::Relaxed)
        || queue.requested.iter().any(|pending| pending.queue_state.load(Ordering::Relaxed) == REQUESTED)
        || HERE_NOW.load(Ordering::Acquire) != 0
        || MEASURED_PLAY_DISK_ACTIVE.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_err()
    {
        return false;
    }
    p.measured_play_disk.store(true, Ordering::Release);
    p.queue_state.store(QUEUED, Ordering::Relaxed);
    queue.measured_play_disk = Some(Arc::clone(p));
    PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
    AVAILABLE.notify_one();
    tracing::info!(pipeline = %p.key(), "LX pipelines: queued measured gameplay compute for disk only");
    true
}

#[test]
fn measured_play_disk_room_bounds_overage_and_host_memory() {
    const MIB: u64 = 1 << 20;
    let budget = 7000 * MIB;
    let sample = |extra| Some([budget, budget + extra * MIB, 0, 0]);
    assert!(measured_play_disk_room(2000 * MIB, sample(280), Some(10000 * MIB)));
    assert!(!measured_play_disk_room(2000 * MIB, sample(385), Some(10000 * MIB)));
    assert!(!measured_play_disk_room(1500 * MIB, sample(0), Some(10000 * MIB)));
    assert!(!measured_play_disk_room(2000 * MIB, sample(0), Some(8000 * MIB)));
    assert!(!measured_play_disk_room(2000 * MIB, None, Some(10000 * MIB)));
}

/// The credit only covers extra resident pipelines that gameplay has not
/// requested yet. Gameplay requests stay ahead of this work in the queue.
fn queue_compute_lookahead(p: &Arc<Pending>, measured_play: bool) -> bool {
    if p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
        || p.asked.load(Ordering::Relaxed) != u64::MAX
        || p.warmed.load(Ordering::Relaxed)
        || super::skipped_shader(&p.shaders).is_some()
    {
        return true;
    }

    let queued = {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
            || p.asked.load(Ordering::Relaxed) != u64::MAX
        {
            return true;
        }
        if !queue.requested.is_empty()
            || (measured_play && (waiting() != 0 || HERE_NOW.load(Ordering::Acquire) > 0))
            || waiting() >= COMPUTE_LOOKAHEAD_BACKLOG
            || COMPUTE_LOOKAHEAD_UNUSED.load(Ordering::Acquire) >= COMPUTE_LOOKAHEAD_LIMIT.load(Ordering::Acquire)
        {
            return false;
        }

        COMPUTE_LOOKAHEAD_UNUSED.fetch_add(1, Ordering::AcqRel);
        p.compute_lookahead.store(true, Ordering::Release);
        if queue.push(p, QUEUED) != Some(true) {
            p.release_compute_lookahead();
            return true;
        }
        // A dispatch may have marked this pipeline while we took the lock.
        if p.asked.load(Ordering::Relaxed) != u64::MAX {
            p.release_compute_lookahead();
        }
        PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        AVAILABLE.notify_one();
        COMPUTE_LOOKAHEAD_QUEUED.fetch_add(1, Ordering::Relaxed) + 1
    };
    if measured_play {
        tracing::info!(pipeline = %p.key(), "LX pipelines: queued measured gameplay compute after the first world frame");
    } else if queued == 1 || queued.is_multiple_of(64) {
        tracing::info!(queued, "LX pipelines: queued compute before first dispatch");
    }
    true
}

#[test]
fn compute_lookahead_credit_releases_once() {
    let pending = Pending::new(Vec::new(), None);
    let before = COMPUTE_LOOKAHEAD_UNUSED.fetch_add(1, Ordering::AcqRel);
    pending.compute_lookahead.store(true, Ordering::Release);
    assert!(pending.release_compute_lookahead());
    assert!(!pending.release_compute_lookahead());
    assert_eq!(COMPUTE_LOOKAHEAD_UNUSED.load(Ordering::Acquire), before);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PrefetchBudget {
    keep: usize,
    batch: usize,
}

fn prefetch_budget_for(available: u64, vram: Option<u64>, constrained: bool) -> Option<PrefetchBudget> {
    const MIB: u64 = 1 << 20;
    if vram.is_some_and(|bytes| bytes < 256 * MIB) {
        return None;
    }
    if available >= 4096 * MIB {
        return Some(PrefetchBudget { keep: usize::MAX, batch: 16 });
    }
    if !constrained || vram.is_none() {
        return None;
    }
    if available >= 768 * MIB {
        return Some(PrefetchBudget { keep: 48, batch: 2 });
    }
    (available >= 256 * MIB).then_some(PrefetchBudget { keep: 12, batch: 1 })
}

/// Reserve room for the world's allocations when replaying startup history
/// on smaller cards (VODKA RDNA f48ed069). The absolute floor still applies.
fn prefetch_vram_room(dedicated: u64, budget: u64, used: u64) -> u64 {
    if dedicated != 0 && dedicated <= (12 << 30) && used > budget / 5 * 3 {
        return 0;
    }
    budget.saturating_sub(used)
}

fn prefetch_budget() -> Option<PrefetchBudget> {
    refresh_drawn_commit_guard();
    if DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        return None;
    }
    let available = crate::host::available_physical_ram()?;
    let vram = crate::host::host().and_then(|host| {
        host.video_memory()
            .map(|[budget, used, ..]| prefetch_vram_room(host.adapter_memory(), budget, used))
    });
    let constrained = available < 4 << 30
        && compute_lookahead_enabled()
        && SystemCommit::sample().is_some_and(|commit| !drawn_commit_headroom_low(commit.headroom()));
    prefetch_budget_for(available, vram, constrained)
}

#[test]
fn constrained_prefetch_keeps_small_batches_and_respects_memory() {
    const MIB: u64 = 1 << 20;
    assert_eq!(prefetch_budget_for(2048 * MIB, Some(512 * MIB), false), None);
    assert_eq!(prefetch_budget_for(2048 * MIB, Some(512 * MIB), true), Some(PrefetchBudget { keep: 48, batch: 2 }));
    assert_eq!(prefetch_budget_for(300 * MIB, Some(512 * MIB), true), Some(PrefetchBudget { keep: 12, batch: 1 }));
    assert_eq!(prefetch_budget_for(255 * MIB, Some(512 * MIB), true), None);
    assert_eq!(prefetch_budget_for(2048 * MIB, Some(255 * MIB), true), None);
    assert_eq!(prefetch_budget_for(2048 * MIB, None, true), None);
    assert_eq!(prefetch_budget_for(4096 * MIB, None, false), Some(PrefetchBudget { keep: usize::MAX, batch: 16 }));
}

#[test]
fn speculative_startup_leaves_vram_for_the_world_on_small_cards() {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    let budget = 5 * GIB;

    assert_eq!(prefetch_vram_room(8 * GIB, budget, 3 * GIB), 2 * GIB);
    assert_eq!(prefetch_vram_room(12 * GIB, budget, 3 * GIB + MIB), 0);
    assert_eq!(prefetch_vram_room(16 * GIB, budget, 3 * GIB + MIB), 2 * GIB - MIB);
    assert_eq!(prefetch_vram_room(0, budget, 3 * GIB + MIB), 2 * GIB - MIB);
    assert_eq!(prefetch_vram_room(8 * GIB, 0, MIB), 0);
}

/// Whether [`prefetch_slow`] is actively warming recorded pipelines at startup.
static PREFETCH_ACTIVE: AtomicBool = AtomicBool::new(false);

struct PrefetchActiveGuard;

impl Drop for PrefetchActiveGuard {
    fn drop(&mut self) {
        PREFETCH_ACTIVE.store(false, Ordering::Release);
    }
}

/// Rebuild only the measured compute PSOs in this startup pass. They go to
/// the existing compute lane, whose priority is still below real draw requests.
pub(super) fn startup_compute_prefetch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LX_DXR_STARTUP_COMPUTE_PREFETCH").is_some_and(|v| v == "1"))
}

/// Start the recorded frame's pipelines while the title is at startup.
fn prefetch_slow() {
    let spawned = std::thread::Builder::new().name("lx-slow-pipelines".into()).spawn(|| {
        let Some(initial) = prefetch_budget() else {
            tracing::info!("LX pipelines: startup history preparation skipped at the memory floor");
            return;
        };
        PREFETCH_ACTIVE.store(true, Ordering::Release);
        let _active = PrefetchActiveGuard;
        let began = Instant::now();
        let compute_only = startup_compute_prefetch();
        let limit = if compute_only { initial.keep.min(96) } else { initial.keep };
        let entry_graphics = compute_only
            && std::env::var_os("LX_DXR_WARM_MAP_GRAPHICS").is_some_and(|v| v == "1");
        let recipes = super::created::slow_recipes(limit, compute_only, entry_graphics);
        let mut in_flight: Vec<Arc<Pending>> = Vec::new();
        let mut batch_end = 0;
        let mut submitted = 0;
        let mut quad_variants = 0;
        let mut graphics_submitted = 0;
        let stop = 'prefetch: {
            for (index, (recipe, shaders, quad)) in recipes.into_iter().enumerate() {
                if index == batch_end {
                    // Resample after each admitted batch, since the title and
                    // the driver are also allocating while we warm the cache.
                    loop {
                        if began.elapsed() >= Duration::from_secs(90)
                            || (compute_only && crate::world::world_since().is_some())
                        {
                            break 'prefetch Some("startup window elapsed");
                        }
                        let Some(budget) = prefetch_budget().filter(|budget| index < budget.keep) else {
                            break 'prefetch Some("memory budget");
                        };
                        let batch = initial.batch.min(budget.batch);
                        let slots = if compute_only {
                            // A backlog of graphics PSOs is not a reason to postpone
                            // every measured compute dependency. Bound our own work.
                            in_flight.retain(|p| {
                                p.made.get().is_none() && !p.warmed.load(Ordering::Relaxed)
                                    && matches!(p.queue_state.load(Ordering::Relaxed), QUEUED | REQUESTED | MAKING)
                            });
                            batch.min(4).saturating_sub(in_flight.len())
                        } else {
                            let outstanding = if budget.batch == 16 {
                                WORKERS.load(Ordering::Relaxed).max(1)
                            } else {
                                budget.batch as u64 - 1
                            };
                            if waiting() <= outstanding { batch } else { 0 }
                        };
                        if slots != 0 {
                            batch_end = (index + slots).min(budget.keep);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                let base = shared(Pending::new(shaders, recipe.graphics()));
                let pending = if quad {
                    quad_variants += 1;
                    shared(Pending::quad_of(&base))
                } else {
                    base
                };
                queue(&pending);
                if compute_only {
                    // The first simulation tick can precede the first rendered world
                    // frame by many seconds. While preparing that frame, give measured
                    // compute work a place ahead of other speculative compute jobs.
                    if pending.computes() {
                        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).prefer_startup_compute(&pending);
                    } else {
                        graphics_submitted += 1;
                    }
                    in_flight.push(Arc::clone(&pending));
                }
                trace_replay(&pending, "prefetch");
                submitted += 1;
            }
            None
        };
        if submitted != 0 || stop.is_some() {
            tracing::info!(submitted, quad_variants, compute_only, graphics_submitted, stop = stop.unwrap_or("catalog exhausted"), ms = began.elapsed().as_millis() as u64,
                "LX pipelines: early preparation from the catalog ended");
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "LX pipelines: could not start slow PSO prefetch");
    }
}

/// Queues every pipeline the list of earlier runs names
/// (`super::created`), on a thread of its own, and starts the progress
/// ([`progress`]). The title creates its first pipelines in its first
/// seconds, before its menu; from then the workers have the whole set, the
/// second batch included, which the title itself creates only when its
/// world loads.
///
/// Prewarm quad mask variants ([Pending::quad_of]) only for pipeline
/// keys a previous draw requested. A first request for a new
/// variant is handled by ready, including its usual cache lookup.
fn listed(limit: Option<usize>, interactive: bool) {
    if interactive {
        HOLD.store(true, Ordering::Relaxed);
    }
    let spawned = std::thread::Builder::new().name("larp-pipelines-listed".into()).spawn(move || {
        // Below the title's own threads (neo 110b2b1): queueing tens of
        // thousands of listed pipelines must not take the cores the title's
        // start-up jobs need. `LARP_LISTED_PRIORITY=normal` keeps normal.
        if listed_below_normal() {
            // SAFETY: a plain call on our own thread.
            unsafe {
                use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
        }
        let began = Instant::now();
        // Offline Prepare always visits and describes its catalogue as before.
        if interactive {
            super::manifest::load();
        }
        let mut stored = match super::created::ShaderCatalog::open() {
            Ok(catalog) => catalog,
            Err(error) => {
                tracing::warn!(%error, "pipelines: saved shader catalog could not be read");
                None
            }
        };
        let with_variant = super::created::quads();
        let [mut queued, mut variants, mut without_shader] = [0u64; 3];
        super::created::visit_list(limit, !interactive, |listed| {
            let shaders: Option<Vec<Arc<Shader>>> = listed
                .shaders
                .iter()
                .map(|(stage, hash)| stored.as_mut()?.resolve(stage, hash))
                .collect();
            let Some(shaders) = shaders else {
                without_shader += 1;
                crate::shader_cache::prepare::failed();
                return;
            };
            let p = shared(Pending::new(shaders, listed.graphics()));
            if crate::shader_cache::prepare::active() {
                if p.shaders.is_empty() || super::skipped_shader(&p.shaders).is_some() {
                    crate::shader_cache::prepare::failed();
                } else {
                    for shader in &p.shaders {
                        crate::shader_cache::prepare::expect(shader.content_hash, &shader.container, false);
                    }
                }
            }
            queue(&p);
            queued += 1;
            if p.graphics.is_some() && with_variant.contains(p.key()) {
                if crate::shader_cache::prepare::active() {
                    for shader in p.shaders.iter().filter(|s| s.stage == "pixel") {
                        crate::shader_cache::prepare::expect(shader.content_hash, &shader.container, true);
                    }
                }
                queue(&shared(Pending::quad_of(&p)));
                variants += 1;
            }
        });
        tracing::info!(
            listed = queued + without_shader,
            queued,
            quad_mask_variants = variants,
            without_a_stored_shader = without_shader,
            ms = began.elapsed().as_millis() as u64,
            "pipelines: those of the title's creations in earlier runs are queued"
        );
        crate::shader_cache::prepare::visited(queued + without_shader);
        // The workers are already making the listed PSOs. Use this thread
        // for the layer's own, which the title never creates. Not in the
        // offline prepare run, which has no window to draw to.
        if interactive {
            crate::host::preload_depth_planes();
            crate::overlay::preload_blend();
        }
        LISTED_QUEUED.store(true, Ordering::Release);
    });
    if let Err(e) = spawned {
        crate::shader_cache::prepare::failed();
        tracing::warn!(error = %e, "pipelines: no thread to queue the listed ones");
        LISTED_QUEUED.store(true, Ordering::Release);
    }
    if interactive {
        progress();
    }
}

/// Whether the thread that queues the listed pipelines runs below normal
/// priority (the default). `LARP_LISTED_PRIORITY=normal|1` leaves it at normal.
fn listed_below_normal() -> bool {
    !matches!(
        std::env::var("LARP_LISTED_PRIORITY").ok().map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("normal" | "1")
    )
}

/// The standalone prepare command warms the cache for the next process.
static OFFLINE_PREPARE: OnceLock<()> = OnceLock::new();

/// Fill the same on-disk library as a title run, using only recorded recipes.
pub(crate) fn prepare_listed(limit: Option<usize>) -> Result<(), &'static str> {
    let _ = OFFLINE_PREPARE.set(());
    let _ = KEEP_DRAWN_ENABLED.set(false);
    let proof = super::created::prepare_proof(limit);
    let tracking = proof.is_some() && crate::shader_cache::prepare::begin();
    let result = drain_prepare(limit);
    if let Some(proof) = proof.filter(|_| tracking) {
        crate::shader_cache::prepare::finish(proof, result.is_ok());
    }
    result
}

fn drain_prepare(limit: Option<usize>) -> Result<(), &'static str> {
    if !workers() {
        return Err("host pipeline workers could not start");
    }
    listed(limit, false);
    let mut observed = (false, 0, 0);
    let mut last_progress = Instant::now();
    let mut last_report = last_progress;
    loop {
        let catalog_queued = LISTED_QUEUED.load(Ordering::Acquire);
        let waiting = WAITING.load(Ordering::Acquire);
        if catalog_queued && waiting == 0 {
            return Ok(());
        }
        let completed = FINISHED.load(Ordering::Relaxed);
        let state = (catalog_queued, completed, waiting);
        if state != observed {
            observed = state;
            last_progress = Instant::now();
        }
        if last_report.elapsed() >= Duration::from_secs(30) {
            tracing::info!(catalog_queued, completed, waiting, "LX pipelines: offline preparation progress");
            last_report = Instant::now();
        }
        if last_progress.elapsed() >= Duration::from_secs(180) {
            tracing::warn!(
                catalog_queued, completed, waiting,
                busy_workers = BUSY.load(Ordering::Relaxed),
                "LX pipelines: offline preparation made no progress for 180 seconds"
            );
            return Err("pipeline preparation stopped making progress; completed cache files were kept");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether [`listed`] has queued all it had.
static LISTED_QUEUED: AtomicBool = AtomicBool::new(false);

/// Whether the title is kept at its menu ([`holding_input`]).
static HOLD: AtomicBool = AtomicBool::new(false);

/// Whether the title gets no input yet: from its first creation of a
/// pipeline until the workers' queue has been empty for [`HOLD_EMPTY`]
/// with the listed pipelines queued. The title's menu shows and its world
/// does not start; the menu's own first batch is created within 4 s of
/// the first creation (58,003 graphics pipelines), far
/// faster than the workers make it, so a queue that long empty has no
/// more coming before a button is pressed. Held once: the pipelines the title creates
/// later (the second batch of a first run, with no list; tens in play)
/// are made beside the title.
pub fn holding_input() -> bool {
    HOLD.load(Ordering::Relaxed)
}

fn release_hold() {
    // Change the admission predicate under the dequeue lock, then wake
    // workers that were waiting for work when their startup-only slot expired.
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if HOLD.swap(false, Ordering::Relaxed) {
        HOLD_ENDED.store(true, Ordering::Relaxed);
        AVAILABLE.notify_all();
    }
}

/// The menu's hold has ended.
static HOLD_ENDED: AtomicBool = AtomicBool::new(false);

/// `LARP_KEEP_LOAD_PIPELINES=1` (off unless set, from xiaohu v3.3.0) and a creation now falls
/// in the world's load: after the menu's hold, before the title's render phases are built.
/// What the title creates then is kept once made, not released until a draw asks, which its
/// first frames would have to make again. Not while Windows' commit headroom is low.
fn in_world_load() -> bool {
    // How many of them are kept: [`world_load_place`].
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_KEEP_LOAD_PIPELINES").is_ok_and(|v| v.trim() == "1"))
        && HOLD_ENDED.load(Ordering::Relaxed)
        && FIRST_RENDER_PHASES.get().is_none()
        && !render_phases_ready()
        && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
}

/// The most pipelines the world's load keeps when the Windows commit headroom is under every one
/// of [`WORLD_LOAD_TIERS`] or unknown: the world's first second made 139 at their draws in one run.
const WORLD_LOAD_FLOOR: usize = 256;

/// The larger caps, the highest first: from this much commit headroom (bytes), at most this many.
const WORLD_LOAD_TIERS: [(u64, usize); 2] = [(16 << 30, 1024), (8 << 30, 512)];

fn world_load_cap(headroom_bytes: Option<u64>) -> usize {
    headroom_bytes
        .and_then(|headroom| WORLD_LOAD_TIERS.iter().find(|(from, _)| headroom >= *from))
        .map_or(WORLD_LOAD_FLOOR, |(_, cap)| *cap)
}

/// Counts one more pipeline in `kept` if that leaves it within `cap`, and says whether it did.
fn take_world_load_place(kept: &AtomicU64, cap: usize) -> bool {
    kept.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        usize::try_from(n).is_ok_and(|n| n < cap).then_some(n + 1)
    })
    .is_ok()
}

/// A place for one more of the world's load pipelines, as many as the commit headroom at the
/// first of them allows.
fn world_load_place() -> bool {
    static CAP: OnceLock<usize> = OnceLock::new();
    static KEPT: AtomicU64 = AtomicU64::new(0);
    let cap = *CAP.get_or_init(|| world_load_cap(SystemCommit::sample().map(|commit| commit.headroom())));
    take_world_load_place(&KEPT, cap)
}

#[cfg(test)]
#[test]
fn the_world_load_keeps_as_many_as_commit_headroom_allows() {
    const GIB: u64 = 1 << 30;
    assert_eq!(world_load_cap(None), 256);
    assert_eq!(world_load_cap(Some(8 * GIB - 1)), 256);
    assert_eq!(world_load_cap(Some(8 * GIB)), 512);
    assert_eq!(world_load_cap(Some(16 * GIB)), 1024);
    let kept = AtomicU64::new(0);
    assert!(take_world_load_place(&kept, 2));
    assert!(take_world_load_place(&kept, 2));
    assert!(!take_world_load_place(&kept, 2));
    assert_eq!(kept.load(Ordering::Relaxed), 2);
}

const HOLD_EMPTY: Duration = Duration::from_secs(3);
const STARTUP_STALL: Duration = Duration::from_secs(180);

/// `LARP_PIPELINE_STUCK_S` (from Bogdy V2.2/V2.4, seconds; unset: 180 as before, `0` or
/// `off`: no limit, otherwise at least 30): how long the startup wait goes with no
/// pipeline made, and some waiting, before it is ended ([`startup_stalled`]). The loading
/// screen only; the control hold of Bogdy's version is not ported.
fn startup_stall() -> Option<Duration> {
    static S: OnceLock<u64> = OnceLock::new();
    let s = *S.get_or_init(|| parse_stuck_s(std::env::var("LARP_PIPELINE_STUCK_S").ok().as_deref()));
    (s > 0).then(|| Duration::from_secs(s))
}

fn parse_stuck_s(raw: Option<&str>) -> u64 {
    match raw.map(str::trim) {
        None | Some("") => STARTUP_STALL.as_secs(),
        Some(v) if v.eq_ignore_ascii_case("off") => 0,
        Some(v) => v.parse::<u64>().map_or(STARTUP_STALL.as_secs(), |s| if s == 0 { 0 } else { s.max(30) }),
    }
}

fn startup_stalled(waiting: u64, time_without_completion: Duration) -> bool {
    waiting != 0 && startup_stall().is_some_and(|limit| time_without_completion >= limit)
}

#[cfg(test)]
#[test]
fn the_stuck_limit_keeps_180_s_unless_asked() {
    assert_eq!(parse_stuck_s(None), 180);
    assert_eq!(parse_stuck_s(Some("")), 180);
    assert_eq!(parse_stuck_s(Some("junk")), 180);
    assert_eq!(parse_stuck_s(Some("0")), 0);
    assert_eq!(parse_stuck_s(Some("off")), 0);
    assert_eq!(parse_stuck_s(Some("5")), 30);
    assert_eq!(parse_stuck_s(Some("90")), 90);
}

#[cfg(test)]
#[test]
fn startup_requires_pending_work_and_a_full_stall_window() {
    assert!(!startup_stalled(0, STARTUP_STALL));
    assert!(!startup_stalled(1, STARTUP_STALL - Duration::from_millis(1)));
    assert!(startup_stalled(1, STARTUP_STALL));
}

/// Whether the title stands in [`wait_until_all_made`] (its watchdog is
/// fed meanwhile, [`feeder`]).
static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// Waits for startup warming on the title's loading thread,
/// where the title itself waits for its pipeline jobs,
/// at the end of the routine that builds its render phases
/// (`frame_render_phases_create`).
/// That routine's constructors create the
/// title's second batch, some 23,500 pipelines, after the start is
/// pressed, and then wait with no limit for the console's compiles; here
/// a creation returns at once, so that wait is over at once and the world
/// started 23 s later with the batch still being made. In a run whose
/// list named the batch ([`listed`]) the queue is empty by then, and this
/// returns at once; in a first run the title stands on its loading screen
/// until the batch is made, the count at the top ([`progress`]).
pub fn wait_until_all_made() {
    let began = Instant::now();
    let _ = FIRST_RENDER_PHASES.set(began);
    let queued_at_start = waiting();
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    // When requests wait for their real dependencies, the render phase
    // need not wait indefinitely for speculative warming elsewhere.
    let prefetch_window = play_on_demand().then_some(Duration::from_secs(4));
    let preload = preload_asked(std::env::var("LARP_PRELOAD").ok().as_deref());
    let mut finished = FINISHED.load(Ordering::Relaxed);
    let mut last_completion = began;
    // `LARP_HOLD_MAX_S=<seconds>` (off unless set, from jaxe v2026.12.13.1): the longest this
    // wait holds the title; the pipelines still missing are made when drawn.
    let hard_cap = std::env::var("LARP_HOLD_MAX_S").ok().and_then(|v| v.trim().parse().ok()).map(Duration::from_secs);
    while waiting() > 0 && prefetch_window.is_none_or(|window| began.elapsed() < window) {
        if hard_cap.is_some_and(|cap| began.elapsed() >= cap) {
            tracing::warn!(queued = waiting(), "LX pipelines: the wait's cap (LARP_HOLD_MAX_S) is reached");
            release_hold();
            break;
        }
        let completed = FINISHED.load(Ordering::Relaxed);
        if completed != finished {
            finished = completed;
            last_completion = Instant::now();
        }
        if !preload && startup_stalled(waiting(), last_completion.elapsed()) {
            tracing::warn!(queued = waiting(), "LX pipelines: ending a stalled startup wait");
            release_hold();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    AT_PHASES.store(false, Ordering::Relaxed);
    crate::drivercache::warm_after_phases();
    tracing::info!(
        queued_at_its_start = queued_at_start,
        still_queued = waiting(),
        ms = began.elapsed().as_millis() as u64,
        "LX pipelines: the title can continue past its startup render phases"
    );
}

/// Attempts that left the queue, including cache skips and commit deferrals.
static FINISHED: AtomicU64 = AtomicU64::new(0);
static SPECULATIVE_DEFERRED: AtomicU64 = AtomicU64::new(0);

/// One attempt left the queue.
fn finished() {
    FINISHED.fetch_add(1, Ordering::Relaxed);
    if WAITING.fetch_sub(1, Ordering::AcqRel) == 1 {
        say_drained();
    }
}

/// Starts the thread that shows the queue's progress across the top of
/// the picture while pipelines are being made, a bar and "made / of" for
/// the batch since the queue was last empty (while the title is held, and
/// later for a batch of [`SHOWN_FROM`] or more), and that ends the hold.
fn progress() {
    /// A batch smaller than this after the hold is not shown: a handful
    /// made in play would flash the bar.
    const SHOWN_FROM: u64 = 10;
    let spawned = std::thread::Builder::new().name("larp-pipelines-progress".into()).spawn(|| {
        let compute_lookahead = compute_lookahead_enabled();
        let measured_disk = measured_play_enabled() && measured_play_disk_enabled();
        let gfx_lookahead = graphics_lookahead_enabled();
        let lookahead = compute_lookahead || gfx_lookahead;
        let preload = preload_asked(std::env::var("LARP_PRELOAD").ok().as_deref());
        if lookahead {
            let _ = COMPUTE_PROGRESS_THREAD.set(std::thread::current());
        }
        let mut compute_sample: Option<Instant> = None;
        // What was finished when the batch began, and since when the queue is empty.
        let mut batch_from = FINISHED.load(Ordering::Relaxed);
        // The cache outcomes seen when the batch began (larpcity/larp#6016).
        let mut previous = CacheCounts::default();
        let mut last_report = Instant::now();
        let mut last_finish_at = last_report;
        let mut last_finished = FINISHED.load(Ordering::Relaxed);
        let mut reported_stall = false;
        let mut empty_since: Option<Instant> = None;
        let mut shown: Option<(u64, u64, CacheCounts)> = None;
        let mut last_commit_sample = Instant::now();
        let mut commit_warning_active = false;
        let mut started_code_release = false;
        let mut code_release: Option<super::ShaderCodeRelease> = None;
        loop {
            std::thread::park_timeout(Duration::from_millis(250));
            if lookahead && compute_sample.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
                compute_sample = Some(Instant::now());
                let physical = crate::host::available_physical_ram().unwrap_or(0);
                let video_memory = crate::host::host().and_then(crate::host::Host::video_memory);
                let vram = video_memory.map(|[budget, used, ..]| budget.saturating_sub(used));
                let commit = SystemCommit::sample().map(|commit| commit.headroom());
                if measured_disk {
                    let room = measured_play_disk_room(physical, video_memory, commit);
                    if room != MEASURED_PLAY_DISK_ROOM.swap(room, Ordering::AcqRel) {
                        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                        AVAILABLE.notify_one();
                    }
                }
                if compute_lookahead {
                    let slots = compute_lookahead_slots(physical, vram, commit);
                    if COMPUTE_LOOKAHEAD_LIMIT.swap(slots, Ordering::Release) != slots {
                        tracing::debug!(slots, "LX pipelines: compute lookahead memory limit");
                    }
                }
                if gfx_lookahead {
                    let slots = graphics_lookahead_slots(physical, vram, commit);
                    if GRAPHICS_LOOKAHEAD_LIMIT.swap(slots, Ordering::Release) != slots {
                        tracing::debug!(slots, "LX pipelines: graphics lookahead memory limit");
                    }
                }
            }
            if (keep_graphics_pipelines() || keep_drawn_pipelines_enabled() || lookahead)
                && last_commit_sample.elapsed() >= COMMIT_SAMPLE_INTERVAL
            {
                last_commit_sample = Instant::now();
                let commit_sample = SystemCommit::sample();
                if let Some(commit) = commit_sample {
                    if keep_graphics_pipelines() {
                        let low = commit.headroom() < LOW_COMMIT_HEADROOM_BYTES;
                        if low && !commit_warning_active {
                            commit.report(LOW_COMMIT_HEADROOM_BYTES, "running");
                        }
                        commit_warning_active = low;
                    }
                    if keep_drawn_pipelines_enabled() && drawn_commit_headroom_low(commit.headroom()) {
                        refresh_drawn_commit_guard();
                    }
                }
            }
            if compute_lookahead {
                service_compute_lookahead();
            }
            if gfx_lookahead {
                service_graphics_lookahead();
            }
            let waiting = WAITING.load(Ordering::Relaxed);
            let finished = FINISHED.load(Ordering::Relaxed);
            let made = finished.saturating_sub(batch_from);
            let of = made + waiting;
            if finished != last_finished || waiting == 0 {
                last_finished = finished;
                last_finish_at = Instant::now();
                reported_stall = false;
            }
            if waiting > 0 && !reported_stall && last_finish_at.elapsed() >= Duration::from_secs(90) {
                reported_stall = true;
                tracing::warn!(
                    made, waiting,
                    busy_workers = BUSY.load(Ordering::Relaxed),
                    title_held = HOLD.load(Ordering::Relaxed),
                    startup_render_phase = AT_PHASES.load(Ordering::Relaxed),
                    "LX pipelines: no completion in 90 seconds"
                );
            }
            let totals = CacheCounts::read();
            let counts = totals.since(previous);
            let compiled = counts.new;
            let reused = counts.loaded.saturating_add(counts.skipped);
            if !preload
                && HOLD.load(Ordering::Relaxed)
                && LISTED_QUEUED.load(Ordering::Acquire)
                && startup_stalled(waiting, last_finish_at.elapsed())
            {
                tracing::warn!(waiting, "LX pipelines: releasing input after a stalled startup");
                release_hold();
            }
            let hold = HOLD.load(Ordering::Relaxed);
            if waiting > 0 && last_report.elapsed() >= Duration::from_secs(30) {
                tracing::info!(
                    made, waiting, compiled, reused,
                    loaded_with_blob = counts.loaded,
                    skipped_with_blob = counts.skipped,
                    title_held = hold,
                    "LX pipelines: progress"
                );
                last_report = Instant::now();
            }
            if waiting == 0 {
                let since = *empty_since.get_or_insert_with(Instant::now);
                if hold && LISTED_QUEUED.load(Ordering::Acquire) && since.elapsed() >= HOLD_EMPTY {
                    if !preload {
                        crate::driver_workers::limit_after_preload();
                    }
                    release_hold();
                    tracing::info!(
                        made,
                        resident_graphics = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
                        loaded_with_blob = super::blobs::LOADED.load(Ordering::Relaxed),
                        skipped_with_blob = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                        created_without_blob = super::blobs::MADE.load(Ordering::Relaxed),
                        "pipelines: every queued one is made, the title gets its input"
                    );
                    if preload {
                        preload_done(made);
                    }
                }
                if !HOLD.load(Ordering::Relaxed) {
                    if !preload && !started_code_release && finished != 0 && LISTED_QUEUED.load(Ordering::Acquire) {
                        started_code_release = true;
                        code_release = super::ShaderCodeRelease::begin();
                    }
                    if code_release.as_mut().is_some_and(super::ShaderCodeRelease::release_slice) {
                        code_release = None;
                    }
                    batch_from = FINISHED.load(Ordering::Relaxed);
                    previous = totals;
                    if shown.take().is_some() {
                        crate::overlay::hide_top();
                    }
                    continue;
                }
            } else {
                empty_since = None;
            }
            if (hold || of >= SHOWN_FROM) && shown != Some((made, of, counts)) {
                shown = Some((made, of, counts));
                crate::overlay::show_at_top(progress_panel(made, of, counts));
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread for their progress, the title is not held at its menu");
        release_hold();
    }
}

// Cache operations, sampled apart from queue completion: a warm graphics entry can be
// skipped without loading or creating a pipeline (larpcity/larp#6016).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CacheCounts {
    loaded: u64,
    skipped: u64,
    new: u64,
}

impl CacheCounts {
    fn read() -> Self {
        Self {
            loaded: super::blobs::LOADED.load(Ordering::Relaxed),
            skipped: super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            new: super::blobs::MADE.load(Ordering::Relaxed),
        }
    }

    fn since(self, previous: Self) -> Self {
        Self {
            loaded: self.loaded.saturating_sub(previous.loaded),
            skipped: self.skipped.saturating_sub(previous.skipped),
            new: self.new.saturating_sub(previous.new),
        }
    }
}

/// The progress panel: the count, what the cache did (loaded, skipped, new), and a bar under it.
fn progress_panel(made: u64, of: u64, counts: CacheCounts) -> crate::overlay::Panel {
    use larp_core::i18n::text;
    let detail = format!(
        "{} {}  {} {}  {} {}",
        text("overlay.pipelines_loaded"),
        counts.loaded,
        text("overlay.pipelines_skipped"),
        counts.skipped,
        text("overlay.pipelines_new"),
        counts.new,
    );
    progress_panel_rows(text("overlay.preparing_pipelines"), Some(&detail), made, of)
}

#[cfg(test)]
fn progress_panel_with_title(title: &str, made: u64, of: u64) -> crate::overlay::Panel {
    progress_panel_rows(title, None, made, of)
}

fn progress_panel_rows(title: &str, detail: Option<&str>, made: u64, of: u64) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    use larp_core::i18n::display_width;
    const MIN_COLUMNS: usize = 40;
    const GAP: usize = 2;
    const ACCENT: [u8; 3] = [255, 99, 107];
    let count = format!("{made} / {of}");
    let count_w = display_width(&count) as u16;
    let needed = display_width(title)
        .saturating_add(GAP + usize::from(count_w))
        .max(detail.map_or(0, display_width));
    let columns = u16::try_from(needed.max(MIN_COLUMNS)).unwrap_or(u16::MAX);
    let filled = if of == 0 {
        u16::MAX
    } else {
        (u128::from(made.min(of)) * u128::from(u16::MAX) / u128::from(of)) as u16
    };
    let mut rows = vec![Row {
        band: Band::Plain,
        spans: vec![
            Span { column: 0, text: title.into(), tone: Tone::Rgb(ACCENT) },
            Span { column: columns - count_w, text: count, tone: Tone::Rgb(ACCENT) },
        ],
    }];
    if let Some(detail) = detail {
        rows.push(Row {
            band: Band::Plain,
            spans: vec![Span { column: 0, text: detail.into(), tone: Tone::Rgb(ACCENT) }],
        });
    }
    rows.push(Row { band: Band::Meter { parts: vec![(filled, ACCENT)], mark: None, thick: 4 }, spans: Vec::new() });
    Panel { columns, rows }
}

#[cfg(test)]
#[test]
fn pipeline_progress_count_never_overlaps_the_translated_title() {
    use larp_core::i18n::display_width;
    for (title, made, total) in [
        ("Compiling pipelines", 112, 83_495),
        ("Carregando cache de pipelines", 112, 83_495),
        ("正在編譯管線", u64::MAX - 1, u64::MAX),
    ] {
        let panel = progress_panel_with_title(title, made, total);
        let row = &panel.rows[0];
        let count = &row.spans[1];
        assert!(usize::from(count.column) >= display_width(title) + 2);
        assert_eq!(usize::from(count.column) + display_width(&count.text), usize::from(panel.columns));
    }
}

/// Title pipelines created (with shaders): graphics and mesh, compute.
static CREATED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The frame a wait budget belongs to (none before the first wait) and what
/// was waited of it, or is taken by a thread waiting now.
type FrameSpent = (Option<u64>, Duration);

/// Waits for `p` while frame `frame` has budget left ([`WAIT_BUDGET`]).
///
/// The frame's budget is one for all threads together: a thread that
/// waits takes what is left of it and gives back what it did not use.
/// Counted only when a wait had ended, the budget was one per thread: each
/// of the title's five recording threads began its first wait of a frame
/// with nothing counted yet and waited the whole half second, 2.5 s of
/// waiting in every frame in which pipelines were being made (several runs:
/// "2504 ms waiting for pipelines" in each such frame).
///
/// The budget is the newest frame's: a thread still recording an older
/// frame when a newer one has begun gets nothing. Reset for it, the count
/// went back to that older frame, the next thread on the newer frame reset
/// it again, and each of them waited a whole budget (larp #4270).
fn run_with_frame_budget(
    spent_lock: &Mutex<FrameSpent>,
    budget: Duration,
    frame: u64,
    f: impl FnOnce(Duration),
) {
    let left = {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        match spent.0 {
            Some(newest) if frame < newest => Duration::ZERO,
            Some(newest) if frame == newest => {
                let left = budget.saturating_sub(spent.1);
                spent.1 += left;
                left
            }
            // No frame yet, or a newer one: its budget begins, taken whole.
            _ => {
                *spent = (Some(frame), budget);
                budget
            }
        }
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    f(left);
    let waited = started.elapsed().min(left);
    {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == Some(frame) {
            spent.1 = spent.1.saturating_sub(left - waited);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        started.elapsed().as_micros() as u64,
    );
}

fn wait(p: &Pending, frame: u64) {
    let _wait = crate::hitch::measure_wait(crate::hitch::WaitKind::Pipeline);
    let _zone = larp_tracy::zone!("pipeline: wait in the frame's budget");
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now).
    static SPENT: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
    run_with_frame_budget(&SPENT, WAIT_BUDGET, frame, |left| {
        // (A graphics pipeline takes a driver well under the budget mostly;
        // one made here can take longer, and the frame's budget is spent then.)
        if !p.computes() && let Some(guard) = claim(p) {
            make_here(p, guard);
        } else {
            until_made(p, left);
        }
    });
}

/// Waits up to `budget` per title frame (shared across all threads) for a
/// worker to finish `p`, never calling `make_here()` on the title thread.
fn wait_budgeted(p: &Pending, frame: u64, budget: Duration) {
    let _wait = crate::hitch::measure_wait(crate::hitch::WaitKind::Pipeline);
    let _zone = larp_tracy::zone!("pipeline: budgeted worker wait");
    static SPENT: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
    run_with_frame_budget(&SPENT, budget, frame, |left| {
        until_made(p, left);
    });
}

/// Where a pipeline stands with the makers.
const NOT_QUEUED: u8 = 0;
/// Listed, or created by the title, and asked for by nothing yet.
const QUEUED: u8 = 1;
/// A draw or dispatch asks for it now ([`ready`]): ahead of the queued.
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;
/// Only a draw or dispatch can requeue a deferred speculative attempt.
const DEFERRED_COMPILE: u8 = 4;
const GRAPHICS_SCAN: usize = 256;

struct Queue {
    /// Compute pipelines, made ahead of the graphics variants: the slowest
    /// to make start with every worker free, not as the last few. (Each
    /// lane in the order queued: largest shaders first took a quarter
    /// longer, 2,164 s against 1,731 s for the whole set made anew.)
    compute_queued: VecDeque<Arc<Pending>>,
    queued: VecDeque<Arc<Pending>>,
    requested: VecDeque<Arc<Pending>>,
    measured_play_disk: Option<Arc<Pending>>,
    entry_secondary_worker: Option<usize>,
    started: BTreeSet<usize>,
    compiling: Vec<(usize, usize)>,
    prefer_graphics_next: bool,
}

impl Queue {
    const fn new() -> Self {
        Self {
            compute_queued: VecDeque::new(),
            queued: VecDeque::new(),
            requested: VecDeque::new(),
            measured_play_disk: None,
            entry_secondary_worker: None,
            started: BTreeSet::new(),
            compiling: Vec::new(),
            prefer_graphics_next: false,
        }
    }

    /// Queues a pipeline, or puts a queued one among those asked for.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        let retrying = prev == DEFERRED_COMPILE && priority == REQUESTED;
        if (prev >= priority && !retrying)
            || (priority == QUEUED && p.warmed.load(Ordering::Relaxed))
        {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if p.computes() {
            self.compute_queued.push_back(p.clone());
        } else {
            self.queued.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED || retrying)
    }

    fn done(&mut self, worker: usize) {
        self.compiling.retain(|&(owner, _)| owner != worker);
        if self.entry_secondary_worker == Some(worker) {
            self.entry_secondary_worker = None;
        }
    }

    fn pop_entry_assist(&mut self, worker: usize, min_cost: u16) -> Option<Arc<Pending>> {
        if worker != 0 && self.entry_secondary_worker.is_some() {
            return None;
        }
        let pending = self.pop_entry_compute(worker, min_cost)?;
        if worker != 0 {
            self.entry_secondary_worker = Some(worker);
        }
        Some(pending)
    }

    #[cfg(test)]
    fn pop(&mut self, worker: usize) -> Option<Arc<Pending>> {
        self.pop_with(worker, false, false)
    }

    fn prefer_startup_compute(&mut self, pipeline: &Arc<Pending>) {
        let Some(index) = self.compute_queued.iter().position(|p| Arc::ptr_eq(p, pipeline)) else { return };
        if index > 0 && let Some(pipeline) = self.compute_queued.remove(index) {
            self.compute_queued.push_front(pipeline);
        }
    }

    fn pop_compute(&mut self) -> Option<Arc<Pending>> {
        std::iter::from_fn(|| self.compute_queued.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED)
    }

    fn pop_with(&mut self, worker: usize, interleave_graphics: bool, requested_only: bool) -> Option<Arc<Pending>> {
        self.done(worker);
        // A requested entry can have been claimed by a title thread ([`claim`]).
        let requested = std::iter::from_fn(|| self.requested.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == REQUESTED);
        if requested.is_none() && !requested_only && let Some(p) = self.pop_measured_play_disk(MEASURED_PLAY_DISK_ROOM.load(Ordering::Acquire)) {
            self.begin(worker, &p);
            return Some(p);
        }
        if requested.is_none() && !requested_only && entry_priority_window() && let Some(p) = self.pop_entry_compute(worker, 1) {
            return Some(p);
        }
        // A queued entry can have been asked for since, and claimed.
        // While a title thread is making a pipeline synchronously (`HERE_NOW > 0`),
        // pause speculative background pops so workers do not contend on the driver's
        // pipeline-creation lock.
        let p = match requested {
            Some(p) => p,
            None if requested_only => return None,
            None if interleave_graphics => {
                let next = if self.prefer_graphics_next {
                    self.pop_graphics().or_else(|| self.pop_compute())
                } else {
                    self.pop_compute().or_else(|| self.pop_graphics())
                }?;
                self.prefer_graphics_next = next.computes();
                next
            }
            None => self.pop_compute().or_else(|| self.pop_graphics())?,
        };
        self.begin(worker, &p);
        Some(p)
    }

    fn pop_measured_play_disk(&mut self, room: bool) -> Option<Arc<Pending>> {
        let p = self.measured_play_disk.as_ref()?;
        if p.queue_state.load(Ordering::Relaxed) != QUEUED {
            self.measured_play_disk = None;
            return None;
        }
        if !room || p.stage_keys().any(|shader| self.compiling.iter().any(|&(_, busy)| busy == shader))
        {
            return None;
        }
        self.measured_play_disk.take()
    }

    fn begin(&mut self, worker: usize, p: &Pending) {
        for shader in p.stage_keys() {
            if self.started.insert(shader) {
                self.compiling.push((worker, shader));
            }
        }
        p.queue_state.store(MAKING, Ordering::Relaxed);
    }

    /// Take the costliest measured map dependency after the requested lane.
    /// Preserve creation order when the measured cost is the same.
    fn pop_entry_compute(&mut self, worker: usize, min_cost: u16) -> Option<Arc<Pending>> {
        let (index, _) = self.compute_queued.iter().enumerate().filter_map(|(index, pending)| {
            let cost = pending.entry_compute.load(Ordering::Relaxed);
            (cost >= min_cost && pending.queue_state.load(Ordering::Relaxed) == QUEUED
                && !pending.stage_keys().any(|shader| self.compiling.iter().any(|&(_, busy)| busy == shader)))
                .then_some((index, cost))
        }).max_by_key(|&(index, cost)| (cost, std::cmp::Reverse(index)))?;
        let pending = self.compute_queued.remove(index)?;
        self.begin(worker, &pending);
        Some(pending)
    }

    /// Avoid duplicate first-time driver compilation when a later background
    /// item is ready. Never defer a draw request, compute job, or the only
    /// graphics work available.
    fn pop_graphics(&mut self) -> Option<Arc<Pending>> {
        while self.queued.front().is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != QUEUED) {
            self.queued.pop_front();
        }
        let index = if self.compiling.is_empty() {
            0
        } else {
            self.queued.iter().take(GRAPHICS_SCAN).position(|p| {
                p.queue_state.load(Ordering::Relaxed) == QUEUED
                    && !p.stage_keys().any(|shader| self.compiling.iter().any(|&(_, busy)| busy == shader))
            }).unwrap_or(0)
        };
        self.queued.remove(index)
    }
}
static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();

/// One worker can prepare an observed map dependency alongside a real
/// title request during startup. Existing memory and queue limits still apply.
fn entry_helper_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LX_DXR_ENTRY_COMPUTE_HELPER").is_some_and(|value| value == "1"))
}

fn entry_priority_window() -> bool {
    entry_helper_enabled() && startup_compute_prefetch()
        && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        && FIRST_RENDER_PHASES.get().is_none_or(|phase| phase.elapsed() < Duration::from_secs(90))
}

fn entry_helper_min_cost(worker: usize, requested_only: bool) -> Option<u16> {
    if !requested_only || FIRST_RENDER_PHASES.get().is_none() || !entry_priority_window() {
        return None;
    }
    if worker == 0 {
        return Some(1);
    }
    if crate::world::world_since().is_some() || COMPUTE_LOOKAHEAD_LIMIT.load(Ordering::Acquire) == 0 {
        return None;
    }
    static FLEX: OnceLock<bool> = OnceLock::new();
    if crate::perf_flags::env_bool_opt_in(
        &FLEX,
        "LX_DXR_ENTRY_COMPUTE_FLEX",
        "host pipelines: the next idle worker may take the second measured entry slot",
    ) {
        return Some(100);
    }
    static PAIR: OnceLock<bool> = OnceLock::new();
    (worker == 1 && crate::perf_flags::env_bool_opt_in(
        &PAIR,
        "LX_DXR_ENTRY_COMPUTE_PAIR",
        "host pipelines: a second worker helps the measured entry dependencies",
    ))
    .then_some(100)
}

/// Queues `p`, or puts it ahead of the queued for a draw that asks. Queue
/// changes and worker claims happen under the same lock.
/// A list binds `p`, ahead of its draws or dispatches (`LARP_PIPELINE_ASK_AHEAD=1`, off unless
/// set; Clancy 2.0, `b21b2c88`): if it is not made, it is asked for now, so the workers make it
/// while the title records on. Never waits and never makes a pipeline on the calling thread; the
/// draw still waits for its own. Only where every draw waits for its pipeline however long (the
/// title's watchdog fed): elsewhere an ask ahead would turn the draw's own making into a dropped
/// draw.
pub(crate) fn ask_ahead(p: &Arc<Pending>) {
    if !ask_ahead_on() || HEARTBEAT.load(Ordering::Relaxed) == 0 || p.made.get().is_some() {
        return;
    }
    ask_ahead_fed(p, workers);
}

fn ask_ahead_fed(p: &Arc<Pending>, workers: impl FnOnce() -> bool) {
    if p.base.is_some() || (p.ahead.load(Ordering::Relaxed) && p.queue_state.load(Ordering::Relaxed) >= REQUESTED) {
        return;
    }
    // Marked under the queue's lock, where a worker making it only for its blob decides whether
    // to let it go ([`Pending::release_if_unasked`]).
    let state = {
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        p.ahead.store(true, Ordering::Relaxed);
        p.queue_state.load(Ordering::Relaxed)
    };
    // (A deferred compile is past `REQUESTED` in number; the queue takes it again.)
    if (state < REQUESTED || state == DEFERRED_COMPILE) && workers() {
        start(p, REQUESTED);
    }
}

/// `LARP_PIPELINE_ASK_AHEAD` (read once).
fn ask_ahead_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_PIPELINE_ASK_AHEAD").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
        if on {
            tracing::info!("pipelines: one not made yet is asked for when a list binds it, ahead of its draw (LARP_PIPELINE_ASK_AHEAD)");
        }
        on
    })
}

#[cfg(test)]
mod ask_ahead_tests {
    use super::*;

    #[test]
    fn a_pipeline_bound_ahead_is_kept_and_not_asked_again() {
        let p = Arc::new(Pending::new(Vec::new(), None));
        assert!(p.needs_blob_only(false));
        ask_ahead_fed(&p, || false);
        assert!(!p.needs_blob_only(false));
        assert!(!p.release_if_unasked(false));
        assert_eq!(p.asked.load(Ordering::Relaxed), u64::MAX);
        p.queue_state.store(MAKING, Ordering::Relaxed);
        ask_ahead_fed(&p, || panic!("asked again"));
    }
}

fn start(p: &Arc<Pending>, priority: u8) {
    // An ask looks under the lock ([`Queue::push`]): a worker may be about
    // to release the pipeline it is making ([`Pending::make`]).
    if priority != REQUESTED && p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            p.make(false);
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        }
        AVAILABLE.notify_one();
    }
}

fn next(
    queue: &Mutex<Queue>,
    available: &Condvar,
    worker: usize,
    steady: usize,
    holding: impl Fn() -> bool,
) -> Option<Arc<Pending>> {
    let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if leaves(worker, steady, holding()) {
            queue.done(worker);
            return None;
        }
        let requested_only = HERE_NOW.load(Ordering::Acquire) > 0;
        let warming_compute = PREFETCH_ACTIVE.load(Ordering::Acquire) && startup_compute_prefetch();
        let interleave_graphics = play_on_demand() && !warming_compute;
        if let Some(p) = queue.pop_with(worker, interleave_graphics, requested_only) {
            return Some(p);
        }
        if let Some(min_cost) = entry_helper_min_cost(worker, requested_only)
            && let Some(p) = queue.pop_entry_assist(worker, min_cost)
        {
            static ASSISTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
            let count = ASSISTS[usize::from(worker != 0)].fetch_add(1, Ordering::Relaxed) + 1;
            if count.is_power_of_two() {
                tracing::info!(count, worker, "LX pipelines: prepared measured entry compute alongside a title request");
            }
            return Some(p);
        }
        queue = available.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

struct PreloadWorkerSettings {
    jobs: Option<usize>,
    saved: Option<String>,
}

static PRELOAD_WORKER_SETTINGS: OnceLock<PreloadWorkerSettings> = OnceLock::new();

/// The offline command can override workers once. Otherwise the environment
/// takes precedence over the saved setting (Larp f331b99e, Victory-xmem 55d6bb4c).
pub fn configure_preload_threads(jobs: Option<usize>, saved: Option<String>) {
    let _ = PRELOAD_WORKER_SETTINGS.set(PreloadWorkerSettings { jobs, saved });
}

/// How many workers make pipelines: three quarters of the logical
/// processors, 2 to 24. A worker is busy for the whole of a compile (the
/// driver's compiler runs on the calling thread), and the whole set is
/// made while the title stands at its menu ([`holding_input`]), where it
/// has little to do itself. On a 32-thread PC (16 cores) the
/// driver's compiles run side by side, at a cost each: the 176 compute
/// pipelines over 0.2 s that one run made one or two at a time took 344 s
/// there, 427 s with eight in flight (1.24 times as long each)
/// and 710 s with 24 (an offline warm of that time on an empty cache, our
/// translation on the same threads, 2.06 times): 8 / 1.24 = 6.5 and
/// 24 / 2.06 = 11.7 compiles' worth at once. Offline, 32 threads made the
/// 83,579 listed pipelines anew in 253 s.
///
/// Fewer on a PC with less memory ([`default_workers_for`]), and more
/// while the title is held at its menu ([`hold_workers_for`]): the second
/// count, of which those past the first leave when the hold ends.
/// `LARP_PRELOAD_THREADS` (aliases: `LARP_PIPELINE_WORKERS`, `LARP_PRELOAD_CPU`) sets one count for both:
/// `low`, `medium`, `high`, `max` or a number.
fn worker_count() -> (usize, usize) {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let ram_gib = total_ram_gib();
    let env_val = std::env::var("LARP_PRELOAD_THREADS")
        .or_else(|_| std::env::var("LARP_PIPELINE_WORKERS"))
        .or_else(|_| std::env::var("LARP_PRELOAD_CPU"))
        .ok();
    let configured = PRELOAD_WORKER_SETTINGS.get();
    let requested = env_val
        .as_deref()
        .or_else(|| configured.and_then(|policy| policy.saved.as_deref()))
        .map(|value| value.trim().to_ascii_lowercase());
    let asked = configured.and_then(|policy| policy.jobs.map(|n| n.clamp(1, 32))).or_else(|| match requested.as_deref() {
        Some("lx") => {
            const GIB: u64 = 1 << 30;
            let capacity = crate::host::available_physical_ram().map_or(2, |bytes| {
                match bytes / GIB {
                    10.. => 8,
                    6.. => 6,
                    4.. => 4,
                    _ => 2,
                }
            });
            // Tambem limitado pela memoria do PC (cada compilacao usa 400-600 MB): em 16 GB, 4 no maximo.
            Some(capacity.min((logical / 2).max(1)).min(memory_cap(ram_gib)))
        }
        Some("low") => Some((logical / 4).max(1)),
        Some("medium" | "med") => Some((logical / 2).max(2)),
        Some("high") => Some((logical * 3 / 4).clamp(2, 24)),
        Some("max" | "full") => Some(logical.clamp(2, 32)),
        Some(n) => n.parse::<usize>().ok().map(|v| v.clamp(1, 32)),
        None => None,
    });
    let (workers, while_held) = match asked {
        Some(n) => (n, n),
        None => {
            let windows_amd = crate::host::host().is_some_and(|h| h.is_amd()) && !crate::host::on_wine();
            let cap = if windows_amd { amd_worker_cap() } else { None };
            default_worker_counts_for(logical, ram_gib, cap)
        }
    };
    tracing::info!(workers, while_held, logical, ram_gib = ?ram_gib, "host pipeline workers: started");
    (workers, while_held)
}

/// Installed physical RAM in GiB (rounded down), or `None` if unavailable.
pub(crate) fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `dwLength` is initialized to the struct's exact size.
    if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 && mem.ullTotalPhys > 0 {
        Some(mem.ullTotalPhys >> 30)
    } else {
        None
    }
}

/// Windows virtual commit headroom (`ullAvailPageFile`) and available physical
/// RAM (`ullAvailPhys`), in bytes. Both matter: commit can look healthy while the
/// RAM is gone and a System Managed pagefile thrashes (Vodka #239).
fn avail_memory_headroom() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `dwLength` is initialized to the struct's exact size.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some((mem.ullAvailPageFile, mem.ullAvailPhys))
}

/// The commit / physical RAM headroom under which the bulk compile workers past
/// [`THROTTLED_WORKERS`] pause ([`wait_for_commit_headroom`]).
const COMMIT_LOW_BYTES: u64 = 2 << 30;
/// The workers that keep compiling while memory headroom is low.
const THROTTLED_WORKERS: usize = 2;

/// During bulk first-time pipeline compilation (the menu hold and the early
/// render phases), the workers past [`THROTTLED_WORKERS`] wait while either
/// Windows commit headroom or available physical RAM is under 2 GiB, until both
/// are over 3 GiB again (or the bulk compile ends): no out-of-memory and no
/// pagefile thrash on a 16 GiB PC with a browser open (Vodka #129, #209, #239).
/// Called before a worker takes a job, so a job taken is never left waiting.
fn wait_for_commit_headroom(worker: usize) {
    const RESUME_BYTES: u64 = 3 << 30;
    const SAMPLE_STRIDE: u64 = 8;

    static CHECKS: AtomicU64 = AtomicU64::new(0);
    static THROTTLED: AtomicBool = AtomicBool::new(false);
    static WARNED: AtomicBool = AtomicBool::new(false);

    if worker < THROTTLED_WORKERS {
        return;
    }
    let already = THROTTLED.load(Ordering::Relaxed);
    if !already && CHECKS.fetch_add(1, Ordering::Relaxed) % SAMPLE_STRIDE != 0 {
        return;
    }
    let Some((mut commit, mut phys)) = avail_memory_headroom() else {
        return;
    };
    if !already && commit >= COMMIT_LOW_BYTES && phys >= COMMIT_LOW_BYTES {
        return;
    }
    THROTTLED.store(true, Ordering::Relaxed);
    if !WARNED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            avail_commit_mb = commit >> 20,
            avail_phys_mb = phys >> 20,
            "host pipeline workers: low Windows memory headroom; throttling bulk compile to 2 workers until memory drains"
        );
    }
    while (commit < RESUME_BYTES || phys < RESUME_BYTES) && bulk_building() {
        std::thread::sleep(Duration::from_millis(100));
        match avail_memory_headroom() {
            Some((c, p)) => {
                commit = c;
                phys = p;
            }
            None => break,
        }
    }
    THROTTLED.store(false, Ordering::Relaxed);
}

/// Bound a background worker pool by the same physical-memory tiers used
/// for D3D12 pipeline compilation.
pub fn limit_workers_for_ram(requested: usize) -> usize {
    requested.max(1).min(memory_cap(total_ram_gib()))
}

/// Processors up to which a PC counts as small for DirectStorage's workers.
const SMALL_PROCESSORS: usize = 12;
/// The workers a small processor keeps (`LARP_DSTORAGE_SMALL_CPU=1`).
const SMALL_DSTORAGE_WORKERS: usize = 4;
/// Where the small processor has 24 GB or more of memory (23 GiB as reported).
const ROOMY_DSTORAGE_WORKERS: usize = 6;
const ROOMY_RAM_GIB: u64 = 23;

/// DirectStorage's default workers with `LARP_DSTORAGE_SMALL_CPU=1` (Clancy 1.9.2): the
/// same as [`limit_workers_for_ram`], but at most four on 12 logical processors or
/// fewer, so the title's threads keep the processor, and six there with 24 GB or
/// more (never past the memory's own cap nor one a processor).
pub fn dstorage_workers_small_cpu(logical: usize) -> usize {
    dstorage_small_for(total_ram_gib(), logical)
}

fn dstorage_small_for(ram_gib: Option<u64>, logical: usize) -> usize {
    let cap = memory_cap(ram_gib);
    let workers = logical.max(1).min(cap);
    if logical > SMALL_PROCESSORS {
        return workers;
    }
    let small = if ram_gib.is_some_and(|gb| gb >= ROOMY_RAM_GIB) {
        SMALL_DSTORAGE_WORKERS.max(cap.min(ROOMY_DSTORAGE_WORKERS))
    } else {
        SMALL_DSTORAGE_WORKERS
    };
    workers.min(small)
}

/// Default pipeline compiler worker count: scaled to CPU threads AND capped by
/// physical RAM so concurrent D3D12 driver compiles (~400–600 MB working set each)
/// do not exhaust system memory or thrash the pagefile on 16–32 GiB PCs.
///
/// Measured on 12 threads with 32 GiB, the whole set made anew (83,961
/// pipelines, the driver's own cache empty): 8 workers 2,104 s and 9.9 GB
/// private at most, 9 workers 1,854 s and 9.5 GB, 12 workers 1,723 s and
/// 11.5 GB with 13 GB of the PC's memory still free.
fn default_workers_for(logical: usize, ram_gib: Option<u64>) -> usize {
    let cpu_target = (logical * 3 / 4).clamp(2, 24);
    cpu_target.min(memory_cap(ram_gib)).max(2)
}

/// The most workers a PC's memory lets compile at once.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    // (A PC sold with n GiB reports a little under it: 31 for 32.)
    match ram_gib {
        Some(gb) if gb <= 16 => 4,
        Some(gb) if gb <= 24 => 6,
        // 8, not 12 (Vodka #239): a 32 GiB PC with other apps open ran out of physical RAM and
        // thrashed its pagefile with twelve driver compiles at once.
        Some(gb) if gb <= 32 => 8,
        Some(gb) if gb <= 64 => 16,
        Some(_) => 24,
        None => 8,
    }
}

/// How many workers make pipelines while the title is held at its menu
/// ([`holding_input`]): one for each logical processor, up to 24 and to what
/// the memory lets ([`memory_cap`]). The title draws its menu and nothing
/// else then, and the workers stay below its threads' priority.
fn hold_workers_for(logical: usize, ram_gib: Option<u64>) -> usize {
    logical.clamp(2, 24).min(memory_cap(ram_gib)).max(default_workers_for(logical, ram_gib))
}

/// Default cap of concurrent pipeline compilers on native Windows AMD
/// (`amdxc64.dll` crashes under high thread counts on 12-32 thread CPUs;
/// Allan v44, larp #208). `LARP_AMD_WORKER_CAP=<n>` sets another cap, `0`
/// removes it. Explicit worker counts ([`worker_count`]) are never capped.
const AMD_WINDOWS_DEFAULT_WORKER_CAP: usize = 8;

fn amd_worker_cap() -> Option<usize> {
    match std::env::var("LARP_AMD_WORKER_CAP").ok().and_then(|v| v.trim().parse::<usize>().ok()) {
        Some(0) => None,
        Some(n) => Some(n.min(32)),
        None => Some(AMD_WINDOWS_DEFAULT_WORKER_CAP),
    }
}

/// `(steady, while_held)` workers by default for this PC; capped at `cap`
/// (native Windows AMD) when there is one.
fn default_worker_counts_for(
    logical: usize,
    ram_gib: Option<u64>,
    cap: Option<usize>,
) -> (usize, usize) {
    let steady = default_workers_for(logical, ram_gib);
    let held = hold_workers_for(logical, ram_gib);
    match cap {
        Some(cap) => (steady.min(cap.max(1)), held.min(cap.max(1))),
        None => (steady, held),
    }
}

/// Whether worker `index` leaves: one of those only the hold has
/// ([`hold_workers_for`]), once the hold is over.
fn leaves(index: usize, steady: usize, holding: bool) -> bool {
    index >= steady && !holding
}

/// Whether bulk startup/loading pipeline compilation is active: the menu hold or
/// the early render phases, before gameplay ([`wait_for_commit_headroom`]).
fn bulk_building() -> bool {
    holding_input() || AT_PHASES.load(Ordering::Relaxed)
}

/// The pipeline workers' stack size, if not the default (2 MiB).
///
/// The host driver compiles on these threads: under Wine, vkd3d-proton's
/// DXIL to SPIR-V translation recurses deep enough to pass 2 MiB on some of
/// the title's programs (taken from the Larp fork, `0a7cc751e`).
/// `LARP_WORKER_STACK_MB=<n>` sets it (`0`: the default); unset, 64 MiB
/// under Wine and 8 MiB on Windows. Reserved, not committed: it costs
/// address space, not memory.
fn worker_stack() -> Option<usize> {
    let mb = std::env::var("LARP_WORKER_STACK_MB").ok().and_then(|v| v.trim().parse::<usize>().ok());
    match mb {
        Some(0) => None,
        Some(mb) => Some(mb.min(1024) << 20),
        None => Some(if crate::host::on_wine() { 64 << 20 } else { 8 << 20 }),
    }
}

thread_local! {
    /// Set on the pipeline workers ([`workers`]): never a title thread making a
    /// pipeline it waits for ([`make_here`]).
    static ON_WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread is one of the pipeline workers ([`workers`]).
fn on_worker() -> bool {
    ON_WORKER.try_with(std::cell::Cell::get).unwrap_or(false)
}

/// `LARP_MESH_WARM=1`: off unless set (Clancy 1.9.2 runs it by default; LX leaves
/// it opt-in, as it puts one more use of each kept mesh pipeline on the workers).
fn mesh_warm() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on("LARP_MESH_WARM");
        tracing::info!(on, "pipelines: a mesh pipeline made in play is used once on its worker ahead of its first draw (LARP_MESH_WARM)");
        on
    })
}

/// Whether a kept pipeline is used once ahead of its first draw
/// ([`warm_mesh`]): a mesh one, made by a worker, in play (not while the title
/// is held at its menu, where nearly all are made only for their blobs and
/// the time is the hold's), with the switch on.
fn mesh_warm_wanted(mesh: bool, worker: bool, holding: bool, on: bool) -> bool {
    mesh && worker && !holding && on
}

thread_local! {
    /// A worker's own list for [`warm_mesh`] (closed between uses, never
    /// executed), and the two shader-visible heaps of one descriptor each
    /// that are set on it before a root signature (ours index the heaps
    /// directly, so a heap must be set first).
    static WARM_LIST: std::cell::RefCell<Option<WarmList>> = const { std::cell::RefCell::new(None) };
}

struct WarmList {
    list: windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList6,
    heaps: [Option<windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap>; 2],
}

impl WarmList {
    /// A new list, open on one of this thread's allocators, and its heaps.
    fn new(
        device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    ) -> windows::core::Result<(crate::allocators::Lease, WarmList)> {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::Interface;
        let heap = |kind| {
            let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            };
            // SAFETY: plain object creation.
            unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc) }
        };
        let heaps = [Some(heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?), Some(heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)?)];
        let (lease, list) = crate::allocators::create(crate::allocators::DIRECT, device)?;
        match list.cast::<ID3D12GraphicsCommandList6>() {
            Ok(list) => Ok((lease, WarmList { list, heaps })),
            Err(e) => {
                // SAFETY: our own open list, closed with nothing recorded.
                let _ = unsafe { list.Close() };
                lease.closed();
                Err(e)
            }
        }
    }
}

/// Mesh pipelines used once ahead of their first draw, and the µs it took.
static MESH_WARMED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Uses the mesh pipeline `p` once, on the worker that made it, in a list of
/// the worker's own that is closed and never executed, so that the driver
/// finishes it here. A driver leaves part of a mesh pipeline's compile to its
/// first use in a list: a pipeline the title made in play was finished inside
/// the first `DispatchMesh` with it on a title thread, a frame of 0.8 s and
/// one of 2.9 s. Recorded: the heaps (before the root signature, which
/// indexes them directly), the root signature, the pipeline and one group.
/// Nothing is executed, so the root arguments, targets and views a real draw
/// needs do not have to be there; the list is reset onto an allocator at the
/// next use and its allocator lease given back at once (a closed list that
/// never runs does not hold its allocator).
fn warm_mesh(p: &HostPipeline) {
    let Some(host) = crate::host::host() else { return };
    let began = Instant::now();
    let warmed = WARM_LIST
        .try_with(|slot| {
            let mut slot = slot.borrow_mut();
            let opened = match slot.take() {
                Some(warm) => {
                    use windows::core::Interface;
                    warm.list
                        .cast::<windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList>()
                        .and_then(|list| crate::allocators::open(crate::allocators::DIRECT, &list))
                        .map(|lease| (lease, warm))
                }
                None => WarmList::new(&host.device),
            };
            let (lease, warm) = match opened {
                Ok(opened) => opened,
                Err(e) => {
                    tracing::debug!(error = %e, "pipelines: no list to use a mesh pipeline once on");
                    return false;
                }
            };
            // SAFETY: the worker's own open list, closed below and never
            // executed; the heaps, root signature and pipeline are live.
            let closed = unsafe {
                warm.list.SetDescriptorHeaps(&warm.heaps);
                warm.list.SetGraphicsRootSignature(&p.root);
                warm.list.SetPipelineState(&p.pso);
                warm.list.DispatchMesh(1, 1, 1);
                warm.list.Close()
            };
            lease.closed();
            drop(lease);
            if let Err(e) = closed {
                tracing::debug!(error = %e, "pipelines: the list a mesh pipeline was used once on did not close");
                return false;
            }
            *slot = Some(warm);
            true
        })
        .unwrap_or(false);
    if !warmed {
        return;
    }
    let us = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    let n = MESH_WARMED[0].fetch_add(1, Ordering::Relaxed) + 1;
    let total = MESH_WARMED[1].fetch_add(us, Ordering::Relaxed) + us;
    if n <= 8 || n.is_power_of_two() || us >= 100_000 {
        tracing::info!(
            warmed = n,
            this_ms = us / 1000,
            ms_so_far = total / 1000,
            "pipelines: a mesh pipeline made in play was used once on its worker ahead of its first draw"
        );
    }
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        let (steady, while_held) = worker_count();
        for i in 0..while_held {
            let mut builder = std::thread::Builder::new().name(format!("larp-pipelines-{i}"));
            if let Some(stack) = worker_stack() {
                builder = builder.stack_size(stack);
            }
            let spawned = builder.spawn(move || {
                    ON_WORKER.set(true);
                    // Its blobs wait for room in the writer's queue; a title
                    // thread's do not (`super::blobs`).
                    super::blobs::waits_for_room();
                    let mut raised: Option<bool> = None;
                    loop {
                        if leaves(i, steady, holding_input()) {
                            QUEUE.lock().unwrap_or_else(|e| e.into_inner()).done(i);
                            break;
                        }
                        if bulk_building() {
                            wait_for_commit_headroom(i);
                        }
                        if i >= 2 && commit_paused() {
                            std::thread::sleep(COMMIT_PAUSE_SAMPLE);
                            continue;
                        }
                        let asked = Instant::now();
                        let Some(p) = next(&QUEUE, &AVAILABLE, i, steady, holding_input) else { break };
                        // Below the title's own threads (loading, recording),
                        // except while held at its menu ([`raise_in_hold`]) or
                        // during early startup render phases (`AT_PHASES`) so
                        // free menu presentation is not starved by prefetch bursts.
                        let prefetching = play_on_demand()
                            && PREFETCH_ACTIVE.load(Ordering::Acquire)
                            && AT_PHASES.load(Ordering::Relaxed);
                        let measured_entry = p.entry_compute.load(Ordering::Relaxed) != 0 && entry_priority_window();
                        let raise = measured_entry
                            || worker_priority_raised(holding_input(), raise_in_hold(), prefetching);
                        if raised != Some(raise) {
                            raised = Some(raise);
                            // SAFETY: a plain call on our own thread.
                            unsafe {
                                use windows::Win32::System::Threading::*;
                                let priority =
                                    if raise { THREAD_PRIORITY_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL };
                                let _ = SetThreadPriority(GetCurrentThread(), priority);
                            }
                        }
                        let began = Instant::now();
                        BUSY.fetch_add(1, Ordering::Relaxed);
                        p.make(background_compile_may_defer());
                        BUSY.fetch_sub(1, Ordering::Relaxed);
                        let ns = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                        WORKER_NS[0].fetch_add(ns(began - asked), Ordering::Relaxed);
                        WORKER_NS[1].fetch_add(ns(began.elapsed()), Ordering::Relaxed);
                        finished();
                    }
                    WORKERS.fetch_sub(1, Ordering::Relaxed);
                });
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "host pipeline workers: one not started");
            } else {
                WORKERS.fetch_add(1, Ordering::Relaxed);
                running = true;
            }
        }
        running
    })
}

/// Whether the workers run at normal priority while the title is held at
/// its menu ([`holding_input`]), and below normal only from then on.
/// `LARP_PIPELINE_HOLD_PRIORITY=normal|below`.
fn raise_in_hold() -> bool {
    static RAISE: OnceLock<bool> = OnceLock::new();
    *RAISE.get_or_init(|| parse_raise_in_hold(std::env::var("LARP_PIPELINE_HOLD_PRIORITY").ok().as_deref()))
}

fn parse_raise_in_hold(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("normal" | "1") => true,
        Some("below" | "below_normal" | "0") => false,
        _ => RAISE_IN_HOLD_DEFAULT,
    }
}

const RAISE_IN_HOLD_DEFAULT: bool = false;

/// Whether a worker runs at normal priority for the pipeline it makes next.
fn raised_now(holding: bool, raise_in_hold: bool) -> bool {
    holding && raise_in_hold
}

/// Whether a worker runs at normal priority during menu hold or startup prefetch.
fn worker_priority_raised(holding: bool, raise_in_hold: bool, prefetching: bool) -> bool {
    raised_now(holding, raise_in_hold) || prefetching
}

/// The workers' time since the start, in ns: waiting for a pipeline to
/// make, and making them (of which the translations' and the host's are
/// `TRANSLATION_NS` and the blobs' counts). Read by [`say_drained`].
static WORKER_NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: the "host pipelines: all made" line, after
/// a batch of 10 or more.
fn say_drained() {
    use super::blobs::{LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::debug!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed),
            kept_for_draws = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
            kept_compute = KEPT_COMPUTE.load(Ordering::Relaxed),
            released_unasked = RELEASED.load(Ordering::Relaxed),
            not_made_blob_on_disk = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            speculative_deferred = SPECULATIVE_DEFERRED.load(Ordering::Relaxed),
            startup_cached_shadows = STARTUP_SHADOW_QUEUED.load(Ordering::Relaxed),
            manifest_skipped = super::manifest::SKIPPED.load(Ordering::Relaxed),
            manifest_mismatched = super::manifest::MISMATCHED.load(Ordering::Relaxed),
            lasting_waits_kept = KEPT[0].load(Ordering::Relaxed),
            lasting_waits_lost = KEPT[1].load(Ordering::Relaxed),
            lasting_wait_ms = KEPT_MS.load(Ordering::Relaxed),
            created_graphics = CREATED[0].load(Ordering::Relaxed),
            created_compute = CREATED[1].load(Ordering::Relaxed),
            short_wait_episodes = SHORT[0].load(Ordering::Relaxed),
            short_wait_episode_ms = SHORT[1].load(Ordering::Relaxed),
            watchdog_feeds = FEEDS.load(Ordering::Relaxed),
            resident_gb = format_args!("{:.1}", crate::host::private_resident() as f64 / 1e9),
            workers_waiting_s = WORKER_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            workers_making_s = WORKER_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            translating_s = super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            waiting_for_translations_s =
                super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            "host pipelines: all made"
        );
    }
}

/// Breakable-glass alpha prepass pixel shader that crashes AMD's `amdxc64`
/// shader compiler on RX 9060 XT / 9070 XT (RDNA 3/4). Skipped automatically
/// on AMD GPUs unless `LARP_AMD_GLASS_PREPASS=1`. `LARP_AMD_GLASS_PREPASS=auto` (Clancy 1.9.2's rule,
/// made on an RX 7800 XT in four runs with no compiler crash; off here until tried on the RX 7600)
/// keeps it on the RX 6000 and RX 7000 only, by device id. Left out, a car's glass shows black or
/// flickers.
const AMD_GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

/// Whether `LARP_AMD_GLASS_PREPASS=auto` keeps the prepass on the AMD card with PCI device id
/// `device_id`: RX 6000 (Navi 21 to 24: 0x73a0-0x73ff, 0x7420-0x743f) and RX 7000 (Navi 31 to 33:
/// 0x7440-0x749f); not RX 5000, RX 9000 (0x75xx) or a card not known.
fn glass_kept_on(device_id: u32) -> bool {
    matches!(device_id, 0x73a0..=0x73ff | 0x7420..=0x749f)
}

/// Shader hashes whose pipelines are skipped via `LARP_LEAVE_OUT=<hash>[,...]`.
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        std::env::var("LARP_LEAVE_OUT")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect()
    })
}

fn amd_glass_left_out(shaders: &[Arc<Shader>]) -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    if *KEEP.get_or_init(|| std::env::var_os("LARP_AMD_GLASS_PREPASS").is_some_and(|v| v == "1")) {
        return false;
    }
    static AUTO: OnceLock<bool> = OnceLock::new();
    if *AUTO.get_or_init(|| {
        std::env::var("LARP_AMD_GLASS_PREPASS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("auto"))
            && crate::host::host().and_then(|h| h.amd_device_id()).is_some_and(glass_kept_on)
    }) {
        return false;
    }
    static IS_AMD: OnceLock<bool> = OnceLock::new();
    let is_amd = *IS_AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()));
    is_amd && shaders.iter().any(|s| s.hash.eq_ignore_ascii_case(AMD_GLASS_PREPASS))
}

/// Mesh programs whose dispatch makes the AMD driver lose the device (DXGI_ERROR_DEVICE_HUNG, a page fault
/// at an address no allocation holds): `06a8af4c912176a2` (left out by default on the RX 9000 by Larp-Fall) and
/// `4cc64e0e379e2541` (a second crash record, RX 9060 XT). Both were the programs of every device removal in
/// play on an RX 7600 (weapon shop, missions: five crashes, none in five minutes of the same play with them
/// left out). Their draws are not made. `LARP_AMD_MESH=1` keeps them.
const AMD_MESH_LEFT_OUT: [&str; 2] = ["06a8af4c912176a2", "4cc64e0e379e2541"];

fn amd_mesh_left_out(shaders: &[Arc<Shader>]) -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    if *KEEP.get_or_init(|| std::env::var_os("LARP_AMD_MESH").is_some_and(|v| v == "1")) {
        return false;
    }
    static IS_AMD: OnceLock<bool> = OnceLock::new();
    let is_amd = *IS_AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()));
    is_amd && shaders.iter().any(|s| AMD_MESH_LEFT_OUT.iter().any(|h| s.hash.eq_ignore_ascii_case(h)))
}

/// Compute shaders whose host pipelines crashed AMD's `amdxc64` compiler on
/// RX 9060 XT / 9070 XT upstream (Darner). The cause is fixed here in the
/// shader translator, so they are made; `LARP_RDNA4_SKIP=1` leaves them out
/// on those cards if the crash still shows.
const AMD_RDNA4_COMPILER_CRASHES: [&str; 3] = ["a567b9ef845fb680", "878933b499cfa14d", "c1eee35dbc50a9ef"];

fn amd_rdna4_left_out(shaders: &[Arc<Shader>]) -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    if !*ASKED.get_or_init(|| std::env::var_os("LARP_RDNA4_SKIP").is_some_and(|v| v == "1")) {
        return false;
    }
    static IS_RDNA4: OnceLock<bool> = OnceLock::new();
    let rdna4 = *IS_RDNA4.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd_rdna4()));
    rdna4 && shaders.iter().any(|s| AMD_RDNA4_COMPILER_CRASHES.iter().any(|h| s.hash.eq_ignore_ascii_case(h)))
}

/// The temporal resolve of the see-through layer. Upstream (Darner), with ray
/// tracing off it made glasses glow indoors. The layer does not know the
/// title's ray tracing setting here, and with it on the pass is needed
/// (reflections leave windows without it): `LARP_GLASS_RESOLVE=0` leaves it
/// out.
const GLASS_RESOLVE: &str = "34992f2b65a789a5";

fn glass_resolve_left_out(shaders: &[Arc<Shader>]) -> bool {
    static OUT: OnceLock<bool> = OnceLock::new();
    *OUT.get_or_init(|| std::env::var_os("LARP_GLASS_RESOLVE").is_some_and(|v| v == "0"))
        && shaders.iter().any(|s| s.hash.eq_ignore_ascii_case(GLASS_RESOLVE))
}

fn left_out(shaders: &[Arc<Shader>]) -> Option<&'static str> {
    if !leave_out().is_empty() && shaders.iter().any(|s| leave_out().contains(&s.hash)) {
        return Some("named in LARP_LEAVE_OUT");
    }
    if amd_mesh_left_out(shaders) {
        return Some("AMD mesh program that loses the device (LARP_AMD_MESH=1 keeps it)");
    }
    if amd_glass_left_out(shaders) {
        return Some("AMD amdxc64 breakable-glass prepass crash workaround (LARP_AMD_GLASS_PREPASS=1 keeps it)");
    }
    if amd_rdna4_left_out(shaders) {
        return Some("AMD RX 9000 shader compiler crash workaround (LARP_RDNA4_SKIP=1)");
    }
    if glass_resolve_left_out(shaders) {
        return Some("glass temporal resolve (LARP_GLASS_RESOLVE=0)");
    }
    None
}

/// `LARP_PRELOAD=1` (off unless set): the run only makes the pipelines the
/// list of earlier runs names, then leaves before any input, once the
/// list and the blobs are on disk; the next start finds them all and its
/// hold at the menu is short. `LARP_PRELOAD_FLUSH_S` (default 120): how long
/// it waits at most for the blob writer before leaving.
fn preload_done(made: u64) {
    super::blobs::save_created();
    // The blobs are written by their own thread: until it has none left.
    let limit = Duration::from_secs(flush_limit_s(std::env::var("LARP_PRELOAD_FLUSH_S").ok().as_deref()));
    let began = Instant::now();
    while !flushed(super::blobs::queued_writes(), began.elapsed(), limit) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let not_written = super::blobs::queued_writes();
    if super::manifest::mode() != super::manifest::Mode::Off {
        super::blobs::save_created();
    }
    tracing::info!(made, blobs_not_written = not_written, "pipelines: preload done, leaving");
    std::process::exit(0);
}

const PRELOAD_FLUSH_S: u64 = 120;

/// Whether `LARP_PRELOAD`'s value asks for a preload run, which leaves
/// before any input: only `1` (or `on`, `true`, `yes`), case and
/// surrounding whitespace ignored. Anything else, empty and `0 ` (cmd
/// keeps the space in `set LARP_PRELOAD=0 && ...`) among them, is a
/// normal run.
fn preload_asked(value: Option<&str>) -> bool {
    preload_drawn(value)
        || value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// `LARP_PRELOAD=drawn`: a preload run that also creates the resident set a
/// normal start keeps (a new executable can be cold to the graphics driver
/// even with our blob on disk), within the same retention and commit guards.
fn preload_drawn(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("drawn"))
}

/// `LARP_PRELOAD_FLUSH_S`'s value in seconds, [`PRELOAD_FLUSH_S`] when unset or not a number.
fn flush_limit_s(value: Option<&str>) -> u64 {
    value.and_then(|s| s.trim().parse().ok()).unwrap_or(PRELOAD_FLUSH_S)
}

/// Whether a preload run leaves: the blob writer has none queued (and had
/// a moment to be handed the last), or `limit` has passed. With a fixed
/// wait of 10 s a run of 12 workers left 5,722 of 74,632 blobs unwritten.
fn flushed(queued: u64, waited: Duration, limit: Duration) -> bool {
    waited >= limit || (queued == 0 && waited >= Duration::from_secs(1).min(limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dstorage_workers_on_a_small_processor_are_four_or_six_with_24_gb() {
        assert_eq!(dstorage_small_for(Some(15), 12), 4);
        assert_eq!(dstorage_small_for(Some(22), 12), 4);
        assert_eq!(dstorage_small_for(None, 12), 4);
        assert_eq!(dstorage_small_for(Some(15), 3), 3);
        for gb in [23, 24, 31, 64, 128] {
            assert_eq!(dstorage_small_for(Some(gb), 12), 6);
        }
        assert_eq!(dstorage_small_for(Some(31), 4), 4);
        // Past 12, as many as the memory lets.
        assert_eq!(dstorage_small_for(Some(31), 13), 8);
    }

    #[test]
    fn the_glass_prepass_auto_rule_keeps_it_on_rx_6000_and_7000_only() {
        assert!(glass_kept_on(0x73bf)); // RX 6800 XT
        assert!(glass_kept_on(0x73ff)); // RX 6600
        assert!(glass_kept_on(0x743f)); // RX 6500 XT
        assert!(glass_kept_on(0x747e)); // RX 7800 XT
        assert!(glass_kept_on(0x7480)); // RX 7600
        assert!(!glass_kept_on(0x731f)); // RX 5700 XT
        assert!(!glass_kept_on(0x7550)); // RX 9070 XT
        assert!(!glass_kept_on(0));
    }

    #[test]
    fn mesh_pipelines_are_used_once_only_by_a_worker_in_play() {
        assert!(mesh_warm_wanted(true, true, false, true));
        // Not a vertex pipeline, not a title thread, not in the menu's hold, not when off.
        assert!(!mesh_warm_wanted(false, true, false, true));
        assert!(!mesh_warm_wanted(true, false, false, true));
        assert!(!mesh_warm_wanted(true, true, true, true));
        assert!(!mesh_warm_wanted(true, true, false, false));
        // This test's thread is no worker.
        assert!(!on_worker());
    }

    #[test]
    fn placedrt_keeps_the_active_pipeline_key() {
        let stages = [("vs", "a"), ("ps", "b")];
        let key = key_for_description(stages.into_iter(), "graphics");
        let expected = blake3::hash(b"vsapsbgraphics").to_hex();
        assert_eq!(key, &expected[..32]);
    }

    #[test]
    fn only_compute_and_pixel_programs_of_the_culling_chain_are_recognised() {
        for name in [
            "g:CS_InitDepthPyramid3x3_0123abcd_Wrapped",
            "a:PS_DownsampleMinDepth_Wrapped",
            "x:CS_BatchCullMeshlets_Prev_deadbeef_Wrapped",
            "x:CS_Visibility_0123abcd_Wrapped",
        ] {
            assert!(in_culling_chain("pixel", name.as_bytes()), "{name}");
            assert!(in_culling_chain("compute", name.as_bytes()), "{name}");
            assert!(!in_culling_chain("vertex", name.as_bytes()), "{name}");
        }
        for name in ["x:CS_RaytracingResolve_Wrapped", "x:PS_Visibility2_Wrapped", "no container"] {
            assert!(!in_culling_chain("pixel", name.as_bytes()), "{name}");
        }
    }

    #[test]
    fn commit_headroom_saturates_at_zero() {
        let commit = SystemCommit { used: 60 << 30, limit: 64 << 30 };
        assert_eq!(commit.headroom(), 4 << 30);
        let over_limit = SystemCommit { used: 65 << 30, ..commit };
        assert_eq!(over_limit.headroom(), 0);
    }

    #[test]
    fn a_thread_still_on_an_older_frame_takes_none_of_a_newer_frames_budget() {
        let budget = Duration::from_millis(500);
        let spent: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
        // Frame 11 waits and uses nearly nothing: all but that is given back.
        let mut ran = 0;
        run_with_frame_budget(&spent, budget, 11, |left| {
            assert_eq!(left, budget);
            ran += 1;
        });
        let after_11 = *spent.lock().unwrap();
        assert_eq!(after_11.0, Some(11));
        assert!(after_11.1 < budget);
        // A late thread of frame 10 gets no wait and leaves frame 11's
        // count as it is (it used to reset it and wait a whole budget).
        run_with_frame_budget(&spent, budget, 10, |_| ran += 1);
        assert_eq!(ran, 1, "the older frame waited");
        assert_eq!(*spent.lock().unwrap(), after_11);
        // Frame 11 goes on with what it has left, not a fresh budget.
        run_with_frame_budget(&spent, budget, 11, |left| {
            assert_eq!(left, budget - after_11.1);
            ran += 1;
        });
        assert_eq!(ran, 2);
        // A newer frame begins with a whole budget.
        run_with_frame_budget(&spent, budget, 12, |left| {
            assert_eq!(left, budget);
            ran += 1;
        });
        assert_eq!(ran, 3);
        assert_eq!(spent.lock().unwrap().0, Some(12));
    }

    #[test]
    fn a_frame_whose_budget_is_taken_gives_a_second_thread_nothing() {
        let budget = Duration::from_millis(500);
        let spent: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
        // While one thread waits with the whole budget, another of the same
        // frame finds none left and does not wait.
        run_with_frame_budget(&spent, budget, 7, |left| {
            assert_eq!(left, budget);
            run_with_frame_budget(&spent, budget, 7, |_| panic!("a second budget in one frame"));
        });
    }

    #[test]
    fn startup_cached_shadows_need_room_and_stop_at_first_gameplay() {
        const GIB: u64 = 1 << 30;
        assert!(startup_shadow_room(false, STARTUP_SHADOW_LIMIT - 1));
        assert!(!startup_shadow_room(false, STARTUP_SHADOW_LIMIT));
        assert!(!startup_shadow_room(true, 0));
        assert!(startup_shadow_has_headroom(Some((6 * GIB, 2 * GIB))));
        assert!(!startup_shadow_has_headroom(Some((6 * GIB - 1, 2 * GIB))));
        assert!(!startup_shadow_has_headroom(Some((6 * GIB, 2 * GIB - 1))));
        assert!(!startup_shadow_has_headroom(None));
    }

    #[test]
    fn offline_preparation_can_release_compute_but_first_use_keeps_it() {
        let p = pending("compute", "prepare");
        p.queue_state.store(MAKING, Ordering::Relaxed);
        let keep = retain_finished(true, true, || panic!("offline does not retain draw history"));
        assert!(retain_finished(false, true, || false));
        assert!(retain_finished(false, false, || true));
        assert!(p.release_if_unasked(keep));
        assert!(p.warmed.load(Ordering::Relaxed));

        p.asked.store(0, Ordering::Relaxed);
        p.queue_state.store(MAKING, Ordering::Relaxed);
        assert!(!p.release_if_unasked(keep));
    }

    #[test]
    fn only_disk_warmed_unasked_pipelines_become_eligible_for_recreation() {
        let base = Arc::new(Pending::new(Vec::new(), None));
        let quad = Pending::quad_of(&base);
        for pipeline in [&*base, &quad] {
            pipeline.queue_state.store(MAKING, Ordering::Relaxed);
            assert!(!pipeline.release_if_unasked(true));
            assert!(!pipeline.warmed.load(Ordering::Relaxed));
            assert_eq!(pipeline.queue_state.load(Ordering::Relaxed), MAKING);

            pipeline.asked.store(0, Ordering::Relaxed);
            assert!(!pipeline.release_if_unasked(false));
            assert_eq!(pipeline.queue_state.load(Ordering::Relaxed), MAKING);

            pipeline.asked.store(u64::MAX, Ordering::Relaxed);
            assert!(pipeline.release_if_unasked(false));
            assert!(pipeline.warmed.load(Ordering::Relaxed));
            assert_eq!(pipeline.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        }
    }

    #[test]
    fn preload_runs_only_when_asked_for() {
        assert!(!preload_asked(None));
        // `set LARP_PRELOAD=0 && larp ...` in cmd keeps the space before `&&`.
        for off in ["0", "0 ", " 0", "", " ", "off", "OFF", "false", "no"] {
            assert!(!preload_asked(Some(off)), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "True", "yes"] {
            assert!(preload_asked(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn flush_limit_reads_a_padded_number() {
        assert_eq!(flush_limit_s(None), PRELOAD_FLUSH_S);
        assert_eq!(flush_limit_s(Some("30")), 30);
        assert_eq!(flush_limit_s(Some("30 ")), 30);
        assert_eq!(flush_limit_s(Some("soon")), PRELOAD_FLUSH_S);
    }

    #[test]
    fn fixed_function_state_is_shared_without_changing_disk_keys() {
        let state = Box::<GraphicsState>::default();
        let old_key = key_of(std::iter::empty(), Some(&state));
        let first = Pending::new(Vec::new(), Some(state));
        let second = Pending::new(Vec::new(), Some(Box::default()));
        assert_eq!(first.key(), old_key);
        assert_eq!(second.key(), old_key);
        assert!(Arc::ptr_eq(first.graphics.as_ref().unwrap(), second.graphics.as_ref().unwrap()));

        let mut different = Box::<GraphicsState>::default();
        different.topology = windows::Win32::Graphics::Direct3D12::D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        let different = Pending::new(Vec::new(), Some(different));
        assert_ne!(first.key(), different.key());
        assert!(!Arc::ptr_eq(first.graphics.as_ref().unwrap(), different.graphics.as_ref().unwrap()));
    }

    #[test]
    fn parse_wait_budget_handles_opt_in_values() {
        assert_eq!(parse_wait_budget(None), None);
        assert_eq!(parse_wait_budget(Some("")), None);
        assert_eq!(parse_wait_budget(Some("0")), None);
        assert_eq!(parse_wait_budget(Some(" 0 ")), None);
        assert_eq!(parse_wait_budget(Some("-5")), None);
        assert_eq!(parse_wait_budget(Some("invalid")), None);
        assert_eq!(parse_wait_budget(Some("8")), Some(Duration::from_millis(8)));
        assert_eq!(parse_wait_budget(Some(" 12 ")), Some(Duration::from_millis(12)));
    }

    #[test]
    fn default_workers_are_capped_by_memory_and_never_exceed_the_processors_share() {
        // 12 threads: 9 by the processors, 8 with 32 GiB (reported as 31): up to 32 GiB the cap is 8 (Vodka #239).
        assert_eq!(default_workers_for(12, Some(31)), 8);
        assert_eq!(default_workers_for(12, Some(32)), 8);
        assert_eq!(default_workers_for(24, Some(31)), 8);
        assert_eq!(default_workers_for(12, Some(15)), 4);
        assert_eq!(default_workers_for(12, Some(23)), 6);
        assert_eq!(default_workers_for(12, Some(63)), 9);
        assert_eq!(default_workers_for(12, None), 8);
        // A large PC keeps what it had without the cap.
        assert_eq!(default_workers_for(32, Some(63)), 16);
        assert_eq!(default_workers_for(32, Some(127)), 24);
        assert_eq!(default_workers_for(64, Some(255)), 24);
        // Never fewer than 2, and memory never raises the count.
        assert_eq!(default_workers_for(1, Some(7)), 2);
        assert_eq!(default_workers_for(4, Some(127)), 3);
    }

    fn pending(stage: &'static str, name: &str) -> Arc<Pending> {
        let shader = Arc::new(Shader {
            ray_miss: false,
            stage,
            hash: name.to_owned(),
            content_hash: blake3::hash(name.as_bytes()),
            container: Default::default(),
            translated: OnceLock::new(),
            unreplaced: OnceLock::new(),
            quad: OnceLock::new(),
        });
        Arc::new(Pending::new(vec![shader], None))
    }

    fn drained(queue: &mut Queue) -> Vec<String> {
        std::iter::from_fn(|| queue.pop(0)).map(|p| p.shaders[0].hash.clone()).collect()
    }

    #[test]
    fn manifest_key_includes_full_shaders_without_changing_the_recipe_key() {
        let a = blake3::hash(b"shader one");
        let mut tail = *a.as_bytes();
        tail[31] ^= 1;
        let b = blake3::Hash::from_bytes(tail);
        let key = |recipe, stage, hash| manifest_key(recipe, [(stage, hash)].into_iter());
        assert_ne!(key("recipe", "vertex", a), key("recipe", "vertex", b));
        assert_ne!(key("recipe", "vertex", a), key("recipe", "pixel", a));
        assert_ne!(key("recipe", "vertex", a), key("other recipe", "vertex", a));
    }

    #[test]
    fn warm_hints_cannot_release_resident_or_unverified_jobs() {
        use super::super::{blobs::WarmBlob, manifest::Mode};

        let p = pending("vertex", "warm");
        p.queue_state.store(MAKING, Ordering::Relaxed);
        for status in [WarmBlob::Missing, WarmBlob::Damaged, WarmBlob::Unchecked] {
            assert!(!p.release_warm_hint(false, Mode::On, status));
        }
        assert!(!p.release_warm_hint(true, Mode::On, WarmBlob::Valid));
        assert!(!p.release_warm_hint(false, Mode::Verify, WarmBlob::Valid));
        assert!(!p.release_warm_hint(false, Mode::Off, WarmBlob::Valid));
        assert_eq!(p.queue_state.load(Ordering::Relaxed), MAKING);
        assert!(!p.warmed.load(Ordering::Relaxed));
    }

    #[test]
    fn a_first_use_before_or_after_manifest_release_keeps_one_owner() {
        use super::super::{blobs::WarmBlob, manifest::Mode};

        for request_before_release in [true, false] {
            let p = pending("vertex", "manifest race");
            let queue = Mutex::new(Queue::new());
            let before = std::sync::Barrier::new(2);
            let after = std::sync::Barrier::new(2);
            p.queue_state.store(MAKING, Ordering::Relaxed);
            std::thread::scope(|scope| {
                let request = scope.spawn(|| {
                    if !request_before_release {
                        before.wait();
                    }
                    p.asked.compare_exchange(u64::MAX, 7, Ordering::Relaxed, Ordering::Relaxed).unwrap();
                    let mut queue = queue.lock().unwrap();
                    let queued = queue.push(&p, REQUESTED);
                    drop(queue);
                    after.wait();
                    queued
                });
                if request_before_release {
                    after.wait();
                }
                let released = p.release_warm_hint(false, Mode::On, WarmBlob::Valid);
                if !request_before_release {
                    before.wait();
                    after.wait();
                }
                let queued = request.join().unwrap();
                assert_eq!(released, !request_before_release);
                let mut queue = queue.lock().unwrap();
                if request_before_release {
                    assert_eq!(queued, None);
                    assert!(queue.pop(0).is_none(), "the worker retains ownership and builds normally");
                } else {
                    assert_eq!(queued, Some(true));
                    assert_eq!(queue.push(&p, REQUESTED), None);
                    assert!(Arc::ptr_eq(&queue.pop(0).unwrap(), &p));
                    assert!(queue.pop(0).is_none(), "only one job was requeued");
                }
                assert!(p.made.get().is_none(), "a hint does not publish a host pipeline or a failure");
            });
        }
    }

    #[test]
    fn a_graphics_timeout_skips_the_frame_and_keeps_the_next_frames_budget() {
        let p = pending("pixel", "frame-budget");
        assert!(!graphics_wait_skipped(&p, 9));
        skip_graphics_wait(&p, 9);
        assert!(graphics_wait_skipped(&p, 9));
        assert!(!graphics_wait_skipped(&p, 10));
        skip_graphics_wait(&p, 11);
        skip_graphics_wait(&p, 10);
        assert!(graphics_wait_skipped(&p, 11));
        assert!(!graphics_wait_skipped(&p, 12));
    }

    #[test]
    fn first_use_requeues_a_commit_deferred_pipeline_as_new_work() {
        let mut queue = Queue::new();
        let p = pending("compute", "deferred");
        assert_eq!(queue.push(&p, QUEUED), Some(true));
        assert!(Arc::ptr_eq(&queue.pop(0).unwrap(), &p));
        assert!(p.defer_compile_if_unasked());
        assert!(p.made.get().is_none());
        assert!(!p.warmed.load(Ordering::Relaxed));
        assert_eq!(queue.push(&p, QUEUED), None);
        assert!(queue.pop(0).is_none());

        p.asked.store(0, Ordering::Relaxed);
        assert_eq!(queue.push(&p, REQUESTED), Some(true));
        assert_eq!(queue.push(&p, REQUESTED), None);
        assert!(Arc::ptr_eq(&queue.pop(0).unwrap(), &p));
    }

    #[test]
    fn a_request_that_reaches_a_making_job_prevents_deferral() {
        let mut queue = Queue::new();
        let p = pending("compute", "requested");
        assert_eq!(queue.push(&p, QUEUED), Some(true));
        assert!(Arc::ptr_eq(&queue.pop(0).unwrap(), &p));
        p.asked.store(0, Ordering::Relaxed);
        assert_eq!(queue.push(&p, REQUESTED), None);
        assert!(!p.defer_compile_if_unasked());
        assert_eq!(p.queue_state.load(Ordering::Relaxed), MAKING);
    }

    #[test]
    fn queue_makes_asked_first_then_compute_then_graphics() {
        let mut queue = Queue::new();
        let [v1, c1, v2, c2] =
            [pending("vertex", "v1"), pending("compute", "c1"), pending("vertex", "v2"), pending("compute", "c2")];
        for p in [&v1, &c1, &v2, &c2] {
            assert_eq!(queue.push(p, QUEUED), Some(true));
        }
        // Queued again changes nothing; asked for, it goes ahead of all.
        assert_eq!(queue.push(&v1, QUEUED), None);
        assert_eq!(queue.push(&v2, REQUESTED), Some(false));
        assert_eq!(drained(&mut queue), ["v2", "c1", "c2", "v1"]);
        assert_eq!(v1.queue_state.load(Ordering::Relaxed), MAKING);
    }

    #[test]
    fn shared_shader_stays_behind_independent_background_work() {
        let pixel = pending("pixel", "shared").shaders[0].clone();
        let with_pixel = |name: &str| Arc::new(Pending::new(
            vec![pending("mesh", name).shaders[0].clone(), pixel.clone()], None
        ));
        let mut queue = Queue::new();
        let first = with_pixel("first");
        let dependent = with_pixel("dependent");
        let requested = with_pixel("requested");
        let independent = pending("mesh", "independent");
        for pipeline in [&first, &dependent, &independent] {
            queue.push(pipeline, QUEUED);
        }
        assert!(Arc::ptr_eq(&queue.pop(0).unwrap(), &first));
        assert!(Arc::ptr_eq(&queue.pop(1).unwrap(), &independent));
        queue.push(&requested, REQUESTED);
        assert!(Arc::ptr_eq(&queue.pop(1).unwrap(), &requested));
        queue.done(0);
        assert!(Arc::ptr_eq(&queue.pop(2).unwrap(), &dependent));
        assert!(queue.pop(2).is_none());
        assert_ne!(
            first.stage_keys().last(),
            Pending::quad_of(&first).stage_keys().last(),
        );
    }

    #[test]
    fn queue_passes_over_one_a_title_thread_claimed() {
        let mut queue = Queue::new();
        let [a, b] = [pending("compute", "a"), pending("compute", "b")];
        queue.push(&a, QUEUED);
        queue.push(&b, QUEUED);
        a.queue_state.store(MAKING, Ordering::Relaxed);
        assert_eq!(drained(&mut queue), ["b"]);
    }

    #[test]
    fn amd_cap_limits_only_the_default_worker_counts() {
        assert_eq!(default_worker_counts_for(12, Some(63), None), (9, 12));
        assert_eq!(default_worker_counts_for(12, Some(63), Some(8)), (8, 8));
        assert_eq!(default_worker_counts_for(12, Some(15), Some(8)), (4, 4));
        assert_eq!(default_worker_counts_for(32, Some(127), Some(8)), (8, 8));
    }

    #[test]
    fn hold_priority_switch_parses() {
        assert!(parse_raise_in_hold(Some("normal")));
        assert!(parse_raise_in_hold(Some(" 1 ")));
        assert_eq!(parse_raise_in_hold(Some("other")), RAISE_IN_HOLD_DEFAULT);
        assert!(!parse_raise_in_hold(Some("Below")));
        assert_eq!(parse_raise_in_hold(None), RAISE_IN_HOLD_DEFAULT);
    }

    #[test]
    fn the_hold_has_a_worker_for_each_processor_within_the_memory_and_the_extra_leave_after() {
        assert_eq!(hold_workers_for(12, Some(31)), 8);
        assert_eq!(hold_workers_for(12, Some(63)), 12);
        assert_eq!(hold_workers_for(12, Some(15)), 4);
        assert_eq!(hold_workers_for(12, Some(23)), 6);
        assert_eq!(hold_workers_for(16, Some(31)), 8);
        assert_eq!(hold_workers_for(32, Some(63)), 16);
        assert_eq!(hold_workers_for(64, Some(255)), 24);
        assert_eq!(hold_workers_for(1, None), 2);
        for (logical, ram) in [(1, None), (4, Some(7)), (12, Some(31)), (32, Some(127)), (128, Some(15))] {
            assert!(hold_workers_for(logical, ram) >= default_workers_for(logical, ram), "{logical} {ram:?}");
        }
        // Workers 0..9 stay; 9..12 leave once the hold is over, not before (a 12-thread PC with 64 GiB).
        assert_eq!((default_workers_for(12, Some(63)), hold_workers_for(12, Some(63))), (9, 12));
        assert!(!leaves(8, 9, false));
        assert!(!leaves(9, 9, true));
        assert!(leaves(9, 9, false));
        assert!(leaves(11, 9, false));
        // Use a local queue and a released hold: other tests may start a
        // preload or schedule real work through the process-wide queue.
        let queue = Mutex::new(Queue::new());
        let available = Condvar::new();
        assert!(next(&queue, &available, 11, 9, || false).is_none());
    }

    #[test]
    fn a_preload_run_leaves_when_the_writer_has_none_queued_or_at_its_limit() {
        let s = Duration::from_secs;
        assert!(!flushed(5, s(0), s(120)));
        assert!(!flushed(5, s(119), s(120)));
        assert!(flushed(5, s(120), s(120)));
        // Not in its first second: the last blobs may not be queued yet.
        assert!(!flushed(0, Duration::from_millis(500), s(120)));
        assert!(flushed(0, s(1), s(120)));
        assert!(flushed(0, s(0), s(0)));
    }

    #[test]
    fn a_wait_is_said_only_when_long_and_in_play() {
        assert!(long_in_play(LONG_WAIT, false));
        assert!(long_in_play(Duration::from_secs(5), false));
        assert!(!long_in_play(LONG_WAIT - Duration::from_millis(1), false));
        assert!(!long_in_play(Duration::from_secs(5), true));
    }

    #[test]
    fn workers_are_raised_only_while_the_title_is_held_and_only_if_asked() {
        assert!(raised_now(true, true));
        assert!(!raised_now(false, true));
        assert!(!raised_now(true, false));
        assert!(!raised_now(false, false));
    }

    #[test]
    fn guarded_pipeline_completions_sample_even_with_interleaved_demand_and_honor_a_pause() {
        let builds = AtomicU64::new(0);
        let low = AtomicBool::new(false);
        // Guarded builds take the odd slots, ordinary draws all even slots.
        // The last guarded completion samples low headroom before retaining its PSO.
        for i in 1..=DRAWN_COMMIT_CHECK_STRIDE {
            let keep = retain_built_graphics(true, &builds, &low, || low.store(true, Ordering::Relaxed));
            assert_eq!(keep, i < DRAWN_COMMIT_CHECK_STRIDE);
            assert!(!retain_built_graphics(false, &builds, &low, || panic!("ordinary draw sampled")));
        }
        assert_eq!(builds.load(Ordering::Relaxed), DRAWN_COMMIT_CHECK_STRIDE);

        // A second speculative build already in flight sees the pause at completion.
        let keep = retain_built_graphics(true, &builds, &low, || panic!("already paused"));
        let unasked = pending("pixel", "background");
        assert!(unasked.release_if_unasked(keep));
        let demanded = pending("pixel", "a draw asked during the build");
        demanded.asked.store(1, Ordering::Relaxed);
        assert!(!demanded.release_if_unasked(keep));
    }

    #[test]
    fn drawn_pipeline_residency_defaults_on_with_opt_out_and_commit_guard() {
        assert!(parse_keep_drawn_pipelines(None));
        assert!(parse_keep_drawn_pipelines(Some("")));
        assert!(parse_keep_drawn_pipelines(Some("1")));
        assert!(parse_keep_drawn_pipelines(Some("on")));
        assert!(!parse_keep_drawn_pipelines(Some("0")));
        assert!(!parse_keep_drawn_pipelines(Some("off")));
        assert!(!parse_keep_drawn_pipelines(Some("FALSE")));
        assert!(!parse_keep_drawn_pipelines(Some(" no ")));

        assert!(drawn_commit_headroom_low(DRAWN_LOW_COMMIT_HEADROOM_BYTES - 1));
        assert!(!drawn_commit_headroom_low(DRAWN_LOW_COMMIT_HEADROOM_BYTES));
        assert!(!drawn_commit_headroom_low(16 << 30));
        assert!(!can_resume_drawn_pipeline_retention(DRAWN_LOW_COMMIT_HEADROOM_BYTES));
        assert!(!can_resume_drawn_pipeline_retention(DRAWN_COMMIT_RESUME_BYTES - 1));
        assert!(can_resume_drawn_pipeline_retention(DRAWN_COMMIT_RESUME_BYTES));
    }

    #[test]
    fn synchronous_claim_keeps_background_work_queued_until_the_last_guard_drops() {
        let mut queue = Queue::new();
        let sync_a = pending("vertex", "sync a");
        let sync_b = pending("vertex", "sync b");
        let background = pending("compute", "background");
        let requested = pending("compute", "first use");
        for p in [&sync_a, &sync_b, &background] {
            assert_eq!(queue.push(p, QUEUED), Some(true));
        }
        assert_eq!(queue.push(&requested, REQUESTED), Some(true));

        let first = claim(&sync_a).unwrap();
        let second = claim(&sync_b).unwrap();
        assert!(claim(&sync_a).is_none());
        assert_eq!(HERE_NOW.load(Ordering::Acquire), 2);
        assert!(Arc::ptr_eq(&queue.pop_with(0, false, true).unwrap(), &requested));
        drop(first);
        let only_requested = HERE_NOW.load(Ordering::Acquire) > 0;
        assert!(only_requested);
        assert!(queue.pop_with(0, false, only_requested).is_none());
        drop(second);
        let only_requested = HERE_NOW.load(Ordering::Acquire) > 0;
        assert!(!only_requested);
        assert!(Arc::ptr_eq(&queue.pop_with(0, false, only_requested).unwrap(), &background));
    }

    #[test]
    fn queue_interleaves_compute_and_graphics_in_play_on_demand() {
        let mut queue = Queue::new();
        let [c1, c2, g1, g2, req] = [
            pending("compute", "c1"),
            pending("compute", "c2"),
            pending("vertex", "g1"),
            pending("vertex", "g2"),
            pending("vertex", "req"),
        ];
        for p in [&c1, &c2, &g1, &g2] {
            assert_eq!(queue.push(p, QUEUED), Some(true));
        }
        assert_eq!(queue.push(&req, REQUESTED), Some(true));
        let order: Vec<String> = std::iter::from_fn(|| queue.pop_with(0, true, false))
            .map(|p| p.shaders[0].hash.clone())
            .collect();
        assert_eq!(order, ["req", "c1", "g1", "c2", "g2"]);
    }

    #[test]
    fn startup_prefetch_runs_after_requests_but_before_speculative_compute() {
        let mut queue = Queue::new();
        let other = pending("compute", "other");
        let startup = pending("compute", "startup");
        let requested = pending("vertex", "requested");
        queue.push(&other, QUEUED);
        queue.push(&startup, QUEUED);
        queue.prefer_startup_compute(&startup);
        queue.push(&requested, REQUESTED);

        let order: Vec<String> = std::iter::from_fn(|| queue.pop(0))
            .map(|p| p.shaders[0].hash.clone())
            .collect();
        assert_eq!(order, ["requested", "startup", "other"]);
    }

    #[test]
    fn entry_second_slot_returns_to_the_next_available_worker() {
        let mut queue = Queue::new();
        let first = pending("compute", "first optional");
        let second = pending("compute", "second optional");
        first.entry_compute.store(500, Ordering::Relaxed);
        second.entry_compute.store(300, Ordering::Relaxed);
        queue.push(&first, QUEUED);
        queue.push(&second, QUEUED);
        assert!(Arc::ptr_eq(&queue.pop_entry_assist(3, 100).unwrap(), &first));
        queue.done(1);
        assert!(queue.pop_entry_assist(2, 100).is_none());
        queue.done(3);
        assert!(Arc::ptr_eq(&queue.pop_entry_assist(2, 100).unwrap(), &second));
    }

    #[test]
    fn measured_play_disk_yields_to_requests_and_budget() {
        let mut queue = Queue::new();
        let speculative = pending("compute", "speculative disk");
        let required = pending("compute", "required");
        speculative.queue_state.store(QUEUED, Ordering::Relaxed);
        queue.measured_play_disk = Some(Arc::clone(&speculative));
        queue.push(&required, REQUESTED);
        assert!(Arc::ptr_eq(&queue.pop_with(0, false, true).unwrap(), &required));
        assert!(queue.pop_with(0, false, true).is_none());
        assert!(queue.pop_measured_play_disk(false).is_none());
        assert!(Arc::ptr_eq(&queue.pop_measured_play_disk(true).unwrap(), &speculative));
    }

    #[test]
    fn entry_helper_only_takes_measured_compute_after_requests() {
        let mut queue = Queue::new();
        let unknown = pending("compute", "unknown");
        let entry = pending("compute", "entry");
        let longer = pending("compute", "longer");
        let tied = pending("compute", "tied");
        let requested = pending("vertex", "requested");
        entry.entry_compute.store(40, Ordering::Relaxed);
        longer.entry_compute.store(1500, Ordering::Relaxed);
        tied.entry_compute.store(1500, Ordering::Relaxed);
        queue.push(&unknown, QUEUED);
        queue.push(&entry, QUEUED);
        queue.push(&longer, QUEUED);
        queue.push(&tied, QUEUED);
        queue.push(&requested, REQUESTED);

        assert!(Arc::ptr_eq(&queue.pop_with(0, false, true).unwrap(), &requested));
        assert!(queue.pop_with(0, false, true).is_none());
        assert!(queue.pop_entry_compute(1, 1600).is_none());
        assert!(Arc::ptr_eq(&queue.pop_entry_compute(1, 100).unwrap(), &longer));
        assert!(Arc::ptr_eq(&queue.pop_entry_compute(0, 1).unwrap(), &tied));
        assert!(queue.pop_entry_compute(1, 100).is_none());
        assert!(Arc::ptr_eq(&queue.pop_entry_compute(0, 1).unwrap(), &entry));
        assert_eq!(entry.queue_state.load(Ordering::Relaxed), MAKING);
        assert!(queue.pop_entry_compute(0, 1).is_none());
        assert!(Arc::ptr_eq(&queue.pop(0).unwrap(), &unknown));
    }

    #[test]
    fn queue_yields_speculative_work_while_render_thread_makes_pipeline() {
        let mut queue = Queue::new();
        let [spec_c, spec_g, req] = [
            pending("compute", "sc"),
            pending("vertex", "sg"),
            pending("vertex", "req"),
        ];
        assert_eq!(queue.push(&spec_c, QUEUED), Some(true));
        assert_eq!(queue.push(&spec_g, QUEUED), Some(true));
        assert_eq!(queue.push(&req, REQUESTED), Some(true));
        // Requested work still drains while HERE_NOW > 0, speculative waits.
        assert_eq!(queue.pop_with(0, true, true).unwrap().shaders[0].hash, "req");
        assert!(queue.pop_with(0, true, true).is_none());
        // Once HERE_NOW returns to 0, speculative resumes.
        let rest: Vec<String> = std::iter::from_fn(|| queue.pop_with(0, true, false))
            .map(|p| p.shaders[0].hash.clone())
            .collect();
        assert_eq!(rest, ["sc", "sg"]);
    }

    #[test]
    fn lookahead_flag_defaults_to_on_demand_and_respects_overrides() {
        assert!(parse_lookahead_flag(None, true));
        assert!(!parse_lookahead_flag(None, false));
        assert!(parse_lookahead_flag(Some("1"), false));
        assert!(parse_lookahead_flag(Some(" on "), false));
        assert!(!parse_lookahead_flag(Some("0"), true));
        assert!(!parse_lookahead_flag(Some(" off "), true));
        assert!(parse_lookahead_flag(Some(""), true));
    }

    #[test]
    fn worker_priority_raises_during_startup_prefetch_and_drops_when_done() {
        assert!(worker_priority_raised(false, false, true));
        assert!(worker_priority_raised(true, true, false));
        assert!(!worker_priority_raised(false, false, false));
        assert!(!worker_priority_raised(false, true, false));
    }

    #[test]
    fn extra_stall_prefetch_slots_allows_8gb_gpus_with_1536_mib_vram_headroom() {
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        assert_eq!(extra_stall_prefetch_slots_for(true, Some(8 * GIB), Some(1536 * MIB), Some(8 * GIB)), 64);
        assert_eq!(extra_stall_prefetch_slots_for(true, Some(8 * GIB), Some(1535 * MIB), Some(8 * GIB)), 0);
        assert_eq!(extra_stall_prefetch_slots_for(false, Some(16 * GIB), Some(8 * GIB), Some(16 * GIB)), 0);
        assert_eq!(extra_stall_prefetch_slots_for(true, Some(7 * GIB), Some(4 * GIB), Some(8 * GIB)), 0);
        assert_eq!(extra_stall_prefetch_slots_for(true, Some(8 * GIB), Some(4 * GIB), Some(7 * GIB)), 0);
    }
}
