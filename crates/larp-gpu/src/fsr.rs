//! AMD FSR in place of the title's FidelityFX upscaler: the second answer
//! of [`crate::dlss`], whose four entry points pass a context made for FSR
//! here. The title's descriptions are FidelityFX's public API, the same
//! structures AMD's PC runtime takes ([`crate::ffx`]), so FSR is the title's
//! own calls passed on with what names the console replaced by the host's:
//! the backend description, the command list and the resources.
//!
//! The runtime picks the newest upscaler the card has (FSR 4 on the AMD
//! cards that have it, else FSR 3.1); [`version`] says which.
//!
//! The third answer of [`crate::dlss`], DittoSR, is the same path on its
//! own runtime ([`ffx::Library::Ditto`]): a context remembers the runtime
//! that made it, and its queries and dispatches go to that one.
//!
//! AMD's documents ask that every input be readable by a compute shader
//! when the dispatch is recorded, and the output writable
//! (`super-resolution-upscaler.md`, "Input resources"). A title texture's
//! host texture is driven by enhanced barriers alone (`crate::barriers`),
//! and is in the layout the title's barriers leave it in: the state the
//! title states in the description. So each resource is stated as the
//! title states it where that holds the read or unordered access the
//! runtime needs; one stated without (the title's reactive and
//! transparency masks, left as its mask pass wrote them,
//! `gctx_ffx_dispatch_pass_q`) is moved for the
//! dispatch and back by a transition of the title's kind
//! ([`crate::barriers::title_transition`]). Not known, the SDK having no
//! backend source: whether the runtime records barriers of its own on what
//! it is handed.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::Interface;

use crate::ffx::{self, Header};
use crate::object::This;

/// `ffxCreateContextDescUpscale`.
#[repr(C)]
#[derive(Clone, Copy)]
struct CreateUpscale {
    header: Header,
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    message: Option<Message>,
}

/// `ffxCreateContextDescUpscaleVersion`: the version of the headers the
/// descriptions' layout is from.
#[repr(C)]
struct UpscaleVersion {
    header: Header,
    version: u32,
}

/// `ffxApiMessage`.
type Message = unsafe extern "C" fn(kind: u32, text: *const u16);

/// `ffxDispatchDescUpscale` (its booleans as bytes, as the title writes
/// them).
#[repr(C)]
#[derive(Clone, Copy)]
struct DispatchUpscale {
    header: Header,
    command_list: *mut c_void,
    /// Colour, depth, motion vectors, exposure, reactive, transparency and
    /// composition, output.
    resources: [ffx::Resource; RESOURCE_COUNT],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    render: [u32; 2],
    upscale: [u32; 2],
    sharpen: u8,
    sharpness: f32,
    frame_ms: f32,
    pre_exposure: f32,
    reset: u8,
    planes: [f32; 2],
    fov: f32,
    meters: f32,
    flags: u32,
}

const _: () = {
    assert!(std::mem::size_of::<ffx::Resource>() == 0x30);
    assert!(std::mem::size_of::<CreateUpscale>() == 0x30);
    assert!(std::mem::offset_of!(DispatchUpscale, jitter) == 0x168);
    assert!(std::mem::offset_of!(DispatchUpscale, sharpness) == 0x18C);
    assert!(std::mem::offset_of!(DispatchUpscale, reset) == 0x198);
    assert!(std::mem::size_of::<DispatchUpscale>() == 0x1B0);
};

const RESOURCE_COUNT: usize = 7;
const OUTPUT: usize = 6;
/// Colour, depth, motion vectors and output must all have host resources.
const REQUIRED: [usize; 4] = [0, 1, 2, OUTPUT];

fn missing_slots<'a, T>(
    host: &[Option<T>; RESOURCE_COUNT],
    slots: &'a mut [usize; REQUIRED.len()],
) -> &'a [usize] {
    let mut count = 0;
    for i in REQUIRED {
        if host[i].is_none() {
            slots[count] = i;
            count += 1;
        }
    }
    &slots[..count]
}

/// `FFX_UPSCALE_ENABLE_*` create flags the frame generation is told.
const DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const MV_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
/// `FFX_UPSCALE_ENABLE_AUTO_EXPOSURE` (0x20).
const AUTO_EXPOSURE: u32 = 1 << 5;

/// `LARP_FSR_AUTO_EXPOSURE=0`: strips `AUTO_EXPOSURE` when creating the FSR
/// upscaler context (port of `lobomfz/VIctory-xmem` PR #442: fixes FSR 4 INT8
/// dark/half-brightness shadows on RDNA 3/4).
fn without_auto_exposure() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        let set = std::env::var("LARP_FSR_AUTO_EXPOSURE").unwrap_or_default();
        match set.trim() {
            "0" => {
                tracing::info!("FSR: upscaler auto-exposure disabled (LARP_FSR_AUTO_EXPOSURE=0)");
                true
            }
            "" | "1" => false,
            other => {
                tracing::warn!(value = other, "LARP_FSR_AUTO_EXPOSURE ignored: only 0 turns auto-exposure off");
                false
            }
        }
    })
}

/// `LARP_FSR_PRE_EXPOSURE=<value>`: overrides `DispatchUpscale::pre_exposure`
/// (e.g. `0.25` with `LARP_FSR_AUTO_EXPOSURE=0` for FSR 4 dark-shadow recovery;
/// port of `lobomfz/VIctory-xmem` PR #442).
fn pre_exposure_override() -> Option<f32> {
    static PRE: OnceLock<Option<f32>> = OnceLock::new();
    *PRE.get_or_init(|| {
        let set = std::env::var("LARP_FSR_PRE_EXPOSURE").unwrap_or_default();
        let set = set.trim();
        if set.is_empty() {
            return None;
        }
        let pre = set.parse::<f32>().ok().filter(|p| p.is_finite() && *p > 0.0);
        match pre {
            Some(p) => tracing::info!(pre = p, "FSR: pre-exposure override set (LARP_FSR_PRE_EXPOSURE)"),
            None => tracing::warn!(value = set, "LARP_FSR_PRE_EXPOSURE ignored: expected finite number > 0"),
        }
        pre
    })
}

/// Each runtime's answer ([`ffx::Library`]), at the first ask.
static PREPARED: [OnceLock<Result<String, String>>; 2] = [const { OnceLock::new() }; 2];

/// Makes a runtime ready ([`crate::ffx::prepare`]) and checks that it
/// offers an upscaler on the host device. Ok: the line to print; Err: why
/// it is not used.
pub fn prepare(library: ffx::Library) -> Result<String, String> {
    PREPARED[library as usize]
        .get_or_init(|| {
            let line = ffx::prepare(library)?;
            if ffx::versions(library, ffx::CREATE_UPSCALE).is_empty() {
                return Err(format!("the FidelityFX runtime offers no upscaler on this device ({line})"));
            }
            if library == ffx::Library::Amd {
                // The versions listed, the upscaler library is loaded.
                crate::fsr4model::install();
            }
            Ok(line)
        })
        .clone()
}

/// The runtime can answer: [`prepare`] found it and an upscaler.
pub fn ready(library: ffx::Library) -> bool {
    PREPARED[library as usize].get().is_some_and(Result::is_ok)
}

/// The version the last context made runs, as the runtime names it.
static RUNNING: [Mutex<Option<String>>; 2] = [const { Mutex::new(None) }; 2];

/// The version that answers: the one the last context made runs, else the
/// newest the runtime offers (the one it picks).
pub fn version(library: ffx::Library) -> Option<String> {
    let running = RUNNING[library as usize].lock().unwrap_or_else(|e| e.into_inner()).clone();
    running.or_else(|| {
        if ready(library) { ffx::versions(library, ffx::CREATE_UPSCALE).into_iter().next().map(|v| v.1) } else { None }
    })
}

/// The runtime's context. Destroyed when the last share goes: the title's
/// context's, and each host list's that recorded a dispatch of it
/// ([`crate::host::HostList::hold`]), let go once it has run: the runtime
/// releases its resources at once.
struct Runtime {
    /// The runtime that made it.
    library: ffx::Library,
    /// One caller at a time (`crate::ffx::Api`).
    context: Mutex<Upscaler>,
    /// What the context was made for: a kept one is taken back only for the same.
    identity: Identity,
}

/// The runtime's handle and whether a dispatch of it was missed since the
/// last one that succeeded: its history then spans more than the one frame
/// the title's motion vectors do, so the next dispatch resets it.
struct Upscaler {
    handle: ffx::Context,
    gap: bool,
    last_success_us: u64,
}

impl Upscaler {
    /// Only a successful dispatch consumes a pending reset. The result and
    /// whether the history was reset.
    fn record(&mut self, requested: bool, dispatch: impl FnOnce(&mut ffx::Context, bool) -> u32) -> (u32, bool) {
        let now_us = crate::host::now_us();
        let reset = requested || self.gap || crate::dlss::history_paused(self.last_success_us, now_us);
        let result = dispatch(&mut self.handle, reset);
        self.gap = result != ffx::OK;
        if !self.gap {
            self.last_success_us = now_us.max(1);
        }
        (result, reset)
    }
}

impl Runtime {
    fn missed(&self) {
        self.context.lock().unwrap_or_else(|e| e.into_inner()).gap = true;
    }
}

/// What an upscaler context was made for, to tell one from another.
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    library: usize,
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    version: Option<u32>,
    asked: Option<String>,
}

/// `LARP_FSR_KEEP_CONTEXT=1` (off unless set, from jaxe v2026.12.13.1): the title destroys
/// and re-creates its context at every frame reset, and one runtime is kept across that
/// instead of making a full set of card resources anew. While another upscaler is in use the
/// kept one holds its card memory, hence opt-in.
fn keep_context() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_FSR_KEEP_CONTEXT").is_ok_and(|v| v.trim() == "1"))
}

static CACHED: Mutex<Option<Arc<Runtime>>> = Mutex::new(None);

// SAFETY: the runtime's handle, used under its lock.
unsafe impl Send for Runtime {}
// SAFETY: as above.
unsafe impl Sync for Runtime {}

impl Drop for Runtime {
    fn drop(&mut self) {
        let Some(api) = ffx::api(self.library) else { return };
        let context = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a context the runtime made, used by nothing still to run.
        let result = unsafe { (api.destroy)(&mut context.handle, std::ptr::null()) };
        if result != ffx::OK {
            tracing::warn!(result, upscaler = self.library.name(), "upscaler: a FidelityFX context could not be destroyed");
        }
        DESTROYED.fetch_add(1, Relaxed);
    }
}

/// The FSR side of a context the title made: the runtime's, if it made one.
pub(crate) struct Context {
    runtime: Option<Arc<Runtime>>,
}

impl Drop for Context {
    fn drop(&mut self) {
        if keep_context()
            && let Some(runtime) = self.runtime.take()
        {
            runtime.missed();
            let old = CACHED.lock().unwrap_or_else(|e| e.into_inner()).replace(runtime);
            drop(old);
        }
    }
}

/// Since the start: contexts made and destroyed, and refused.
static CREATED: AtomicU64 = AtomicU64::new(0);
static DESTROYED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Since the last report: dispatches recorded, failed, and with nothing
/// recorded (no host list, resource or context).
static EVALUATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// The runtime's messages, the first 50.
unsafe extern "C" fn message(kind: u32, text: *const u16) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if text.is_null() || SAID.fetch_add(1, Relaxed) >= 50 {
        return;
    }
    let mut len = 0;
    // SAFETY: the runtime passes a terminated string, valid for the call.
    while unsafe { text.add(len).read() } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters, read above.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    let kind = if kind == 0 { "error" } else { "warning" };
    tracing::warn!(kind, "upscaler: the FidelityFX runtime says: {}", text.trim_end());
}

/// The version description in the chain of the title's creation, if it has
/// one.
fn title_version(desc: *const u8) -> Option<u32> {
    // SAFETY: the title's description, its header first.
    let mut next = unsafe { desc.cast::<Header>().read_unaligned() }.next;
    // (The title chains two: its console backend's and the version.)
    for _ in 0..8 {
        if next.is_null() {
            return None;
        }
        // SAFETY: a description of the title's chain.
        let header = unsafe { next.read_unaligned() };
        if header.kind == ffx::CREATE_UPSCALE_VERSION {
            // SAFETY: `ffxCreateContextDescUpscaleVersion`.
            return Some(unsafe { next.cast::<UpscaleVersion>().read_unaligned() }.version);
        }
        next = header.next;
    }
    None
}

/// The title's `ffxCreateContextDescUpscale` made on the PC runtime: its
/// flags and sizes, its version description, the host device's backend in
/// place of its console's, and a message callback of ours (the title gives
/// none). Returns the context and the runtime's result; a refused context
/// has no runtime, and its dispatches record nothing.
pub(crate) fn create(library: ffx::Library, desc: *const u8) -> (Context, u32) {
    let _zone = larp_tracy::zone!("upscaler: FidelityFX context");
    let name = library.name();
    // SAFETY: the title's description of this type.
    let title = unsafe { desc.cast::<CreateUpscale>().read_unaligned() };
    let refused = |why: &str, result: u32| {
        REFUSED.fetch_add(1, Relaxed);
        tracing::error!(
            result,
            "{name}: the title's upscaler context was not made: {why}; its dispatches record nothing and the output \
             keeps what it had"
        );
        (Context { runtime: None }, if result == ffx::OK { ffx::ERROR } else { result })
    };
    let Some(api) = ffx::api(library) else { return refused("no FidelityFX runtime", ffx::ERROR) };
    let Some(mut backend) = ffx::backend() else { return refused("no host device", ffx::ERROR) };
    let version = title_version(desc);
    let identity = Identity {
        library: library as usize,
        flags: title.flags,
        max_render: title.max_render,
        max_upscale: title.max_upscale,
        version,
        asked: std::env::var("LARP_FSR_VERSION").ok(),
    };
    if keep_context() {
        let kept = CACHED.lock().unwrap_or_else(|e| e.into_inner()).take();
        // One of another kind is let go here, before the new one is made.
        if let Some(runtime) = kept
            && runtime.identity == identity
        {
            runtime.missed();
            tracing::info!("{name}: the title's upscaler context made again: the earlier runtime is taken back");
            return (Context { runtime: Some(runtime) }, ffx::OK);
        }
    }
    let mut version_desc = UpscaleVersion { header: Header::new(ffx::CREATE_UPSCALE_VERSION), version: version.unwrap_or(0) };
    let mut override_desc = std::env::var("LARP_FSR_VERSION")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .and_then(|want| {
            let offered = ffx::versions(library, ffx::CREATE_UPSCALE);
            let selected = offered.iter().find(|(_, name)| {
                name == &want || name.strip_prefix(want.as_str()).is_some_and(|tail| tail.starts_with('.'))
            });
            if selected.is_none() {
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| {
                    let names: Vec<_> = offered.iter().map(|(_, name)| name.as_str()).collect();
                    tracing::warn!(requested = %want, ?names, "FSR version not offered, using the runtime default");
                });
            }
            selected.cloned().map(|(id, name)| {
                    tracing::info!(requested = %want, selected = %name, id = format_args!("{id:#x}"), "FSR: overriding upscaler version (LARP_FSR_VERSION)");
                    ffx::OverrideVersion {
                        header: Header::new(ffx::OVERRIDE_VERSION),
                        version_id: id,
                    }
                })
        });
    let mut flags = title.flags;
    if without_auto_exposure() {
        flags &= !AUTO_EXPOSURE;
    }
    if version.is_some() {
        if let Some(ref mut ov) = override_desc {
            version_desc.header.next = &mut ov.header;
        }
        backend.header.next = &mut version_desc.header;
    } else if let Some(ref mut ov) = override_desc {
        backend.header.next = &mut ov.header;
    }
    let mut create = CreateUpscale {
        header: Header { kind: ffx::CREATE_UPSCALE, next: &mut backend.header },
        flags,
        max_render: title.max_render,
        max_upscale: title.max_upscale,
        message: Some(message as Message),
    };
    let mut context: ffx::Context = std::ptr::null_mut();
    // (What the context takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the upscaler's FidelityFX context is made");
    // SAFETY: the runtime's call with a chain of our descriptions, alive
    // for the call.
    let mut result = unsafe { (api.create)(&mut context, &mut create.header, std::ptr::null()) };
    if (result != ffx::OK || context.is_null()) && crate::fsr4model::armed() {
        // Lite made no context: the runtime's own pick for the rest of the run.
        tracing::warn!(result, "FSR 4 Lite: the context was refused, made again with AMD's own model");
        crate::fsr4model::disarm();
        context = std::ptr::null_mut();
        // SAFETY: the same chain, still alive.
        result = unsafe { (api.create)(&mut context, &mut create.header, std::ptr::null()) };
    }
    memory("right after the upscaler's FidelityFX context is made");
    if result != ffx::OK || context.is_null() {
        return refused("the runtime refused it", result);
    }
    CREATED.fetch_add(1, Relaxed);
    let running = ffx::provider(library, &mut context);
    tracing::info!(
        flags = format_args!("{:#x}", title.flags),
        max_render = format_args!("{}x{}", title.max_render[0], title.max_render[1]),
        max_upscale = format_args!("{}x{}", title.max_upscale[0], title.max_upscale[1]),
        headers = version.map_or("none".to_owned(), |v| format!("{}.{}.{}", v >> 22, (v >> 12) & 0x3FF, v & 0xFFF)),
        runs = running.as_deref().unwrap_or("?"),
        "{name}: the title's upscaler context made"
    );
    *RUNNING[library as usize].lock().unwrap_or_else(|e| e.into_inner()) = running;
    let upscaler = Upscaler { handle: context, gap: false, last_success_us: 0 };
    let runtime = Runtime { library, context: Mutex::new(upscaler), identity };
    (Context { runtime: Some(Arc::new(runtime)) }, ffx::OK)
}

/// `ffxQuery` on an FSR context: the jitter phase count, jitter offset and
/// memory queries passed to the runtime on its context, with no chain (each
/// is a header, plain values and out pointers into the title's memory).
/// None: not passed (no runtime context, or another query), for
/// [`crate::dlss::query`] to answer.
pub(crate) fn query(ctx: &Context, desc: *mut u8) -> Option<u32> {
    let runtime = ctx.runtime.as_ref()?;
    let api = ffx::api(runtime.library)?;
    // SAFETY: the title's description, its header first.
    let kind = unsafe { desc.cast::<Header>().read_unaligned() }.kind;
    let size = match kind {
        ffx::QUERY_UPSCALE_JITTER_PHASE_COUNT => 0x20,
        ffx::QUERY_UPSCALE_JITTER_OFFSET => 0x28,
        ffx::QUERY_UPSCALE_GPU_MEMORY => 0x18,
        _ => return None,
    };
    let mut copy = [0u64; 5];
    // SAFETY: the title's description of `size` bytes, into ours of 40.
    unsafe { std::ptr::copy_nonoverlapping(desc.cast_const(), copy.as_mut_ptr().cast::<u8>(), size) };
    copy[1] = 0;
    let mut context = runtime.context.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the runtime's context and a description of the type it names.
    Some(unsafe { (api.query)(&mut context.handle, copy.as_mut_ptr().cast()) })
}

/// `FfxApiResourceState` bits as the legacy D3D12 states the runtime's
/// barriers give them (`ffxGetDX12StateFromResourceState`).
fn legacy_state(state: u32) -> u32 {
    const MAP: [(u32, u32); 9] = [
        (ffx::STATE_UNORDERED_ACCESS, 0x8),
        (ffx::STATE_COMPUTE_READ, 0x40),
        (1 << 3, 0x80),   // pixel read
        (1 << 4, 0x800),  // copy source
        (1 << 5, 0x400),  // copy destination
        (1 << 6, 0x200),  // indirect argument
        (1 << 8, 0x4),    // render target
        (1 << 9, 0x10),   // depth attachment
        (1 << 0, 0),      // common
    ];
    MAP.iter().filter(|(bit, _)| state & bit != 0).fold(0, |s, (_, legacy)| s | legacy)
}

fn once_failed(what: &str, result: u32) {
    FAILED.fetch_add(1, Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::error!(
            what,
            result,
            "upscaler (FidelityFX): a call failed; the title's upscaled picture is not written (said once; counted)"
        );
    }
}

/// `ffxDispatch` on an FSR context: the title's description recorded by the
/// runtime into the title's host list where the dispatch stands, with the
/// host list and host resources in place of the title's (each described as
/// the host texture is, the runtime's views being made of it), and the
/// layer's sharpening ([`crate::sharpen`]; the title asks none).
pub(crate) fn dispatch(ctx: &Context, ctx_flags: u32, desc: *const u8, title_list: This) -> u32 {
    let _zone = larp_tracy::zone!("upscaler: FSR dispatch");
    // SAFETY: the title's description of this type.
    let title = unsafe { desc.cast::<DispatchUpscale>().read_unaligned() };
    let Some(runtime) = ctx.runtime.clone() else {
        SKIPPED.fetch_add(1, Relaxed);
        crate::dlssfg::missed_upscale(title_list);
        return ffx::ERROR;
    };
    let Some(api) = ffx::api(runtime.library) else {
        runtime.missed();
        crate::dlssfg::missed_upscale(title_list);
        return ffx::ERROR;
    };
    let mut code = ffx::ERROR;
    let mut ran = false;
    crate::list::with_state(title_list, |list, state| {
        ran = true;
        let named = title.resources.map(|r| r.resource as This);
        // The host resources first: resolving an input that aliases another
        // texture records the copy into it, which has to come before the
        // input is moved to a readable state.
        let host: [_; RESOURCE_COUNT] = std::array::from_fn(|i| match i {
            OUTPUT => crate::dlss::output_resource(list, named[i]),
            _ => crate::dlss::input_resource(list, named[i]),
        });
        // Each resource stated as the title states it, where that holds
        // the runtime's use; else moved for the dispatch (module comment).
        let needs = |i: usize| if i == OUTPUT { ffx::STATE_UNORDERED_ACCESS } else { ffx::STATE_COMPUTE_READ };
        let mut transitions = [(0, 0, 0); RESOURCE_COUNT];
        let mut count = 0;
        for (i, &resource) in named.iter().enumerate() {
            if !resource.is_null()
                && host[i].is_some()
                && crate::resource::host_side(resource).is_some()
                && title.resources[i].state & needs(i) == 0
            {
                transitions[count] = (i, legacy_state(title.resources[i].state), legacy_state(needs(i)));
                count += 1;
            }
        }
        let moved = &transitions[..count];
        for &(i, from, to) in moved {
            crate::barriers::title_transition(list, named[i] as usize, u32::MAX, from, to);
        }
        let mut slots = [0; REQUIRED.len()];
        let missing = missing_slots(&host, &mut slots);
        let mut result = None;
        if missing.is_empty() {
            let mut d = title;
            d.header.next = std::ptr::null_mut();
            d.command_list = list.list.as_raw();
            for (i, resource) in d.resources.iter_mut().enumerate() {
                let stated = if moved.iter().any(|m| m.0 == i) { needs(i) } else { title.resources[i].state };
                *resource = match host[i] {
                    Some(h) => ffx::resource(h, stated),
                    None => ffx::Resource::NONE,
                };
            }
            let sharpness = crate::sharpen::strength();
            d.sharpen = u8::from(sharpness > 0.0);
            d.sharpness = sharpness;
            if let Some(pre) = pre_exposure_override() {
                d.pre_exposure = pre;
            }
            let mut context = runtime.context.lock().unwrap_or_else(|e| e.into_inner());
            result = Some(context.record(title.reset != 0, |handle, reset| {
                d.reset = u8::from(reset);
                // SAFETY: the runtime's context, an open host list and live
                // host resources.
                unsafe { (api.dispatch)(handle, &d.header) }
            }));
        } else {
            runtime.missed();
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    missing = ?missing,
                    "upscaler (FidelityFX): a dispatch recorded nothing; a resource the title named (by its place: colour 0, depth 1, \
                     motion vectors 2, output 6) has no host copy, and the output keeps what it had (said once; counted)"
                );
            }
        }
        for &(i, from, to) in moved {
            crate::barriers::title_transition(list, named[i] as usize, u32::MAX, to, from);
        }
        let Some((result, reset)) = result else {
            crate::dlssfg::missed_upscale(title_list);
            return;
        };
        // The runtime left the list in a state of its own.
        state.after_foreign(list);
        // The list's run needs the context: destroyed only after it.
        list.hold(Box::new(runtime.clone()));
        if result != ffx::OK {
            crate::dlssfg::missed_upscale(title_list);
            once_failed("dispatching", result);
            return;
        }
        EVALUATED.fetch_add(1, Relaxed);
        code = ffx::OK;
        // The frame's depth, motion vectors and camera, for the frame
        // generated at its present.
        crate::dlssfg::dispatched(
            list,
            title_list,
            &crate::dlssfg::Dispatched {
                depth: named[1],
                vectors: named[2],
                render: title.render,
                upscale: title.upscale,
                vectors_scale: title.vectors_scale,
                jitter: title.jitter,
                reset,
                planes: title.planes,
                fov: title.fov,
                depth_inverted: ctx_flags & DEPTH_INVERTED != 0,
                vectors_jittered: ctx_flags & MV_JITTERED != 0,
                vectors_at_output: ctx_flags & DISPLAY_RESOLUTION_MV != 0,
            },
        );
    });
    if !ran {
        runtime.missed();
        SKIPPED.fetch_add(1, Relaxed);
    }
    code
}

/// The FSR part of the upscaler's report line (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) -> String {
    let per = |v: &AtomicU64| v.swap(0, Relaxed) as f64 / frames;
    format!(
        "FidelityFX (FSR, DittoSR) {:.2} dispatched, {:.2} failed, {:.2} with nothing recorded (no host list, resource or context); since \
         the start {} contexts made, {} destroyed, {} refused",
        per(&EVALUATED),
        per(&FAILED),
        per(&SKIPPED),
        CREATED.load(Relaxed),
        DESTROYED.load(Relaxed),
        REFUSED.load(Relaxed),
    )
}
