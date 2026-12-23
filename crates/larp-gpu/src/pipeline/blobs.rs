//! Compiled host pipelines kept on disk, one cached blob each.
//!
//! Each host pipeline's own cache, `GetCachedBlob`, is kept in a file of
//! its own, named by a hash of all that its host description holds
//! ([`name`]: kind, root signature, the translated shaders' code, which
//! changes when a translation does, and the graphics state), and handed
//! back at creation as `D3D12_CACHED_PIPELINE_STATE`. A pipeline is
//! written once, when it is made, and nothing written is written again.
//!
//! The host's pipeline library, which this replaced, is written whole at
//! every save: 5.35 GB with the pipelines of earlier translations in it,
//! over 79 s under Proton, and a run that ended before a save did lost all
//! it had compiled (two runs compiled the same 2,500 one after
//! the other).
//!
//! - An entry's name is split into its first two hex digits and the rest.
//!   Native Windows uses a directory for the adapter, driver and PIX mode,
//!   or keeps blobs in process if that identity is unavailable.
//!   Each file has a header of ours (a tag, the blob's length and a hash
//!   of it), then the host's blob. A file that is short, of another tag or
//!   whose hash does not match is counted as damaged and taken as absent.
//! - Entries are written once, by one writer thread fed by a channel, to
//!   a temporary name and renamed when complete. It runs below normal
//!   priority for a small queue and at normal priority for a backlog or
//!   while draining at shutdown. A
//!   file under an entry's name is always whole. The one lock shared with
//!   creation is the map of blobs still queued, held for a lookup, an
//!   insert or a removal and never over a disk call. What the queue holds
//!   when the process is killed is lost and compiled again by the next run.
//! - The host refuses a blob of another adapter, driver or vkd3d-proton
//!   build (`D3D12_ERROR_ADAPTER_NOT_FOUND`, `D3D12_ERROR_DRIVER_VERSION_MISMATCH`,
//!   also for a blob it finds damaged) or of another description
//!   (`E_INVALIDARG`): vkd3d-proton's `d3d12_cached_pipeline_state_validate`.
//!   The pipeline is then created without it, the code counted, and the
//!   entry replaced.
//!   Under vkd3d-proton each such host has a folder of its own
//!   ([`vkd3d_host`]), so only a blob it finds damaged is refused there.
//! - Under vkd3d-proton a pipeline made without a library has a
//!   `VkPipelineCache` of its own, and its blob holds that cache's data and
//!   the pipeline's SPIR-V, while vkd3d-proton keeps no cache of its own
//!   ([`prepare_host`]); with its own cache a blob holds no driver data.
//! - The list of the title's creations (`created`) is appended to by the
//!   writer (at most every 20 s, from the sweep), and at the end.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};
use windows::core::{Error, HRESULT};

#[cfg(test)]
#[path = "blobs/hardware_test.rs"]
mod hardware_test;
#[cfg(test)]
#[path = "blobs/tests.rs"]
mod tests;

/// The cache's folder for pipelines: driver blob directories under it, the
/// lists of the title's creations (`super::created`) beside them.
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keeps compiled pipelines and the lists of the title's creations in
/// `dir` from now on.
pub fn use_pipeline_cache(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The folder they are kept in, if any.
pub(crate) fn dir() -> Option<&'static PathBuf> {
    DIR.get()
}

/// The persistent properties of the device used to create native blobs.
#[derive(Clone, Copy)]
pub(crate) struct WindowsIdentity {
    pub(crate) adapter: [u8; 32],
    pub(crate) driver: u64,
    pub(crate) pix: bool,
}

static WINDOWS_IDENTITY: OnceLock<Option<WindowsIdentity>> = OnceLock::new();

/// Called once the native device and its capture mode have been selected.
pub(crate) fn set_windows_identity(identity: Option<WindowsIdentity>) {
    let _ = WINDOWS_IDENTITY.set(identity);
}

enum Scope<'a> {
    NativeWindows(Option<WindowsIdentity>),
    Wine { pix: bool, vkd3d: Option<&'a str> },
}

/// Keep reusable native blobs within a budget when the driver cannot be identified.
const MEMORY_ONLY_BLOB_BYTES: usize = 64 << 20;

#[derive(Default)]
struct PendingBlobs {
    entries: HashMap<String, Arc<[u8]>>,
    bytes: usize,
}

impl PendingBlobs {
    fn insert(&mut self, name: &str, blob: Arc<[u8]>, limit: usize) -> bool {
        self.remove(name);
        if blob.len() > limit.saturating_sub(self.bytes) {
            return false;
        }
        self.bytes += blob.len();
        self.entries.insert(name.to_owned(), blob);
        true
    }

    fn remove(&mut self, name: &str) {
        if let Some(old) = self.entries.remove(name) {
            self.bytes -= old.len();
        }
    }
}

type Pending = Mutex<PendingBlobs>;

/// The bytes of the blobs handed to the writer and not written yet, and the
/// pipeline workers waiting for room among them ([`keep`]).
///
/// Unbounded, the queue outgrew the writer: up to 24 compiling workers against
/// one writer, each blob held in memory until written, and the commit charge
/// rose with them (Vodka #129, #149: 32 GiB PCs ran out of memory).
struct ByteGate {
    bytes: Mutex<u64>,
    room: Condvar,
}

impl ByteGate {
    const fn new() -> ByteGate {
        ByteGate { bytes: Mutex::new(0), room: Condvar::new() }
    }

    /// Counts `len` bytes in once they fit under `cap`, waiting up to
    /// `patience` for the writer to make room: whether they were. A blob
    /// larger than `cap` goes when nothing else is queued, so no blob waits
    /// for room that can never be.
    fn acquire(&self, len: u64, cap: u64, patience: Duration) -> bool {
        let deadline = Instant::now() + patience;
        let mut bytes = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *bytes == 0 || bytes.saturating_add(len) <= cap {
                *bytes += len;
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            bytes = self.room.wait_timeout(bytes, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// `len` bytes were written (or will never be): room for those waiting.
    fn release(&self, len: u64) {
        let mut bytes = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        *bytes = bytes.saturating_sub(len);
        self.room.notify_all();
    }

    fn queued(&self) -> u64 {
        *self.bytes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The blobs' bytes queued for the writer ([`ByteGate`]).
static QUEUED_BYTES: ByteGate = ByteGate::new();

/// The most bytes queued for the writer at once, and at least what an eighth of
/// the commit headroom allows ([`queue_cap`]).
const QUEUE_CAP: u64 = 256 << 20;
const QUEUE_FLOOR: u64 = 16 << 20;

/// How long a pipeline worker waits for room before its blob is not kept. Bounds
/// the wait where the writer has stopped or the disk does not answer. A blob
/// not kept is compiled again by the next run.
const ROOM_PATIENCE: Duration = Duration::from_secs(5);

thread_local! {
    /// This thread is a pipeline worker, which waits for room ([`waits_for_room`]).
    static WAITS_FOR_ROOM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Blobs not kept for want of room in the writer's queue.
static NO_ROOM: AtomicU64 = AtomicU64::new(0);

/// Called by each pipeline worker as it starts: its blobs wait up to
/// [`ROOM_PATIENCE`] for room in the writer's queue. Every other thread (the
/// title's, making a pipeline a draw waits for) waits for none: with the queue
/// full, its blob is not kept.
pub(crate) fn waits_for_room() {
    WAITS_FOR_ROOM.set(true);
}

/// How long this thread's blobs wait for room ([`waits_for_room`]).
fn room_patience() -> Duration {
    if WAITS_FOR_ROOM.get() { ROOM_PATIENCE } else { Duration::ZERO }
}

/// What the writer's queue may hold: an eighth of the commit headroom
/// (`crate::host::available_commit_headroom`), between [`QUEUE_FLOOR`] and
/// [`QUEUE_CAP`]; the cap if the headroom is not known.
fn queue_cap(headroom: Option<u64>) -> u64 {
    headroom.map_or(QUEUE_CAP, |h| (h / 8).clamp(QUEUE_FLOOR, QUEUE_CAP))
}

const PACK_NAME: &str = "lx-pipelines";

struct Store {
    entries: Option<PathBuf>,
    packed: Option<crate::grouped_cache::Reader>,
    /// Entries awaiting the writer, or retained for this process when the
    /// native device's identity could not be established.
    pending: Arc<Pending>,
}

impl Store {
    fn new(root: &Path, scope: Scope<'_>) -> Self {
        let entries = match scope {
            Scope::NativeWindows(Some(identity)) => {
                let adapter = blake3::Hash::from_bytes(identity.adapter);
                let mode = if identity.pix { "pix" } else { "plain" };
                Some(root.join(format!("blobs-windows-v1-{adapter}-{:016x}-{mode}", identity.driver)))
            }
            Scope::NativeWindows(None) => None,
            Scope::Wine { pix: true, .. } => Some(root.join("blobs-pix")),
            Scope::Wine { pix: false, vkd3d: Some(host) } => Some(root.join(format!("blobs-{host}"))),
            Scope::Wine { pix: false, vkd3d: None } => Some(root.join("blobs")),
        };
        let packed = entries.as_deref().and_then(|dir| crate::grouped_cache::Reader::open(dir, PACK_NAME));
        Self { entries, packed, pending: Arc::default() }
    }

    fn read_packed(&self, name: &str, limit: usize) -> Option<Vec<u8>> {
        let key = crate::grouped_cache::key("", name, 16)?;
        self.packed.as_ref()?.read(&key, limit).filter(|bytes| valid_file_blob(bytes))
    }

    fn on_disk(&self, name: &str) -> bool {
        if self.pending.lock().unwrap_or_else(|e| e.into_inner()).entries.contains_key(name) {
            return true;
        }
        if let Some(index) = &self.packed
            && let Some(key) = crate::grouped_cache::key("", name, 16)
            && index.contains(&key)
        {
            return true;
        }
        self.entries.as_ref().is_some_and(|dir| {
            std::fs::metadata(path_of(dir, name)).is_ok_and(|m| m.is_file() && m.len() > HEADER as u64)
        })
    }
}

/// The folder of this device's blobs, once it is known: what is kept by
/// adapter, driver and capture mode beside them lies there (`super::used`).
pub(crate) fn scoped() -> Option<PathBuf> {
    store()?.entries.clone()
}

fn store() -> Option<&'static Store> {
    static STORE: OnceLock<Store> = OnceLock::new();
    let dir = DIR.get()?;
    if !blobs_on() {
        return None;
    }
    let native = if crate::host::on_wine() { None } else { Some(WINDOWS_IDENTITY.get()?) };
    Some(STORE.get_or_init(|| {
        let scope = match native {
            Some(identity) => Scope::NativeWindows(*identity),
            None => {
                let pix = crate::pix::capturing();
                let vkd3d = if pix { None } else { vkd3d_host() };
                Scope::Wine { pix, vkd3d }
            }
        };
        let store = Store::new(dir, scope);
        if let Some(entries) = &store.entries {
            tracing::debug!(folder = %entries.display(), "pipeline blobs: scoped entries");
            if native.is_some() && entries.is_dir() {
                let _ = send(Job::Prune(entries.clone()));
            }
        } else {
            tracing::warn!("pipeline blobs: the native adapter or driver identity is unavailable, blobs are kept in this process");
        }
        store
    }))
}

pub(super) fn refresh_grouped() {
    if let Some(dir) = scoped() {
        crate::grouped_cache::refresh(&dir, PACK_NAME, 16, valid_file_blob);
    }
}

pub(super) fn report_grouped() {
    if let Some(index) = store().and_then(|store| store.packed.as_ref()) {
        index.report(PACK_NAME);
    }
}

/// Whether compiled pipelines are kept on disk and loaded from there
/// (`LARP_PIPELINE_BLOBS=0` turns that off). Off, every pipeline is made
/// without a blob and none is kept, while the lists of the title's
/// creations are still read and written. Under Wine with Mesa RADV on
/// RDNA2, pipelines made from their blobs drew corrupted geometry and hung
/// the GPU where the same pipelines made anew did not (#732).
fn blobs_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = blobs_switch(std::env::var("LARP_PIPELINE_BLOBS").ok().as_deref());
        if !on {
            tracing::info!("pipeline blobs: off (LARP_PIPELINE_BLOBS=0), every pipeline is made anew");
        }
        on
    })
}

/// `LARP_PIPELINE_BLOBS`: `0` or `off` turns the blobs off; unset or any
/// other value keeps them.
fn blobs_switch(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("off"))
}

/// Builds a byte slice from a raw blob pointer and length: empty when `ptr` is null, `len` is
/// 0, or `len` is over `isize::MAX` (more than a slice may hold).
///
/// # Safety
/// When `ptr` is non-null and `0 < len <= isize::MAX as usize`, `ptr` must point to `len`
/// readable, initialized bytes valid for `'a`.
unsafe fn raw_blob_bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 || len > isize::MAX as usize {
        &[]
    } else {
        // SAFETY: caller guarantees `ptr` is valid for `len` initialized bytes.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// `blob`'s bytes, for as long as `blob` is borrowed: empty when its pointer is null or its
/// size is 0 or over `isize::MAX`. Callers treat empty as no blob.
///
/// # Safety
/// The blob's pointer and size, where they pass those checks, describe bytes the blob keeps
/// readable and unmoved while it is alive (the `ID3DBlob` contract).
unsafe fn blob_bytes(blob: &windows::Win32::Graphics::Direct3D::ID3DBlob) -> &[u8] {
    // SAFETY: caller ensures `blob` is live; null/zero/oversize pointers yield an empty slice.
    unsafe { raw_blob_bytes(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }
}

/// Under vkd3d-proton, what it takes a cached blob by, as 16 hex digits:
/// a hash of the blob header's version, vendor and device, its build, its
/// shader interface key and the driver's cache UUID
/// (`struct vkd3d_pipeline_blob`, `d3d12_cached_pipeline_state_validate`:
/// a blob that differs in one of them is refused), read from the blob of
/// a pipeline of our own (`crate::indirect::own_pipeline`). `None` on
/// Windows, where a blob's layout is the driver's own, and if that
/// pipeline or its blob is not to be had.
///
/// The entries of each such host are in a folder of their own, so a run
/// of one neither is refused the other's nor writes its own over them:
/// the interface key differs by `VKD3D_CONFIG` (`fault`,
/// `descriptor_qa_checks`) and by the extensions left to vkd3d-proton
/// (`VKD3D_DISABLE_EXTENSIONS`), the UUID by driver version. In one folder,
/// 818 compute pipelines of one run were refused the blobs an earlier run
/// of another interface key had written under their names, and compiled
/// for 5 s each at the load.
fn vkd3d_host() -> Option<&'static str> {
    static HOST: OnceLock<Option<String>> = OnceLock::new();
    HOST.get_or_init(|| {
        if !crate::host::on_wine() {
            return None;
        }
        let Some(pso) = crate::indirect::own_pipeline() else {
            tracing::warn!("pipeline blobs: no pipeline of ours to read the host from, the entries are in `blobs`");
            return None;
        };
        // SAFETY: a live pipeline; the header is copied out before the blob is let go.
        let header = unsafe { pso.GetCachedBlob() }.ok().and_then(|blob| {
            // SAFETY: the blob's own bytes, alive until it is released.
            let bytes = unsafe { blob_bytes(&blob) };
            // Version, vendor, device (12 bytes), a checksum of the
            // contents (4), then build, interface key and UUID (32).
            (bytes.len() >= 48).then(|| [&bytes[..12], &bytes[16..48]].concat())
        });
        let Some(header) = header else {
            tracing::warn!("pipeline blobs: no cached blob of our own pipeline to read the host from, the entries are in `blobs`");
            return None;
        };
        // FNV-1a, 64 bits.
        let hash = header.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        let word = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap_or_default());
        let host = format!("{hash:016x}");
        tracing::info!(
            folder = %format!("blobs-{host}"),
            build = %format!("{:x}", word(12)),
            interface_key = %format!("{:x}", word(20)),
            cache_uuid = %header[28..44].iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "pipeline blobs: this host's entries (vkd3d-proton's build, its shader interface key and the driver's cache UUID)"
        );
        Some(host)
    })
    .as_deref()
}

/// Appends the title's creations the list on disk lacks
/// (`super::created::save`), and says so.
pub(crate) fn save_created() {
    match super::created::save() {
        Some(Ok((new, listed))) if new > 0 => {
            tracing::debug!(new, listed, "pipeline creations: listed for the next start")
        }
        Some(Err(e)) => tracing::warn!(error = %e, "pipeline creations: the list for the next start is not saved"),
        _ => {}
    }
    super::used::save_replay();
    if let Some(Err(error)) = super::manifest::flush() {
        tracing::warn!(%error, "pipeline warm manifest: could not save");
    }
}

/// The option of vkd3d-proton's `VKD3D_CONFIG` that has it keep compiled
/// pipelines in the application's library.
const APP_CACHE: &str = "pipeline_library_app_cache";

/// Called before the host device is made: under Wine (vkd3d-proton), with
/// pipelines kept on disk, asks vkd3d-proton to keep no cache of its own,
/// so that a pipeline's cached blob holds what it is made from.
///
/// vkd3d-proton keeps a shader cache of its own (`vkd3d-proton.cache` in
/// the working folder) and then gives the application a library of names
/// only: it enforces `global_pipeline_cache` (`device_workarounds.c`,
/// "shader_cache is used, global_pipeline_cache is enforced"), with which
/// `CreatePipelineLibrary` stores neither the SPIR-V nor the driver's
/// compiled pipeline (`d3d12_device_CreatePipelineLibrary`). Its own cache
/// on an NVIDIA card holds shader module identifiers only (2,407 entries of
/// 200 bytes in one), which answer only while the driver's cache
/// still has the pipeline; else the DXIL is converted and compiled again.
/// Measured offline under Proton on the RTX 5090 with the driver's cache
/// off, 11 compute pipelines, made by one process and loaded by the next:
/// as before, a library of 1,816 bytes and every load as slow as a compile
/// (1.7-2.6 s for the 300 KB programs); with this option, 4.2 MB and each
/// load 1-23 ms. A pipeline made without a library then has a
/// `VkPipelineCache` of its own, and its cached blob holds that cache's
/// data and the pipeline's SPIR-V (`vkd3d_serialize_pipeline_state`).
/// vkd3d-proton reads `VKD3D_CONFIG` once, when the first
/// device is made, from this process's environment.
fn vkd3d_app_cache_config(has_dir: bool, on_wine: bool, blobs_enabled: bool, existing: &str) -> Option<String> {
    if !has_dir || !on_wine || !blobs_enabled {
        return None;
    }
    if existing.split([',', ';']).any(|o| o.trim() == APP_CACHE) {
        return None;
    }
    Some(if existing.trim().is_empty() { APP_CACHE.to_owned() } else { format!("{existing},{APP_CACHE}") })
}

pub(crate) fn prepare_host() {
    if DIR.get().is_none() || !crate::host::on_wine() {
        return;
    }
    let existing = std::env::var("VKD3D_CONFIG").unwrap_or_default();
    let Some(config) = vkd3d_app_cache_config(true, true, blobs_on(), &existing) else {
        return;
    };
    // SAFETY: on Windows the standard library sets the variable under its
    // own lock with SetEnvironmentVariableW, which is safe to call while
    // other threads run; nothing holds a pointer into the environment.
    unsafe { std::env::set_var("VKD3D_CONFIG", &config) };
    tracing::info!(
        config,
        "vkd3d-proton: keeps compiled pipelines in their cached blobs, not in a cache of its own"
    );
}

/// Host pipelines made, and created from their blobs, since the start.
pub(crate) static MADE: AtomicU64 = AtomicU64::new(0);
pub(crate) static LOADED: AtomicU64 = AtomicU64::new(0);

/// The pipeline creations running now: thread, what (load, make), the
/// pipeline, and since when (`crate::host::now_us`).
static CALLS: Mutex<Vec<(u32, &'static str, String, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// The pipeline this thread is making (its shaders), for [`CALLS`].
    static LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    /// Whether this thread is inside a creation ([`Call`]) now.
    static IN_CALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pipeline this thread is creating now ([`label`]), None outside a
/// creation. For a crash report on this thread: no lock, and nothing if the
/// label is being written or the thread's locals are gone.
pub(crate) fn making_on_this_thread() -> Option<String> {
    if !IN_CALL.try_with(std::cell::Cell::get).unwrap_or(false) {
        return None;
    }
    LABEL
        .try_with(|l| l.try_borrow().ok().map(|l| l.clone()))
        .ok()
        .flatten()
        .filter(|l| !l.is_empty())
}

/// Names the pipeline this thread makes next: its shaders.
pub(crate) fn label(text: String) {
    LABEL.with(|l| *l.borrow_mut() = text);
}

/// The pipeline this thread is making ([`label`]).
fn label_now() -> String {
    LABEL.with(|l| l.borrow().clone())
}

/// A creation of this thread, listed in [`CALLS`] until dropped.
struct Call(u32, u64, #[allow(dead_code)] larp_tracy::Zone);

fn call(what: &'static str, name: &str) -> Call {
    let (thread, since) = (crate::host::thread_id(), crate::host::now_us());
    let label = LABEL.with(|l| l.borrow().clone());
    tracing::trace!(thread, mode = what, key = name, shaders = label, "pipeline blobs: host call");
    let zone = larp_tracy::Zone::at(match what {
        "load" => larp_tracy::location!("pipeline: load"),
        _ => larp_tracy::location!("pipeline: create"),
    });
    zone.text(format_args!("{label}"));
    CALLS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((thread, what, format!("{name} {label}"), since));
    IN_CALL.with(|c| c.set(true));
    Call(thread, since, zone)
}

impl Drop for Call {
    fn drop(&mut self) {
        let _ = IN_CALL.try_with(|c| c.set(false));
        CALLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| (c.0, c.3) != (self.0, self.1));
    }
}

/// For the report when the host device is removed: the pipeline creations
/// running at that moment.
pub(crate) fn removal_note() -> String {
    use std::fmt::Write;
    let now = crate::host::now_us();
    let mut text = String::from("pipelines: ");
    let calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    if calls.is_empty() {
        text.push_str("no creation running");
    }
    for (i, (thread, what, name, since)) in calls.iter().enumerate() {
        let _ = write!(
            text,
            "{}{what} of {name} running for {:.1} ms on thread {thread}",
            if i == 0 { "" } else { ", " },
            now.saturating_sub(*since) as f64 / 1000.0
        );
    }
    text
}

/// A pipeline's name on disk: the hash of what its host
/// description holds.
pub(crate) fn name(kind: &str, root: &[u8], code: &[&[u8]], state: &str) -> String {
    let mut h = blake3::Hasher::new();
    for part in [kind.as_bytes(), root].into_iter().chain(code.iter().copied()).chain([state.as_bytes()]) {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().to_hex()[..32].to_owned()
}

/// The entry's file for the pipeline named `name` ([`name`], 32 hex
/// digits).
fn path_of(dir: &Path, name: &str) -> PathBuf {
    let split = name.len().min(2);
    dir.join(&name[..split]).join(&name[split..])
}

/// An entry's header: [`TAG`], the blob's length (u64, little-endian) and
/// the first 16 bytes of its blake3 hash; the blob follows.
const TAG: &[u8; 8] = b"VICBLOB1";
const HEADER: usize = 8 + 8 + 16;

fn header(blob: &[u8]) -> [u8; HEADER] {
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(TAG);
    header[8..16].copy_from_slice(&(blob.len() as u64).to_le_bytes());
    header[16..].copy_from_slice(&blake3::hash(blob).as_bytes()[..16]);
    header
}

mod speculative_compile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BuildSkip {
    BlobOnDisk,
    CommitBudget,
    CacheOnly,
}

#[derive(Clone, Copy)]
struct BuildOptions {
    warming: bool,
    speculative: bool,
    cache_only: bool,
    skipped: Option<BuildSkip>,
    manifest_key: Option<[u8; 16]>,
    warm_probe: Option<([u8; 16], WarmBlob)>,
}

impl BuildOptions {
    const DEFAULT: Self = Self {
        warming: false,
        speculative: false,
        cache_only: false,
        skipped: None,
        manifest_key: None,
        warm_probe: None,
    };
}

thread_local! {
    static BUILD_OPTIONS: std::cell::Cell<BuildOptions> = const { std::cell::Cell::new(BuildOptions::DEFAULT) };
    static MANIFEST_ATTEMPT: std::cell::Cell<Option<[u8; 16]>> = const { std::cell::Cell::new(None) };
}

pub(super) fn with_manifest_build<T>(
    warming: bool,
    speculative: bool,
    key: [u8; 16],
    probe: Option<(&str, WarmBlob)>,
    make: impl FnOnce() -> T,
) -> (T, Option<BuildSkip>, Option<String>) {
    let _ = MANIFEST_ATTEMPT.take();
    let (made, skipped) = with_policy(BuildOptions {
        warming,
        speculative,
        manifest_key: Some(key),
        warm_probe: probe.and_then(|(name, status)| Some((super::manifest::hex16(name)?, status))),
        ..BuildOptions::DEFAULT
    }, make);
    (made, skipped, MANIFEST_ATTEMPT.take().as_ref().map(super::manifest::to_hex))
}

pub(super) fn tracks_manifest() -> bool {
    BUILD_OPTIONS.get().manifest_key.is_some()
}

/// Build policy for this attempt, including driver fallback on the same
/// thread. Restore the outer policy on return or unwind.
pub(super) fn with_build_options<T>(
    warming: bool,
    speculative: bool,
    make: impl FnOnce() -> T,
) -> (T, Option<BuildSkip>) {
    with_policy(BuildOptions { warming, speculative, ..BuildOptions::DEFAULT }, make)
}

/// A startup shadow probe may reuse a blob and has no cold fallback.
pub(super) fn with_cached_blob<T>(make: impl FnOnce() -> T) -> T {
    with_policy(BuildOptions { cache_only: true, ..BuildOptions::DEFAULT }, make).0
}

fn with_policy<T>(options: BuildOptions, make: impl FnOnce() -> T) -> (T, Option<BuildSkip>) {
    struct Restore(BuildOptions);
    impl Drop for Restore {
        fn drop(&mut self) {
            BUILD_OPTIONS.set(self.0);
        }
    }

    let _restore = Restore(BUILD_OPTIONS.replace(options));
    let made = make();
    (made, BUILD_OPTIONS.get().skipped)
}

#[cfg(test)]
fn unless_on_disk<T>(warming: bool, make: impl FnOnce() -> T) -> (T, bool) {
    let (made, skipped) = with_build_options(warming, false, make);
    (made, skipped == Some(BuildSkip::BlobOnDisk))
}

/// An intentional skip ends the host build without a driver-error fallback.
pub(crate) fn passed_over() -> bool {
    BUILD_OPTIONS.get().skipped.is_some()
}

fn skip_build(reason: BuildSkip) -> windows::core::Error {
    let mut options = BUILD_OPTIONS.get();
    options.skipped = Some(reason);
    BUILD_OPTIONS.set(options);
    windows::core::Error::from(windows::Win32::Foundation::E_ABORT)
}

/// What [`read`] found for a pipeline.
enum Found {
    /// The host's blob.
    Blob(BlobData),
    /// No entry.
    Absent,
    /// An entry that is short, of another tag or whose hash does not match.
    Damaged,
}

// Retain the validated file until the driver returns, avoiding a second
// allocation and copy of the entire payload on every disk hit.
enum BlobData {
    Pending(Arc<[u8]>),
    File(Vec<u8>),
}

impl BlobData {
    fn payload(&self) -> &[u8] {
        match self {
            Self::Pending(data) => data,
            Self::File(bytes) => &bytes[HEADER..],
        }
    }
}

/// Payload limit for startup shadow probes. First use follows the normal read path.
const STARTUP_BLOB_BYTES: usize = 8 << 20;

pub(super) fn read_capped(source: impl std::io::Read, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    source.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() <= limit).then_some(bytes))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WarmBlob {
    Valid,
    Missing,
    Damaged,
    Unchecked,
}

/// Probe only the durable entry in this store. A queued blob is not proof of a disk hit.
pub(super) fn check_warm_blob(name: &str) -> WarmBlob {
    store().map_or(WarmBlob::Unchecked, |store| warm_blob_in(store, name, &super::manifest::PROBES))
}

fn warm_blob_in(store: &Store, name: &str, budget: &super::manifest::ProbeBudget) -> WarmBlob {
    use std::io::{ErrorKind, Read};

    let Some(dir) = &store.entries else { return WarmBlob::Unchecked };
    let Some(_slot) = budget.enter() else { return WarmBlob::Unchecked };
    if let Some(bytes) = store.read_packed(name, HEADER + STARTUP_BLOB_BYTES) {
        return if budget.bytes(bytes.len() as u64) { WarmBlob::Valid } else { WarmBlob::Unchecked };
    }
    let mut file = match std::fs::File::open(path_of(dir, name)) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return WarmBlob::Missing,
        Err(_) => return WarmBlob::Unchecked,
    };
    let Ok(meta) = file.metadata() else { return WarmBlob::Unchecked };
    if !meta.is_file() {
        return WarmBlob::Unchecked;
    }
    if meta.len() <= HEADER as u64 {
        return WarmBlob::Damaged;
    }
    if meta.len() > (HEADER + STARTUP_BLOB_BYTES) as u64 || !budget.bytes(meta.len()) {
        return WarmBlob::Unchecked;
    }
    let mut header = [0; HEADER];
    if let Err(error) = file.read_exact(&mut header) {
        return if error.kind() == ErrorKind::UnexpectedEof { WarmBlob::Damaged } else { WarmBlob::Unchecked };
    }
    let Some(size) = blob_len(&header, meta.len()) else { return WarmBlob::Damaged };
    let mut hash = blake3::Hasher::new();
    let mut payload = (&mut file).take(size);
    if hash.update_reader(&mut payload).is_err() {
        return WarmBlob::Unchecked;
    }
    if payload.limit() != 0 || header[16..] != hash.finalize().as_bytes()[..16] {
        return WarmBlob::Damaged;
    }
    match file.read(&mut [0; 1]) {
        Ok(0) => WarmBlob::Valid,
        Ok(_) => WarmBlob::Damaged,
        Err(_) => WarmBlob::Unchecked,
    }
}

fn blob_len(header: &[u8], file_len: u64) -> Option<u64> {
    let payload = file_len.checked_sub(HEADER as u64)?;
    (payload != 0 && &header[..8] == TAG && u64::from_le_bytes(header[8..16].try_into().ok()?) == payload)
        .then_some(payload)
}

fn valid_file_blob(bytes: &[u8]) -> bool {
    blob_len(bytes, bytes.len() as u64).is_some()
        && bytes[16..HEADER] == blake3::hash(&bytes[HEADER..]).as_bytes()[..16]
}

/// The entry named `name`: still in the writer's queue, or on disk.
fn read(store: &Store, name: &str) -> Found {
    let cache_only = BUILD_OPTIONS.get().cache_only;
    if let Some(blob) = store.pending.lock().unwrap_or_else(|e| e.into_inner()).entries.get(name) {
        if cache_only && blob.len() > STARTUP_BLOB_BYTES {
            return Found::Absent;
        }
        return Found::Blob(BlobData::Pending(blob.clone()));
    }
    let Some(dir) = &store.entries else { return Found::Absent };
    let _zone = larp_tracy::zone!("pipeline blob: read");
    let began = Instant::now();
    let limit = if cache_only { HEADER + STARTUP_BLOB_BYTES } else { usize::MAX };
    if let Some(bytes) = store.read_packed(name, limit) {
        COUNTS.read.add(began.elapsed());
        return Found::Blob(BlobData::File(bytes));
    }
    let path = path_of(dir, name);
    let bytes = if cache_only {
        std::fs::File::open(path).and_then(|file| read_capped(file, HEADER + STARTUP_BLOB_BYTES))
    } else {
        std::fs::read(path).map(Some)
    };
    let found = match bytes {
        Ok(None) => Found::Absent,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Absent,
        Err(_) => Found::Damaged,
        Ok(Some(bytes)) => {
            if valid_file_blob(&bytes) { Found::Blob(BlobData::File(bytes)) } else { Found::Damaged }
        }
    };
    COUNTS.read.add(began.elapsed());
    found
}

/// A time measured many times: how many, the total and the longest, in
/// microseconds.
struct Timed([AtomicU64; 3]);

impl Timed {
    const fn new() -> Timed {
        Timed([const { AtomicU64::new(0) }; 3])
    }

    fn add(&self, took: Duration) {
        let us = took.as_micros() as u64;
        self.0[0].fetch_add(1, Relaxed);
        self.0[1].fetch_add(us, Relaxed);
        self.0[2].fetch_max(us, Relaxed);
    }

    fn n(&self) -> u64 {
        self.0[0].load(Relaxed)
    }

    /// "<n> in <total> ms, longest <longest> ms".
    fn text(&self) -> String {
        let ms = |i: usize| self.0[i].load(Relaxed) as f64 / 1e3;
        format!("{} in {:.1} ms, longest {:.1} ms", self.n(), ms(1), ms(2))
    }
}

/// The kinds of pipeline [`pipeline`] is given.
const KINDS: [&str; 3] = ["compute", "graphics", "mesh"];

struct Counts {
    /// Pipelines whose entry was not on disk, was damaged, or was refused
    /// by the host (and created without it).
    absent: AtomicU64,
    damaged: AtomicU64,
    /// Entries written, and their bytes (header included); writes that
    /// failed; `GetCachedBlob` calls that failed.
    written: AtomicU64,
    written_bytes: AtomicU64,
    write_failed: AtomicU64,
    blob_failed: AtomicU64,
    /// Entries in the writer's queue now, and the most at once.
    queue: AtomicU64,
    queue_peak: AtomicU64,
    write: Timed,
    get_blob: Timed,
    read: Timed,
    /// Creation by kind ([`KINDS`]): with a blob (accepted), and without.
    with_blob: [Timed; 3],
    without: [Timed; 3],
    /// The bytes of the blobs pipelines were created with, by kind: what a
    /// pipeline kept alive holds on the host's side is about its blob.
    blob_bytes: [AtomicU64; 3],
}

static COUNTS: Counts = Counts {
    absent: AtomicU64::new(0),
    damaged: AtomicU64::new(0),
    written: AtomicU64::new(0),
    written_bytes: AtomicU64::new(0),
    write_failed: AtomicU64::new(0),
    blob_failed: AtomicU64::new(0),
    queue: AtomicU64::new(0),
    queue_peak: AtomicU64::new(0),
    write: Timed::new(),
    get_blob: Timed::new(),
    read: Timed::new(),
    with_blob: [const { Timed::new() }; 3],
    without: [const { Timed::new() }; 3],
    blob_bytes: [const { AtomicU64::new(0) }; 3],
};

/// Blobs the host refused at creation, by result code.
static REFUSED: Mutex<BTreeMap<i32, u64>> = Mutex::new(BTreeMap::new());

/// Pipelines not created because their entry was already available.
pub(crate) static PASSED_OVER: AtomicU64 = AtomicU64::new(0);

/// Errors that make further creation attempts on the same device futile.
pub(super) fn device_lost(code: HRESULT) -> bool {
    matches!(
        code,
        DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

/// Creation can return a generic error from a device already removed: the
/// removal reason then stands for it. A caught driver exception keeps its
/// own code, which the fault record needs.
fn creation_failure(error: Error, removed_reason: impl FnOnce() -> windows::core::Result<()>) -> Error {
    if device_lost(error.code()) || error.code() == super::compiler_guard::DRIVER_FAULT {
        return error;
    }
    match removed_reason() {
        Err(reason) if device_lost(reason.code()) => reason,
        _ => error,
    }
}

/// The pipeline named `name`, of `kind`: by `create` with its cached blob
/// if there is one, else (or if the host refuses the blob) by `create(None)`,
/// its blob then queued for the writer. Returned at once in every case. A
/// lost `device` is not asked again, and its refusal forgets no blob.
pub(crate) fn pipeline(
    device: &ID3D12Device,
    name: &str,
    kind: &str,
    manifestable: bool,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    let active_key = BUILD_OPTIONS.get().manifest_key;
    let key = active_key.filter(|_| manifestable);
    if active_key.is_some() {
        MANIFEST_ATTEMPT.set(key.and_then(|_| super::manifest::hex16(name)));
    }
    let create = |blob: Option<&[u8]>| {
        create(blob).map_err(|error| {
            // SAFETY: a status query on the live device that rejected the creation.
            creation_failure(error, || unsafe { device.GetDeviceRemovedReason() })
        })
    };
    let made = pipeline_in_tracked(store(), name, kind, create, cached_blob, crate::host::available_commit_headroom, key);
    if made.is_ok() {
        // The driver's cache files grow and are read as it makes pipelines.
        crate::drivercache::pipeline_made();
    }
    made
}

#[cfg(test)]
fn pipeline_in<T>(
    store: Option<&Store>,
    name: &str,
    kind: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<T>,
    cached_blob: impl FnOnce(&T) -> windows::core::Result<Arc<[u8]>>,
) -> windows::core::Result<T> {
    pipeline_in_with_headroom(store, name, kind, create, cached_blob, crate::host::available_commit_headroom)
}

#[cfg(test)]
fn pipeline_in_with_headroom<T>(
    store: Option<&Store>,
    name: &str,
    kind: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<T>,
    cached_blob: impl FnOnce(&T) -> windows::core::Result<Arc<[u8]>>,
    headroom: impl FnOnce() -> Option<u64>,
) -> windows::core::Result<T> {
    pipeline_in_tracked(store, name, kind, create, cached_blob, headroom, None)
}

fn trace_slow_compute(kind: usize, name: &str, elapsed: std::time::Duration, source: &str) {
    if KINDS.get(kind) != Some(&"compute") || elapsed.as_millis() < 250 {
        return;
    }
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("LX_DXR_TRACE_PIPELINE_WAITS").is_some_and(|v| v == "1")) {
        tracing::info!(blob = %name, source, driver_ms = elapsed.as_millis(), "host compute pipeline: slow driver creation");
    }
}

fn pipeline_in_tracked<T>(
    store: Option<&Store>,
    name: &str,
    kind: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<T>,
    cached_blob: impl FnOnce(&T) -> windows::core::Result<Arc<[u8]>>,
    headroom: impl FnOnce() -> Option<u64>,
    manifest_key: Option<[u8; 16]>,
) -> windows::core::Result<T> {
    let options = BUILD_OPTIONS.get();
    if options.warming && store.is_some_and(|store| {
        if let Some(key) = manifest_key {
            // A metadata hit alone would hide same-length corruption here.
            let status = options.warm_probe
                .filter(|(hint, _)| super::manifest::hex16(name) == Some(*hint))
                .map_or_else(|| warm_blob_in(store, name, &super::manifest::PROBES), |(_, status)| status);
            match status {
                WarmBlob::Valid => {
                    super::manifest::note(key, name);
                    true
                }
                WarmBlob::Missing | WarmBlob::Damaged => {
                    super::manifest::forget(key, name);
                    false
                }
                WarmBlob::Unchecked => store.on_disk(name),
            }
        } else {
            store.on_disk(name)
        }
    }) {
        PASSED_OVER.fetch_add(1, Relaxed);
        return Err(skip_build(BuildSkip::BlobOnDisk));
    }
    let kind = KINDS.iter().position(|&k| k == kind).unwrap_or(KINDS.len() - 1);
    let began = Instant::now();
    let (found, replace) = match store.map_or(Found::Absent, |store| read(store, name)) {
        Found::Blob(data) => {
            let blob = data.payload();
            let created = Instant::now();
            let made = {
                let _call = call("load", name);
                create(Some(blob))
            };
            match made {
                Ok(pso) => {
                    let elapsed = created.elapsed();
                    COUNTS.with_blob[kind].add(elapsed);
                    trace_slow_compute(kind, name, elapsed, "cached");
                    COUNTS.blob_bytes[kind].fetch_add(blob.len() as u64, Relaxed);
                    if let (Some(key), BlobData::File(_)) = (manifest_key, &data) {
                        super::manifest::note(key, name);
                    }
                    LOADED.fetch_add(1, Relaxed);
                    crate::host::trail(|| {
                        format!(
                            "pipeline blobs: created {} from its blob in {:.1} ms",
                            label_now(),
                            began.elapsed().as_secs_f64() * 1e3
                        )
                    });
                    return Ok(pso);
                }
                Err(e) if e.code() == super::compiler_guard::DRIVER_FAULT => {
                    if let Some(key) = manifest_key {
                        super::manifest::forget(key, name);
                    }
                    record_driver_fault(store, name, "load");
                    if options.cache_only {
                        return Err(skip_build(BuildSkip::CacheOnly));
                    }
                    return Err(e);
                }
                Err(_) if options.cache_only => return Err(skip_build(BuildSkip::CacheOnly)),
                // Not the blob's fault: it stays, and nothing is compiled on a lost device.
                Err(e) if device_lost(e.code()) => return Err(e),
                Err(e) => {
                    if let Some(key) = manifest_key {
                        super::manifest::forget(key, name);
                    }
                    let first = {
                        let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
                        let first = refused.is_empty();
                        *refused.entry(e.code().0).or_default() += 1;
                        first
                    };
                    if first {
                        tracing::debug!(
                            error = %e,
                            "pipeline blobs: the host refused a cached blob (another driver, adapter or vkd3d-proton \
                             build, or a damaged blob), the pipeline is made without it and its entry replaced; the \
                             counts line has them by code"
                        );
                    }
                    (format!("its blob refused: {e}"), true)
                }
            }
        }
        Found::Absent | Found::Damaged if options.cache_only => return Err(skip_build(BuildSkip::CacheOnly)),
        Found::Absent => {
            COUNTS.absent.fetch_add(1, Relaxed);
            ("no blob".to_owned(), false)
        }
        Found::Damaged => {
            if let Some(key) = manifest_key {
                super::manifest::forget(key, name);
            }
            COUNTS.damaged.fetch_add(1, Relaxed);
            ("its blob damaged".to_owned(), true)
        }
    };
    // Cache reuse (including the pending writer's blob) has already had
    // its chance. Reserve commit only for the speculative cold call.
    let permit = if BUILD_OPTIONS.get().speculative {
        let Some(permit) = speculative_compile::try_begin(headroom()) else {
            return Err(skip_build(BuildSkip::CommitBudget));
        };
        Some(permit)
    } else {
        None
    };
    let created = Instant::now();
    let pso = {
        let _permit = permit;
        let _call = call("make", name);
        create(None).inspect_err(|error| {
            if error.code() == super::compiler_guard::DRIVER_FAULT {
                record_driver_fault(store, name, "make");
            }
        })?
    };
    let elapsed = created.elapsed();
    COUNTS.without[kind].add(elapsed);
    trace_slow_compute(kind, name, elapsed, "cold");
    MADE.fetch_add(1, Relaxed);
    crate::host::trail(|| {
        format!(
            "pipeline blobs: made {} in {:.1} ms ({found})",
            label_now(),
            began.elapsed().as_secs_f64() * 1e3
        )
    });
    let Some(store) = store else { return Ok(pso) };
    let asked = Instant::now();
    let getting = larp_tracy::zone!("pipeline blob: get from the host");
    let blob = cached_blob(&pso);
    drop(getting);
    COUNTS.get_blob.add(asked.elapsed());
    match blob {
        Ok(blob) if !blob.is_empty() => keep(store, name, blob, replace, manifest_key),
        Ok(_) => {
            COUNTS.blob_failed.fetch_add(1, Relaxed);
        }
        Err(e) => {
            if COUNTS.blob_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, "pipeline blobs: the host gave none for a pipeline, it is compiled again by the next run");
            }
        }
    }
    Ok(pso)
}

#[cfg(test)]
mod commit_tests {
    use super::*;
    use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG, E_OUTOFMEMORY};

    const NAME: &str = "test-commit";
    const BLOB: &[u8] = b"existing pipeline";

    fn store_with_blob() -> Store {
        let store = Store::new(Path::new(""), Scope::NativeWindows(None));
        store.pending.lock().unwrap().insert(NAME, Arc::from(BLOB), usize::MAX);
        store
    }

    #[test]
    fn cache_loads_and_blob_only_skips_bypass_commit() {
        let store = store_with_blob();
        for warming in [false, true] {
            let (result, skipped) = with_build_options(warming, true, || {
                pipeline_in_with_headroom(Some(&store), NAME, "graphics", |cached| {
                    assert!(!warming);
                    assert_eq!(cached, Some(BLOB));
                    Ok(())
                }, |_| panic!("a cache hit has no new blob"), || panic!("a cache hit needs no sample"))
            });
            if warming {
                assert_eq!(skipped, Some(BuildSkip::BlobOnDisk));
                assert_eq!(result.unwrap_err().code(), E_ABORT);
            } else {
                result.unwrap();
                assert_eq!(skipped, None);
            }
        }
    }

    #[test]
    fn low_commit_defers_a_rejected_blob_without_discarding_it() {
        let store = store_with_blob();
        let (result, skipped) = with_build_options(false, true, || {
            let result = pipeline_in_with_headroom(Some(&store), NAME, "graphics", |cached| {
                assert_eq!(cached, Some(BLOB), "cold fallback was called");
                Err::<(), _>(E_INVALIDARG.into())
            }, |_| panic!("a deferred compile has no blob"), || Some(0));
            assert!(passed_over());
            result
        });
        assert_eq!(result.unwrap_err().code(), E_ABORT);
        assert_eq!(skipped, Some(BuildSkip::CommitBudget));
        assert!(!passed_over());
        let Found::Blob(kept) = read(&store, NAME) else { panic!("existing blob was lost") };
        assert_eq!(kept.payload(), BLOB);

        let (result, skipped) = with_build_options(false, false, || {
            pipeline_in_with_headroom(Some(&store), NAME, "graphics", |cached| {
                if cached.is_some() { Err(E_INVALIDARG.into()) } else { Ok(()) }
            }, |_| Ok(Arc::from(&b"recompiled"[..])), || panic!("first use needs no sample"))
        });
        result.unwrap();
        assert_eq!(skipped, None);
        let Found::Blob(replacement) = read(&store, NAME) else { panic!("new blob was not saved") };
        assert_eq!(replacement.payload(), b"recompiled");
    }

    #[test]
    fn a_lost_device_is_not_asked_again_and_keeps_the_blob() {
        use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_RESET;
        let store = store_with_blob();
        let calls = std::cell::Cell::new(0);
        let (result, skipped) = with_build_options(false, false, || {
            pipeline_in_with_headroom(Some(&store), NAME, "graphics", |cached| {
                calls.set(calls.get() + 1);
                assert_eq!(cached, Some(BLOB));
                Err::<(), _>(DXGI_ERROR_DEVICE_RESET.into())
            }, |_| panic!("a lost device has no new blob"), || panic!("first use needs no sample"))
        });
        assert_eq!(result.unwrap_err().code(), DXGI_ERROR_DEVICE_RESET);
        assert_eq!(skipped, None);
        assert_eq!(calls.get(), 1);
        let Found::Blob(kept) = read(&store, NAME) else { panic!("existing blob was lost") };
        assert_eq!(kept.payload(), BLOB);
    }

    #[test]
    fn a_removed_device_stands_for_a_generic_creation_error() {
        use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;
        let removed = || -> windows::core::Result<()> { Err(DXGI_ERROR_DEVICE_REMOVED.into()) };
        assert_eq!(creation_failure(E_INVALIDARG.into(), removed).code(), DXGI_ERROR_DEVICE_REMOVED);
        assert_eq!(creation_failure(E_OUTOFMEMORY.into(), || Ok(())).code(), E_OUTOFMEMORY);
        let fault = super::super::compiler_guard::DRIVER_FAULT;
        assert_eq!(creation_failure(fault.into(), removed).code(), fault);
    }

    #[test]
    fn required_cold_calls_preserve_driver_out_of_memory() {
        let (result, skipped) = with_build_options(false, false, || {
            pipeline_in_with_headroom(None, NAME, "compute", |cached| {
                assert!(cached.is_none());
                Err::<(), _>(E_OUTOFMEMORY.into())
            }, |_| panic!("a failed driver call has no blob"), || panic!("first use needs no sample"))
        });
        assert_eq!(result.unwrap_err().code(), E_OUTOFMEMORY);
        assert_eq!(skipped, None);
    }

    #[test]
    fn a_failed_build_cannot_leak_its_policy_to_the_next_call() {
        let result = std::panic::catch_unwind(|| with_build_options(true, true, || {
            let _ = skip_build(BuildSkip::CommitBudget);
            panic!("simulated driver panic");
        }));
        assert!(result.is_err());
        assert!(!passed_over());
        assert!(!BUILD_OPTIONS.get().warming);
        assert!(!BUILD_OPTIONS.get().speculative);
    }
}

#[cfg(test)]
mod startup_cache_tests {
    use super::*;
    use std::io::Cursor;
    use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};

    fn store_with_blob(name: &str, bytes: &[u8]) -> Store {
        let store = Store::new(Path::new(""), Scope::NativeWindows(None));
        store.pending.lock().unwrap().insert(name, Arc::from(bytes), usize::MAX);
        store
    }

    #[test]
    fn capped_read_consumes_at_most_the_limit_and_one_probe_byte() {
        assert_eq!(read_capped(&b"four"[..], 4).unwrap().unwrap(), b"four");
        let mut file = Cursor::new(b"over the limit");
        assert!(read_capped(&mut file, 4).unwrap().is_none());
        assert_eq!(file.position(), 5);
    }

    #[test]
    fn startup_cache_skips_oversized_pending_blobs_and_required_loads_keep_them() {
        let name = "large";
        let store = store_with_blob(name, &vec![0; STARTUP_BLOB_BYTES + 1]);
        let found = with_cached_blob(|| read(&store, name));
        assert!(matches!(found, Found::Absent));
        let Found::Blob(blob) = read(&store, name) else { panic!("required read lost the blob") };
        assert_eq!(blob.payload().len(), STARTUP_BLOB_BYTES + 1);
    }

    #[test]
    fn startup_cache_loads_a_hit_and_never_cold_compiles() {
        let store = store_with_blob("hit", b"valid blob");
        let result = with_cached_blob(|| {
            pipeline_in_with_headroom(
                Some(&store), "hit", "graphics",
                |cache| {
                    assert_eq!(cache, Some(&b"valid blob"[..]));
                    Ok(9)
                },
                |_| panic!("no new cache entry"),
                || panic!("no cold admission"),
            )
        });
        assert_eq!(result.unwrap(), 9);

        let result = with_cached_blob(|| {
            let result: windows::core::Result<()> = pipeline_in_with_headroom(
                Some(&store), "absent", "graphics",
                |_| panic!("a miss must not call the driver"),
                |_| panic!("no new cache entry"),
                || panic!("no cold admission"),
            );
            assert!(passed_over());
            result
        });
        assert_eq!(result.unwrap_err().code(), E_ABORT);
        assert!(!passed_over());
    }

    #[test]
    fn startup_cache_preserves_a_refused_blob_for_the_required_path() {
        let store = store_with_blob("refused", b"old");
        let result = with_cached_blob(|| {
            pipeline_in_with_headroom(
                Some(&store), "refused", "graphics",
                |cache| {
                    assert_eq!(cache, Some(&b"old"[..]));
                    Err::<(), _>(E_INVALIDARG.into())
                },
                |_| panic!("no new cache entry"),
                || panic!("no cold admission"),
            )
        });
        assert_eq!(result.unwrap_err().code(), E_ABORT);
        let Found::Blob(blob) = read(&store, "refused") else { panic!("old blob was discarded") };
        assert_eq!(blob.payload(), b"old");

        let done = pipeline_in(
            Some(&store), "refused", "graphics",
            |cache| {
                if cache.is_some() {
                    Err(E_INVALIDARG.into())
                } else {
                    Ok(9)
                }
            },
            |_| Ok(Arc::from(&b"new"[..])),
        );
        assert_eq!(done.unwrap(), 9);
        let Found::Blob(blob) = read(&store, "refused") else { panic!("required fallback lost its blob") };
        assert_eq!(blob.payload(), b"new");
    }
}

fn cached_blob(pso: &ID3D12PipelineState) -> windows::core::Result<Arc<[u8]>> {
    // SAFETY: a live pipeline; the blob is copied out before it is released.
    let blob = unsafe { pso.GetCachedBlob()? };
    // SAFETY: the blob's own bytes, alive until it is released.
    Ok(Arc::from(unsafe { blob_bytes(&blob) }))
}

/// What the writer is given.
enum Job {
    /// An entry: written unless one is there already, or over it
    /// (`replace`: the one there was refused or damaged).
    Entry {
        dir: PathBuf,
        pending: Arc<Pending>,
        name: String,
        blob: Arc<[u8]>,
        replace: bool,
        manifest_key: Option<[u8; 16]>,
    },
    /// The list of the title's creations, and the counts' line after it.
    Created,
    /// Temporary entries left by an earlier run of the native Windows process.
    Prune(PathBuf),
    /// An adapter-scoped record of a driver exception, for troubleshooting.
    DriverFault { dir: PathBuf, name: String, mode: &'static str },
}

fn record_driver_fault(store: Option<&Store>, name: &str, mode: &'static str) {
    tracing::error!(key = name, mode, shaders = label_now(), "pipeline blobs: guarded driver fault");
    if let Some(dir) = store.and_then(|store| store.entries.as_ref()) {
        let _ = send(Job::DriverFault { dir: dir.clone(), name: name.to_owned(), mode });
    }
}

/// Publishes the blob for this process and, when scoped, for later runs.
fn keep(store: &Store, name: &str, blob: Arc<[u8]>, replace: bool, manifest_key: Option<[u8; 16]>) {
    // The bytes queued for the writer are bounded: waited for here, before the
    // map's lock is taken, so the lookups of other creating threads go on
    // meanwhile. A blob that finds no room in this thread's patience
    // ([`room_patience`]: a pipeline worker's, none for a title thread) is not kept.
    let counted = store.entries.is_some().then(|| blob.len() as u64);
    if let Some(len) = counted {
        let cap = queue_cap(crate::host::available_commit_headroom());
        if !QUEUED_BYTES.acquire(len, cap, room_patience()) {
            if NO_ROOM.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(
                    queued_mb = QUEUED_BYTES.queued() / 1_000_000,
                    cap_mb = cap / 1_000_000,
                    "pipeline blobs: the writer's queue had no room for a blob, it is not kept and is compiled again (the first)"
                );
            }
            return;
        }
    }
    let mut pending = store.pending.lock().unwrap_or_else(|e| e.into_inner());
    let limit = if store.entries.is_some() { usize::MAX } else { MEMORY_ONLY_BLOB_BYTES };
    if !pending.insert(name, blob.clone(), limit) {
        if let Some(len) = counted {
            QUEUED_BYTES.release(len);
        }
        return;
    }
    let Some(dir) = &store.entries else { return };
    COUNTS.queue_peak.fetch_max(COUNTS.queue.fetch_add(1, Relaxed) + 1, Relaxed);
    if !send(Job::Entry {
        dir: dir.clone(),
        pending: store.pending.clone(),
        name: name.to_owned(),
        blob,
        replace,
        manifest_key,
    }) {
        pending.remove(name);
        COUNTS.queue.fetch_sub(1, Relaxed);
        if let Some(len) = counted {
            QUEUED_BYTES.release(len);
        }
    }
}

/// The entries given to the writer and not written yet.
pub(crate) fn queued_writes() -> u64 {
    COUNTS.queue.load(Relaxed)
}

/// Removes a completed job's blob if a later job has not replaced it.
fn forget(pending: &Pending, name: &str, blob: &Arc<[u8]>) {
    // Its bytes go back to the queue's room ([`QUEUED_BYTES`]), by its own blob,
    // which a replacement under the same name does not change.
    QUEUED_BYTES.release(blob.len() as u64);
    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
    if pending.entries.get(name).is_some_and(|entry| Arc::ptr_eq(entry, blob)) {
        pending.remove(name);
    }
    COUNTS.queue.fetch_sub(1, Relaxed);
}

const WRITER_RAISE_AT: u64 = 1024;
const WRITER_LOWER_AT: u64 = 64;
const DEFAULT_FLUSH_SECONDS: u64 = 90;
static WRITER_DRAINING: AtomicBool = AtomicBool::new(false);

fn writer_wants_normal(queued: u64, normal: bool, draining: bool) -> bool {
    draining || queued >= WRITER_RAISE_AT || (normal && queued > WRITER_LOWER_AT)
}

fn flush_seconds(value: Option<&str>) -> u64 {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(DEFAULT_FLUSH_SECONDS, |seconds| seconds.clamp(2, 600))
}

/// Sends `job` to the writer, started on first use; whether it went.
fn send(job: Job) -> bool {
    static WRITER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (sender, jobs) = channel::<Job>();
        let spawned = std::thread::Builder::new().name("larp-pipeline-blobs".into()).spawn(move || {
            use windows::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                THREAD_PRIORITY_NORMAL,
            };

            // SAFETY: these priorities are set on the writer's own pseudo-handle.
            let thread = unsafe { GetCurrentThread() };
            let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL) };
            let mut normal = false;
            for job in jobs {
                let wanted = writer_wants_normal(queued_writes(), normal, WRITER_DRAINING.load(Relaxed));
                if normal != wanted {
                    let priority = if wanted { THREAD_PRIORITY_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL };
                    let _ = unsafe { SetThreadPriority(thread, priority) };
                    normal = wanted;
                }
                match job {
                    Job::Entry { dir, pending, name, blob, replace, manifest_key } => {
                        if write(&dir, &name, &blob, replace) && let Some(key) = manifest_key {
                            super::manifest::note(key, &name);
                        }
                        forget(&pending, &name, &blob);
                    }
                    Job::Created => {
                        save_created();
                        say("a save of the list");
                    }
                    Job::DriverFault { dir, name, mode } => {
                        use std::io::Write;
                        let written = std::fs::create_dir_all(&dir).and_then(|()| {
                            let mut file = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(dir.join("warm-bad.txt"))?;
                            writeln!(file, "{name} {mode}")
                        });
                        if let Err(error) = written {
                            tracing::warn!(%error, "pipeline blobs: could not save a driver fault record");
                        }
                    }
                    Job::Prune(dir) => {
                        let removed = prune_staging(&dir, process_has_exited);
                        if removed != 0 {
                            tracing::info!(removed, "pipeline blobs: removed abandoned temporary files");
                        }
                    }
                }
            }
        });
        match spawned {
            Ok(_) => Some(Mutex::new(sender)),
            Err(e) => {
                tracing::warn!(error = %e, "pipeline blobs: no thread to write them, pipelines are not kept");
                None
            }
        }
    });
    writer
        .as_ref()
        .is_some_and(|sender| sender.lock().unwrap_or_else(|e| e.into_inner()).send(job).is_ok())
}

fn staging_owner(name: &str) -> Option<u32> {
    let (key, pid) = name.strip_suffix(".tmp")?.rsplit_once('.')?;
    if key.len() != 30 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    if pid.is_empty() || !pid.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    pid.parse().ok().filter(|&pid| pid != 0)
}

fn process_has_exited(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    // SAFETY: request only the right to check whether this process has exited.
    match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(handle) => {
            // SAFETY: the handle is valid until closed, and the wait never blocks.
            let exited = unsafe { WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 };
            let _ = unsafe { CloseHandle(handle) };
            exited
        }
        // Access denied and other unknown states leave another process's file alone.
        Err(error) => error.code() == ERROR_INVALID_PARAMETER.to_hresult(),
    }
}

fn prune_staging(dir: &Path, inactive: impl Fn(u32) -> bool) -> usize {
    use std::os::windows::fs::MetadataExt;

    const REPARSE_POINT: u32 = 0x400;
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & REPARSE_POINT == 0) {
        return 0;
    }
    let Ok(shards) = std::fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    for shard in shards.flatten() {
        let name = shard.file_name();
        if !name.to_str().is_some_and(|name| name.len() == 2 && name.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            continue;
        }
        if !std::fs::symlink_metadata(shard.path()).is_ok_and(|m| m.is_dir() && m.file_attributes() & REPARSE_POINT == 0) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(shard.path()) else { continue };
        for file in files.flatten() {
            let name = file.file_name();
            let Some(pid) = name.to_str().and_then(staging_owner) else { continue };
            if pid != std::process::id() && file.file_type().is_ok_and(|ty| ty.is_file()) && inactive(pid) {
                removed += usize::from(std::fs::remove_file(file.path()).is_ok());
            }
        }
    }
    removed
}

/// Free space on the cache's volume below which no entry is written, and from which
/// writing goes on again.
const DISK_RESERVE: u64 = 4 << 30;
const DISK_RESUME: u64 = DISK_RESERVE + (512 << 20);

/// Whether writing stays paused, given that it was `paused` and `free` bytes are left
/// (`None`: the system did not say).
fn disk_low(paused: bool, free: Option<u64>) -> bool {
    free.is_some_and(|free| free < if paused { DISK_RESUME } else { DISK_RESERVE })
}

/// Whether the volume of `dir` is too full for another entry: the cache is left as it is
/// while less than 4 GiB is free, so that it cannot starve the saves, the logs or the
/// system (xiaohu 3.3.1). `LARP_CACHE_DISK_RESERVE=0` turns this off.
fn disk_reserved(dir: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    static ON: OnceLock<bool> = OnceLock::new();
    static PAUSED: AtomicBool = AtomicBool::new(false);
    if !*ON.get_or_init(|| !std::env::var("LARP_CACHE_DISK_RESERVE").is_ok_and(|v| v.trim() == "0")) {
        return false;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: a terminated path and a local the call writes.
    let asked = unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(windows::core::PCWSTR(wide.as_ptr()), Some(&mut free), None, None)
    };
    let was = PAUSED.load(Relaxed);
    let low = disk_low(was, asked.ok().map(|()| free));
    if low != was {
        PAUSED.store(low, Relaxed);
        tracing::warn!(free_mib = free >> 20, paused = low, "pipeline blobs: writing entries paused while the disk is nearly full");
    }
    low
}

/// Writes the entry named `name` (the writer's thread): to a temporary
/// name beside it, renamed over it when whole.
fn write(dir: &Path, name: &str, blob: &[u8], replace: bool) -> bool {
    let _zone = larp_tracy::zone!("pipeline blob: write");
    let path = path_of(dir, name);
    if !replace && path.is_file() {
        return false;
    }
    if disk_reserved(dir) {
        return false;
    }
    let began = Instant::now();
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            use std::io::Write;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&header(blob))?;
            file.write_all(blob)
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    COUNTS.write.add(began.elapsed());
    match written {
        Ok(()) => {
            COUNTS.written.fetch_add(1, Relaxed);
            COUNTS.written_bytes.fetch_add((HEADER + blob.len()) as u64, Relaxed);
            true
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if COUNTS.write_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, path = %path.display(), "pipeline blobs: an entry was not written");
            }
            false
        }
    }
}

/// Called once a second by the host's sweep: at most
/// every 20 s, when the title created pipelines the list lacks or
/// entries were written since the last time, the writer appends to the
/// list and says the counts.
pub(crate) fn save_soon() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    if now < LAST.load(Relaxed) + 20_000 {
        return;
    }
    let written = COUNTS.written.load(Relaxed);
    if !super::created::waiting()
        && !super::used::replay_waiting()
        && !super::manifest::dirty()
        && WRITTEN.load(Relaxed) == written
    {
        return;
    }
    LAST.store(now, Relaxed);
    WRITTEN.store(written, Relaxed);
    send(Job::Created);
}

/// At normal shutdown, give queued blobs time to reach disk so the next
/// run can reuse them. The timeout bounds shutdown on a slow or stalled disk.
pub(crate) fn end() {
    let began = Instant::now();
    let seconds = flush_seconds(std::env::var("LX_DXR_BLOB_FLUSH_S").ok().as_deref());
    let limit = Duration::from_secs(seconds);
    let before = queued_writes();
    WRITER_DRAINING.store(true, Relaxed);
    if before > 0 {
        tracing::info!(queued = before, limit_s = seconds, "pipeline blobs: draining cache writes before exit");
    }
    while queued_writes() != 0 && began.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = queued_writes();
    WRITER_DRAINING.store(false, Relaxed);
    if left != 0 {
        tracing::warn!(queued = before, left, limit_s = seconds, "pipeline blobs: shutdown timed out writing cache");
    }
    tracing::info!(
        queue_now = left,
        queue_peak = COUNTS.queue_peak.load(Relaxed),
        written = COUNTS.written.load(Relaxed),
        write_failed = COUNTS.write_failed.load(Relaxed),
        no_entry = COUNTS.absent.load(Relaxed),
        made_without = COUNTS.without.iter().map(Timed::n).sum::<u64>(),
        waited_ms = began.elapsed().as_millis() as u64,
        "pipeline blobs: final cache counts"
    );
    say("the end");
}

/// The counts' line, said `at` a save of the list, the end, or the
/// diagnostics report.
fn say(at: &str) {
    let refused = {
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
        let n: u64 = refused.values().sum();
        let codes: Vec<String> = refused.iter().map(|(code, n)| format!("{n} with {:#x}", *code as u32)).collect();
        if codes.is_empty() { "0".to_owned() } else { format!("{n} ({})", codes.join(", ")) }
    };
    let by_kind = |timed: &[Timed; 3]| {
        KINDS.iter().zip(timed).map(|(kind, t)| format!("{kind} {}", t.text())).collect::<Vec<_>>().join("; ")
    };
    let blob_mb = KINDS
        .iter()
        .zip(&COUNTS.blob_bytes)
        .map(|(kind, b)| format!("{kind} {:.0}", b.load(Relaxed) as f64 / 1e6))
        .collect::<Vec<_>>()
        .join("; ");
    let loaded: u64 = COUNTS.with_blob.iter().map(Timed::n).sum();
    let made: u64 = COUNTS.without.iter().map(Timed::n).sum();
    tracing::debug!(
        at,
        loaded_with_blob = loaded,
        made_without = made,
        no_entry = COUNTS.absent.load(Relaxed),
        damaged = COUNTS.damaged.load(Relaxed),
        refused = %refused,
        written = COUNTS.written.load(Relaxed),
        written_mb = format_args!("{:.1}", COUNTS.written_bytes.load(Relaxed) as f64 / 1e6),
        write_failed = COUNTS.write_failed.load(Relaxed),
        no_blob_from_host = COUNTS.blob_failed.load(Relaxed),
        queue_now = COUNTS.queue.load(Relaxed),
        queue_peak = COUNTS.queue_peak.load(Relaxed),
        writes = %COUNTS.write.text(),
        get_cached_blob = %COUNTS.get_blob.text(),
        reads = %COUNTS.read.text(),
        create_with_blob = %by_kind(&COUNTS.with_blob),
        create_without = %by_kind(&COUNTS.without),
        blob_mb = %blob_mb,
        "pipeline blobs since the start: pipelines created with their blob and made without one (no entry \
         on disk, a damaged entry, or a blob the host refused, by result code), entries written by the writer \
         thread and their MB, its queue now and at most, and the times: writes, GetCachedBlob, reads, creation \
         with a blob and without by kind, and the MB of the blobs created with by kind"
    );
}

/// The diagnostics report's line (`copystat`).
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    say("the diagnostics report");
}
