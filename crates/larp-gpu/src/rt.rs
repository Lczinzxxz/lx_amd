//! Host ray-tracing structures, the only ones the title's structures are made as.
//!
//! The title builds its structures through `XboxBvhBuilder.dll` ([`crate::bvh`] hooks the
//! calls). The DLL's prebuild, build, rehydrate and copy are not called: the prebuild is
//! answered with the host device's, and each other call is recorded on the host list of the
//! title's list as host D3D12 work in its place:
//!
//! - **prebuild** ([`prebuild`]): the host's sizes of the same inputs, translated as the build
//!   translates them ([`header`], [`describe`]: levels, counts, formats, flags, which buffers
//!   are present; no buffer is read, as D3D12's prebuild reads none). Every size the title has
//!   for a structure and its scratch comes from this call, so its arena, budget and caps count
//!   the host's bytes. Inputs the layer does not build by their description (procedural, a
//!   format or layout it does not take) are answered 0, the title's own word for no
//!   structure: it allocates and builds nothing for them;
//! - **build**: a bottom level from the call's geometry descriptions (vertex and index
//!   buffers from their host copies, each geometry's 3x4 transform as the title's bytes at the
//!   call ([`Job::transforms`]); the console's packed index format 53, as 16-bit indices, and
//!   its quantised vertex format 16 decoded by passes of ours first), a top level from its
//!   instance descriptions with every prebuilt bottom level's title address replaced by its
//!   host structure's (a pass of ours; an instance naming no host structure gets mask 0 and no
//!   structure, and is counted). An update needs the structure it updates; without one it is
//!   a full build, counted. Its scratch is the range of the title's scratch buffer the call
//!   names ([`title_scratch`]);
//! - **rehydrate**: a full build from the call's geometry descriptions (the build does not
//!   read the dehydrated bytes; diagnostics builds count their leaves' opaque bits), with
//!   scratch of the layer's own (the title gives a rehydrate none);
//! - **copy**: a clone of the source's host structure, or a compaction of it (below).
//!
//! **The title's structure memory is the layer's buffers.** Every block of it the title asks
//! for (`xmem_alloc_wc_256_or_break`: its arena's block, each top level's, the cube's and the
//! quad's) is a host buffer in the structures' state (reserved, below), and the title is
//! given its card address ([`block`]); the title's own allocator hands out ranges of the
//! arena's block as offsets from that address. So a structure the title allocates is named
//! by its card address: a build's or a copy's destination is used as it is, inside the block
//! it lies in, and an update is in place. A build or copy is refused, and counted, when the host's size is
//! larger than the range the title gave it (the arena's size entry for a range it handed out,
//! the block's size for a block) or when the address is in no such range ([`range_at`]). The
//! title's free (`xmem_free_bvh`, [`freed`]) of an arena range ends the layer's record of the
//! structure there and lets the arena have it back; of a block, releases the buffer once the
//! submissions in flight have run, and every record in it ends. The title's order (the fills
//! it waits before a free, its barriers) keeps a range from being written while a list that
//! reads what was there may run, as on the console.
//!
//! **Prebuilt structures** (a rehydrate's: the console builder's output inside a drawable's
//! streamed resource) are the one kind named by a title address, an address of streamed
//! memory. Each lies in a range on 256 bytes of a buffer of the layer's that several share
//! ([`Slab`], [`Lease`]); a rehydrate at a mapped address builds into the same range when it
//! is large enough, else into a new one. One ends when the streamed memory its address lies
//! in is taken back ([`released`]), as on the console, where it is bytes of that memory; its
//! range is free again once no top level built while it was alive can name it ([`Lease`]).
//! No buffer of the layer's that holds structures has a card range that meets streamed
//! memory's address range ([`structure_buffer`]), so a name is one kind or the other.
//!
//! The layer's record of a structure ([`Structure`], [`MAP`], by its name) says what it built
//! there: its level and flags (an update and a compaction need them), where the card writes
//! its compacted size, its copy of positions, and the buffer it lies in (held by the lists that
//! use it). Lifetime: a buffer is released only when the title frees it (a block) or its last
//! range goes (a slab), and no top level built from it and no list that used it (until that
//! list is reset) holds it. A top level holds the buffers its bottom levels lie in ([`Holds`]):
//! the arena's block and the slabs.
//!
//! Translated programs that query a structure view (`larp_shader::emit::sites`) are bound
//! the host top level of the view's address ([`structure`]), or an empty top level of ours
//! when none was built there.
//!
//! The title's compacted-size asks are answered from the host structure's own post-build
//! information (emitted into a layer buffer at the build, copied into the title's destination
//! on the same list, which the layer puts back into title memory after the submission), and a
//! compaction copy compacts the host structure to the size in that layer buffer. On NVIDIA under
//! Wine a structure built with `ALLOW_UPDATE` is kept whole instead ([`kept_whole`]): its
//! compacted size is its full size, written by the CPU, and its compaction copy is a clone.
//! Without host ray tracing ([`ready`]: no hooks, or a device below tier 1.1) the calls make
//! nothing, the prebuild is the console library's own and the title's memory functions run as
//! they were ([`crate::bvh`]).
//!
//! Each host bottom level also has a copy of its triangles' positions in one pool buffer
//! ([`Range`]), written by a pass of ours ([`TRIANGLES`]) from the inputs its build reads, and
//! each host top level an array of one dword an instance: the pool offset of the copy of the
//! bottom level the instance names, or [`NONE`]. A replacement shader that declares them
//! (`shader_replace`, `positions` in its `.views`) reads both through root UAVs
//! ([`SLOT_POOL`], [`SLOT_INSTANCES`]).
//!
//! **Memory where it is used.** The blocks of the title's structure memory and the positions'
//! pool are named by addresses that must not change, and are used in a small part of their
//! size: each is a reserved buffer whose memory is mapped chunk by chunk where it is used
//! (`crate::sparse`), made whole where that cannot be. What names bytes of one holds the span
//! of those bytes for as long as it does, so a chunk is not unmapped under it: a structure's
//! record ([`Structure`]), the top levels built over it ([`Holds`]), every list that builds into
//! it, copies from or into it, or binds a top level (the list's holds, until its reset), and a
//! view-heap slot that shows a top level ([`Shown`]); a range of the pool, which its holders
//! hold ([`Range`]). A list recorded before a fill's builds and run behind them traces
//! structures it holds no span of ([`structure`] binds the record of the build before): such a
//! list is of the frame of that fill, and the title gives a structure's memory back two fills
//! after its last request at the earliest,
//! so by then it has been submitted, and an unmapping goes behind everything
//! submitted. A chunk mapped again holds anything: every taker writes its bytes before anything
//! reads them (a build, a structure copy, the passes that write a copy of positions or an
//! instance array).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, PCSTR, s};

use crate::askwhy::{Ask, Who};
use crate::host::{HostList, host, transition};
use crate::sparse::{Class, Span, Sparse};

/// The pool's size, `LARP_RT_POSITIONS_MB` (MiB, 1 to 4095: a pool offset is a dword),
/// default [`POOL_MB`]. The triangles alive are not known before a run counts them; the report
/// says the pool's most used.
fn pool_bytes() -> u64 {
    let mb = std::env::var("LARP_RT_POSITIONS_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&mb| (1..4096).contains(&mb))
        .unwrap_or(POOL_MB);
    mb << 20
}

/// [`pool_bytes`] by default. Not measured: the triangles alive (a copy is 36 bytes a
/// triangle). Host structures were 144.1 MB in one run and 229.4 MB in another.
const POOL_MB: u64 = 512;

/// The pool's chunk where it is a reserved buffer ([`Sparse`]): its ranges are taken first fit
/// ([`Runs`]), so what is in use lies low, and a chunk of several tiles is mapped in one go.
const POOL_CHUNK: u64 = 1 << 20;

/// A chunk of a block of the title's structure memory where it is a reserved buffer: one tile
/// (where the title's allocators put a structure in a block was not read).
const BLOCK_CHUNK: u64 = 64 << 10;

/// The root UAV `u<SLOT_POOL> space1` of a replacement that declares positions: the pool
/// ([`Range`]), read only.
pub(crate) const SLOT_POOL: u8 = 254;
/// The root UAV `u<SLOT_INSTANCES + k> space1`: the instance array of the top level bound at
/// `t<SLOT_RTAS + k>` (in the pool, read only), beside the structure view `k`.
pub(crate) const SLOT_INSTANCES: u8 = larp_shader::emit::sites::SLOT_RTAS;

/// The structure view whose instance array root UAV `slot` is.
pub(crate) fn instances_view(slot: u8) -> Option<usize> {
    let k = slot.checked_sub(SLOT_INSTANCES)?;
    (k < larp_shader::emit::sites::RTAS_VIEWS).then_some(usize::from(k))
}

/// Whether root UAV `slot` is one of the positions' ([`SLOT_POOL`], [`SLOT_INSTANCES`]).
pub(crate) fn is_positions_slot(slot: u8) -> bool {
    slot == SLOT_POOL || instances_view(slot).is_some()
}

/// An instance array's dword for an instance whose bottom level has no copy.
const NONE: u32 = u32::MAX;

/// What the host side needs, made once: the device's ray-tracing interface, our passes,
/// the empty top level and the counters' buffer.
struct Ready {
    device: ID3D12Device5,
    decode: Pass,
    positions: Pass,
    /// The empty top level (built and run before anything could bind it),
    /// and its cached GPU virtual address.
    empty: ID3D12Resource,
    empty_gpu: u64,
    /// The sites' counters (`larp_shader::emit::sites::RT_COUNTS` dwords), then the
    /// instance misses: written by shaders, read here, plus its cached GPU address.
    counts: ID3D12Resource,
    counts_gpu: u64,
    #[cfg(feature = "diagnostics")]
    counts_data: usize,
    copies: Copies,
}

/// The positions' pool and passes.
struct Copies {
    /// The pool, held for the process's life (the passes and binds use `gpu`): a reserved
    /// buffer mapped where its ranges lie ([`Range`]), or one made whole.
    _pool: ID3D12Resource,
    gpu: u64,
    /// Our pass that writes a bottom level's copy ([`TRIANGLES`]).
    triangles: Pass,
    /// Our pass that copies a range of the pool to another ([`COPY`]).
    copy: Pass,
    /// [`INSTANCES`], which also writes the instance array.
    instances: Pass,
}

// SAFETY: D3D12 objects are free-threaded; `counts_data` is a persistent mapping only read.
unsafe impl Send for Ready {}
// SAFETY: as above.
unsafe impl Sync for Ready {}

static READY: OnceLock<Option<Ready>> = OnceLock::new();

/// [`Ready`], made at the first ask (from a builder hook, the prebuild's or the structure
/// memory's detour: no lock of the layer is held there, and making it runs a list of ours);
/// `None` without the builder's hooks or below ray-tracing tier 1.1.
fn ready() -> Option<&'static Ready> {
    if !crate::bvh::hooked() {
        return None;
    }
    READY
        .get_or_init(|| {
            let r = make_ready();
            if r.is_none() {
                tracing::warn!(
                    "host ray tracing: off, the title's build, rehydrate and copy calls make no structures, and the \
                     dispatches of the programs translated with host queries are dropped"
                );
            }
            r
        })
        .as_ref()
}

/// A top level structure has been recorded ([`rays_found`]).
static TOP_BUILT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the title's rays can find anything: host ray tracing set up and a top level built.
pub(crate) fn rays_found() -> bool {
    made().is_some() && TOP_BUILT.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`Ready`] if it is made, without making it.
fn made() -> Option<&'static Ready> {
    READY.get().and_then(Option::as_ref)
}

/// Whether host hardware ray tracing has been set up.
pub(crate) fn active() -> bool {
    made().is_some()
}

fn make_ready() -> Option<Ready> {
    let _zone = larp_tracy::zone!("ray tracing: set-up");
    let host = host()?;
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS5,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    };
    let tier = if asked.is_ok() { options.RaytracingTier.0 } else { 0 };
    TIER.store(tier as u64, Ordering::Relaxed);
    tracing::info!(tier = format_args!("{}.{}", tier / 10, tier % 10), "host ray tracing: the device's ray-tracing tier");
    if tier < D3D12_RAYTRACING_TIER_1_1.0 {
        tracing::warn!("host ray tracing: needs tier 1.1 (inline ray queries, the tier-1.1 vertex formats)");
        return None;
    }
    let device = host.device.cast::<ID3D12Device5>().ok()?;
    let decode = pass(&host.device, "packed indices", DECODE, &DECODE_ROOT)?;
    let positions = pass(&host.device, "quantised positions", POSITIONS, &POSITIONS_ROOT)?;
    let size = pool_bytes();
    let Some(copies) = make_copies(&host.device, size) else {
        tracing::warn!(
            mb = size >> 20,
            "host ray tracing: the positions' pool or passes could not be made (its size: LARP_RT_POSITIONS_MB)"
        );
        return None;
    };
    tracing::info!(mb = size >> 20, "host ray tracing: on, the triangles' positions are copied into a pool");
    #[cfg(feature = "diagnostics")]
    let (counts, counts_data) = match counts_heap_for(true) {
        CountsHeap::CpuShared => {
            let (counts, data) = host.shared_buffer(crate::hostmem::Pool::RayTracing, COUNTS_BYTES)?;
            // SAFETY: the mapping of a buffer of that many bytes.
            unsafe { std::ptr::write_bytes(data, 0, COUNTS_BYTES as usize) };
            (counts, data as usize)
        }
        CountsHeap::DeviceLocal => unreachable!(),
    };
    #[cfg(not(feature = "diagnostics"))]
    let counts = match counts_heap_for(false) {
        CountsHeap::DeviceLocal => host.uav_buffer(crate::hostmem::Pool::RayTracing, COUNTS_BYTES)?,
        CountsHeap::CpuShared => unreachable!(),
    };
    crate::host::name(&counts, || "host ray tracing counts".into());
    let empty = make_empty(host, &device)?;
    // SAFETY: live buffers owned by `Ready` for the process lifetime.
    let empty_gpu = unsafe { empty.GetGPUVirtualAddress() };
    let counts_gpu = unsafe { counts.GetGPUVirtualAddress() };
    Some(Ready {
        device,
        decode,
        positions,
        empty,
        empty_gpu,
        counts,
        counts_gpu,
        #[cfg(feature = "diagnostics")]
        counts_data,
        copies,
    })
}

/// `LARP_RT_NO_HITS=1`: the rays of the title's passes meet nothing, every instance of every
/// top level masked out. Reflections, bounced light and traced shadows go wrong or away; the
/// structures are built and the passes run as ever. To tell whether a card that stops in the
/// passes that trace stops in the tracing, and for a player to get past a place where it does.
fn no_hits() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on("LARP_RT_NO_HITS");
        if on {
            tracing::warn!("host ray tracing: rays meet nothing (LARP_RT_NO_HITS): a test, the picture is wrong with it");
        }
        on
    })
}

/// [`INSTANCES`], with its `NO_HITS` defined or not.
fn instances_source(no_hits: bool) -> String {
    format!("{}{INSTANCES}", if no_hits { "#define NO_HITS 1\n" } else { "" })
}

/// The pool (in unordered access for good: it is written on some lists and read on others,
/// on both queues, and no list knows at its recording what state another left it in; a buffer
/// is promoted to it from the common state at its first use in a list) and its passes. The
/// pool is a reserved buffer ([`Sparse`], chunks of [`POOL_CHUNK`]): a run uses what its
/// triangles need of it, and its offsets stay where they are. Where one cannot be made it is
/// made whole.
fn make_copies(device: &ID3D12Device, size: u64) -> Option<Copies> {
    let triangles = pass(device, "triangle positions", TRIANGLES, &TRIANGLES_ROOT)?;
    let copy = pass(device, "copies of positions", COPY, &COPY_ROOT)?;
    let instances = pass(device, "instances with their copies", &instances_source(no_hits()), &INSTANCES_ROOT)?;
    const WHAT: &str = "ray tracing positions' pool";
    let sparse = Sparse::new(size, POOL_CHUNK, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, Class::Positions);
    let pool = match &sparse {
        Some(s) => {
            crate::host::note_buffer(WHAT, s.resource(), size);
            s.resource().clone()
        }
        None => {
            crate::sparse::whole(Class::Positions);
            buffer(size, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, WHAT)?
        }
    };
    crate::host::name(&pool, || "host ray tracing: the positions' pool".into());
    // SAFETY: a live buffer.
    let gpu = unsafe { pool.GetGPUVirtualAddress() };
    *ranges() = Some(Pool::new(size, sparse));
    Some(Copies { _pool: pool, gpu, triangles, copy, instances })
}

/// The first dwords of the counts buffer: the sites' counters, the instance misses, then the
/// samples of the committed hits (`larp_shader::emit::sites::SAMPLES_AT`).
const COUNT_DWORDS: u32 = larp_shader::emit::sites::SAMPLES_AT + larp_shader::emit::sites::SAMPLES;

/// The counts buffer has [`POSITION_COUNTS`] dwords from here: what a
/// replacement that reads positions counts (`shaders/replace/README.md`, "Ray tracing"): per
/// block b (0 to 3) at 3b lanes at the block's position test, lanes with positions, normals of
/// length 0; at 12 lanes at the facing test, lanes passing it. The replacement writes them at
/// byte 4 x this (34000), which its sources state (`RT_COUNTS_AT`); the dwords between
/// [`COUNT_DWORDS`] and it are unused.
pub(crate) const POSITION_COUNTS_AT: u32 = 34000 / 4;
const POSITION_COUNTS: u32 = 16;
const _: () = assert!(COUNT_DWORDS <= POSITION_COUNTS_AT);

/// Dwords of the counts buffer.
const COUNTS_DWORDS: u32 = POSITION_COUNTS_AT + POSITION_COUNTS;

/// Byte size of the counts buffer (`u252`).
const COUNTS_BYTES: u64 = (COUNTS_DWORDS as u64) * 4;

/// Heap selection for `Ready::counts` (`u252`).
///
/// Only `diagnostics` builds read `counts_data` on the CPU (every 5 s). Non-diagnostics
/// builds bind `counts` exclusively as a GPU root UAV, so allocating it in device-local
/// `DEFAULT` VRAM avoids PCIe L0 atomic serialization when full-screen RT replacement
/// shaders (6 V-buffer passes) and `INSTANCES` execute `InterlockedAdd` on `u252`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CountsHeap {
    DeviceLocal,
    CpuShared,
}

const fn counts_heap_for(diagnostics: bool) -> CountsHeap {
    if diagnostics {
        CountsHeap::CpuShared
    } else {
        CountsHeap::DeviceLocal
    }
}

// ---- the pool ----

/// A range of the pool: a bottom level's copy of its triangles' positions, or a top level's
/// instance array. Its bytes go back to the pool when the last holder lets it go: the host
/// structure it belongs to, the top levels built while it was alive, and each list that wrote
/// or bound it (until that list is reset), as for a structure's buffer. Those are every list
/// that names its bytes (a pass that writes it, a copy from or into it, a bind of the top level
/// whose array it is or whose instances' copies it holds), so the range holds the span of its
/// bytes in a reserved pool ([`Span`]): they are mapped while it lives. A pass writes a copy or
/// an array before anything reads it, so a chunk mapped anew holds nothing that is read.
///
/// A copy: dword 0 the geometries G, dwords 1 to G the first triangle of each geometry, dword
/// G + 1 the triangles; from byte 4 (G + 2) 36 bytes a triangle, its three vertices' float3 in
/// the order of its indices, after the geometry's Transform3x4 (the bottom level's space). An
/// array: one dword an instance, in the top level's instance order: the pool offset of the
/// copy of the bottom level the instance names, or [`NONE`].
pub(crate) struct Range {
    at: u64,
    len: u64,
    /// A copy's triangles; 0 for an array.
    triangles: u64,
    array: bool,
    /// Its bytes' memory in a reserved pool ([`allocate`]); `None` in a whole one.
    span: Option<Span>,
}

impl Drop for Range {
    fn drop(&mut self) {
        if let Some(p) = ranges().as_mut() {
            p.give(self);
        }
    }
}

/// Free runs of a range of bytes, taken first fit: offset to length, none touching another. The
/// positions' pool ([`Pool`]) and each buffer of the prebuilt structures ([`Slab`]) are one.
struct Runs(BTreeMap<u64, u64>);

impl Runs {
    /// `len` bytes, all free.
    fn new(len: u64) -> Runs {
        Runs(BTreeMap::from([(0, len)]))
    }

    /// The first free run of `len` bytes.
    fn take(&mut self, len: u64) -> Option<u64> {
        let (&at, &free) = self.0.iter().find(|e| *e.1 >= len)?;
        self.0.remove(&at);
        if free > len {
            self.0.insert(at + len, free - len);
        }
        Some(at)
    }

    /// `len` bytes at `at` free again, joined with the free runs beside them.
    fn give(&mut self, at: u64, len: u64) {
        let (mut from, mut n) = (at, len);
        if let Some((&before, &l)) = self.0.range(..at).next_back()
            && before + l == at
        {
            self.0.remove(&before);
            from = before;
            n += l;
        }
        if let Some(l) = self.0.remove(&(at + len)) {
            n += l;
        }
        self.0.insert(from, n);
    }
}

/// The pool's ranges: free ones by offset, and what is in use (for the report).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
struct Pool {
    size: u64,
    /// The pool's buffer where it is reserved.
    sparse: Option<Arc<Sparse>>,
    free: Runs,
    used: u64,
    most: u64,
    copies: u64,
    copy_bytes: u64,
    triangles: u64,
    arrays: u64,
    array_bytes: u64,
}

impl Pool {
    fn new(size: u64, sparse: Option<Arc<Sparse>>) -> Pool {
        Pool {
            size,
            sparse,
            free: Runs::new(size),
            used: 0,
            most: 0,
            copies: 0,
            copy_bytes: 0,
            triangles: 0,
            arrays: 0,
            array_bytes: 0,
        }
    }

    /// The first free range of `len` bytes (a multiple of 16).
    fn take(&mut self, len: u64, triangles: u64, array: bool) -> Option<Range> {
        let at = self.free.take(len)?;
        self.used += len;
        self.most = self.most.max(self.used);
        if array {
            self.arrays += 1;
            self.array_bytes += len;
        } else {
            self.copies += 1;
            self.copy_bytes += len;
            self.triangles += triangles;
        }
        Some(Range { at, len, triangles, array, span: None })
    }

    /// `r`'s bytes free again, joined with the free ranges beside them.
    fn give(&mut self, r: &Range) {
        self.free.give(r.at, r.len);
        self.used -= r.len;
        if r.array {
            self.arrays -= 1;
            self.array_bytes -= r.len;
        } else {
            self.copies -= 1;
            self.copy_bytes -= r.len;
            self.triangles -= r.triangles;
        }
    }
}

static POOL: Mutex<Option<Pool>> = Mutex::new(None);

/// The pool's ranges (taken inside [`map`]'s lock where both are held, never the reverse; the
/// reserved pool's lock, `crate::sparse`, is taken after this one, never before).
fn ranges() -> std::sync::MutexGuard<'static, Option<Pool>> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

/// A range of `len` bytes (on 16), or `None` when the pool has no room. In a reserved pool the
/// range takes the span of its bytes now (memory for its chunks that have none): where no heap
/// memory can be had it is refused as with no room.
fn allocate(len: u64, triangles: u64, array: bool) -> Option<Arc<Range>> {
    let len = len.max(16).next_multiple_of(16);
    let (taken, sparse) = {
        let mut p = ranges();
        let p = p.as_mut()?;
        (p.take(len, triangles, array), p.sparse.clone())
    };
    // (a range refused here drops, outside the pool's lock, and gives its bytes back)
    let r = taken.and_then(|mut r| {
        if let Some(s) = &sparse {
            r.span = Some(s.span(r.at, r.len)?);
        }
        Some(Arc::new(r))
    });
    if r.is_none() {
        POS[if array { X_ARRAYS_REFUSED } else { X_REFUSED }].fetch_add(1, Ordering::Relaxed);
    }
    r
}

/// The triangles of a geometry as the host builds it (D3D12's primitive indices run below it).
fn triangles_of(d: &D3D12_RAYTRACING_GEOMETRY_DESC) -> u32 {
    // SAFETY: triangle descriptions (`geometry` makes only those).
    let t = unsafe { d.Anonymous.Triangles };
    if t.VertexCount == 0 || t.VertexBuffer.StartAddress == 0 {
        0
    } else if t.IndexFormat == DXGI_FORMAT_UNKNOWN {
        t.VertexCount / 3
    } else {
        t.IndexCount / 3
    }
}

/// The bytes of a copy of `geometries`, with their triangles.
fn copy_len(geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> (u64, u64) {
    let triangles: u64 = geometries.iter().map(|g| u64::from(triangles_of(g))).sum();
    (4 * (geometries.len() as u64 + 2) + 36 * triangles, triangles)
}

/// Positions' counts ([`POS`]): copies written (and of them in their own range again), their
/// triangles, copies refused (no room), copies of a copy, instance arrays written, arrays
/// refused (no room: the top level gets no host structure), and (diagnostics builds, counted
/// on the CPU from the instance descriptions the call read) instances whose bottom level has a
/// copy and instances whose bottom level has a host structure without one.
const X_WRITTEN: usize = 0;
const X_IN_PLACE: usize = 1;
const X_TRIANGLES: usize = 2;
const X_REFUSED: usize = 3;
const X_COPIED: usize = 4;
const X_ARRAYS: usize = 5;
const X_ARRAYS_REFUSED: usize = 6;
#[cfg(feature = "diagnostics")]
const X_WITH: usize = 7;
#[cfg(feature = "diagnostics")]
const X_WITHOUT: usize = 8;
/// Instance arrays made anew at another place for a top level that had one ([`instance_array`]).
const X_ARRAYS_MOVED: usize = 9;
static POS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The empty top level, built on a list of ours and run now.
fn make_empty(host: &'static crate::host::Host, device: &ID3D12Device5) -> Option<ID3D12Resource> {
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        ..Default::default()
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    // SAFETY: plain inputs, no descriptions.
    unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
    let structure = buffer(
        info.ResultDataMaxSizeInBytes,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        "ray tracing structure",
    )?;
    let scratch =
        brief_buffer(info.ScratchDataSizeInBytes.max(256), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "ray tracing scratch")?;
    crate::host::name(&structure, || "host ray tracing: the empty top level".into());
    let list = host.new_list().ok()?;
    let l4 = list.list.cast::<ID3D12GraphicsCommandList4>().ok()?;
    // SAFETY: an open list of ours and live buffers.
    unsafe {
        let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
            DestAccelerationStructureData: structure.GetGPUVirtualAddress(),
            Inputs: inputs,
            SourceAccelerationStructureData: 0,
            ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
        };
        l4.BuildRaytracingAccelerationStructure(&desc, None);
    }
    list.keep(&scratch);
    list.close();
    host.execute(&[&list]);
    Some(structure)
}

/// A device-local buffer that shaders may write, starting in `state`; `what` it is for, as
/// `crate::host::note_buffer` logs it. Counted as ray tracing's (`crate::hostmem`): every
/// caller is.
#[track_caller]
fn buffer(size: u64, state: D3D12_RESOURCE_STATES, what: &'static str) -> Option<ID3D12Resource> {
    buffer_in(crate::heaps::Kind::Card, size, state, what)
}

/// As [`buffer`], for one that lives a submission or two (scratch, decoded inputs,
/// instances): with `LARP_CARD_SPLIT=1` cut from heaps apart from the long-lived
/// structures' ([`crate::heaps::brief_kind`]).
#[track_caller]
fn brief_buffer(size: u64, state: D3D12_RESOURCE_STATES, what: &'static str) -> Option<ID3D12Resource> {
    buffer_in(crate::heaps::brief_kind(), size, state, what)
}

#[track_caller]
fn buffer_in(
    kind: crate::heaps::Kind,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    what: &'static str,
) -> Option<ID3D12Resource> {
    let host = host()?;
    // A piece of a heap of ours (`crate::heaps`): a build writes its
    // structure and uses its scratch as it likes, and the decoded inputs and
    // instance arrays are written before the build reads them.
    if let Some(made) = crate::heaps::buffer(
        &host.device,
        kind,
        crate::hostmem::Pool::RayTracing,
        size.max(256).next_multiple_of(256),
        state,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    ) {
        crate::host::note_buffer(what, &made, size);
        return Some(made);
    }
    committed(size, state, what)
}

/// A committed device-local buffer that shaders may write, starting in `state` ([`buffer`]'s
/// way when no heap piece is had): its memory goes back to the card when it is released.
#[track_caller]
fn committed(size: u64, state: D3D12_RESOURCE_STATES, what: &'static str) -> Option<ID3D12Resource> {
    let host = host()?;
    crate::made::at(what, size);
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256).next_multiple_of(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer.
    let r = unsafe {
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
    };
    match r {
        Ok(()) => made.inspect(|b| {
            crate::hostmem::committed(crate::hostmem::Pool::RayTracing, &heap, b);
            crate::host::note_buffer(what, b, size);
        }),
        Err(e) => {
            C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
            tracing::warn!(error = %e, size, "host ray tracing: no buffer");
            None
        }
    }
}

// ---- counts ----

static TIER: AtomicU64 = AtomicU64::new(0);

const C_BUILDS: usize = 0;
const C_UPDATES: usize = 1;
const C_REHYDRATES: usize = 2;
const C_COPIES: usize = 3;
const C_UPDATE_WITHOUT: usize = 4;
const C_TOPS: usize = 5;
const C_FREED: usize = 6;
const C_FREED_OTHER: usize = 7;
const C_COPY_WITHOUT: usize = 8;
const C_NO_MEMORY: usize = 9;
const C_NO_LIST: usize = 10;
const C_IN_PLACE: usize = 11;
const C_DECODED: usize = 12;
/// Geometries of vertex format 16 decoded, and their vertices.
const C_POSITIONS: usize = 13;
const C_POSITION_VERTICES: usize = 14;
/// The title's build, rehydrate and copy calls.
const C_CALL_BUILDS: usize = 15;
const C_CALL_REHYDRATES: usize = 16;
const C_CALL_COPIES: usize = 17;
/// Copies in the compacting mode made as host compactions, and their bytes before
/// and after; such copies made as clones because the source was built without
/// ALLOW_COMPACTION, or because its compacted size was not read back yet; copies of a mode
/// other than clone and compact (made as clones).
const C_COMPACTED: usize = 18;
const C_COMPACTED_FROM: usize = 19;
const C_COMPACTED_TO: usize = 20;
const C_COMPACT_UNFLAGGED: usize = 21;
const C_COMPACT_UNREAD: usize = 22;
const C_COPY_OTHER_MODE: usize = 23;
/// The title's post-build asks for a compacted size, the ones given (copied into
/// its destination), the ones of a structure built without ALLOW_COMPACTION, the ones whose
/// destination has no copy the title reads back (none, the GPU's own memory, a buffer
/// object's upload); asks of another info type.
const C_POST_ASKED: usize = 24;
const C_POST_GIVEN: usize = 25;
const C_POST_UNFLAGGED: usize = 26;
const C_POST_NO_COPY: usize = 27;
const C_POST_OTHER_TYPE: usize = 28;
/// Compacted-size asks of a structure built with ALLOW_COMPACTION whose call's
/// post-build buffer could not be made.
const C_POST_NO_BUFFER: usize = 29;
/// Geometry transforms put in lists' upload memory at the title's call ([`place_transforms`]).
const C_TRANSFORMS: usize = 30;
/// The title's prebuilds answered with the host's sizes, of a bottom level and of a top level;
/// answered by the console library (no host ray tracing); given a stream description.
const C_PREBUILD_BOTTOM: usize = 31;
const C_PREBUILD_TOP: usize = 32;
const C_PREBUILD_CONSOLE: usize = 33;
const C_PREBUILD_STREAM: usize = 34;
/// Structures ended with the streamed memory their title address lies in ([`released`]), and
/// of them those that lay in no [`Slab`] (made by no rehydrate: none is expected there);
/// rehydrates at an address where a structure stands ([`rehydrated`]); instances of a top-level
/// build naming a structure ended with its memory (diagnostics builds, [`count_instances`]);
/// [`Slab`]s made and released.
const C_ENDED_WITH_MEMORY: usize = 35;
const C_ENDED_UNLEASED: usize = 36;
const C_REHYDRATE_OVER: usize = 37;
#[cfg(feature = "diagnostics")]
const C_NAMED_ENDED: usize = 38;
const C_SLABS_MADE: usize = 39;
const C_SLABS_RELEASED: usize = 40;
/// The title's structure memory ([`block`], [`freed`]): blocks made as host buffers,
/// released at the title's free, made by the title's own function (no buffer could be made);
/// builds and copies refused because the host's size is larger than the range the title gave
/// them, and because their address is in no range the title handed out of a block of ours;
/// frees of an address that is neither a range the arena handed out nor a block; buffers kept
/// aside for meeting streamed memory's range.
const C_BLOCKS_MADE: usize = 41;
const C_BLOCKS_RELEASED: usize = 42;
const C_BLOCKS_TITLE: usize = 43;
const C_LARGER: usize = 44;
const C_UNPLACED: usize = 45;
const C_FREED_NEITHER: usize = 46;
const C_ASIDE: usize = 47;
/// Builds refused for their scratch ([`title_scratch`]): the description names none, the
/// address is in no memory the card owns, the range is smaller than the host's need, the host
/// address is not on 256 bytes.
const C_SCRATCH_NONE: usize = 48;
const C_SCRATCH_NOT_OWNED: usize = 49;
const C_SCRATCH_SHORT: usize = 50;
const C_SCRATCH_UNALIGNED: usize = 51;
/// Updates of a structure whose update before left another compacted size than its full
/// build's ([`Structure::resized`]).
const C_UPDATE_RESIZED: usize = 52;
/// Copies in the compacting mode made as clones because the source is kept whole
/// ([`kept_whole`]).
const C_COMPACT_WHOLE: usize = 53;
/// Packed index buffers an update took from its structure's full build ([`Kept`]), not decoded.
const C_DECODES_KEPT: usize = 54;
/// Updates given no compacted size: their structure is not compacted again and the title asks
/// none ([`takes_size`]).
const C_UPDATE_UNSIZED: usize = 55;
/// Copies refused because their source and destination bytes overlap ([`disjoint_copy`]).
const C_COPY_OVERLAP: usize = 56;
/// Refusals of a build by [`Refusal`], from here; then prebuilds answered 0, by [`Refusal`],
/// from [`C_PREBUILD_ZERO`].
const C_REFUSED: usize = 57;
/// Structure buffers made before streamed memory's range was reserved that meet it
/// ([`window_opened`]; a total, not a count since the last report).
static MET_AT_OPEN: AtomicU64 = AtomicU64::new(0);
const C_PREBUILD_ZERO: usize = C_REFUSED + Refusal::ALL.len();
static C: [AtomicU64; C_PREBUILD_ZERO + Refusal::ALL.len()] = [const { AtomicU64::new(0) }; C_PREBUILD_ZERO + Refusal::ALL.len()];

/// Per program of the site table (`larp_shader::emit::sites::program`): its structure
/// views bound to a host top level, to the empty one, its dispatches dropped before the host
/// side was ready, and its dispatches bound with its walks.
const P_BOUND_HOST: usize = 0;
const P_BOUND_EMPTY: usize = 1;
const P_DROPPED: usize = 2;
const P_WALKS_BOUND: usize = 3;
static P: [[AtomicU64; 4]; larp_shader::emit::sites::PROGRAMS] =
    [const { [const { AtomicU64::new(0) }; 4] }; larp_shader::emit::sites::PROGRAMS];

/// The same counts (the first three) for each program outside the table whose structure
/// views its replacement declares (`shader_replace`, `<hash>.<stage>.views`), by hash, since
/// the last report.
#[cfg(feature = "diagnostics")]
static DECLARED: Mutex<Vec<(String, [u64; 3])>> = Mutex::new(Vec::new());

/// Counts `what` for the program with this hash (as logs name it): in [`P`] if it is in the
/// table, else (diagnostics builds) in [`DECLARED`]: a structure slot outside the table is
/// one a replacement declares.
fn count(hash: &str, what: usize) {
    if let Some(k) = u64::from_str_radix(hash, 16).ok().and_then(larp_shader::emit::sites::program) {
        P[k][what].fetch_add(1, Ordering::Relaxed);
        return;
    }
    #[cfg(feature = "diagnostics")]
    if what < 3 {
        let mut d = DECLARED.lock().unwrap_or_else(|e| e.into_inner());
        match d.iter_mut().find(|e| e.0 == hash) {
            Some(e) => e.1[what] += 1,
            None => {
                let mut n = [0; 3];
                n[what] = 1;
                d.push((hash.to_owned(), n));
            }
        }
    }
}
/// Bytes of the layer's own scratch (a rehydrate call's builds) of one call, the most.
static SCRATCH_MOST: AtomicU64 = AtomicU64::new(0);

/// Why a structure gets no host structure. Those [`header`] and [`describe`] find (a format, a
/// stride, procedural, the layout, a description that cannot be read) are of the description
/// alone, and the prebuild answers 0 for them; the others only a build's buffers show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    VertexFormat,
    IndexFormat,
    /// A stride that is not a multiple of the vertex format's component (the description), or
    /// a buffer's host address that is not on its element's size (the build).
    Alignment,
    /// A vertex, index or instance buffer with no host copy.
    NoCopy,
    Procedural,
    /// Descriptions through an array of pointers.
    Layout,
    /// A description that cannot be read.
    Unreadable,
    /// Vertex format 16 whose header (the 32 bytes before the vertex buffer) is not readable
    /// title memory.
    Header,
}

impl Refusal {
    const ALL: [Refusal; 8] = [
        Refusal::VertexFormat,
        Refusal::IndexFormat,
        Refusal::Alignment,
        Refusal::NoCopy,
        Refusal::Procedural,
        Refusal::Layout,
        Refusal::Unreadable,
        Refusal::Header,
    ];

    #[cfg(feature = "diagnostics")]
    fn name(self) -> &'static str {
        match self {
            Refusal::VertexFormat => "vertex format",
            Refusal::IndexFormat => "index format",
            Refusal::Alignment => "alignment",
            Refusal::NoCopy => "no host copy",
            Refusal::Procedural => "procedural",
            Refusal::Layout => "array of pointers",
            Refusal::Unreadable => "unreadable",
            Refusal::Header => "format 16 header",
        }
    }

    fn index(self) -> usize {
        Refusal::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }

    /// A build refused.
    fn count(self) {
        C[C_REFUSED + self.index()].fetch_add(1, Ordering::Relaxed);
    }

    /// A prebuild answered 0.
    fn zero(self) {
        C[C_PREBUILD_ZERO + self.index()].fetch_add(1, Ordering::Relaxed);
    }
}

// ---- the map ----

/// The layer's record of a host structure, by its name in [`MAP`].
struct Structure {
    /// The buffer it lies in: the [`Block`] of the title's structure memory its name lies in, or
    /// its [`Slab`]'s ([`lease`](Structure::lease)).
    resource: ID3D12Resource,
    /// Its card address: its name for one the title allocates, its range's for a prebuilt one.
    gpu: u64,
    /// The host's size of it.
    size: u64,
    /// Its range of a [`Slab`]: a prebuilt structure's (made by a rehydrate). `None`: one the
    /// title allocates.
    lease: Option<Arc<Lease>>,
    /// One the title allocates in a reserved [`Block`]: the span of its bytes ([`placed`]), held
    /// by the record, the top levels built over it ([`Holds`]) and every list and heap slot that
    /// names it. `None` in a slab or a block made whole.
    span: Option<Arc<Span>>,
    top: bool,
    /// Lifetime of this top-level name in the map (zero for a bottom level).
    generation: u64,
    /// Built with `ALLOW_UPDATE`.
    updatable: bool,
    /// Host build flags (without `PERFORM_UPDATE`) used when this structure was built,
    /// checked before permitting an in-place `PERFORM_UPDATE`.
    build_flags: u32,
    /// Stable signature of the geometry/instance layout used when this structure was built,
    /// checked before permitting an in-place `PERFORM_UPDATE`.
    geom_sig: u64,
    /// A top level: the bottom levels alive when it was built (what its instances may name).
    holds: Option<Arc<Holds>>,
    /// A bottom level's copy of its positions, a top level's instance
    /// array (none for a bottom level whose copy was refused, or with no triangles).
    range: Option<Arc<Range>>,
    /// A top level: the copies of the bottom levels alive when it was built.
    ranges: Option<Arc<Vec<Arc<Range>>>>,
    /// Built with `ALLOW_COMPACTION` (a clone keeps the flag; a compacted structure is not
    /// compacted again).
    compactable: bool,
    /// Where the card (the CPU for one kept whole, [`kept_whole`]) writes the compacted size of
    /// the full build it stands on (a [`PostBuild`] and its qword), kept through its updates:
    /// the size the title is given (only a full build asks) and sizes a compaction copy's
    /// destination from.
    compacted: Option<(Arc<PostBuild>, u32)>,
    /// An updated structure: where the card (or the CPU) writes its newest update's compacted
    /// size.
    updated: Option<(Arc<PostBuild>, u32)>,
    /// A bottom level built with `ALLOW_UPDATE`: its packed index buffers as its full build
    /// decoded them, which its updates take ([`Kept`]). A copy keeps its source's.
    indices: Option<Arc<Kept>>,
    /// The compaction of this very record under way ([`Compaction`]): alive while the list its
    /// copy is recorded on may still run. A record made anew at the same name (a rebuild in
    /// place, in the same range) has none.
    compacting: std::sync::Weak<Compaction>,
    /// GPU VAs of DXR 1.2 OMM arrays attached per geometry (empty if none linked).
    omm_arrays: Vec<u64>,
    /// Those arrays (`None`: none linked). The structure names them by their addresses, and a ray
    /// that meets it reads them: they live as long as its memory ([`Holds`]).
    omms: Option<Arc<Omms>>,
}

/// The opacity micromap arrays a bottom level was built with.
struct Omms(#[allow(dead_code)] Vec<ID3D12Resource>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Omms {}
// SAFETY: as above.
unsafe impl Sync for Omms {}

impl Omms {
    fn of(links: &[Option<crate::rt_omm_bake::OmmLink>]) -> Option<Arc<Omms>> {
        let arrays: Vec<ID3D12Resource> = links.iter().flatten().map(|l| l.array.clone()).collect();
        (!arrays.is_empty()).then(|| Arc::new(Omms(arrays)))
    }
}

/// A bottom level's packed index buffers decoded at its full build, kept for its updates: an
/// update's indices are its build's (D3D12 lets an update change positions, transforms and
/// instances only; Vulkan, which vkd3d builds through, requires the same index values), so an
/// update reads these instead of decoding the same indices again every time.
struct Kept {
    resource: ID3D12Resource,
    /// Each decoded geometry: (geometry, card address of its indices, triangles, corner swap).
    at: Vec<(usize, u64, u32, bool)>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Kept {}
// SAFETY: as above.
unsafe impl Sync for Kept {}

impl Kept {
    /// Whether these are the indices `decodes` would make: the same geometries, triangle
    /// counts and corner swaps (the indices themselves are the title's promise for an update).
    fn takes(&self, decodes: &[(usize, (u64, u64), u32, bool, u32)]) -> bool {
        same_decodes(&self.at, decodes)
    }
}

/// [`Kept::takes`] of kept indices `at`.
fn same_decodes(at: &[(usize, u64, u32, bool)], decodes: &[(usize, (u64, u64), u32, bool, u32)]) -> bool {
    at.len() == decodes.len() && at.iter().zip(decodes).all(|(k, d)| k.0 == d.0 && k.2 == d.2 && k.3 == d.3)
}

impl Structure {
    /// The qword of `slot` as the card wrote it (the CPU, for one kept whole: [`kept_whole`]);
    /// 0 until then (volatile: the card writes it behind the CPU's back).
    fn qword(slot: &(Arc<PostBuild>, u32)) -> u64 {
        // SAFETY: the mapping of a buffer of at least `slot + 1` qwords, alive while `post` is;
        // the card, or the CPU before the structure is put, writes it whole.
        unsafe { std::ptr::read_volatile(slot.0.data.cast::<u64>().add(slot.1 as usize)) }
    }

    /// The size a compaction copy recorded now compacts it to, if the card has written it: not
    /// 0 and no more than the structure. The copy reads the structure as its newest update left
    /// it: that update's compacted size once the card has run the update, else its full
    /// build's. The title compacts two fills after the build and updates the structure every
    /// fill in between, so the copy is recorded before the card has run the last update; the
    /// build's size is written whenever the title has read it (its readback is that qword, put
    /// into title memory after the list that wrote it has run, [`size_copied`]). D3D12 keeps an
    /// update's bytes ("the memory requirement for the output acceleration structure is the
    /// same as in the input") and does not say an update keeps the compacted size; the title
    /// takes it to, sizing the copy's destination from the build's. An update's size, written,
    /// that is larger than that range refuses the copy, counted ([`placed`]); one the card
    /// writes after the copy's recording is not seen here, and the card's copy takes that size:
    /// whether updates change it at all is counted ([`Structure::resized`]). Not read for one
    /// kept whole ([`kept_whole`]): its compaction copy is a clone. `LARP_RT_COMPACT_LATEST=1`
    /// ([`latest_size_only`]) takes no older size while the newest update's is not written.
    fn compacted_size(&self) -> Option<u64> {
        let written = |slot: &Option<(Arc<PostBuild>, u32)>| slot.as_ref().map(Self::qword);
        pick_compacted(self.size, latest_size_only(), written(&self.updated), written(&self.compacted))
    }

    /// The size to compact it to by the layer's own copy ([`compact_prebuilt`]): a prebuilt
    /// structure's, when that is at most 90% of its range, no such copy of it is under way and
    /// the submission that built it has finished. The title orders nothing between that build
    /// and a copy it does not know of: with the size alone to go by, the copy could run on the
    /// other queue while the build's list still ran, and read a structure not yet whole.
    fn compaction_size(&self) -> Option<u64> {
        if self.top || !self.compactable || self.lease.is_none() || self.compacting.strong_count() > 0 {
            return None;
        }
        if !self.compacted.as_ref().is_some_and(|c| c.0.ran.load(Ordering::Acquire)) {
            return None;
        }
        self.compacted_size().filter(|&n| n * 10 <= self.size * 9)
    }

    /// Its newest update's compacted size, written, is not its full build's.
    fn resized(&self) -> bool {
        let written = |slot: &Option<(Arc<PostBuild>, u32)>| slot.as_ref().map(Self::qword).filter(|&n| n != 0);
        matches!((written(&self.updated), written(&self.compacted)), (Some(update), Some(build)) if update != build)
    }
}

/// [`Structure::compacted_size`] of a structure of `size` bytes, from what its newest update's
/// qword and its full build's read (`None`: no qword; 0: not written). With `latest_only`, an
/// update's qword not written yet gives no size (the copy is then a clone) instead of the
/// build's.
fn pick_compacted(size: u64, latest_only: bool, update: Option<u64>, build: Option<u64>) -> Option<u64> {
    let n = if latest_only && update.is_some() { update } else { update.filter(|&n| n != 0).or(build) };
    n.filter(|&n| n != 0 && n <= size)
}

#[cfg(test)]
#[test]
fn a_pending_update_takes_the_builds_size_unless_asked_for_the_latest() {
    assert_eq!(pick_compacted(100, false, Some(0), Some(60)), Some(60));
    assert_eq!(pick_compacted(100, true, Some(0), Some(60)), None);
    assert_eq!(pick_compacted(100, true, Some(70), Some(60)), Some(70));
    assert_eq!(pick_compacted(100, true, None, Some(60)), Some(60));
    assert_eq!(pick_compacted(100, false, Some(101), Some(60)), None);
}

#[test]
fn the_compaction_cap_only_lowers_and_skips_small_gains() {
    for off in [None, Some(""), Some("0"), Some("-1"), Some("x")] {
        assert_eq!(parse_prebuilt_max(off), None, "{off:?}");
    }
    assert_eq!(parse_prebuilt_max(Some(" 8 ")), Some(8));
    assert_eq!(parse_prebuilt_max(Some("9999")), Some(1024));
    assert_eq!(compact_most(32, None), 32);
    assert_eq!(compact_most(32, Some(8)), 8);
    assert_eq!(compact_most(4, Some(8)), 4);
    assert!(gain_is_enough(2000, 1500, false));
    assert!(!gain_is_enough(2000, 1500, true));
    assert!(gain_is_enough(4096, 3072, true));
}

/// `LARP_RT_COMPACT_LATEST=1` (upstream's rule; off unless asked for: the title compacts while
/// updates are pending, and a clone needs more memory than the range it sized).
fn latest_size_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_RT_COMPACT_LATEST").is_ok_and(|v| v.trim() == "1"))
}

/// A layer buffer the host builds of one call write their compacted sizes into
/// (D3D12 post-build information), a qword a structure built with `ALLOW_COMPACTION`: mapped,
/// zero until the card has written it (or the CPU, for one kept whole: [`kept_whole`]). Held
/// by the structures whose sizes it has (read at a compaction copy) and by the list that
/// writes it.
struct PostBuild {
    resource: ID3D12Resource,
    data: *mut u8,
    /// A submission of the list that makes the builds has finished ([`BuildsRan`]). A size can be
    /// read before that: the card writes each as its build ends, with the list still running.
    ran: std::sync::atomic::AtomicBool,
}

/// Dropped when the submission with the builds of a [`PostBuild`] has finished
/// ([`crate::host::retire`]).
struct BuildsRan(Arc<PostBuild>);

impl Drop for BuildsRan {
    fn drop(&mut self) {
        self.0.ran.store(true, Ordering::Release);
    }
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping, read volatile: the
// CPU zeroes it before it is shared ([`post_build`]), the card writes the qwords it is asked
// for, and the CPU a qword under the map's lock before its structure is put ([`record_jobs`]).
unsafe impl Send for PostBuild {}
// SAFETY: as above.
unsafe impl Sync for PostBuild {}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Structure {}

/// The host structures by name, in address order: a card address in a [`Block`] for one the
/// title allocates, a title address of streamed memory for a prebuilt one (the two never meet:
/// [`structure_buffer`]). A range of streamed memory taken back finds the prebuilt structures
/// named in it ([`released`]); a block released, the structures in it ([`freed`]).
static MAP: std::sync::RwLock<Option<BTreeMap<u64, Structure>>> = std::sync::RwLock::new(None);

/// The last answer of each post-build slot of the title's staging buffer (its
/// address): the layer buffer holding the compacted size and where in its mapping. The title
/// numbers the slots from 0 in every build call, so at most its per-call limit of them exist.
static SLOTS: Mutex<BTreeMap<u64, (Arc<PostBuild>, usize)>> = Mutex::new(BTreeMap::new());

/// The title copies `len` bytes from `from` to `to` on `l` (its `CopyBufferRegion`). True if
/// `from` is a post-build slot the host answered ([`give_sizes`]): the title's copy of a
/// compacted size into the entry's readback buffer, which its CPU reads through `Map`
/// (`tex_readback_first_qword_q`). The host's size is stored at `to` when this list has run, in
/// place of the copy (the slot's bytes in title memory are not the answer when the copy is
/// recorded).
pub(crate) fn size_copied(l: &HostList, to: usize, from: usize, len: u64) -> bool {
    if len != 8 {
        return false;
    }
    let Some((post, at)) = SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get(&(from as u64)).cloned() else {
        return false;
    };
    l.defer_write(to as *mut u8, crate::queue::Written::Mapped(at), 8);
    l.hold(Box::new(post));
    C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
    true
}

fn map() -> std::sync::RwLockWriteGuard<'static, Option<BTreeMap<u64, Structure>>> {
    MAP.write().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn map_read() -> std::sync::RwLockReadGuard<'static, Option<BTreeMap<u64, Structure>>> {
    MAP.read().unwrap_or_else(|e| e.into_inner())
}

/// Changes of what a top level's instance pass reads of the bottom levels in [`MAP`] (their
/// name, card address, buffer and copy), counted under the map's lock: [`live`] makes its
/// table again only after one.
static BOTTOMS: AtomicU64 = AtomicU64::new(1);

/// What the instance pass reads of a bottom level, with the chunks of its span and its micromap
/// arrays (what a top level built over it holds of its memory); `None` for a top level.
#[allow(clippy::type_complexity)]
fn bottom(s: &Structure) -> Option<(u64, usize, usize, Option<(u64, u32, u32)>, usize)> {
    use windows::core::Interface;
    (!s.top).then(|| {
        (
            s.gpu,
            s.resource.as_raw() as usize,
            s.range.as_ref().map_or(0, |r| Arc::as_ptr(r) as usize),
            s.span.as_ref().map(|p| p.chunks()),
            s.omms.as_ref().map_or(0, |o| Arc::as_ptr(o) as usize),
        )
    })
}

fn top_generation(previous: Option<&Structure>) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    previous.filter(|s| s.top).map_or_else(|| NEXT.fetch_add(1, Ordering::Relaxed), |s| s.generation)
}

/// Maps `s` at `at`.
fn put(m: &mut BTreeMap<u64, Structure>, at: u64, s: Structure) {
    let new = bottom(&s);
    #[cfg(feature = "diagnostics")]
    with(&ENDED, |e| e.remove(&at));
    let old = m.insert(at, s);
    if new != old.as_ref().and_then(bottom) {
        BOTTOMS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Takes the structure mapped at `at` out.
fn gone(m: &mut BTreeMap<u64, Structure>, at: u64) -> Option<Structure> {
    let old = m.remove(&at);
    if old.as_ref().is_some_and(|s| !s.top) {
        BOTTOMS.fetch_add(1, Ordering::Relaxed);
    }
    old
}

/// [`put`] of a structure whose build or copy is recorded on `l`: a top level it takes the
/// place of keeps what it held, its bottom levels and its bytes' span, until `l` has run
/// ([`keep_until_run`]).
fn put_on(l: &HostList, m: &mut BTreeMap<u64, Structure>, at: u64, s: Structure) {
    if s.top
        && let Some(old) = m.get(&at).filter(|old| old.top)
    {
        let holds = unless_same(&old.holds, &s.holds);
        let span = unless_same(&old.span, &s.span);
        if holds.is_some() || span.is_some() {
            keep_until_run(l, (holds, span));
        }
    }
    put(m, at, s);
}

/// `old`, unless it is `new` itself.
fn unless_same<T>(old: &Option<Arc<T>>, new: &Option<Arc<T>>) -> Option<Arc<T>> {
    old.clone().filter(|o| !new.as_ref().is_some_and(|n| Arc::ptr_eq(o, n)))
}

/// Keeps `kept`, what a top level held before a build or copy over it recorded on `l`, until
/// `l`'s submission and every submission before it have finished. A list that names the top
/// level after the new record is in place keeps what the new one holds; run before `l`, it
/// still traces the bytes of before, whose instances name the bottom levels of before. Let go
/// at the record, those could lose their memory under that list (their slab ranges another
/// structure's, their chunks unmapped): a page fault on the card, and the device removed.
fn keep_until_run<T: Clone + Send + 'static>(l: &HostList, kept: T) {
    l.defer_host(move || crate::host::retire_as(crate::host::Retiring::RtStructure, 0, kept.clone()));
}

/// Appends bottom-level entries and their optional holds. The table and offsets have one
/// item per bottom level; the hold lists and ranges contain only present values.
fn live_parts<'a, I, B, L, S, R>(
    items: I,
    count: usize,
    buffer_key: impl Fn(&B) -> usize,
) -> (Vec<u64>, Vec<u32>, Vec<B>, Vec<L>, Vec<S>, Vec<R>)
where
    I: IntoIterator<
        Item = (
            bool,
            u64,
            u64,
            u32,
            &'a B,
            Option<&'a L>,
            Option<&'a S>,
            Option<&'a R>,
        ),
    >,
    B: Clone + 'a,
    L: Clone + 'a,
    S: Clone + 'a,
    R: Clone + 'a,
{
    let mut table = Vec::with_capacity(count * 2);
    let mut offsets = Vec::with_capacity(count);
    let mut buffers = Vec::new();
    let mut held_buffers = crate::host::FastSet::with_capacity_and_hasher(count, Default::default());
    let mut leases = Vec::with_capacity(count);
    let mut spans = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    for (top, address, gpu, offset, buffer, lease, span, range) in items {
        if top {
            continue;
        }
        table.extend_from_slice(&[address, gpu]);
        offsets.push(offset);
        // Hold a buffer shared by several BLASes (a slab, or the arena's block) once,
        // without AddRef/Release for each BLAS in it.
        if held_buffers.insert(buffer_key(buffer)) {
            buffers.push(buffer.clone());
        }
        if let Some(lease) = lease {
            leases.push(lease.clone());
        }
        if let Some(span) = span {
            spans.push(span.clone());
        }
        if let Some(range) = range {
            ranges.push(range.clone());
        }
    }
    (table, offsets, buffers, leases, spans, ranges)
}

/// The bottom levels alive, as a top level's instance pass reads them: the table of (name,
/// card address) in the order of the names (the two equal for a structure the title
/// allocates; the pass puts a prebuilt one's card address in place of its title address),
/// beside each entry the pool offset of its copy, what a top level built from the table holds
/// ([`Holds`]), and the copies' ranges.
struct Live {
    table: Vec<u64>,
    offsets: Vec<u32>,
    holds: Arc<Holds>,
    ranges: Arc<Vec<Arc<Range>>>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Live {}
// SAFETY: as above.
unsafe impl Sync for Live {}

/// [`Live`]s made, for the report.
static TABLES: AtomicU64 = AtomicU64::new(0);

/// The last [`Live`] made and the count of [`BOTTOMS`] it was made at.
static LIVE: Mutex<Option<(u64, Arc<Live>)>> = Mutex::new(None);

/// The bottom levels alive now ([`Live`]): the one made last while no bottom level changed
/// since, else made here (the map is locked for the reading of its entries only).
fn live() -> Arc<Live> {
    let mut kept = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let (at, table, offsets, buffers, leases, spans, ranges, omms) = {
        let m = map_read();
        let at = BOTTOMS.load(Ordering::Relaxed);
        if let Some((made_at, live)) = kept.as_ref()
            && *made_at == at
        {
            return live.clone();
        }
        // Build the persistent arrays directly, in the order of title addresses.
        let count = m.as_ref().map_or(0, |m| m.values().filter(|s| !s.top).count());
        let items = m
            .as_ref()
            .into_iter()
            .flat_map(|m| m.iter())
            .map(|(&address, s)| {
                (
                    s.top,
                    address,
                    s.gpu,
                    s.range.as_ref().map_or(NONE, |r| r.at as u32),
                    &s.resource,
                    s.lease.as_ref(),
                    s.span.as_ref(),
                    s.range.as_ref(),
                )
            });
        let (table, offsets, buffers, leases, spans, ranges) =
            live_parts(items, count, |r| r.as_raw() as usize);
        let omms = m.iter().flat_map(|m| m.values()).filter(|s| !s.top).filter_map(|s| s.omms.clone()).collect();
        (at, table, offsets, buffers, leases, spans, ranges, omms)
    };
    let live = Arc::new(Live {
        table,
        offsets,
        ranges: Arc::new(ranges),
        holds: Arc::new(Holds { buffers, leases, spans, omms }),
    });
    TABLES.fetch_add(1, Ordering::Relaxed);
    *kept = Some((at, live.clone()));
    live
}

/// Whether the host's sweep lets go of a [`Live`] table no top level can use any more
/// (`LARP_RT_TRIM_LIVE`, on unless `0`).
fn trim_live_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("LARP_RT_TRIM_LIVE").is_none() || larp_core::switch::on("LARP_RT_TRIM_LIVE");
        tracing::info!(on, "host ray tracing: a table of bottom levels left stale for a sweep is let go (LARP_RT_TRIM_LIVE)");
        on
    })
}

/// Stale [`Live`]s let go, for the report.
static TABLES_LET_GO: AtomicU64 = AtomicU64::new(0);

/// Takes the table kept in `cache` out if it was made before the count of bottom levels the
/// sweep before this one saw (`previous`, which becomes `current`): it has been stale since
/// then at least, and no top level was built in between (a build makes a table at the count
/// of now). A table still current is kept, and so is one locked now (a build making one).
fn take_stale<T>(cache: &Mutex<Option<(u64, Arc<T>)>>, current: u64, previous: &AtomicU64) -> Option<Arc<T>> {
    let cutoff = previous.swap(current, Ordering::Relaxed).min(current);
    let mut kept = cache.try_lock().ok()?;
    if kept.as_ref().is_some_and(|(at, _)| *at < cutoff) { kept.take().map(|(_, live)| live) } else { None }
}

/// Once a host sweep: after the bottom levels change, a menu, a load or a scene with no ray
/// tracing builds no top level, and the last [`Live`] would keep the buffers, slab ranges and
/// spans of bottom levels gone. Let go of it, through the retirement, outside the lock; a top
/// level built from it, and a list that built or used one, hold what they need on their own.
pub(crate) fn let_go_stale_table() {
    static PREVIOUS: AtomicU64 = AtomicU64::new(0);
    if !trim_live_on() {
        return;
    }
    if let Some(old) = take_stale(&LIVE, BOTTOMS.load(Ordering::Relaxed), &PREVIOUS) {
        TABLES_LET_GO.fetch_add(1, Ordering::Relaxed);
        crate::host::retire(old);
    }
}

/// What a top level holds of the bottom levels alive when it was built ([`Live`]): the buffers
/// they lie in, each once (the arena's [`Block`], the [`Slab`]s), the prebuilt ones'
/// ranges ([`Lease`]), the spans of the others' bytes in a reserved block ([`Span`]) and their
/// opacity micromap arrays ([`Omms`]), so that no buffer a top level's instances may name is released, no slab range is another
/// structure's, and no chunk of a bottom level's memory is unmapped, while the top level stands
/// or a list that built or used it is not reset (a top-level build may read its bottom levels).
/// (A range of the arena is the title's to hand out again, by its own order.)
struct Holds {
    #[allow(dead_code)]
    buffers: Vec<ID3D12Resource>,
    #[allow(dead_code)]
    leases: Vec<Arc<Lease>>,
    #[allow(dead_code)]
    spans: Vec<Arc<Span>>,
    #[allow(dead_code)]
    omms: Vec<Arc<Omms>>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Holds {}
// SAFETY: as above.
unsafe impl Sync for Holds {}

/// What a top level holds, held by a list as one thing.
struct Held(#[allow(dead_code)] Arc<Holds>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Held {}

/// `list` keeps what a top level holds until it is reset: the set once, whatever its
/// length.
fn keep_holds(list: &HostList, holds: &Arc<Holds>) {
    if list.first(Arc::as_ptr(holds) as usize) {
        list.hold(Box::new(Held(holds.clone())));
    }
}

/// `list` keeps the span of a structure's bytes (if it has one) until it is reset: once.
fn keep_span(list: &HostList, span: &Option<Arc<Span>>) {
    if let Some(span) = span
        && list.first(Arc::as_ptr(span) as usize)
    {
        list.hold(Box::new(span.clone()));
    }
}

/// Keep a structure's slab range as well as its buffer, so the bytes cannot
/// be handed to another structure before this list has run.
fn keep_lease(list: &HostList, lease: &Option<Arc<Lease>>) {
    if let Some(lease) = lease
        && list.first(Arc::as_ptr(lease) as usize)
    {
        list.hold(Box::new(lease.clone()));
    }
}

/// The record at `at` ends, as the title gives the memory there back (counted: a structure
/// was there, or none was).
fn end_at(at: u64) {
    let gone = map().as_mut().and_then(|m| gone(m, at));
    C[if gone.is_some() { C_FREED } else { C_FREED_OTHER }].fetch_add(1, Ordering::Relaxed);
    ended(at, gone);
}

/// The structure at `at`, taken out of the map, ends: the heap slots that show it stop, and the
/// diagnostics' records of it. Dropped here, with no lock of this module held: its buffer, and
/// its range of a [`Slab`], live on while a top level or a list holds them.
fn ended(at: u64, gone: Option<Structure>) {
    // The heap slots that show it keep it until the title writes them again.
    let old = {
        let map = map_read();
        let live = map.as_ref().and_then(|m| m.get(&at)).filter(|s| s.top).map(|s| s.generation);
        heap_slots().as_mut().and_then(|slots| {
            if slots.built.get(&at).is_some_and(|built| Some(built.stamp.generation) != live) {
                slots.built.remove(&at)
            } else {
                None
            }
        })
    };
    if let Some(old) = old {
        crate::host::retire_as(crate::host::Retiring::RtStructure, 0, old);
    }
    if gone.as_ref().is_some_and(|s| !s.top) {
        forget_deferred_omm(at);
        let mut retired = Vec::new();
        crate::rt_omm_bake::take_blas_omms(at, &mut retired);
        crate::rt_omm_bake::clear_blas_sources(at);
        drop(retired);
    }
    #[cfg(feature = "diagnostics")]
    {
        with(&MADE, |m| m.remove(&at));
        with(&TOPS, |m| m.remove(&at));
    }
    drop(gone);
}

/// The streaming allocator takes back `[at, at + len)` of its arena (`crate::pager`, a block or
/// a small page's slots, beside `crate::pieces::released`): the structures named in it end, as
/// [`freed`] ends one. On the console a prebuilt structure is bytes of its resource's memory
/// and goes with it; the title frees none. A structure the title
/// allocates is named by a card address, which never lies in streamed memory's range
/// ([`structure_buffer`]), so only prebuilt ones are found here (any other is counted).
///
/// Called under the title's pager lock and the allocator's, from a title thread: the map
/// precedes the heap slots, and both are unlocked before retiring finished publications.
/// No lock of this module is held
/// where the pager's are taken.
pub(crate) fn released(at: usize, len: usize) {
    if made().is_none() || len == 0 {
        return;
    }
    let (from, to) = (at as u64, at as u64 + len as u64);
    let ended_here: Vec<(u64, Structure)> = {
        let mut m = map();
        let Some(m) = m.as_mut() else { return };
        let names: Vec<u64> = m.range(from..to).map(|(&a, _)| a).collect();
        names.into_iter().filter_map(|a| gone(m, a).map(|s| (a, s))).collect()
    };
    for (name, s) in ended_here {
        C[C_ENDED_WITH_MEMORY].fetch_add(1, Ordering::Relaxed);
        if s.lease.is_none() {
            C[C_ENDED_UNLEASED].fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "diagnostics")]
        with(&ENDED, |e| e.insert(name, ()));
        ended(name, Some(s));
    }
}

/// The host GPU address of the top level a structure view names, for a translated query
/// (`draw.rs`): the host structure mapped at `title`, else our empty one; kept alive with
/// what it holds until `list` is reset. `None` before [`Ready`] is made: the dispatch is
/// dropped. Counted for the program `hash` (as logs name it), whose structure view `view`
/// (its slot: `sites::view_slot` for a program of the table, the `k` a replacement's
/// declaration gives otherwise) this is.
///
/// Beside it, from the same look-up, the address of that top level's instance array
/// ([`SLOT_INSTANCES`]): for the empty top level, or one with no instances, the pool's start
/// (a top level with no instances has no hit, so it is not read).
pub(crate) fn structure(list: &HostList, title: Option<u64>, hash: &str, view: u32) -> Result<(u64, u64), Dropped> {
    #[cfg(feature = "diagnostics")]
    if let (Some(t), Some(k)) = (title, u64::from_str_radix(hash, 16).ok().and_then(larp_shader::emit::sites::program)) {
        with(&BOUND_TOPS, |m| m.insert((k, view), t));
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = view;
    let ready = made();
    let Some(ready) = ready else {
        count(hash, P_DROPPED);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                "host ray tracing: a program translated with ray queries is dispatched before the host side is ready \
                 (no builder call yet, the builder not hooked, or the tier refused): its dispatches are dropped until it is"
            );
        });
        return Err(Dropped::Unready);
    };
    if rt_held() {
        count(hash, P_DROPPED);
        return Err(Dropped::Held);
    }
    list.note_rt_read();
    let pool = ready.copies.gpu;
    if let Some(title) = title
        && let Some(s) = map_read().as_ref().and_then(|m| m.get(&title)).filter(|s| s.top)
    {
        list.keep(&s.resource);
        keep_lease(list, &s.lease);
        keep_span(list, &s.span);
        if let Some(holds) = &s.holds {
            keep_holds(list, holds);
        }
        if let Some(r) = &s.ranges {
            list.hold(Box::new(r.clone()));
        }
        let array = match &s.range {
            Some(r) => {
                list.hold(Box::new(r.clone()));
                pool + r.at
            }
            None => pool,
        };
        count(hash, P_BOUND_HOST);
        return Ok((s.gpu, array));
    }
    // A top level the title made in its structure memory and has not built yet: on a card
    // where a trace over it may not end ([`skip_unbuilt`]) the dispatch is dropped until it is
    // built. With the driver's cache cold the title's first builds are recorded later than the
    // first dispatches that trace them, by seconds while the driver makes pipelines. An
    // address outside that memory still gets the empty one.
    if let Some(title) = title.filter(|&t| t != 0)
        && skip_unbuilt()
        && in_structure_memory(title)
    {
        count(hash, P_DROPPED);
        said_skipped(hash, "a top level the title made and has not built yet");
        return Err(Dropped::Unbuilt);
    }
    list.keep(&ready.empty);
    count(hash, P_BOUND_EMPTY);
    Ok((ready.empty_gpu, pool))
}

/// Whether the dispatches that trace are held back now (dropped, as before [`Ready`]): for
/// `LARP_RT_HOLD_FRAMES` frames (0 unless requested) from the first one that traces,
/// and again from the first after [`HOLD_GAP`] frames with none in which the title built or
/// rehydrated at least [`HOLD_WORLD_BUILDS`] bottom levels (a loading screen, [`rearm`]).
///
/// A gap without such builds (the pause menu, the map, the phone, a minimized window) does not
/// hold them back: the world is the one already traced, and 60 frames without the title's ray
/// tracing passes left their outputs and the denoiser's history unwritten, shown as coloured
/// blotches over the scene and no sun shadows for about a second after closing the menu.
///
/// port-gellhorn (gellhorn-050 387dc775, RESEARCH.md section 13): on an RX 7600 the device
/// hung (DXGI_ERROR_DEVICE_HUNG) at the first frames that traced on entering the world, with
/// every program tracing an empty top level or nothing built as well, so dropping dispatches
/// over unbuilt structures ([`skip_unbuilt`]) does not cover it: it is the first tracing
/// frames meeting the world's loading, not what is traced. Held back, 8 of 8 boots kept the
/// device, and the lighting was the same once they ran.
fn rt_held() -> bool {
    static FRAMES: OnceLock<u64> = OnceLock::new();
    let frames = *FRAMES.get_or_init(|| {
        let asked = std::env::var("LARP_RT_HOLD_FRAMES").ok().and_then(|v| v.trim().parse().ok());
        let n = asked.unwrap_or(0);
        if n > 0 {
            tracing::info!(
                frames = n,
                "host ray tracing: the first frames that trace after a stretch without are held back \
                 (LARP_RT_HOLD_FRAMES)"
            );
        }
        n
    });
    if frames == 0 {
        return false;
    }
    static START: AtomicU64 = AtomicU64::new(0);
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    static LAST_BUILDS: AtomicU64 = AtomicU64::new(0);
    let now = crate::frame::current();
    let builds = WORLD_BUILDS.load(Ordering::Relaxed);
    let last = LAST.swap(now, Ordering::Relaxed);
    let last_builds = LAST_BUILDS.swap(builds, Ordering::Relaxed);
    if rearm(now, last, builds.wrapping_sub(last_builds)) {
        START.store(now, Ordering::Relaxed);
    }
    now < START.load(Ordering::Relaxed).saturating_add(frames)
}

/// Whether [`rt_held`] starts holding back again at frame `now`, the last dispatch that traced
/// having been at frame `last` (`u64::MAX`: none yet), with `builds` bottom levels built or
/// rehydrated since: at the first, and after a gap of more than [`HOLD_GAP`] frames in which
/// the title loaded a world ([`HOLD_WORLD_BUILDS`]).
fn rearm(now: u64, last: u64, builds: u64) -> bool {
    last == u64::MAX || (now > last.saturating_add(HOLD_GAP) && builds >= HOLD_WORLD_BUILDS)
}

#[cfg(test)]
#[test]
fn the_hold_rearms_after_a_loading_screen_but_not_after_a_menu() {
    // The first frame that traces.
    assert!(rearm(100, u64::MAX, 0));
    // Tracing every frame, or a short gap.
    assert!(!rearm(101, 100, 0));
    assert!(!rearm(130, 100, 5_000));
    // A long pause menu, map or minimized window: the world was not loaded again.
    assert!(!rearm(2_000, 100, 0));
    assert!(!rearm(2_000, 100, HOLD_WORLD_BUILDS - 1));
    // A loading screen.
    assert!(rearm(2_000, 100, HOLD_WORLD_BUILDS));
}

/// Frames without a dispatch that traces after which [`rt_held`] may hold the next ones back again.
const HOLD_GAP: u64 = 30;

/// Bottom levels built or rehydrated during such a gap from which it is a world being loaded
/// (and the next tracing frames are held back), not a menu over the same world.
const HOLD_WORLD_BUILDS: u64 = 256;

/// Bottom levels built or rehydrated by the title, for the process's life (not reset at the
/// reports, unlike [`C`]): read by [`rt_held`].
static WORLD_BUILDS: AtomicU64 = AtomicU64::new(0);


/// Why a ray-tracing dispatch is dropped ([`structure`], [`heap_structures`],
/// [`walks_unbuilt`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dropped {
    /// The host side is not made yet.
    Unready,
    /// In the hold of the world's first frames ([`rt_held`]).
    Held,
    /// It would trace structures nothing has built ([`skip_unbuilt`]).
    Unbuilt,
}

impl Dropped {
    /// Whether the dispatch's outputs are written with neutral values in its place
    /// ([`drop_clear_on`]): a drop of the hold or of an unbuilt structure.
    pub(crate) fn clears(self) -> bool {
        matches!(self, Dropped::Held | Dropped::Unbuilt) && drop_clear_on()
    }
}

/// `LARP_RT_DROP_CLEAR`: a ray-tracing dispatch dropped for the hold ([`rt_held`]) or for a
/// structure nothing has built ([`skip_unbuilt`]) has the texture views it would write cleared
/// in its place, on the same list (`crate::draw`), so what the title's temporal passes read
/// there is no ray-traced light rather than what the memory held before (coloured grain over
/// the first picture after a load). On unless `LARP_RT_DROP_CLEAR=0`.
pub(crate) fn drop_clear_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // On unless turned off: only dropped dispatches are cleared, and a dispatch is dropped
        // by default on AMD cards only (unbuilt structures), where unwritten outputs showed as
        // coloured grain on the first picture after a load.
        let on = std::env::var_os("LARP_RT_DROP_CLEAR").is_none() || larp_core::switch::on("LARP_RT_DROP_CLEAR");
        tracing::info!(
            on,
            "host ray tracing: a dispatch dropped for the hold or for unbuilt structures has the textures it writes \
             cleared in its place (LARP_RT_DROP_CLEAR)"
        );
        on
    })
}

/// The programs whose texture output, at table entry [`LIT_ENTRY`], holds the distant shadow
/// of the directional light and its history: the low byte 255 times the square root of the
/// light that reaches the pixel, bits 8 to 11 the frames accumulated. Where nothing is hit the
/// program stores 1.0 (255); a cleared texel is that, with no frames accumulated.
/// CS_RTDistantShadowTraceLeakPlug32_Tiled, CS_RTDistantShadowTraceLeakPlugTemporalUpsample4X32_Tiled,
/// CS_RTDistantShadowTrace32_Tiled and CS_RTDistantShadowTraceTemporalUpsample4X32_Tiled.
const LIT_WHERE_MISSED: [&str; 4] = ["e8c962358d862e3f", "afeea48bbb9913ad", "a1b20bc47e3c9597", "17829ac71aab4e8d"];

/// The table entry of those programs' output (their table's byte 320).
const LIT_ENTRY: u32 = 10;

/// The bits a cleared texture view of program `hash` at table entry `entry` gets
/// (`ClearUnorderedAccessViewUint`, which copies each channel's low bits whatever the format):
/// what the program stores where its rays find nothing. 0 (no ray-traced light, nothing
/// accumulated) but for [`LIT_WHERE_MISSED`]'s output, 255, where the view's format takes those
/// bits as the program's store does (one channel of 16 or 32 bits); in another format, 0.
pub(crate) fn drop_clear_bits(hash: &str, entry: u32, format: DXGI_FORMAT) -> u32 {
    if entry != LIT_ENTRY || !LIT_WHERE_MISSED.contains(&hash) {
        return 0;
    }
    if one_wide_channel(format) {
        return 255;
    }
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|h| h == hash) {
        said.push(hash.to_owned());
        tracing::warn!(
            hash,
            format = format.0,
            "host ray tracing: a dropped distant shadow's output is in a format its lit value is not cleared as, cleared to 0"
        );
    }
    0
}

/// One channel of 16 or 32 bits, as [`drop_clear_bits`] takes.
fn one_wide_channel(format: DXGI_FORMAT) -> bool {
    matches!(
        format,
        DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_SINT | DXGI_FORMAT_R16_UINT | DXGI_FORMAT_R16_SINT
    )
}

#[test]
fn drop_clear_bits_by_program_entry_and_format() {
    assert_eq!(drop_clear_bits("6d7fe7745ab9c6d8", 10, DXGI_FORMAT_R32_UINT), 0);
    assert_eq!(drop_clear_bits("a1b20bc47e3c9597", 10, DXGI_FORMAT_R32_UINT), 255);
    assert_eq!(drop_clear_bits("17829ac71aab4e8d", 10, DXGI_FORMAT_R16_UINT), 255);
    assert_eq!(drop_clear_bits("e8c962358d862e3f", 10, DXGI_FORMAT_R32_FLOAT), 255);
    assert_eq!(drop_clear_bits("e8c962358d862e3f", 11, DXGI_FORMAT_R32_UINT), 0);
    assert_eq!(drop_clear_bits("afeea48bbb9913ad", 10, DXGI_FORMAT_R8G8B8A8_UNORM), 0);
}

/// A program's dispatches that ran in the title's frame now ([`drop_clear_ran`]), so that a
/// dispatch of it dropped later in the same frame leaves what they wrote ([`drop_clear_due`]).
static RAN: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// A dispatch of program `hash` that traces rays is bound to run (`crate::draw`), with
/// [`drop_clear_on`].
pub(crate) fn drop_clear_ran(hash: &str) {
    let Ok(key) = u64::from_str_radix(hash, 16) else { return };
    let now = crate::frame::current();
    let mut ran = RAN.lock().unwrap_or_else(|e| e.into_inner());
    match ran.iter_mut().find(|(k, _)| *k == key) {
        Some(at) => at.1 = now,
        None => ran.push((key, now)),
    }
}

/// Whether a dropped dispatch of program `hash` has its outputs cleared: not when a dispatch
/// of it ran in this frame, whose writes to the same views a clear would take away (a program
/// dispatched more than once a frame, some with their structures built). Counted.
pub(crate) fn drop_clear_due(hash: &str) -> bool {
    let now = crate::frame::current();
    let ran_now = u64::from_str_radix(hash, 16).is_ok_and(|key| {
        RAN.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|&(k, at)| k == key && at == now && now != 0)
    });
    if ran_now {
        DROP_CLEAR[DC_RAN_NOW].fetch_add(1, Ordering::Relaxed);
    }
    !ran_now
}

/// [`DROP_CLEAR`]'s counts: dropped dispatches whose views were cleared, the views cleared,
/// buffer views left as they were, texture views the host could not clear (no host texture,
/// a depth texture's twin, a view it does not make), dropped dispatches left because a
/// dispatch of the program ran in the frame.
const DC_DISPATCHES: usize = 0;
const DC_VIEWS: usize = 1;
const DC_BUFFERS: usize = 2;
const DC_UNMADE: usize = 3;
const DC_RAN_NOW: usize = 4;
static DROP_CLEAR: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A dropped dispatch of program `hash` had `views` texture views cleared and left `buffers`
/// buffer views and `unmade` texture views as they were: the first of each program is said,
/// with what it wrote, and the counts at each power of two of the dispatches.
pub(crate) fn drop_cleared(hash: &str, views: u32, buffers: u32, unmade: u32) {
    let add = |i: usize, n: u32| DROP_CLEAR[i].fetch_add(u64::from(n), Ordering::Relaxed);
    add(DC_VIEWS, views);
    add(DC_BUFFERS, buffers);
    add(DC_UNMADE, unmade);
    let dispatches = if views > 0 { add(DC_DISPATCHES, 1) + 1 } else { 0 };
    {
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.iter().any(|h| h == hash) {
            said.push(hash.to_owned());
            if views > 0 {
                tracing::info!(
                    hash,
                    views,
                    buffers,
                    unmade,
                    "host ray tracing: a dropped dispatch's texture outputs are cleared in its place (LARP_RT_DROP_CLEAR); \
                     its buffer views are left as they were"
                );
            } else {
                tracing::warn!(
                    hash,
                    buffers,
                    unmade,
                    "host ray tracing: a dropped dispatch has no texture output the host can clear, it is dropped as it was \
                     (LARP_RT_DROP_CLEAR)"
                );
            }
        }
    }
    if dispatches.is_power_of_two() {
        let c = |i: usize| DROP_CLEAR[i].load(Ordering::Relaxed);
        tracing::info!(
            dispatches,
            views = c(DC_VIEWS),
            buffers_left = c(DC_BUFFERS),
            textures_unmade = c(DC_UNMADE),
            left_ran_this_frame = c(DC_RAN_NOW),
            "host ray tracing: dropped dispatches whose outputs were cleared, so far"
        );
    }
}

/// Whether `at` lies in a block of the title's structure memory ([`Block`], by its card
/// address): a top level the title allocated there, built or not.
fn in_structure_memory(at: u64) -> bool {
    blocks().by_gpu.range(..=at).next_back().is_some_and(|(&gpu, block)| at - gpu < block.width)
}

/// Whether a dispatch that would trace structures nothing has built is dropped rather than
/// run: an unbuilt top level ([`structure`]), or walks of the console's structures
/// ([`walks_unbuilt`]). On AMD's driver such a trace was seen not to end (the device removed,
/// 0x887A0006, in the first frames of the world after the driver's cache was made again);
/// what it would trace is not there, so nothing it would find is lost. Other cards keep the
/// empty top level. `LARP_SKIP_UNBUILT_RT=1` or `0` says it for every card.
fn skip_unbuilt() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let amd = host().is_some_and(|h| h.is_amd());
        let on = skip_unbuilt_on(amd, std::env::var("LARP_SKIP_UNBUILT_RT").ok().as_deref());
        tracing::info!(on, amd, "host ray tracing: dispatches over structures not built are dropped (LARP_SKIP_UNBUILT_RT)");
        on
    })
}

/// Whether the prebuilt structures the layer builds for a rehydrate are compacted
/// ([`compact_prebuilt`]): built with `ALLOW_COMPACTION` when the title does not update them,
/// and copied in the compacting mode into a range of their compacted size once the card has
/// written it. A compacted structure is the same structure (D3D12: a compacting copy keeps
/// what a trace finds), in less of the card's memory. Off on RX 9000 cards
/// ([`compaction_asked`]); `LARP_RT_COMPACT_PREBUILT` 0 or 1 says it for any card. Off by default: on an 8 GB card it made a run's GPU time swing between ~15 and ~50 ms per frame (2.0.3.26 tests), the 2.0.3.25 behaviour has none.
fn compact_prebuilt_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("LARP_RT_COMPACT_PREBUILT").ok();
        let rdna4 = crate::hwinfo::first_card_is_rdna4();
        let on = compaction_asked(asked.as_deref(), rdna4);
        tracing::info!(on, rdna4, "host ray tracing: prebuilt structures compacted (LARP_RT_COMPACT_PREBUILT)");
        on
    })
}

/// [`compact_prebuilt_on`] for what the variable says: 0 off, anything else on; unset, on but
/// for an RX 9000 card (RDNA 4). The title's async compute runs there (the recording threads
/// are its own five, `subrender.rs` of the program) and a player's card stopped in these copies
/// on that queue. Off until the copies' order behind the builds is confirmed on such a card.
fn compaction_asked(variable: Option<&str>, _rdna4: bool) -> bool {
    variable.map_or(false, |v| v.trim() != "0")
}

/// Prebuilt structures compacted: how many, their bytes before and after.
static PREBUILT_COMPACTED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The bytes of the prebuilt structures compacted since the start, before and after (landed).
pub(crate) fn compacted_bytes() -> [u64; 2] {
    [1, 2].map(|i| PREBUILT_COMPACTED[i].load(Ordering::Relaxed))
}

/// The most prebuilt structures compacted ahead of one top-level build, and the most bytes (their
/// ranges before the copy) one build's copies read, so that a burst of rehydrates (a drawable
/// streamed in) spreads its copies over many builds and the old and new ranges held together
/// stay small. `LARP_RT_COMPACT_MOST` (count) and `LARP_RT_COMPACT_MB` (MiB) set them; one
/// structure is always taken.
const COMPACT_MOST_DEFAULT: usize = 32;
const COMPACT_MB_DEFAULT: u64 = 16;

fn compact_limits() -> (usize, u64) {
    static LIMITS: OnceLock<(usize, u64)> = OnceLock::new();
    *LIMITS.get_or_init(|| {
        let var = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0);
        let most = var("LARP_RT_COMPACT_MOST").map_or(COMPACT_MOST_DEFAULT, |n| n.min(1024) as usize);
        let most = compact_most(most, prebuilt_max());
        let mb = var("LARP_RT_COMPACT_MB").unwrap_or(COMPACT_MB_DEFAULT).min(4096);
        tracing::info!(most, mb, "host ray tracing: prebuilt compaction pace (LARP_RT_COMPACT_MOST, LARP_RT_COMPACT_MB)");
        (most, mb << 20)
    })
}

/// The most MiB of structures (their ranges before the copy) taken for compaction in a second,
/// over every top-level build, where `LARP_RT_COMPACT_ON_PRESSURE` asks: the per-build limit
/// alone comes to hundreds of MiB a second. `LARP_RT_COMPACT_MB_PER_S` sets it.
const COMPACT_MB_PER_S_DEFAULT: u64 = 32;

fn compact_per_second() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let mb = parse_per_second(std::env::var("LARP_RT_COMPACT_MB_PER_S").ok().as_deref());
        tracing::info!(mb, "host ray tracing: compaction's allowance a second (LARP_RT_COMPACT_MB_PER_S)");
        mb << 20
    })
}

fn parse_per_second(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0).map_or(COMPACT_MB_PER_S_DEFAULT, |n| n.min(4096))
}

/// What was taken in the second under way.
struct Allowance {
    since_ms: u64,
    used: u64,
}

impl Allowance {
    /// Whether a structure of `size` bytes may be taken now, and takes it. The first of a
    /// second always may, so that one larger than the allowance is compacted too.
    fn take(&mut self, now_ms: u64, per_second: u64, size: u64) -> bool {
        if now_ms.saturating_sub(self.since_ms) >= 1000 {
            self.since_ms = now_ms;
            self.used = 0;
        }
        if self.used != 0 && self.used.saturating_add(size) > per_second {
            return false;
        }
        self.used = self.used.saturating_add(size);
        true
    }
}

static ALLOWANCE: Mutex<Allowance> = Mutex::new(Allowance { since_ms: 0, used: 0 });

#[test]
fn compaction_is_held_to_its_allowance_a_second() {
    assert_eq!(parse_per_second(None), COMPACT_MB_PER_S_DEFAULT);
    assert_eq!(parse_per_second(Some("0")), COMPACT_MB_PER_S_DEFAULT);
    assert_eq!(parse_per_second(Some(" 8 ")), 8);
    let mut a = Allowance { since_ms: 0, used: 0 };
    assert!(a.take(5_000, 100, 60));
    assert!(a.take(5_100, 100, 40));
    assert!(!a.take(5_999, 100, 1));
    assert!(a.take(6_000, 100, 500), "the first of a second, however large");
    assert!(!a.take(6_500, 100, 1));
    assert!(a.take(7_000, 100, 1));
}

/// `LARP_RT_COMPACT_PREBUILT_MAX` (allan baaa1fe's cap; off unless a number above 0): no
/// more than that many compactions ahead of one top-level build, whatever
/// `LARP_RT_COMPACT_MOST` says, and none that saves less than [`COMPACT_LEAST_GAIN`].
fn prebuilt_max() -> Option<usize> {
    static MAX: OnceLock<Option<usize>> = OnceLock::new();
    *MAX.get_or_init(|| parse_prebuilt_max(std::env::var("LARP_RT_COMPACT_PREBUILT_MAX").ok().as_deref()))
}

fn parse_prebuilt_max(value: Option<&str>) -> Option<usize> {
    value.and_then(|v| v.trim().parse::<usize>().ok()).filter(|&n| n > 0).map(|n| n.min(1024))
}

fn compact_most(most: usize, max: Option<usize>) -> usize {
    max.map_or(most, |max| most.min(max))
}

/// The least bytes a compaction is to save where [`prebuilt_max`] or
/// `LARP_RT_COMPACT_ON_PRESSURE` asks (the 10 % of [`Structure::compaction_size`] holds too).
const COMPACT_LEAST_GAIN: u64 = 1024;

fn gain_is_enough(size: u64, compacted: u64, strict: bool) -> bool {
    !strict || size.saturating_sub(compacted) >= COMPACT_LEAST_GAIN
}

/// Whether prebuilt structures are compacted now: for the whole run
/// ([`compact_prebuilt_on`]), or while the card is short of memory (`crate::relief`).
fn compaction_wanted() -> bool {
    compact_prebuilt_on() || crate::relief::compacting()
}

/// A prebuilt structure's compaction, its copy recorded on a list: the range it is read from
/// and the one it is written to, both kept while the list may run. The structure's record names
/// the new range only once the card has finished the submission with the copy ([`Landed`]). Until
/// then every top level names the old range and holds it, on whatever list or queue it is built:
/// named from the record of the copy on, the new range could be read before it was written, by a
/// list submitted ahead of the copy's or run by the other queue, and for good if the copy's list
/// was never submitted.
struct Compaction {
    /// The structure's name in [`MAP`].
    at: u64,
    old: Arc<Lease>,
    new: Arc<Lease>,
    /// The compacted size.
    size: u64,
}

impl Compaction {
    /// The card has written the new range: the record names it from here on, if it is still the
    /// one the copy was made of. A record made since (a rebuild, which may be in the old range
    /// again) or none (the title took the memory back) is left as it is, and the copy is not
    /// used. Nothing happens the second time (a list submitted twice).
    fn land(self: &Arc<Self>) {
        let old = {
            let mut m = map();
            let Some(m) = m.as_mut() else { return };
            if !m.get(&self.at).is_some_and(|s| std::ptr::eq(s.compacting.as_ptr(), Arc::as_ptr(self))) {
                return;
            }
            let Some(old) = m.remove(&self.at) else { return };
            let s = Structure {
                resource: self.new.resource.clone(),
                gpu: self.new.gpu,
                size: self.size,
                lease: Some(self.new.clone()),
                span: None,
                top: false,
                updatable: old.updatable,
                build_flags: old.build_flags,
                geom_sig: old.geom_sig,
                holds: None,
                range: old.range.clone(),
                ranges: None,
                compactable: false,
                compacted: None,
                updated: None,
                indices: old.indices.clone(),
                generation: 0,
                compacting: std::sync::Weak::new(),
                omm_arrays: old.omm_arrays.clone(),
                omms: old.omms.clone(),
            };
            put(m, self.at, s);
            old
        };
        PREBUILT_COMPACTED[0].fetch_add(1, Ordering::Relaxed);
        PREBUILT_COMPACTED[1].fetch_add(old.size, Ordering::Relaxed);
        PREBUILT_COMPACTED[2].fetch_add(self.size, Ordering::Relaxed);
        // (with the map let go: the old range goes back here, once no top level holds it)
        drop(old);
    }
}

/// Dropped when the submission that makes the copies has finished ([`crate::host::retire`]).
struct Landed(Vec<Arc<Compaction>>);

impl Drop for Landed {
    fn drop(&mut self) {
        for c in &self.0 {
            c.land();
        }
    }
}

/// Marks the structures of `sized` (names and compacted sizes) as under compaction on `l`, each
/// into a range of its own: what is to be copied. They land once a submission of `l` has
/// finished; a list reset without one lets the marks and the new ranges go, and the structures
/// may be taken again.
fn start_compactions(l: &HostList, sized: Vec<(u64, u64)>) -> Vec<Arc<Compaction>> {
    let mut started = Vec::new();
    for (at, size) in sized {
        // (outside the map's lock: it may make a slab)
        let Some(new) = Lease::take(size) else { break };
        let mut m = map();
        // (looked at again: the map was let go since)
        let Some(s) = m.as_mut().and_then(|m| m.get_mut(&at)).filter(|s| s.compaction_size() == Some(size)) else {
            continue;
        };
        let Some(old) = s.lease.clone() else { continue };
        let c = Arc::new(Compaction { at, old, new: Arc::new(new), size });
        s.compacting = Arc::downgrade(&c);
        started.push(c);
    }
    if !started.is_empty() {
        // (held until the list's reset, and by its submissions until they have finished)
        l.hold(Box::new(started.clone()));
        let landing = started.clone();
        l.defer_host(move || crate::host::retire(Landed(landing.clone())));
    }
    started
}

/// Before a top-level build on `l`: each prebuilt structure (a rehydrate's, in a [`Lease`])
/// built with `ALLOW_COMPACTION` whose compacted size the card has written, at most 90% of
/// its range, is copied in the compacting mode into a range of that size, which takes the old
/// one's place once the card has run the copy ([`Compaction`]). The top levels built until then
/// name the old range and hold it, as any lease. The copies are ordered behind the builds and
/// reads before them by a UAV barrier on each buffer they read or write, and what follows them
/// by one on each buffer they wrote.
fn compact_prebuilt(l: &crate::host::HostList) {
    if !compaction_wanted() {
        return;
    }
    let Ok(l4) = l.list.cast::<ID3D12GraphicsCommandList4>() else { return };
    let strict = prebuilt_max().is_some() || crate::relief::compact_on_pressure();
    // (name, compacted size, size now): the largest savings first, within the pace's limits
    let mut found: Vec<(u64, u64, u64)> = map_read()
        .iter()
        .flat_map(|m| m.iter())
        .filter_map(|(&at, s)| s.compaction_size().map(|n| (at, n, s.size)))
        .filter(|&(_, n, size)| gain_is_enough(size, n, strict))
        .collect();
    if found.is_empty() {
        return;
    }
    found.sort_unstable_by_key(|&(at, n, size)| (std::cmp::Reverse(size - n), at));
    let (most, bytes) = compact_limits();
    let per_second = crate::relief::compact_on_pressure().then(compact_per_second);
    let now = crate::host::now_ms();
    let mut read = 0u64;
    let mut wanted: Vec<(u64, u64)> = Vec::new();
    for (at, n, size) in found {
        if wanted.len() >= most || (!wanted.is_empty() && read + size > bytes) {
            break;
        }
        if per_second.is_some_and(|per| !ALLOWANCE.lock().unwrap_or_else(|e| e.into_inner()).take(now, per, size)) {
            break;
        }
        read += size;
        wanted.push((at, n));
    }
    let copies: Vec<(u64, u64, ID3D12Resource, ID3D12Resource)> = start_compactions(l, wanted)
        .iter()
        .map(|c| (c.new.gpu, c.old.gpu, c.old.resource.clone(), c.new.resource.clone()))
        .collect();
    if copies.is_empty() {
        return;
    }
    let mut before: Vec<ID3D12Resource> = Vec::new();
    for (_, _, from, to) in &copies {
        for r in [from, to] {
            if !before.iter().any(|b| b.as_raw() == r.as_raw()) {
                before.push(r.clone());
            }
        }
    }
    let ahead: Vec<D3D12_RESOURCE_BARRIER> = before.iter().map(uav_barrier_for).collect();
    let mut after: Vec<ID3D12Resource> = Vec::new();
    for (_, _, _, to) in &copies {
        if !after.iter().any(|b| b.as_raw() == to.as_raw()) {
            after.push(to.clone());
        }
    }
    let behind: Vec<D3D12_RESOURCE_BARRIER> = after.iter().map(uav_barrier_for).collect();
    l.note_rt_write();
    l.noted_barrier();
    // SAFETY: an open list; both ranges of every copy live while the list holds them
    // ([`start_compactions`]).
    unsafe {
        l4.ResourceBarrier(&ahead);
        for (to, from, _, _) in &copies {
            l4.CopyRaytracingAccelerationStructure(*to, *from, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT);
        }
        l4.ResourceBarrier(&behind);
    }
    // The totals since the start, at most every 15 s.
    static SAID_MS: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let said = SAID_MS.load(Ordering::Relaxed);
    if now.saturating_sub(said) >= 15_000 && SAID_MS.compare_exchange(said, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        let c = |i: usize| PREBUILT_COMPACTED[i].load(Ordering::Relaxed);
        tracing::info!(
            compacted = c(0),
            from_mb = c(1) >> 20,
            to_mb = c(2) >> 20,
            "host ray tracing: prebuilt structures compacted since the start"
        );
    }
}

fn skip_unbuilt_on(amd: bool, asked: Option<&str>) -> bool {
    match asked.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("on") => true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("off") => false,
        _ => amd,
    }
}

#[test]
fn unbuilt_structures_are_skipped_on_amd_unless_asked_otherwise() {
    assert!(skip_unbuilt_on(true, None));
    assert!(!skip_unbuilt_on(false, None));
    assert!(!skip_unbuilt_on(true, Some(" OFF ")));
    assert!(skip_unbuilt_on(false, Some("1")));
    assert!(skip_unbuilt_on(true, Some("other")));
    assert!(!skip_unbuilt_on(false, Some("other")));
}

/// A dispatch of program `hash` dropped by [`skip_unbuilt`]: said once a program.
fn said_skipped(hash: &str, why: &str) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|h| h == hash) {
        said.push(hash.to_owned());
        tracing::warn!(
            hash,
            why,
            "host ray tracing: a dispatch over structures nothing has built is dropped (LARP_SKIP_UNBUILT_RT=0 runs it)"
        );
    }
}

// ---- the prebuilt structures' buffers ----

/// The size of a [`Slab`]. Structures are ranges of it on 256 bytes, so a structure costs its
/// own bytes and not the 64 KiB a buffer of its own is placed on; one slab is one piece of a heap of
/// `crate::heaps` (made and released without the kernel's allocation). Not measured: the sizes
/// of the prebuilt structures alive (the report gives their bytes against the slabs').
const SLAB: u64 = 4 << 20;

/// Optional smaller shared allocations from Vodka RDNA.
fn shared_slab_size() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        let asked = std::env::var("LARP_RT_SLAB_MB").ok().and_then(|value| value.trim().parse::<u64>().ok());
        let size = match asked {
            Some(mb @ (1 | 2 | 4)) => mb << 20,
            _ => SLAB,
        };
        tracing::info!(mib = size >> 20, "RT: shared prebuilt slab size");
        size
    })
}

/// A structure over half a shared slab receives its own buffer.
fn slab_layout(size: u64, shared: u64) -> Option<(u64, u64)> {
    let len = size.max(1).checked_next_multiple_of(256)?;
    Some((len, if len > shared / 2 { len } else { shared }))
}

#[test]
fn smaller_rt_slabs_keep_alignment_and_bound_every_lease() {
    let shared = 2 << 20;
    assert_eq!(slab_layout(0, shared), Some((256, shared)));
    assert_eq!(slab_layout(shared / 2, shared), Some((shared / 2, shared)));
    assert_eq!(slab_layout(shared / 2 + 1, shared), Some((shared / 2 + 256, shared / 2 + 256)));
    assert_eq!(slab_layout(u64::MAX, shared), None);
}

/// A buffer of the layer's in the structures' state that prebuilt structures lie in, several to
/// it, each in a range on 256 bytes (D3D12's alignment of a structure's address) ([`Lease`]).
struct Slab {
    resource: ID3D12Resource,
    gpu: u64,
    len: u64,
    free: Runs,
    /// Bytes leased.
    used: u64,
}

/// The slabs by the order they were made in, which is the order a range is looked for in: the
/// oldest fill first, and the newest are the first to empty and go.
struct Slabs {
    by_id: BTreeMap<u64, Slab>,
    next: u64,
    /// Leases alive and their bytes, for the report.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    leases: u64,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    leased: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Slabs {}

static SLABS: Mutex<Slabs> = Mutex::new(Slabs { by_id: BTreeMap::new(), next: 0, leases: 0, leased: 0 });

fn slabs() -> std::sync::MutexGuard<'static, Slabs> {
    SLABS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A structure's range of a [`Slab`]: its bytes are free again when its last holder drops it.
/// The holders are the structure and every top level built while the structure was alive
/// ([`Holds`]), with the lists that built or bound such a top level until their reset. So a
/// range is another structure's only once no top level that could name the first stands or is
/// in a list not yet run: when the title takes a resource's memory back relative to the last
/// top level that named its structure was not read in the title, so the layer does not rest on
/// it (the positions' copies are held the same way, [`Range`]).
///
/// A slab whose last range is given back leaves [`SLABS`] and its buffer is let go once the
/// submissions in flight have run (`crate::host::retire`).
struct Lease {
    slab: u64,
    at: u64,
    len: u64,
    resource: ID3D12Resource,
    /// The range's card address.
    gpu: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Lease {}

impl Lease {
    /// A range for a structure of `size` bytes: in the first slab with room, else in a new one;
    /// over half a shared slab, a slab of its own. `None` when no buffer could be made (counted).
    fn take(size: u64) -> Option<Lease> {
        let shared = shared_slab_size();
        let (len, whole) = slab_layout(size, shared)?;
        let mut s = slabs();
        let found = if len > shared / 2 {
            None
        } else {
            s.by_id.iter_mut().filter(|(_, slab)| slab.len == shared)
                .find_map(|(&id, slab)| slab.free.take(len).map(|at| (id, at)))
        };
        let (id, at) = match found {
            Some(f) => f,
            None => {
                let (resource, _) = structure_buffer(whole, "ray tracing prebuilt structures", false)?;
                crate::host::name(&resource, || "host ray tracing: prebuilt structures".into());
                // SAFETY: a live buffer.
                let gpu = unsafe { resource.GetGPUVirtualAddress() };
                let mut free = Runs::new(whole);
                let at = free.take(len)?;
                let id = s.next;
                s.next += 1;
                s.by_id.insert(id, Slab { resource, gpu, len: whole, free, used: 0 });
                C[C_SLABS_MADE].fetch_add(1, Ordering::Relaxed);
                (id, at)
            }
        };
        let b = s.by_id.get_mut(&id)?;
        b.used += len;
        let (resource, gpu) = (b.resource.clone(), b.gpu + at);
        s.leases += 1;
        s.leased += len;
        Some(Lease { slab: id, at, len, resource, gpu })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let emptied = {
            let mut s = slabs();
            s.leases -= 1;
            s.leased -= self.len;
            match s.by_id.get_mut(&self.slab) {
                Some(b) => {
                    b.free.give(self.at, self.len);
                    b.used -= self.len;
                    if b.used == 0 { s.by_id.remove(&self.slab) } else { None }
                }
                None => None,
            }
        };
        if let Some(b) = emptied {
            C[C_SLABS_RELEASED].fetch_add(1, Ordering::Relaxed);
            crate::host::retire_as(crate::host::Retiring::RtPrebuilt, b.len, b.resource);
        }
    }
}

/// The slabs now: (leases, their bytes, slabs, their bytes, slabs of one structure each).
#[cfg(feature = "diagnostics")]
fn slab_counts() -> (u64, u64, usize, u64, usize) {
    let s = slabs();
    let shared = shared_slab_size();
    let own = s.by_id.values().filter(|b| b.len != shared).count();
    (s.leases, s.leased, s.by_id.len(), s.by_id.values().map(|b| b.len).sum(), own)
}

// ---- the title's structure memory ----
//
// Lock order: the title's arena lock (taken inside its size and owns entries, `crate::bvh`)
// is never taken while a lock of this module is held; [`BLOCKS`] is taken alone, or before
// [`MAP`]'s ([`range_at`] lets it go first; [`freed`] takes them one after the other); the
// slabs' lock ([`SLABS`]) is held while a structure buffer is made, which takes no other lock
// of this module. A structure dropped under [`MAP`]'s lock gives its range back ([`SLABS`], the
// positions' pool): those are taken after [`MAP`]'s there and never before it. The reserved
// buffers' lock (`crate::sparse`) comes after every lock of this module: a span is taken or
// dropped under any of them or none (a record, a range, what a top level holds or a heap slot
// shows dropped under its lock; [`placed`] takes one with [`BLOCKS`] let go), and that module
// takes none of this one's.

/// A block of structure memory the title asked for (`xmem_alloc_wc_256_or_break`): a host
/// buffer in the structures' state, named by its card address ([`BLOCKS`]). It is a reserved
/// buffer ([`Sparse`], chunks of [`BLOCK_CHUNK`]) mapped where structures lie ([`placed`]):
/// the title sizes the arena's block for all it may hold and a top level's for its capacity,
/// not its instance count, and a structure in it is named by its address there. Where a
/// reserved buffer cannot be made the block is made whole.
struct Block {
    resource: ID3D12Resource,
    /// The reserved buffer it is; `None` for a block made whole.
    sparse: Option<Arc<Sparse>>,
    /// The size the title asked for.
    len: u64,
    /// The buffer's bytes (the size on D3D12's or a heap piece's step, or on a reserved
    /// buffer's chunk).
    width: u64,
    /// The title's arena lies over it (seen when a build or copy was given a range of it).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    arena: bool,
}

/// The blocks alive by card address, and the addresses of blocks the title's own function made
/// where no buffer could be made (title memory: no structure is built there, and their free is
/// the title's).
struct Blocks {
    by_gpu: BTreeMap<u64, Block>,
    title: BTreeSet<u64>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Blocks {}

static BLOCKS: Mutex<Blocks> = Mutex::new(Blocks { by_gpu: BTreeMap::new(), title: BTreeSet::new() });

fn blocks() -> std::sync::MutexGuard<'static, Blocks> {
    BLOCKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Buffers made one after another that met streamed memory's range, at most, before the
/// making is given up (a block or slab then has no buffer).
const ASIDE_MOST: usize = 16;

/// A device-local buffer of `size` bytes in the structures' state (`what` it is for, as
/// [`buffer`] logs it) whose card range does not meet the address range of streamed memory
/// (`crate::pager::meets_window`): one that does is kept aside until another is made, then
/// released (never named by anything, it goes at once), so that the next is not the same
/// range again. A structure in such a buffer is named by its card address, a prebuilt one by
/// its address in streamed memory: so no name is both, and the title's window test on a top
/// level's view address (`xmem_bvh_tlas_srv_init_q`, which rebases an address inside window
/// A) is never true. With `reserved`, a reserved buffer ([`Sparse`], chunks of
/// [`BLOCK_CHUNK`]; its card range is its whole size, and one set aside costs no memory) where
/// one can be made, else a whole one. `None` when no buffer could be made, or every one tried
/// met the range.
fn structure_buffer(size: u64, what: &'static str, reserved: bool) -> Option<(ID3D12Resource, Option<Arc<Sparse>>)> {
    const STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE;
    let mut aside = Vec::new();
    loop {
        let sparse = if reserved { Sparse::new(size, BLOCK_CHUNK, STATE, Class::Structures) } else { None };
        let made = match sparse {
            Some(s) => {
                crate::host::note_buffer(what, s.resource(), size);
                (s.resource().clone(), Some(s))
            }
            None => {
                if reserved {
                    crate::sparse::whole(Class::Structures);
                }
                // The prebuilt structures' slabs live long and go whole when their last
                // structure does (once compacted ones leave them, [`compact_prebuilt`]):
                // committed, so their memory is the card's again, not a free piece in a heap
                // that frame buffers keep.
                let compacts = compact_prebuilt_on() || crate::relief::compact_on_pressure();
                let b = if !reserved && compacts {
                    committed(size, STATE, what)
                } else if !reserved && size == shared_slab_size() && own_prebuilt_slabs() {
                    committed(size, STATE, what).or_else(|| buffer(size, STATE, what))
                } else {
                    buffer(size, STATE, what)
                };
                (b?, None)
            }
        };
        // SAFETY: a live buffer.
        let (gpu, width) = unsafe { (made.0.GetGPUVirtualAddress(), made.0.GetDesc().Width) };
        if !crate::pager::meets_window(gpu, width) {
            return Some(made);
        }
        C[C_ASIDE].fetch_add(1, Ordering::Relaxed);
        if aside.len() >= ASIDE_MOST {
            tracing::warn!(
                tries = ASIDE_MOST + 1,
                size,
                "host ray tracing: every structure buffer made met streamed memory's address range; none is made"
            );
            return None;
        }
        aside.push(made);
    }
}

/// Give each small prebuilt RT slab its own backing so that it cannot pin a partly
/// empty frame-buffer heap after the rest of the scene is released (Vodka #971).
fn own_prebuilt_slabs() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool_opt_in(&ON, "LARP_RT_OWN_SLABS", "keep small prebuilt ray tracing slabs out of the common heaps")
}

/// In place of `xmem_alloc_wc_256_or_break(size)`: a host buffer of `size` bytes in the
/// structures' state ([`structure_buffer`]), and its card address, the name the title uses for
/// the block from now on. The title's own function (`title`) makes it without host ray tracing
/// ([`ready`]), and where no buffer could be made: rather than a null the title breaks on,
/// title memory, in which every build is then refused as in no block of ours (counted, said
/// once), and whose free is the title's.
pub(crate) fn block(size: u64, title: impl FnOnce(u64) -> u64) -> u64 {
    if ready().is_none() {
        return title(size);
    }
    let Some((resource, sparse)) = structure_buffer(size, "ray tracing structure memory", true) else {
        C[C_BLOCKS_TITLE].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                size,
                "host ray tracing: no buffer for a block of the title's structure memory; the title's function makes it \
                 in title memory, and no structure is built in it"
            );
        });
        let at = title(size);
        if at != 0 {
            blocks().title.insert(at);
        }
        return at;
    };
    crate::host::name(&resource, || format!("host ray tracing: structure memory, {size} bytes"));
    // SAFETY: a live buffer.
    let (gpu, width) = unsafe { (resource.GetGPUVirtualAddress(), resource.GetDesc().Width) };
    blocks().by_gpu.insert(gpu, Block { resource, sparse, len: size, width, arena: false });
    C[C_BLOCKS_MADE].fetch_add(1, Ordering::Relaxed);
    tracing::trace!(at = format_args!("{gpu:#x}"), size, "host ray tracing: a block of the title's structure memory made");
    gpu
}

/// In place of `xmem_free_bvh(at)`: what the title gives back. True: the title's own function
/// runs after (it gives the address to the arena or the write-combined heap).
///
/// - A range the title's arena handed out (its owns entry, then its size entry not 0): the
///   record there ends, and the arena has the range back by the title's own free.
/// - A block of ours: the records in it end and its buffer is released once the submissions in
///   flight have run (`crate::host::retire`; a list or top level holding it keeps it until
///   then). The arena's block has the address of the first range the arena can hand out: the
///   arena's size entry tells them apart, 0 for its base when nothing is handed out there,
///   which is so whenever the title frees the block (at a re-creation after everything was
///   evicted, while the old arena is current; at the device's end, with the arena gone).
/// - A block the title's function made (no buffer): the title's.
/// - Anything else (no caller was found to pass one: a prebuilt entry's +0x20 is freed only
///   when the write-combined heap owns it, `xmem_bvh_deferred_free_list_flush_q`): counted,
///   its record (if any) ends, and the title's function does what it does with it.
///
/// Without host ray tracing nothing here was made, and the title's function runs.
pub(crate) fn freed(at: u64) -> bool {
    if at == 0 || made().is_none() {
        return true;
    }
    // The title's arena first: its entries take a lock of the title's.
    if crate::bvh::in_arena(at) && crate::bvh::handed_out(at) != 0 {
        end_at(at);
        arrays_end(at, 1);
        return true;
    }
    let (block, title) = {
        let mut b = blocks();
        match b.by_gpu.remove(&at) {
            Some(block) => (Some(block), false),
            None => (None, b.title.remove(&at)),
        }
    };
    if let Some(block) = block {
        let ended_here: Vec<(u64, Structure)> = {
            let mut m = map();
            m.as_mut().map_or_else(Vec::new, |m| {
                let names: Vec<u64> = m.range(at..at + block.len).map(|(&a, _)| a).collect();
                names.into_iter().filter_map(|a| gone(m, a).map(|s| (a, s))).collect()
            })
        };
        for (name, s) in ended_here {
            ended(name, Some(s));
        }
        arrays_end(at, block.len);
        C[C_BLOCKS_RELEASED].fetch_add(1, Ordering::Relaxed);
        // (a reserved block's memory goes once no span of it is left either)
        crate::host::retire_as(crate::host::Retiring::RtStructure, block.width, (block.resource, block.sparse));
        return false;
    }
    if !title {
        C[C_FREED_NEITHER].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                at = format_args!("{at:#x}"),
                "host ray tracing: the title frees structure memory at an address that is neither a range its arena \
                 handed out nor a block; the title's function frees it (the first 8 are said)"
            );
        }
        end_at(at);
        arrays_end(at, 1);
    }
    true
}

/// The block a structure the title allocated at `dest` lies in, and the size of the range the
/// title gave it: the arena's size entry for an address in the arena's block (0 for one it did
/// not hand out), the block's size for a block's own address, else 0; with the block's
/// reserved buffer and `dest`'s offset in it. `None`: in no block of ours. Calls the arena's
/// entries, which take a lock of the title's: with no lock of the layer held.
#[allow(clippy::type_complexity)]
fn range_at(dest: u64) -> Option<(ID3D12Resource, u64, Option<(Arc<Sparse>, u64)>)> {
    let in_arena = crate::bvh::in_arena(dest);
    let handed = if in_arena { crate::bvh::handed_out(dest) } else { 0 };
    let mut b = blocks();
    let (&base, block) = b.by_gpu.range_mut(..=dest).next_back()?;
    if dest >= base + block.len {
        return None;
    }
    let range = if in_arena {
        block.arena = true;
        handed
    } else if dest == base {
        block.len
    } else {
        0
    };
    Some((block.resource.clone(), range, block.sparse.clone().map(|s| (s, dest - base))))
}

/// Where a build or copy of the title's at `dest` goes: its block's buffer, when the host's
/// size `need` fits the range the title gave it ([`range_at`]), with the span of its `need`
/// bytes in a reserved block: taken here, so that they are mapped before the list that writes
/// them runs (a chunk is mapped before the first build into it: mapping a tile into an
/// acceleration structure invalidates its contents). Else refused, counted, and the record at
/// `dest` ends (the title's structure there is not built); refused too where no heap memory can
/// be had for the span (counted by `crate::sparse`). `what`: the kind of call, for the line.
/// With the block and the span, the range itself: a build is checked against it again where it
/// is recorded ([`build_room`]), with no lock of the title's taken there.
fn placed(
    dest: u64,
    need: u64,
    what: &'static str,
) -> Option<(ID3D12Resource, Option<Arc<Span>>, u64)> {
    let refuse = |why: Option<usize>| {
        if let Some(why) = why {
            C[why].fetch_add(1, Ordering::Relaxed);
        }
        map().as_mut().and_then(|m| gone(m, dest));
        None
    };
    match range_at(dest) {
        None | Some((_, 0, _)) => refuse(Some(C_UNPLACED)),
        Some((_, range, _)) if need > range => {
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::warn!(
                    at = format_args!("{dest:#x}"),
                    host = need,
                    range,
                    what,
                    "host ray tracing: a structure's host size is larger than the range the title gave it; refused \
                     (the first 8 are said)"
                );
            }
            refuse(Some(C_LARGER))
        }
        Some((block, range, None)) => Some((block, None, range)),
        Some((block, range, Some((sparse, at)))) => match sparse.span(at, need) {
            Some(span) => Some((block, Some(Arc::new(span)), range)),
            None => refuse(None),
        },
    }
}

/// Streamed memory's range `[base, base + len)` was reserved (`crate::pager::open`): a
/// structure buffer made before it, whose card range meets it, is counted and said (none is
/// expected: the title makes its structure memory after its pager's).
pub(crate) fn window_opened(base: u64, len: u64) {
    let meets = |gpu: u64, width: u64| gpu < base + len && base < gpu + width;
    let blocks = blocks().by_gpu.iter().filter(|(g, b)| meets(**g, b.width)).count();
    let slabs = slabs().by_id.values().filter(|b| meets(b.gpu, b.len)).count();
    let n = (blocks + slabs) as u64;
    if n > 0 {
        MET_AT_OPEN.fetch_add(n, Ordering::Relaxed);
        tracing::warn!(
            n,
            "host ray tracing: structure buffers made before streamed memory's range was reserved meet it"
        );
    }
}

/// The blocks alive: (the arena's: blocks, bytes; the others': blocks, bytes).
#[cfg(feature = "diagnostics")]
fn block_counts() -> (u64, u64, u64, u64) {
    let b = blocks();
    let (arena, other): (Vec<&Block>, Vec<&Block>) = b.by_gpu.values().partition(|b| b.arena);
    let bytes = |v: &[&Block]| v.iter().map(|b| b.width).sum::<u64>();
    (arena.len() as u64, bytes(&arena), other.len() as u64, bytes(&other))
}

// ---- heap slots ----
//
// Title view-heap slots that hold a structure view show, at the same host index, the host top
// level at that view's address: for programs that pick their structure from the heap by an
// index they read from memory. A top level's name is its card address and never changes, so
// a slot shows our empty top level until the first build there has run. Later in-place
// builds change what the slot keeps once their own submission finishes ([`Remake`]).

/// A top level, as a heap slot shows it and keeps it: its storage and bottom levels.
struct Shown {
    resource: ID3D12Resource,
    gpu: u64,
    // A slot snapshot owns these dependencies for every list that uses it.
    _lease: Option<Arc<Lease>>,
    _span: Option<Arc<Span>>,
    _holds: Option<Arc<Holds>>,
}

struct Slot {
    title: u64,
    write: u64,
    /// A null view if made before [`Ready`].
    shown: Option<Arc<Shown>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BuildStamp {
    generation: u64,
    submitted: u64,
}

impl BuildStamp {
    fn is_current(self, generation: Option<u64>, previous: Option<Self>) -> bool {
        generation == Some(self.generation) && previous.is_none_or(|stamp| stamp < self)
    }
}

struct Published {
    stamp: BuildStamp,
    shown: Arc<Shown>,
}

#[derive(Default)]
struct Slots {
    by_handle: HashMap<u64, Slot>,
    writes: u64,
    /// By title address, the newest top level whose submission has finished.
    built: HashMap<u64, Published>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Slots {}

static HEAP_SLOTS: Mutex<Option<Slots>> = Mutex::new(None);

fn heap_slots() -> std::sync::MutexGuard<'static, Option<Slots>> {
    HEAP_SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts: remakes retired (at a build's submission), remakes run (when it finished), slots made
/// while the host side was not ready, dispatches of programs that read heap structures, those
/// dispatched while no slot showed a structure.
const H_RETIRED: usize = 0;
const H_RUN: usize = 1;
const H_UNREADY: usize = 2;
const H_DISPATCHES: usize = 3;
const H_NONE_SHOWN: usize = 4;
static H: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Makes the host slot at `at` for the title slot `handle`, which holds a structure view of the
/// top level at `title`: a structure view of the newest top level built there, else of our empty
/// one. What the slot keeps; `None` before [`Ready`] is made (the slot is made null, and made
/// again at the first bind of a program that reads it).
pub(crate) fn show(handle: u64, title: u64, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<ID3D12Resource> {
    let mut slots = heap_slots();
    let s = slots.get_or_insert_with(Slots::default);
    let shown = s.built.get(&title).map(|built| built.shown.clone()).or_else(|| {
        made().map(|r| Arc::new(Shown {
            resource: r.empty.clone(),
            gpu: r.empty_gpu,
            _lease: None,
            _span: None,
            _holds: None,
        }))
    });
    s.writes += 1;
    let write = s.writes;
    let Some(shown) = shown else {
        H[H_UNREADY].fetch_add(1, Ordering::Relaxed);
        let old = s.by_handle.insert(handle, Slot { title, write, shown: None });
        drop(slots);
        if let Some(old) = old.and_then(|slot| slot.shown) {
            crate::host::retire_as(crate::host::Retiring::RtStructure, 0, old);
        }
        return None;
    };
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: shown.gpu },
        },
    };
    let host = host()?;
    // SAFETY: a slot of our heap; a structure view names no resource.
    unsafe { host.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), at) };
    crate::shows::wrote(at, None, "as a structure's view");
    let resource = shown.resource.clone();
    // What it showed before goes once the submissions running now have finished.
    let old = s.by_handle.insert(handle, Slot { title, write, shown: Some(shown) });
    drop(slots);
    if let Some(old) = old.and_then(|slot| slot.shown) {
        crate::host::retire_as(crate::host::Retiring::RtStructure, 0, old);
    }
    Some(resource)
}

/// Register publication at submission, including in-place rebuilds. Recording
/// alone does not let a slot give up the BLASes that the card can still trace.
fn shown_built(l: &HostList, dest: u64, generation: u64, shown: Arc<Shown>) {
    l.defer_host(move || {
        // The host runs submission steps in order under its submission lock.
        static SUBMITTED: AtomicU64 = AtomicU64::new(1);
        let submitted = SUBMITTED.fetch_add(1, Ordering::Relaxed);
        H[H_RETIRED].fetch_add(1, Ordering::Relaxed);
        let stamp = BuildStamp { generation, submitted };
        crate::host::retire(Remake { dest, stamp, shown: shown.clone() });
    });
}

/// Dropped once the submission building a top level has finished.
struct Remake {
    dest: u64,
    stamp: BuildStamp,
    shown: Arc<Shown>,
}

impl Drop for Remake {
    fn drop(&mut self) {
        H[H_RUN].fetch_add(1, Ordering::Relaxed);
        let mut remakes = Vec::new();
        let mut retired = Vec::new();
        {
            // Keep the map read-locked through publication so free/reuse cannot
            // slip between validating the generation and changing the slots.
            let map = map_read();
            let generation = map.as_ref().and_then(|m| m.get(&self.dest)).filter(|s| s.top).map(|s| s.generation);
            let mut slots = heap_slots();
            let slots = slots.get_or_insert_with(Slots::default);
            let previous = slots.built.get(&self.dest).map(|built| built.stamp);
            if !self.stamp.is_current(generation, previous) {
                return;
            }
            let published = Published { stamp: self.stamp, shown: self.shown.clone() };
            if let Some(old) = slots.built.insert(self.dest, published) {
                retired.push(old.shown);
            }
            for (&handle, slot) in &mut slots.by_handle {
                if slot.title != self.dest {
                    continue;
                }
                if let Some(now) = &mut slot.shown
                    && now.gpu == self.shown.gpu
                    && now.resource.as_raw() == self.shown.resource.as_raw()
                {
                    // The descriptor still points at the same bytes.
                    retired.push(std::mem::replace(now, self.shown.clone()));
                } else {
                    remakes.push((handle, slot.write));
                }
            }
        }
        if !retired.is_empty() {
            crate::host::retire_as(crate::host::Retiring::RtStructure, 0, retired);
        }
        let stale = remakes.into_iter()
            .filter(|&(handle, _)| !crate::descriptor::remake_structure_view(handle, self.dest))
            .collect();
        forget_stale_slots(stale);
    }
}

fn forget_stale_slots(stale: Vec<(u64, u64)>) {
    if stale.is_empty() {
        return;
    }
    let mut retired = Vec::new();
    if let Some(slots) = heap_slots().as_mut() {
        for (handle, write) in stale {
            if slots.by_handle.get(&handle).is_some_and(|slot| slot.write == write)
                && let Some(old) = slots.by_handle.remove(&handle).and_then(|slot| slot.shown)
            {
                retired.push(old);
            }
        }
    }
    if !retired.is_empty() {
        crate::host::retire_as(crate::host::Retiring::RtStructure, 0, retired);
    }
}

#[cfg(test)]
#[test]
fn tlas_publication_rejects_freed_reused_and_superseded_builds() {
    let first = BuildStamp { generation: 1, submitted: 3 };
    let later = BuildStamp { generation: 1, submitted: 4 };
    let reused = BuildStamp { generation: 2, submitted: 5 };
    assert!(first.is_current(Some(1), None));
    assert!(later.is_current(Some(1), Some(first)));
    assert!(!first.is_current(None, None));
    assert!(!first.is_current(Some(2), None));
    assert!(!first.is_current(Some(1), Some(later)));
    assert!(!later.is_current(Some(1), Some(later)));
    assert!(reused.is_current(Some(2), Some(later)));
}

#[cfg(test)]
#[test]
#[ignore = "requires D3D12; exercises submission and retirement without a title"]
fn tlas_heap_keeps_its_published_snapshot_until_rebuild_finishes() {
    let host = host().unwrap();
    let resource = buffer(4096, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "TLAS publication test").unwrap();
    // SAFETY: a live buffer. This test publishes metadata without issuing a DXR build.
    let dest = unsafe { resource.GetGPUVirtualAddress() };
    let generation = top_generation(None);
    let snapshot = || {
        Arc::new(Shown { resource: resource.clone(), gpu: dest, _lease: None, _span: None, _holds: None })
    };
    let published = || {
        heap_slots().as_ref()?.built.get(&dest).map(|built| built.shown.clone())
    };
    put(
        map().get_or_insert_with(BTreeMap::new),
        dest,
        Structure {
            resource: resource.clone(),
            gpu: dest,
            size: 4096,
            lease: None,
            span: None,
            top: true,
            generation,
            updatable: false,
            build_flags: 0,
            geom_sig: 0,
            holds: None,
            range: None,
            ranges: None,
            compactable: false,
            compacted: None,
            updated: None,
            indices: None,
            omm_arrays: Vec::new(),
            compacting: std::sync::Weak::new(),
            omms: None,
        },
    );

    let build = host.new_list().unwrap();
    let first = snapshot();
    shown_built(&build, dest, generation, first.clone());
    assert!(published().is_none());
    build.close();
    host.execute(&[&build]);
    assert!(Arc::ptr_eq(&published().unwrap(), &first));

    let handle = 1;
    heap_slots().as_mut().unwrap().by_handle.insert(
        handle,
        Slot { title: dest, write: 1, shown: Some(first.clone()) },
    );
    let in_slot = || heap_slots().as_ref().and_then(|slots| slots.by_handle.get(&handle)?.shown.clone());
    let abandoned = host.new_list().unwrap();
    shown_built(&abandoned, dest, generation, snapshot());
    abandoned.close();
    abandoned.release();
    assert!(Arc::ptr_eq(&published().unwrap(), &first));

    let rebuild = host.new_list().unwrap();
    let update = snapshot();
    shown_built(&rebuild, dest, generation, update.clone());
    assert!(Arc::ptr_eq(&published().unwrap(), &first));
    assert!(Arc::ptr_eq(&in_slot().unwrap(), &first));
    rebuild.close();
    host.execute(&[&rebuild]);
    assert!(Arc::ptr_eq(&published().unwrap(), &update));
    assert!(Arc::ptr_eq(&in_slot().unwrap(), &update));

    forget_stale_slots(vec![(handle, 0)]);
    assert!(in_slot().is_some());
    forget_stale_slots(vec![(handle, 1)]);
    assert!(in_slot().is_none());
    end_at(dest);
    assert!(published().is_none());
}

/// At a bind of a program that picks structures from the view heap (`shader_replace`, a
/// `.views` file's `heap` line) on `list`: the slots made before the host side was ready are
/// made, and the list keeps what every slot shows and the structure at its title address now
/// (an in-place rebuild changes what a top level holds). False before [`Ready`] is made: the
/// dispatch is dropped (counted for `hash`).
pub(crate) fn heap_structures(list: &HostList, hash: &str) -> Result<(), Dropped> {
    if made().is_none() {
        count(hash, P_DROPPED);
        return Err(Dropped::Unready);
    }
    if rt_held() {
        count(hash, P_DROPPED);
        return Err(Dropped::Held);
    }
    list.note_rt_read();
    H[H_DISPATCHES].fetch_add(1, Ordering::Relaxed);
    // A slot the title wrote with another view since is let go of here.
    let entries: Vec<(u64, u64, u64)> = heap_slots()
        .as_ref()
        .map(|s| s.by_handle.iter().map(|(&h, slot)| (h, slot.title, slot.write)).collect())
        .unwrap_or_default();
    // Read the title slots outside the RT lock, and leave any slot registered
    // again while we checked it alone.
    let stale: Vec<_> = entries.into_iter()
        .filter(|&(h, t, _)| crate::descriptor::structure_view_at(h) != Some(t))
        .map(|(handle, _, write)| (handle, write))
        .collect();
    forget_stale_slots(stale);
    let unmade: Vec<(u64, u64)> = heap_slots().as_ref().map(|s| {
        s.by_handle.iter().filter(|(_, slot)| slot.shown.is_none()).map(|(&h, slot)| (h, slot.title)).collect()
    }).unwrap_or_default();
    for (handle, title) in unmade {
        let _ = crate::descriptor::remake_structure_view(handle, title);
    }
    let mut titles: Vec<u64> = Vec::new();
    let mut shown = 0usize;
    if let Some(s) = heap_slots().as_ref() {
        for slot in s.by_handle.values() {
            if let Some(now) = &slot.shown {
                shown += 1;
                if list.first(Arc::as_ptr(now) as usize) {
                    list.hold(Box::new(now.clone()));
                }
            }
            if !titles.contains(&slot.title) {
                titles.push(slot.title);
            }
        }
    }
    if let Some(m) = map_read().as_ref() {
        for title in &titles {
            if let Some(s) = m.get(title).filter(|s| s.top) {
                list.keep(&s.resource);
                keep_lease(list, &s.lease);
                keep_span(list, &s.span);
                if let Some(holds) = &s.holds {
                    keep_holds(list, holds);
                }
            }
        }
    }
    if shown == 0 {
        H[H_NONE_SHOWN].fetch_add(1, Ordering::Relaxed);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                hash,
                "host ray tracing: a program that picks structures from the view heap is dispatched while no heap slot \
                 shows a structure: a slot its records name holds no structure view of the layer's"
            );
        });
    }
    Ok(())
}

/// The slots showing a host top level and the empty one, and the [`H`] counts.
#[cfg(feature = "diagnostics")]
fn heap_counts() -> [u64; 7] {
    let (mut host, mut empty) = (0u64, 0u64);
    let empty_gpu = made().map(|r| r.empty_gpu);
    if let Some(s) = heap_slots().as_ref() {
        for slot in s.by_handle.values() {
            match &slot.shown {
                Some(n) if Some(n.gpu) == empty_gpu => empty += 1,
                Some(_) => host += 1,
                None => {}
            }
        }
    }
    let h = |i: usize| H[i].load(Ordering::Relaxed);
    [host, empty, h(H_RETIRED), h(H_RUN), h(H_UNREADY), h(H_DISPATCHES), h(H_NONE_SHOWN)]
}

/// The pool's address ([`SLOT_POOL`]); `None` before [`Ready`] is made.
pub(crate) fn pool() -> Option<u64> {
    Some(made()?.copies.gpu)
}

/// The host address of the sites' counters (`larp_shader::emit::sites::SLOT_RT_COUNTS`).
pub(crate) fn counters() -> Option<u64> {
    made().map(|r| r.counts_gpu)
}

/// A listed program bound with its walks (its translation without queries).
pub(crate) fn walks_bound(hash: &str) {
    count(hash, P_WALKS_BOUND);
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|h| h == hash) {
        said.push(hash.to_owned());
        tracing::warn!(hash, "host ray tracing: a program with query sites runs with its walks (its translation says why)");
    }
}

/// A program that reads title memory by address and traces no host structure is bound for a
/// dispatch: one of the title's programs with a node test that is neither in the site table
/// nor replaced, whose walks read title memory where nothing
/// builds a structure. The first of each program is said once; diagnostics builds count the
/// dispatches by program for the report. False: the dispatch is dropped ([`skip_unbuilt`]).
pub(crate) fn walks_unbuilt(hash: &str) -> bool {
    if skip_unbuilt() {
        said_skipped(hash, "its walks of the console's structures, which nothing builds");
        return false;
    }
    {
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.iter().any(|h| h == hash) {
            said.push(hash.to_owned());
            tracing::warn!(
                hash,
                "host ray tracing: a program runs with its walks of the console's structures, which nothing builds"
            );
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        let mut u = UNBUILT.lock().unwrap_or_else(|e| e.into_inner());
        match u.iter_mut().find(|e| e.0 == hash) {
            Some(e) => e.1 += 1,
            None => u.push((hash.to_owned(), 1)),
        }
    }
    true
}

/// Whether a dispatch of a program that walks the console's structures, which nothing builds,
/// is dropped: on AMD GPUs, unless `LARP_KEEP_UNBUILT_WALKS=1`. Its walks follow addresses
/// out of title memory no structure was built in; on an RX 6800 the ray binning pass
/// `6d7fe7745ab9c6d8` faulted at such an address (DRED: no title memory copy there) one to
/// two seconds after it first ran, in all five runs that ran it (2026-12-11). On NVIDIA the
/// two runs that ran it stayed up, so it is kept there.
pub(crate) fn drop_unbuilt_walks() -> bool {
    static DROP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DROP.get_or_init(|| {
        let keep = std::env::var_os("LARP_KEEP_UNBUILT_WALKS").is_some_and(|v| v == "1");
        let amd = crate::host::host().is_some_and(|h| h.is_amd());
        if amd {
            tracing::info!(
                kept = keep,
                "host ray tracing: on AMD, dispatches of programs that walk the console's structures, \
                 which nothing builds, are dropped (LARP_KEEP_UNBUILT_WALKS=1 keeps them)"
            );
        }
        drops_unbuilt_walks(amd, keep)
    })
}

/// [`drop_unbuilt_walks`]'s rule: on AMD, unless kept.
fn drops_unbuilt_walks(amd: bool, keep: bool) -> bool {
    amd && !keep
}

#[cfg(test)]
mod unbuilt_walks_tests {
    #[test]
    fn unbuilt_walks_are_dropped_on_amd_only_unless_kept() {
        assert!(super::drops_unbuilt_walks(true, false));
        assert!(!super::drops_unbuilt_walks(true, true));
        assert!(!super::drops_unbuilt_walks(false, false));
        assert!(!super::drops_unbuilt_walks(false, true));
    }
}

/// [`walks_unbuilt`]'s dispatches since the last report: program, count.
#[cfg(feature = "diagnostics")]
static UNBUILT: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

// ---- the hooks ----

/// Reads a `T` of title memory (VEH-guarded in-place copy first to avoid
/// `ReadProcessMemory` kernel transitions in hot RT build jobs).
#[inline]
fn read<T: Copy + Default>(at: u64) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes; `copy_known` is VEH-guarded.
    if crate::safecopy::copy_known(at as *const u8, (&raw mut v).cast::<u8>(), size_of::<T>()) {
        return Some(v);
    }
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    crate::host::read_into(at as *const u8, bytes).then_some(v)
}

/// Read a small, live builder input (a packed index header or its block
/// records). A fault can partially fill the destination. Only consume it
/// after a complete copy or a successful kernel retry.
pub(crate) fn read_builder_bytes(at: u64, bytes: &mut [u8]) -> bool {
    if at == 0 || at.checked_add(bytes.len() as u64).is_none() {
        return false;
    }
    crate::safecopy::copy_known(at as *const u8, bytes.as_mut_ptr(), bytes.len())
        || crate::host::read_into(at as *const u8, bytes)
}

/// One structure of a call, as the host builds it.
#[derive(Clone)]
struct Job {
    dest: u64,
    top: bool,
    flags: u32,
    count: u32,
    /// Bottom level: the geometry descriptions (host addresses).
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    /// Bottom level: `(geometry_index, title_vb, is_quantised, title_stride)` for OMM matching.
    omm_geoms: Vec<(usize, u64, bool, u32)>,
    /// Bottom level: packed index buffers to decode (geometry, source, triangles, corner swap, ib bytes).
    decodes: Vec<(usize, (u64, u64), u32, bool, u32)>,
    /// Byte offsets in the call's or kept buffer for each entry in `decodes`.
    decode_offsets: Vec<u64>,
    /// Whether each entry in `decodes` needs its own dispatch (false when it reuses a prior one).
    decode_dispatch: Vec<bool>,
    /// Bottom level: its decoded indices kept for its updates ([`Kept`]): an update's taken from
    /// the structure it updates in place of [`decodes`](Job::decodes), a full build's made by it.
    kept: Option<Arc<Kept>>,
    /// Bottom level: quantised positions (vertex format 16) to decode (geometry, source of the
    /// header and vertices, vertices, stride).
    positions: Vec<(usize, (u64, u64), u32, u32)>,
    /// Bottom level: each geometry's 3x4 transform (geometry, title address, its 48 bytes as
    /// read at the call), put in the list's upload memory where the build reads it
    /// ([`place_transforms`]). The title writes a transform only where it makes the record
    /// that holds it (`rt_MakeBvhRecord_Prebuild`, `rt_make_blob_bvh_record`,
    /// `rt_bvh_record_copy`), before it hands the record to the call, in memory of the
    /// coherent heap no object holds; nothing on the GPU but the builder reads it.
    transforms: Vec<(usize, u64, [u32; 12])>,
    /// Top level: the title's instance array (host address, its bias from 16 bytes).
    instances: Option<(u64, u32)>,
    /// Top level: its instance array's range ([`instance_array`]).
    array: Option<Arc<Range>>,
    /// The host's sizes of the structure, built in full ([`size_job`]).
    info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    /// A build's: the [`Block`] its destination lies in ([`placed`]). `None` for a rehydrate's
    /// (a prebuilt structure, in a [`Slab`]).
    block: Option<ID3D12Resource>,
    /// A build's in a reserved block: the span of its destination's bytes, and the bytes it was
    /// taken for ([`placed`]).
    span: Option<(Arc<Span>, u64)>,
    /// A build's: the range the title gave its destination, read at the call with the span
    /// ([`placed`]). 0 for a rehydrate's (it has no block).
    range: u64,
    /// A build's: its range of the title's scratch buffer, the host address and the bytes
    /// ([`title_scratch`]). `None` for a rehydrate's: the title gives a rehydrate no scratch,
    /// and the layer's own is used.
    scratch: Option<(u64, u64)>,
    /// Where the title asks for the structure's compacted size (its post-build
    /// descriptions' destinations).
    posts: Vec<u64>,
    /// Top level: the title's instance descriptions as read at the call, for the report.
    #[cfg(feature = "diagnostics")]
    described: Vec<[u32; 16]>,
    /// Bottom level: where each geometry's triangles are in title memory, for the report.
    #[cfg(feature = "diagnostics")]
    sources: Vec<Source>,
}

/// In place of the DLL's `BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`:
/// the title's asks for compacted sizes (the descriptions' post-build information) are
/// answered from the host structures.
///
/// Each structure is built at its destination, in the block of the title's structure memory
/// it lies in, when its host size fits the range the title gave it ([`placed`], decided here,
/// where no lock of the layer is held: the arena's entries take a lock of the title's), with
/// the scratch the title gave it ([`title_scratch`]).
pub(crate) fn built(list: usize, count: u32, descs: *const u8) {
    let Some(ready) = ready() else { return };
    C[C_CALL_BUILDS].fetch_add(1, Ordering::Relaxed);
    let count = u64::from(count.min(4096));
    // Every description's scratch address (+0x28): each build's range ends where the next of
    // the call begins.
    let scratches: Vec<u64> = (0..count).map(|i| read::<u64>(descs as u64 + i * 80 + 0x28).unwrap_or(0)).collect();
    let mut jobs = Vec::new();
    for i in 0..count {
        let d = descs as u64 + i * 80;
        let Some(dest) = read::<u64>(d).filter(|&a| a != 0) else { continue };
        let posts = post_asks(d);
        if let Some(mut job) = job(dest, d + 8) {
            job.posts = posts;
            size_job(ready, &mut job);
            // An update writes where its source stands and needs the source's bytes (D3D12: "the
            // memory requirement for the output acceleration structure is the same as in the
            // input"), not a full build's: the title updates a compacted structure in the range
            // it allocated at the compacted size. An update with no structure to update is made
            // a full build ([`record_jobs`]) and needs a full build's.
            let standing = (job.flags & 0x20 != 0)
                .then(|| map_read().as_ref().and_then(|m| m.get(&dest)).filter(|s| s.top == job.top && s.updatable).map(|s| s.size))
                .flatten();
            // Alternate-frame update of small dynamic structures (`LARP_RT_DYN_BLAS_THROTTLE`, off):
            // one with a structure standing and no compacted-size ask keeps what it has this frame.
            if standing.is_some() && !job.top && job.posts.is_empty() {
                let (_, triangles) = copy_len(&job.geometries);
                if should_throttle_dyn_blas_update(dyn_blas_throttle_on(), crate::frame::current(), dest, triangles) {
                    let skipped = DYN_BLAS_SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
                    DYN_BLAS_SAID.call_once(|| {
                        tracing::info!(skipped, "host ray tracing: an update left out for a frame (LARP_RT_DYN_BLAS_THROTTLE, said once)");
                    });
                    continue;
                }
            }
            let (need, what) = match standing {
                Some(size) => (size, "an update"),
                None if job.flags & 0x20 != 0 => (job.info.ResultDataMaxSizeInBytes, "an update with no structure, a full build"),
                None => (job.info.ResultDataMaxSizeInBytes, "a build"),
            };
            let Some((block, span, range)) = placed(dest, need, what) else { continue };
            let Some(scratch) = title_scratch(dest, scratches[i as usize], &scratches) else { continue };
            job.block = Some(block);
            job.span = span.map(|s| (s, need));
            job.range = range;
            job.scratch = Some(scratch);
            jobs.push(job);
        }
    }
    record(list, jobs, false);
}

/// The scratch the title gave the build of the structure at `dest`: its address `at` in the
/// title's scratch buffer (`rt_BuildBvhBatch_dup` hands each build of a batch the next range
/// of it, on 256 bytes, of the size its prebuild returned, the host's), as the host address
/// of the buffer's copy, and the bytes to the next build's range in the same call (`all`, the
/// call's scratch addresses) or to the buffer's end. The title's buffer is memory the card
/// owns (`gbuf_new_rw_transient`: the alias pool or the write-combined heap), whose copy is a
/// buffer in the card's memory with unordered access that nothing copies in or out
/// (`crate::shadow`, `owned_copy`), kept by the list it is used on; between batches that
/// reuse the buffer the title puts an unordered access barrier, as on the console. Refused,
/// counted (the record at `dest` ends), when the description names no scratch, the address
/// is in no memory the card owns, or its host address is not on 256 bytes.
fn title_scratch(dest: u64, at: u64, all: &[u64]) -> Option<(u64, u64)> {
    let refuse = |why: usize| {
        C[why].fetch_add(1, Ordering::Relaxed);
        map().as_mut().and_then(|m| gone(m, dest));
        None
    };
    if at == 0 {
        return refuse(C_SCRATCH_NONE);
    }
    let Some(copy) = crate::shadow::find(at, 1).filter(|c| c.owned()) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                at = format_args!("{at:#x}"),
                "host ray tracing: a build's scratch is not in memory the card owns; refused"
            );
        });
        return refuse(C_SCRATCH_NOT_OWNED);
    };
    let left = copy.left(at);
    let range = all.iter().filter(|&&s| s > at).min().map_or(left, |&next| (next - at).min(left));
    let gpu = copy.gpu(at);
    // D3D12 wants a build's scratch on 256 bytes; the title's are (its cursor steps by 256 from
    // its buffer's start), so the host's are when the copy begins where the title's buffer does.
    if !gpu.is_multiple_of(256) {
        return refuse(C_SCRATCH_UNALIGNED);
    }
    COPIES.with(|c| c.borrow_mut().push((copy, at, range)));
    Some((gpu, range))
}

/// The compacted-size asks of the 80-byte build description at `d`: its post-build
/// descriptions (count at +0x30, pointer at +0x38; each D3D12's 16 bytes, the destination
/// then the info type). Asks of another type are counted and not answered (the first of each
/// type said once).
fn post_asks(d: u64) -> Vec<u64> {
    let (Some(n), Some(at)) = (read::<u32>(d + 0x30), read::<u64>(d + 0x38)) else { return Vec::new() };
    let mut asks = Vec::new();
    for p in 0..u64::from(n.min(16)) {
        let (Some(dest), Some(kind)) = (read::<u64>(at + p * 16), read::<u32>(at + p * 16 + 8)) else { continue };
        if dest == 0 {
            continue;
        }
        if kind == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE.0 as u32 {
            C[C_POST_ASKED].fetch_add(1, Ordering::Relaxed);
            asks.push(dest);
            continue;
        }
        C[C_POST_OTHER_TYPE].fetch_add(1, Ordering::Relaxed);
        static SAID: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.contains(&kind) {
            said.push(kind);
            tracing::warn!(
                kind,
                dest = format_args!("{dest:#x}"),
                "host ray tracing: the title asks for post-build information of a type other \
                 than the compacted size; not answered"
            );
        }
    }
    asks
}

/// Whether static rehydrated world structures whose dehydrated leaves are all marked opaque
/// get the host's `GEOMETRY_FLAG_OPAQUE` before sizing and building ([`promote_opaque_from_leaves`]),
/// as Allan v50 does (`LARP_RT_LEAF_OPAQUE`). The host trace then skips the any-hit step on those
/// geometries. Off by default: it changes which candidates a trace sees; `1` turns it on.
fn leaf_opaque_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_LEAF_OPAQUE").ok().is_some_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        });
        if on {
            tracing::info!("host ray tracing: leaf-level opaque promotion of rehydrated structures on (LARP_RT_LEAF_OPAQUE)");
        }
        on
    })
}

/// Structures promoted by [`promote_opaque_from_leaves`], and its one line in the log.
static LEAF_OPAQUE_PROMOTED: AtomicU64 = AtomicU64::new(0);
static LEAF_OPAQUE_SAID: std::sync::Once = std::sync::Once::new();
/// A leaf count above this is taken as a header misread.
const LEAF_OPAQUE_MOST_LEAVES: u32 = 1 << 22;

/// Sets the opaque flag on each geometry of `geometries` that `seen[g]` leaves name and none of
/// them (`non_opaque[g]`) is non-opaque; the count of geometries changed.
fn apply_leaf_opaque_flags(geometries: &mut [D3D12_RAYTRACING_GEOMETRY_DESC], seen: &[u32], non_opaque: &[bool]) -> u64 {
    let mut promoted = 0u64;
    for (g, desc) in geometries.iter_mut().enumerate() {
        if desc.Flags.0 & D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE.0 == 0
            && seen.get(g).copied().unwrap_or(0) > 0
            && !non_opaque.get(g).copied().unwrap_or(true)
        {
            desc.Flags = D3D12_RAYTRACING_GEOMETRY_FLAGS(desc.Flags.0 | D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE.0);
            promoted += 1;
        }
    }
    promoted
}

/// Reads the leaves of the dehydrated source of the rehydrate description at `desc` (the `i`th of
/// its call; `cpu` the call's array of header CPU addresses, or 0; the layout [`leaf_flags`] says)
/// and marks the geometries of `job` whose leaves are all opaque as opaque. Does nothing for a
/// top level, a structure with micromaps, an unreadable or taken header, or when anything fails
/// to read: the structure is built as the title's flags say.
fn promote_opaque_from_leaves(job: &mut Job, desc: u64, cpu: u64, i: u64) {
    if !leaf_opaque_on() || job.top || job.geometries.is_empty() || !job.omm_geoms.is_empty() {
        return;
    }
    if job.geometries.iter().all(|g| g.Flags.0 & D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE.0 != 0) {
        return;
    }
    let taken = |at: u64, len: usize| crate::regions::touches_taken(at as usize, len);
    let source = read::<u64>(desc + 0x20).unwrap_or(0);
    let header = if cpu != 0 { read::<u64>(cpu + 8 * i).unwrap_or(0) } else { source };
    if header == 0 || source == 0 || taken(header, 0x38) {
        return;
    }
    let Some(h) = read::<[u32; 14]>(header) else { return };
    let (leaves, base) = (h[3], h[13]);
    if leaves == 0 || leaves > LEAF_OPAQUE_MOST_LEAVES {
        return;
    }
    let geometries = job.geometries.len();
    let mut seen = vec![0u32; geometries];
    let mut non_opaque = vec![false; geometries];
    let mut bytes = Vec::new();
    for g in 0..leaves.div_ceil(2048) {
        let n = (leaves - g * 2048).min(2048) as usize;
        let at = source.wrapping_add(u64::from(base)).wrapping_add(u64::from(g) * 0x20000);
        if taken(at, 4 * n) {
            return;
        }
        bytes.resize(4 * n, 0);
        if !crate::host::read_title(at as *const u8, &mut bytes) {
            return;
        }
        for l in 0..n {
            let geometry = u32::from_le_bytes([bytes[3 * l], bytes[3 * l + 1], bytes[3 * l + 2], 0]) as usize;
            if geometry < geometries {
                seen[geometry] = seen[geometry].saturating_add(1);
                if bytes[3 * n + l] & 1 == 0 {
                    non_opaque[geometry] = true;
                }
            }
        }
    }
    let promoted = apply_leaf_opaque_flags(&mut job.geometries, &seen, &non_opaque);
    if promoted > 0 {
        let total = LEAF_OPAQUE_PROMOTED.fetch_add(promoted, Ordering::Relaxed) + promoted;
        LEAF_OPAQUE_SAID.call_once(|| {
            tracing::info!(promoted = total, "host ray tracing: geometries with all-opaque leaves built as opaque (said once)");
        });
    }
}

/// Whether a dynamic structure's update is left out on alternate frames
/// ([`should_throttle_dyn_blas_update`]), as Allan v52 does (`LARP_RT_DYN_BLAS_THROTTLE`). The
/// structure keeps what it was last built with for that frame. Off by default: a moving mesh's
/// ray tracing lags one frame; `1` turns it on.
fn dyn_blas_throttle_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_DYN_BLAS_THROTTLE").ok().is_some_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        });
        if on {
            tracing::info!("host ray tracing: small dynamic structures updated every other frame (LARP_RT_DYN_BLAS_THROTTLE)");
        }
        on
    })
}

static DYN_BLAS_SKIPPED: AtomicU64 = AtomicU64::new(0);
static DYN_BLAS_SAID: std::sync::Once = std::sync::Once::new();

/// Whether the update of the structure at `dest` (of `triangles`) is left out in `frame`: only
/// with the switch on, after 120 frames, for meshes of at most 4500 triangles (larger ones, the
/// title's characters and vehicles, update every frame), and on one parity of `frame` chosen by
/// the destination, so neighbours alternate.
#[inline]
fn should_throttle_dyn_blas_update(enabled: bool, frame: u64, dest: u64, triangles: u64) -> bool {
    if !enabled || frame < 120 || triangles == 0 || triangles > 4_500 {
        return false;
    }
    (((dest >> 8) ^ frame) & 1) != 0
}

/// In place of the DLL's `RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs,
/// cpu)`: full builds from the descriptions' inputs. Diagnostics builds also count the opaque
/// bits of the dehydrated leaves against the geometries' flags ([`leaf_flags`]).
pub(crate) fn rehydrated(list: usize, count: u32, descs: *const u8, cpu: *const u64) {
    let Some(ready) = ready() else { return };
    C[C_CALL_REHYDRATES].fetch_add(1, Ordering::Relaxed);
    let mut jobs = Vec::new();
    // (the description's index, its address, its destination)
    let dests: Vec<(u64, u64, u64)> = (0..u64::from(count.min(4096)))
        .filter_map(|i| {
            let d = descs as u64 + i * 48;
            read::<u64>(d).filter(|&a| a != 0).map(|dest| (i, d, dest))
        })
        .collect();
    // A rehydrate where a structure stands: the title rehydrates a blob again while its
    // resource is loaded (or names one where its memory was not seen taken back).
    let over = map_read().as_ref().map_or(0, |m| dests.iter().filter(|e| m.contains_key(&e.2)).count());
    C[C_REHYDRATE_OVER].fetch_add(over as u64, Ordering::Relaxed);
    for (i, d, dest) in dests {
        let copy_start = COPIES.with(|c| c.borrow().len());
        if let Some(mut job) = job(dest, d + 8) {
            job.flags &= !0x20;
            // A structure the title does not update is compacted once built ([`compact_prebuilt`]).
            if (compact_prebuilt_on() || crate::relief::marking()) && job.flags & ALLOW_UPDATE == 0 {
                job.flags |= ALLOW_COMPACTION;
            }
            if job.flags & ALLOW_UPDATE == 0 {
                promote_opaque_from_leaves(&mut job, d, cpu as u64, i);
            }
            size_job(ready, &mut job);
            #[cfg(feature = "diagnostics")]
            leaf_flags(&job, d, cpu as u64, i);
            if !job.top && !job.omm_geoms.is_empty() && larp_shader::emit::rt_omm_bake_enabled() {
                // With each range the copy's own number: the job holds addresses in that
                // copy and no hold on it ([`take_deferred_omm_jobs`]).
                let ranges: Vec<(u64, u64, u64)> = COPIES.with(|c| {
                    c.borrow()[copy_start..]
                        .iter()
                        .map(|(copy, at, len)| (*at, *len, copy.id()))
                        .collect()
                });
                remember_deferred_omm(&job, ranges);
            }
            jobs.push(job);
        }
    }
    record(list, jobs, true);
}

/// In place of the DLL's `CopyRaytracingAccelerationStructure(list, dest, source, mode)`: a
/// copy in the compacting mode (D3D12's, 1) of a source built with `ALLOW_COMPACTION`, not kept
/// whole ([`kept_whole`]), whose compacted size the card has written compacts the host
/// structure to that size; any other copy is a clone, counted by why. The copy is made at its
/// destination, in its block, when its size fits the range the title gave it ([`placed`]).
pub(crate) fn copied(list: usize, dest: u64, source: u64, mode: u32) {
    let Some(ready) = ready() else { return };
    const COMPACT: u32 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT.0 as u32;
    C[C_CALL_COPIES].fetch_add(1, Ordering::Relaxed);
    if mode != COMPACT && mode != D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE.0 as u32 {
        C[C_COPY_OTHER_MODE].fetch_add(1, Ordering::Relaxed);
        static SAID: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.contains(&mode) {
            said.push(mode);
            tracing::warn!(
                mode,
                "host ray tracing: a structure copy of a mode other than clone and compact; made as a clone"
            );
        }
    }
    // The compacted size when this copy compacts, read once (the card writes it), and the
    // bytes the copy needs: the map is not held over the title's arena entries ([`placed`]).
    let sized = map_read().as_ref().and_then(|m| m.get(&source)).map(|from| {
        let compact = (mode == COMPACT)
            .then(|| {
                if let Some(why) = AsClone::of(from.compactable, || keeps_whole(from.updatable)) {
                    why.count();
                    return None;
                }
                let n = from.compacted_size();
                if n.is_none() {
                    C[C_COMPACT_UNREAD].fetch_add(1, Ordering::Relaxed);
                }
                n
            })
            .flatten();
        (compact, compact.unwrap_or(from.size))
    });
    let Some((compact, size)) = sized else {
        C[C_COPY_WITHOUT].fetch_add(1, Ordering::Relaxed);
        map().as_mut().and_then(|m| gone(m, dest));
        return;
    };
    // At the destination, in its block, when it fits the range the title gave it.
    let Some((block, span, _)) = placed(dest, size, if compact.is_some() { "a compaction copy" } else { "a copy" }) else {
        return;
    };
    let done = crate::list::with_recording(list as crate::object::This, |l, state| {
        let mut m = map();
        let m = m.get_or_insert_with(BTreeMap::new);
        let Some(from) = m.get(&source) else {
            C[C_COPY_WITHOUT].fetch_add(1, Ordering::Relaxed);
            gone(m, dest);
            return;
        };
        // (rebuilt to take updates since its size was read: not compacted, and too small a
        // range for a clone)
        if compact.is_some() && keeps_whole(from.updatable) {
            gone(m, dest);
            return;
        }
        // D3D12 leaves a copy whose source and destination overlap undefined: two title
        // names may resolve to overlapping card ranges. Refused, and the record at `dest`
        // ends, but for a copy onto its own name, whose structure stays as it is.
        if !disjoint_copy(from.gpu, from.size, dest, size) {
            C[C_COPY_OVERLAP].fetch_add(1, Ordering::Relaxed);
            if dest != source {
                gone(m, dest);
            }
            return;
        }
        let (from_gpu, top, holds) = (from.gpu, from.top, from.holds.clone());
        let (build_flags, geom_sig) = (from.build_flags, from.geom_sig);
        let omm_arrays = from.omm_arrays.clone();
        let omms = from.omms.clone();
        // A compacted structure takes updates as its source did (D3D12 keeps in it what an
        // update needs while ALLOW_UPDATE is set, and an update's output needs its input's
        // bytes: the title updates it in place, in the range of the compacted size) and is not
        // compacted again; a clone keeps the source's flags and compacted size.
        let (updatable, compactable, compacted, updated) = match compact {
            Some(_) => (from.updatable, false, None, None),
            None => (from.updatable, from.compactable, from.compacted.clone(), from.updated.clone()),
        };
        if let Some(n) = compact {
            C[C_COMPACTED].fetch_add(1, Ordering::Relaxed);
            C[C_COMPACTED_FROM].fetch_add(from.size, Ordering::Relaxed);
            C[C_COMPACTED_TO].fetch_add(n, Ordering::Relaxed);
        }
        let (from_resource, from_span) = (from.resource.clone(), from.span.clone());
        let from_indices = from.indices.clone();
        // (a prebuilt source's range: a compaction may take its place before this list runs)
        let from_lease = from.lease.clone();
        let (from_range, ranges) = (from.range.clone(), from.ranges.clone());
        let Ok(l4) = l.list.cast::<ID3D12GraphicsCommandList4>() else {
            gone(m, dest);
            return;
        };
        let (resource, gpu) = (block, dest);
        keep_lease(l, &from.lease);
        // The copy's positions: the destination's own range again where it holds them, else a
        // new one.
        let fits = |s: &Structure| s.range.as_ref().zip(from_range.as_ref()).is_some_and(|(d, f)| d.len >= f.len);
        let range = from_range.as_ref().and_then(|f| {
            let own = m.get(&dest).filter(|s| s.top == top && fits(s)).and_then(|s| s.range.clone());
            own.or_else(|| allocate(f.len, f.triangles, f.array))
        });
        if top && from_range.is_some() && range.is_none() {
            // No room for the instance array: no host structure.
            gone(m, dest);
            return;
        }
        let how = if compact.is_some() {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE
        };
        let copy_positions = from_range.is_some() && range.is_some();
        let (pre_targets, pre_len) = pre_copy_uav_targets(
            &from_resource,
            &resource,
            copy_positions.then_some(&ready.copies._pool),
        );
        let pre_barriers = pre_targets.map(uav_barrier_for);
        l.note_rt_write();
        l.noted_barrier();
        structure_copy_wait(l, crate::barriers::Wait::StructureCopyBefore);
        // SAFETY: an open list; both structures (and the process-lifetime positions pool)
        // live while the list holds them.
        unsafe {
            l4.ResourceBarrier(&pre_barriers[..pre_len]);
            l4.CopyRaytracingAccelerationStructure(gpu, from_gpu, how);
        }
        if let (Some(f), Some(r)) = (&from_range, &range) {
            let copies = &ready.copies;
            copies.copy.bind(l);
            let quads = (f.len / 16) as u32;
            let groups = quads.div_ceil(64).clamp(1, MOST_GROUPS);
            // SAFETY: an open list; the pool lives as long as the process, both ranges while
            // the list holds them.
            unsafe {
                let constants = [f.at as u32, r.at as u32, quads, groups * 64];
                l.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                l.list.SetComputeRootUnorderedAccessView(1, copies.gpu);
                l.list.Dispatch(groups, 1, 1);
            }
            l.hold(Box::new([f.clone(), r.clone()]));
            state.host_compute_lost();
            POS[X_COPIED].fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: an open list; targeted UAV barriers on the written AS (and positions pool if copied).
        unsafe {
            if copy_positions {
                l4.ResourceBarrier(&[uav_barrier_for(&resource), uav_barrier_for(&ready.copies._pool)]);
            } else {
                l4.ResourceBarrier(&[uav_barrier_for(&resource)]);
            }
        }
        structure_copy_wait(l, crate::barriers::Wait::StructureCopyAfter);
        l.keep(&from_resource);
        l.keep(&resource);
        if let Some(lease) = from_lease {
            l.hold(Box::new(lease));
        }
        keep_span(l, &from_span);
        keep_span(l, &span);
        if let Some(holds) = &holds {
            keep_holds(l, holds);
        }
        let generation = if top { top_generation(m.get(&dest)) } else { 0 };
        if top {
            let shown = Arc::new(Shown {
                resource: resource.clone(),
                gpu,
                _lease: None,
                _span: span.clone(),
                _holds: holds.clone(),
            });
            shown_built(l, dest, generation, shown);
        }
        put_on(
            l,
            m,
            dest,
            Structure {
                resource,
                gpu,
                size,
                lease: None,
                span,
                top,
                generation,
                updatable,
                build_flags,
                geom_sig,
                holds,
                range,
                ranges,
                compactable,
                compacted,
                updated,
                indices: from_indices,
                compacting: std::sync::Weak::new(),
                omm_arrays,
                omms,
            },
        );
        if !top {
            crate::rt_omm_bake::move_blas_omms(source, dest);
            crate::rt_omm_bake::move_blas_sources(source, dest);
        }
        C[C_COPIES].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        if top {
            with(&TOPS, |m| {
                if let Some(d) = m.get(&source).cloned() {
                    m.insert(dest, d);
                }
            });
        } else {
            with(&MADE, |m| {
                let geometries = m.get(&source).map(|f| f.geometries.clone()).unwrap_or_default();
                m.insert(dest, Made { how: format!("copied from {source:#x}"), geometries });
            });
        }
    });
    if done.is_none() {
        C[C_NO_LIST].fetch_add(1, Ordering::Relaxed);
    }
}

/// The host form of the D3D12 inputs at `inputs` (type, flags, count, layout, pointer) for a
/// structure at `dest`; `None` (the structure loses any host structure it had) when refused.
fn job(dest: u64, inputs: u64) -> Option<Job> {
    let refuse = |r: Refusal| -> Option<Job> {
        r.count();
        map().as_mut().and_then(|m| gone(m, dest));
        None
    };
    let Header { top, flags, count, descs: at } = match header(inputs) {
        Ok(h) => h,
        Err(r) => return refuse(r),
    };
    let mut job = Job {
        dest,
        top,
        flags,
        count,
        geometries: Vec::new(),
        omm_geoms: Vec::new(),
        decodes: Vec::new(),
        decode_offsets: Vec::new(),
        decode_dispatch: Vec::new(),
        kept: None,
        positions: Vec::new(),
        transforms: Vec::new(),
        instances: None,
        array: None,
        info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default(),
        block: None,
        span: None,
        range: 0,
        scratch: None,
        posts: Vec::new(),
        #[cfg(feature = "diagnostics")]
        described: Vec::new(),
        #[cfg(feature = "diagnostics")]
        sources: Vec::new(),
    };
    if count == 0 {
        return Some(job);
    }
    if top {
        // 64-byte instance descriptions in title memory.
        let len = u64::from(count) * 64;
        let Some(copy) = crate::shadow::find(at, len).filter(|c| c.left(at) >= len) else {
            return refuse(Refusal::NoCopy);
        };
        let gpu = copy.gpu(at);
        if gpu % 4 != 0 {
            return refuse(Refusal::Alignment);
        }
        job.instances = Some((gpu, (gpu & 15) as u32));
        #[cfg(feature = "diagnostics")]
        {
            let mut d = vec![[0u32; 16]; count.min(1 << 16) as usize];
            // SAFETY: plain data of that many bytes.
            let bytes = unsafe { std::slice::from_raw_parts_mut(d.as_mut_ptr().cast::<u8>(), d.len() * 64) };
            // Title memory holds the descriptions as the CPU wrote them, which is
            // what the build reads, also when the ring member is a buffer the GPU
            // owns (its shader writes come after the build): not a stale read.
            if crate::host::read_title(at as *const u8, bytes) {
                job.described = d;
            }
        }
        COPIES.with(|c| c.borrow_mut().push((copy, at, len)));
        return Some(job);
    }
    let mut copies = Vec::new();
    let omm_enabled = larp_shader::emit::rt_omm_bake_enabled();
    for i in 0..u64::from(count.min(MOST_GEOMETRIES)) {
        match geometry(at + i * 56, &mut copies) {
            Ok((g, decode, positions, transform, omm_geom, seen)) => {
                if let Some((source, triangles, swap, ib_bytes)) = decode {
                    job.decodes.push((job.geometries.len(), source, triangles, swap, ib_bytes));
                }
                if let Some((source, stride)) = positions {
                    // SAFETY: triangle descriptions (`geometry` makes only those).
                    let vertices = unsafe { g.Anonymous.Triangles.VertexCount };
                    job.positions.push((job.geometries.len(), source, vertices, stride));
                }
                if let Some((at, bytes)) = transform {
                    job.transforms.push((job.geometries.len(), at, bytes));
                }
                if omm_enabled {
                    job.omm_geoms.push((job.geometries.len(), omm_geom.0, omm_geom.1, omm_geom.2));
                }
                job.geometries.push(g);
                #[cfg(feature = "diagnostics")]
                job.sources.push(seen);
                #[cfg(not(feature = "diagnostics"))]
                let () = seen;
            }
            Err(r) => return refuse(r),
        }
    }
    COPIES.with(|c| c.borrow_mut().extend(copies));
    Some(job)
}

/// The host's sizes of `job` built in full (an update's scratch beside them), into
/// [`Job::info`]: the prebuild of the inputs the build will take, with the addresses the
/// build sets later (transforms, decoded indices and positions, the instances) present.
fn size_job(ready: &Ready, job: &mut Job) {
    let stand_in = ready.empty_gpu;
    let mut geometries = job.geometries.clone();
    for g in job.transforms.iter().map(|t| t.0) {
        geometries[g].Anonymous.Triangles.Transform3x4 = stand_in;
    }
    for g in job.decodes.iter().map(|d| d.0) {
        geometries[g].Anonymous.Triangles.IndexBuffer = stand_in;
    }
    for g in job.positions.iter().map(|p| p.0) {
        geometries[g].Anonymous.Triangles.VertexBuffer.StartAddress = stand_in;
    }
    let instances = if job.top && job.count > 0 { stand_in } else { 0 };
    let inputs = host_inputs(job.top, job.flags & !0x20, job.count, &geometries, instances);
    // SAFETY: inputs whose descriptions live through the call; D3D12 reads no address.
    unsafe { ready.device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut job.info) };
}

thread_local! {
    /// Host copies the jobs being made read, with the title range: brought up to date on the
    /// list the jobs are recorded on.
    static COPIES: std::cell::RefCell<Vec<(Arc<crate::shadow::Shadow>, u64, u64)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The component bytes of a vertex format the host builds from (tier 1.1), `None` for
/// others.
fn component(format: u32) -> Option<u64> {
    match format {
        6 | 16 | 24 => Some(4),
        10 | 34 | 13 | 37 | 11 | 35 => Some(2),
        28 | 31 | 49 | 51 => Some(1),
        _ => None,
    }
}

/// The bytes of one vertex of a format [`component`] takes.
fn vertex_bytes(format: u32) -> u64 {
    match format {
        6 => 12,
        16 | 10 | 13 | 11 => 8,
        34 | 37 | 35 | 24 | 28 | 31 => 4,
        _ => 2,
    }
}

/// What [`geometry`] says of the title's side of a geometry: its [`Source`] in diagnostics
/// builds, nothing in others.
#[cfg(feature = "diagnostics")]
type Seen = Source;
#[cfg(not(feature = "diagnostics"))]
type Seen = ();

/// Geometries of one bottom level the host builds and sizes at most (the rest of a longer
/// list are not built).
const MOST_GEOMETRIES: u32 = 1 << 16;

/// The 24-byte D3D12 inputs at `at` (type, flags, count, layout, pointer) as the host takes
/// them: the level, the D3D12 build flags (the title's bits above them dropped), the count, the
/// title address of the instance or geometry descriptions. A layout other than an array is
/// refused (with descriptions to read).
struct Header {
    top: bool,
    flags: u32,
    count: u32,
    descs: u64,
}

fn header(at: u64) -> Result<Header, Refusal> {
    let (Some(kind), Some(flags), Some(count), Some(layout), Some(descs)) =
        (read::<u32>(at), read::<u32>(at + 4), read::<u32>(at + 8), read::<u32>(at + 12), read::<u64>(at + 16))
    else {
        return Err(Refusal::Unreadable);
    };
    if count > 0 && layout != 0 {
        return Err(Refusal::Layout);
    }
    Ok(Header { top: kind == 0, flags: flags & 0x3F, count, descs })
}

/// A geometry description as the host builds it, from its 56 bytes alone ([`describe`]), and
/// the title's side of it that the build reads buffers by.
struct Described {
    desc: D3D12_RAYTRACING_GEOMETRY_DESC,
    /// The title's index and vertex formats, the description's transform field (an address, or
    /// at a prebuild a marker: 0 none, else one), index and vertex counts, index and vertex
    /// buffers (title addresses), stride (the low 15 bits), corner swap (stride bit 15).
    index_format: u32,
    vertex_format: u32,
    transform: u64,
    indices: u32,
    vertices: u32,
    ib: u64,
    vb: u64,
    stride: u64,
    swap: bool,
}

/// The geometry description (56 bytes: type, flags, transform, index format, vertex format,
/// index count, vertex count, index buffer, vertex buffer, stride) at `g` in host form, reading
/// no buffer: what the build takes ([`geometry`] sets its addresses) and the prebuild sizes
/// ([`prebuild`]), so that the title is told the sizes of what the host builds. The host's
/// formats: format 16 (quantised positions) decoded to R32G32B32_FLOAT with a stride of 12,
/// the packed index format 53 decoded to R16_UINT, three indices a triangle (what the title
/// tells its prebuilds: 57 and that count). D3D12's prebuild may look at whether an address is
/// null and at nothing behind it: each address the build will have (a transform where the
/// field is not 0, an index buffer where there is an index format, a vertex buffer where there
/// are vertices) is `stand_in` here, the others 0.
fn describe(g: u64, stand_in: u64) -> Result<Described, Refusal> {
    let r = |at: u64| read::<u32>(at).ok_or(Refusal::Unreadable);
    let r64 = |at: u64| read::<u64>(at).ok_or(Refusal::Unreadable);
    if r(g)? != 0 {
        return Err(Refusal::Procedural);
    }
    let flags = r(g + 4)?;
    let transform = r64(g + 8)?;
    let (index_format, vertex_format) = (r(g + 16)?, r(g + 20)?);
    let (indices, vertices) = (r(g + 24)?, r(g + 28)?);
    let (ib, vb) = (r64(g + 32)?, r64(g + 40)?);
    let stride_word = r64(g + 48)?;
    // The console's stride is the low 15 bits; bit 15 swaps corners 0 and 2 of a packed
    // index buffer's triangles.
    let stride = stride_word & 0x7FFF;
    let swap = stride_word & 0x8000 != 0;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    if vertices > 0 && stride % comp != 0 {
        return Err(Refusal::Alignment);
    }
    // What the build reads: the decoded positions of format 16, else the title's vertices.
    let (vertex_host, stride_host) =
        if vertex_format == 16 { (DXGI_FORMAT_R32G32B32_FLOAT, 12) } else { (DXGI_FORMAT(vertex_format as i32), stride) };
    let (index_host, count_host) = match index_format {
        0 => (DXGI_FORMAT_UNKNOWN, indices),
        57 | 42 => (DXGI_FORMAT(index_format as i32), indices),
        53 => (DXGI_FORMAT_R16_UINT, indices / 3 * 3),
        _ => return Err(Refusal::IndexFormat),
    };
    let present = |yes: bool| if yes { stand_in } else { 0 };
    let desc = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(flags as i32 & 3),
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: present(transform != 0),
                IndexFormat: index_host,
                VertexFormat: vertex_host,
                IndexCount: count_host,
                VertexCount: vertices,
                IndexBuffer: present(index_format != 0),
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: present(vertices > 0),
                    StrideInBytes: stride_host,
                },
            },
        },
    };
    Ok(Described { desc, index_format, vertex_format, transform, indices, vertices, ib, vb, stride, swap })
}

/// Whether structures are built for traversal speed (LARP_RT_FAST_TRACE=1): top levels and
/// bottom levels the title never updates ask the driver for a slower build and a faster trace.
/// The same structure either way (same geometry, same hits), only its inner layout. Off by
/// default until measured.
fn fast_trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_FAST_TRACE").is_ok_and(|v| matches!(v.trim(), "1" | "on"));
        if on {
            tracing::info!("host ray tracing: structures built to trace fast (LARP_RT_FAST_TRACE)");
        }
        on
    })
}

/// The build flags with the traversal preference of [`fast_trace_on`]: one answer for the
/// prebuild, the build and the update of a structure, so the sizes the title was told hold.
fn fast_trace(top: bool, flags: u32) -> u32 {
    fast_trace_with(fast_trace_on(), top, flags)
}

fn fast_trace_with(on: bool, top: bool, flags: u32) -> u32 {
    const ALLOW_UPDATE: u32 = 0x1;
    const PREFER_FAST_TRACE: u32 = 0x4;
    const PREFER_FAST_BUILD: u32 = 0x8;
    if on && (top || flags & ALLOW_UPDATE == 0) {
        (flags & !PREFER_FAST_BUILD) | PREFER_FAST_TRACE
    } else {
        flags
    }
}

/// D3D12 inputs of a structure: `count` instances at `instances` for a top level, `geometries`
/// for a bottom level. The prebuild and the build make theirs here.
fn host_inputs(
    top: bool,
    flags: u32,
    count: u32,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    instances: u64,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: if top {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        },
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(fast_trace(top, flags) as i32),
        NumDescs: if top { count } else { geometries.len() as u32 },
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: if top {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: instances }
        } else {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: geometries.as_ptr() }
        },
    }
}

/// In place of the DLL's `GetRaytracingAccelerationStructurePrebuildInfo(inputs, stream,
/// info)`: the sizes (result, scratch, update scratch) the title is told for a structure of the
/// 24-byte D3D12 inputs at `inputs` (descriptions as the build's, [`header`] and [`describe`]),
/// the host device's prebuild of them; 0 for inputs the layer does not build by their
/// description (counted by why), which the title takes as no structure. `None` without host
/// ray tracing ([`ready`]): the console library answers ([`crate::bvh`]). The stream
/// description (the console's, of a dehydrated structure) is null at every call the title
/// makes; one that is not is said once, counted and not read.
pub(crate) fn prebuild(inputs: u64, stream: u64) -> Option<[u64; 3]> {
    let Some(ready) = ready() else {
        C[C_PREBUILD_CONSOLE].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    if stream != 0 {
        C[C_PREBUILD_STREAM].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                stream = format_args!("{stream:#x}"),
                "host ray tracing: a prebuild with a stream description; answered with the host's sizes of its \
                 inputs, the description not read"
            );
        });
    }
    let stand_in = ready.empty_gpu;
    let sized = header(inputs).and_then(|h| {
        let mut geometries = Vec::new();
        if !h.top {
            for i in 0..u64::from(h.count.min(MOST_GEOMETRIES)) {
                geometries.push(describe(h.descs + i * 56, stand_in)?.desc);
            }
        }
        let instances = if h.top && h.count > 0 { stand_in } else { 0 };
        let inputs = host_inputs(h.top, h.flags, h.count, &geometries, instances);
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: inputs whose descriptions live through the call; D3D12 reads no address.
        unsafe { ready.device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
        Ok((h.top, h.top.then_some(h.count), info))
    });
    match sized {
        Ok((top, top_count, info)) => {
            C[if top { C_PREBUILD_TOP } else { C_PREBUILD_BOTTOM }].fetch_add(1, Ordering::Relaxed);
            if let Some(count) = top_count.filter(|_| info.ResultDataMaxSizeInBytes > 0) {
                let mut asked = top_asks();
                let most = asked.entry(info.ResultDataMaxSizeInBytes).or_insert(0);
                *most = (*most).max(count);
            }
            // A scratch of 0 is the title's word for no structure as much as a result of 0;
            // D3D12 may need none for a structure it builds: the title is told 256 bytes (the
            // scratch's alignment) for it.
            let result = info.ResultDataMaxSizeInBytes;
            let scratch = if result > 0 { info.ScratchDataSizeInBytes.max(256) } else { info.ScratchDataSizeInBytes };
            Some([result, scratch, info.UpdateScratchDataSizeInBytes])
        }
        Err(r) => {
            r.zero();
            Some([0; 3])
        }
    }
}

/// A geometry description (56 bytes) at `g` in host form ([`describe`], with the build's
/// addresses), the packed index buffer to decode for it: (host address and bias, triangles,
/// corner swap), the quantised positions to decode for it: (host address and bias of the
/// header, stride), its transform (title address, the 48 bytes there now; the description's
/// `Transform3x4` is set by [`place_transforms`]), and its title side.
#[allow(clippy::type_complexity)]
fn geometry(
    g: u64,
    copies: &mut Vec<(Arc<crate::shadow::Shadow>, u64, u64)>,
) -> Result<
    (
        D3D12_RAYTRACING_GEOMETRY_DESC,
        Option<((u64, u64), u32, bool, u32)>,
        Option<((u64, u64), u32)>,
        Option<(u64, [u32; 12])>,
        (u64, bool, u32),
        Seen,
    ),
    Refusal,
> {
    let Described { mut desc, index_format, vertex_format, transform, indices, vertices, ib, vb, stride, swap } =
        describe(g, 0)?;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    let mut copy_of = |at: u64, len: u64| -> Result<u64, Refusal> {
        let c = crate::shadow::find(at, len).ok_or(Refusal::NoCopy)?;
        if c.left(at) < len {
            return Err(Refusal::NoCopy);
        }
        let gpu = c.gpu(at);
        copies.push((c, at, len));
        Ok(gpu)
    };
    // The title's bytes now: it wrote them before the call and does not again while the
    // record is in use ([`Job::transforms`]).
    let transform_bytes = if transform != 0 {
        Some((transform, read::<[u32; 12]>(transform).ok_or(Refusal::Unreadable)?))
    } else {
        None
    };
    // Vertex format 16, the console's quantised position ([`POSITIONS`]): its header, before
    // the vertex buffer, is read with the vertices from the same host copy.
    let quantised = vertex_format == 16;
    let mut positions = None;
    let vertex_gpu = if vertices > 0 {
        let len = u64::from(vertices - 1) * stride + vertex_bytes(vertex_format);
        let gpu = if quantised {
            let header = vb.checked_sub(HEADER).ok_or(Refusal::Header)?;
            // Readable title memory: a page that is not reads as zeros in a
            // copy. A piece's address is not memory: its system copy is
            // read (`crate::pieces`), and a header outside the vertex
            // buffer's piece is counted.
            crate::pieces::header(header, vb);
            read::<[u32; 8]>(crate::pieces::readable(header, HEADER, crate::pieces::Reader::Header)).ok_or(Refusal::Header)?;
            copy_of(header, HEADER + len)? + HEADER
        } else {
            copy_of(vb, len)?
        };
        if gpu % comp != 0 {
            return Err(Refusal::Alignment);
        }
        if quantised {
            let header = gpu - HEADER;
            // (the decoded buffer's address is set when it is made)
            positions = Some(((header & !15, header & 15), stride as u32));
            0
        } else {
            gpu
        }
    } else {
        0
    };
    let (index_gpu, decode) = match index_format {
        0 => (0, None),
        57 | 42 => {
            let size = if index_format == 57 { 2 } else { 4 };
            let gpu = copy_of(ib, u64::from(indices) * size)?;
            if gpu % size != 0 {
                return Err(Refusal::Alignment);
            }
            (gpu, None)
        }
        // 53 ([`describe`] takes no other)
        _ => {
            let len = crate::bvh::packed_indices(ib);
            if len == 0 {
                return Err(Refusal::Unreadable);
            }
            let ib_bytes = u32::try_from(len)
                .ok()
                .filter(|&n| n <= u32::MAX - 16)
                .ok_or(Refusal::Unreadable)?;
            let gpu = copy_of(ib, len)?;
            if gpu % 4 != 0 {
                return Err(Refusal::Alignment);
            }
            // (the decoded buffer's address is set when it is made)
            (0, Some(((gpu & !15, gpu & 15), indices / 3, swap, ib_bytes)))
        }
    };
    // SAFETY: triangle descriptions (`describe` makes only those).
    unsafe {
        let t = &mut desc.Anonymous.Triangles;
        t.Transform3x4 = 0;
        t.IndexBuffer = index_gpu;
        t.VertexBuffer.StartAddress = vertex_gpu;
    }
    #[cfg(feature = "diagnostics")]
    let seen = Source {
        vertices_at: vb,
        indices_at: ib,
        transform_at: transform,
        stride,
        vertex_format,
        index_format,
        swap,
        vertices,
        indices,
    };
    #[cfg(not(feature = "diagnostics"))]
    let seen = ();
    Ok((desc, decode, positions, transform_bytes, (vb, quantised, stride as u32), seen))
}

/// Puts the jobs' transforms ([`Job::transforms`]) in `l`'s upload memory, 48 bytes each (on
/// 16 bytes, as D3D12 asks), and points their geometries' `Transform3x4` there. Without
/// upload memory the jobs that have transforms are taken out (counted: no buffer) and their
/// structures lose any host structure. In diagnostics builds the title's bytes are read again when the list is submitted, where the mirror read
/// them before, and compared ([`transforms_checked`]).
fn place_transforms(l: &HostList, jobs: &mut Vec<Job>) {
    let n: usize = jobs.iter().map(|j| j.transforms.len()).sum();
    if n == 0 {
        return;
    }
    let Some((gpu, data)) = l.scratch(48 * n as u64) else {
        C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
        let mut m = map();
        jobs.retain(|j| {
            if j.transforms.is_empty() {
                return true;
            }
            m.as_mut().and_then(|m| gone(m, j.dest));
            false
        });
        return;
    };
    let mut at = 0u64;
    for job in jobs.iter_mut() {
        for &(g, _, bytes) in &job.transforms {
            // SAFETY: `data` maps `48 * n` bytes of upload memory the list holds until it is
            // reset; `at` stays below that.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<u8>(), data.add(at as usize), 48) };
            job.geometries[g].Anonymous.Triangles.Transform3x4 = gpu + at;
            at += 48;
        }
    }
    C[C_TRANSFORMS].fetch_add(n as u64, Ordering::Relaxed);
    #[cfg(feature = "diagnostics")]
    {
        let kept: Vec<(u64, [u32; 12])> =
            jobs.iter().flat_map(|j| j.transforms.iter().map(|&(_, at, bytes)| (at, bytes))).collect();
        l.defer_host(move || transforms_checked(&kept));
    }
}

/// The transforms' check (diagnostics builds), at the
/// submission of the list a call's builds were recorded on: the title's 48 bytes at each
/// transform's address against those read at the call ([`TRANSFORM_CHECK`]).
#[cfg(feature = "diagnostics")]
fn transforms_checked(kept: &[(u64, [u32; 12])]) {
    for &(at, bytes) in kept {
        let mut now = [0u32; 12];
        // SAFETY: plain data of 48 bytes.
        let to = unsafe { std::slice::from_raw_parts_mut(now.as_mut_ptr().cast::<u8>(), 48) };
        let i = if !crate::host::read_title(at as *const u8, to) {
            T_UNREADABLE
        } else if now != bytes {
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::warn!(
                    at = format_args!("{at:#x}"),
                    "host ray tracing: a geometry transform changed in title memory between the title's build call and \
                     the submission of its list, the build used the bytes at the call (the first 8 are said)"
                );
            }
            T_CHANGED
        } else {
            T_SAME
        };
        TRANSFORM_CHECK[i].fetch_add(1, Ordering::Relaxed);
    }
}

/// The transforms' check since the last report: the same at the submission, changed, not
/// readable.
#[cfg(feature = "diagnostics")]
static TRANSFORM_CHECK: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
#[cfg(feature = "diagnostics")]
const T_SAME: usize = 0;
#[cfg(feature = "diagnostics")]
const T_CHANGED: usize = 1;
#[cfg(feature = "diagnostics")]
const T_UNREADABLE: usize = 2;

/// Records `jobs` on the host list of the title's list `list`: the decodes and instance
/// passes, then the builds and the compacted sizes.
fn record(list: usize, jobs: Vec<Job>, rehydrate: bool) {
    let copies = COPIES.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if jobs.is_empty() {
        return;
    }
    let Some(ready) = made() else { return };
    let done = crate::list::with_recording(list as crate::object::This, |l, state| {
        for (copy, at, len) in &copies {
            copy.refresh(l, *at, *len, Ask::sized(Who::RtRange, *len));
        }
        // Prebuilt structures compacted ahead of the top levels built here (they name the new
        // ranges).
        if !rehydrate && jobs.iter().any(|j| j.top) {
            compact_prebuilt(l);
        }
        let built_dests: Vec<u64> = jobs.iter().map(|j| j.dest).collect();
        let mut passes = record_jobs(ready, l, state, jobs, rehydrate);
        if !rehydrate
            && larp_shader::emit::rt_omm_bake_enabled()
            && crate::rt_hw::tier_1_2_supported(&ready.device)
        {
            let deferred = take_deferred_omm_jobs(ready, l, &built_dests);
            if !deferred.is_empty() {
                crate::rt_omm_bake::note_deferred_rebuild();
                passes |= record_jobs(ready, l, state, deferred, true);
            }
        }
        if passes {
            // Our passes set the compute root signature and pipeline.
            state.host_compute_lost();
        }
    });
    if done.is_none() {
        C[C_NO_LIST].fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct DeferredOmmStore {
    builds: std::collections::HashMap<u64, (Job, Vec<(u64, u64, u64)>)>,
    by_vertex: BTreeMap<u64, Vec<u64>>,
}

static DEFERRED_OMM: Mutex<Option<DeferredOmmStore>> = Mutex::new(None);

fn remember_deferred_omm(job: &Job, ranges: Vec<(u64, u64, u64)>) {
    let mut guard = DEFERRED_OMM.lock().unwrap_or_else(|e| e.into_inner());
    let store = guard.get_or_insert_with(DeferredOmmStore::default);
    store.builds.insert(job.dest, (job.clone(), ranges));
    for &(_, vb, _, _) in &job.omm_geoms {
        if vb == 0 {
            continue;
        }
        let list = store.by_vertex.entry(vb).or_default();
        if !list.contains(&job.dest) {
            list.push(job.dest);
        }
    }
}

fn forget_deferred_omm(dest: u64) {
    let mut guard = DEFERRED_OMM.lock().unwrap_or_else(|e| e.into_inner());
    let Some(store) = guard.as_mut() else { return };
    if let Some((job, _)) = store.builds.remove(&dest) {
        for &(_, vb, _, _) in &job.omm_geoms {
            if let Some(list) = store.by_vertex.get_mut(&vb) {
                list.retain(|&d| d != dest);
                if list.is_empty() {
                    store.by_vertex.remove(&vb);
                }
            }
        }
    }
}

fn take_deferred_omm_jobs(ready: &Ready, l: &HostList, skip_dests: &[u64]) -> Vec<Job> {
    let budget = crate::rt_omm_bake::rebuild_budget();
    if budget == 0 {
        return Vec::new();
    }
    let pending_vas = crate::rt_omm_bake::take_pending_vertex_rebuilds(budget);
    if pending_vas.is_empty() {
        return Vec::new();
    }
    let candidate_dests: Vec<u64> = {
        let mut guard = DEFERRED_OMM.lock().unwrap_or_else(|e| e.into_inner());
        let Some(store) = guard.as_mut() else {
            return Vec::new();
        };
        let mut dests = Vec::new();
        for va in pending_vas {
            let matching_keys: Vec<u64> = if let Some((span_end, _)) = crate::rt_omm_bake::vertex_span_for(va) {
                store.by_vertex.range(va..span_end).map(|(&k, _)| k).collect()
            } else if store.by_vertex.contains_key(&va) {
                vec![va]
            } else {
                Vec::new()
            };
            for key in matching_keys {
                if let Some(list) = store.by_vertex.get(&key) {
                    for &d in list {
                        if !skip_dests.contains(&d) && !dests.contains(&d) {
                            dests.push(d);
                        }
                    }
                }
            }
            if dests.len() >= budget {
                dests.truncate(budget);
                break;
            }
        }
        dests
    };
    if candidate_dests.is_empty() {
        return Vec::new();
    }
    let alive: Vec<u64> = {
        let guard = map_read();
        let Some(m) = guard.as_ref() else {
            return Vec::new();
        };
        candidate_dests
            .into_iter()
            .filter(|d| m.get(d).is_some_and(|s| !s.top))
            .collect()
    };
    let taken: Vec<(Job, Vec<(u64, u64, u64)>)> = {
        let mut guard = DEFERRED_OMM.lock().unwrap_or_else(|e| e.into_inner());
        let Some(store) = guard.as_mut() else {
            return Vec::new();
        };
        alive
            .into_iter()
            .filter_map(|d| {
                let entry = store.builds.remove(&d)?;
                for &(_, vb, _, _) in &entry.0.omm_geoms {
                    if let Some(list) = store.by_vertex.get_mut(&vb) {
                        list.retain(|&x| x != d);
                        if list.is_empty() {
                            store.by_vertex.remove(&vb);
                        }
                    }
                }
                Some(entry)
            })
            .collect()
    };
    let mut jobs = Vec::with_capacity(taken.len());
    for (mut job, ranges) in taken {
        let mut copies = Vec::with_capacity(ranges.len());
        let mut all_present = true;
        for (at, len, id) in ranges {
            // Only the very copy the job was made from: another one in its place (the title
            // released the buffer, or `LARP_SHADOW_DEMOTE` moved it) leaves the job's
            // addresses in a freed buffer, and the job is dropped.
            if let Some(c) = crate::shadow::find(at, len).filter(|c| c.id() == id && c.left(at) >= len) {
                copies.push((c, at, len));
            } else {
                all_present = false;
                break;
            }
        }
        if !all_present {
            continue;
        }
        for (copy, at, len) in copies {
            copy.refresh(l, at, len, Ask::sized(Who::RtRange, len));
        }
        size_job(ready, &mut job);
        jobs.push(job);
    }
    jobs
}

/// [`record`] on the host list `l`; whether a pass of ours ran.
fn record_jobs(
    ready: &Ready,
    l: &HostList,
    state: &mut crate::draw::State,
    mut jobs: Vec<Job>,
    rehydrate: bool,
) -> bool {
    let _zone = larp_tracy::zone!("ray tracing: host structure builds recorded");
    let Ok(l4) = l.list.cast::<ID3D12GraphicsCommandList4>() else { return false };
    place_transforms(l, &mut jobs);
    if jobs.is_empty() {
        return false;
    }
    // An update in place of a bottom level whose full build kept its decoded indices takes them
    // ([`Kept`]) and decodes none.
    {
        let m = map_read();
        for i in 0..jobs.len() {
            let s = standing(m.as_ref(), &jobs, i);
            let kept = s.and_then(|s| s.indices.clone()).filter(|k| {
                !jobs[i].decodes.is_empty() && k.takes(&jobs[i].decodes)
            });
            jobs[i].kept = kept;
        }
    }
    for job in &mut jobs {
        let Some(kept) = job.kept.clone() else { continue };
        for &(g, at, ..) in &kept.at {
            job.geometries[g].Anonymous.Triangles.IndexBuffer = at;
        }
        l.keep(&kept.resource);
        C[C_DECODES_KEPT].fetch_add(kept.at.len() as u64, Ordering::Relaxed);
    }
    let keeps = |j: &Job| j.kept.is_none() && !j.top && j.flags & ALLOW_UPDATE != 0 && !j.decodes.is_empty();
    // Sharing is deliberately opt-in until it has been checked across scenes and drivers.
    let share = share_packed_indices();
    let keys = job_decode_keys(&jobs);
    // A full build of an updatable bottom level keeps its decoded indices with the structure;
    // all other decodes live in the call's buffer. Plan the two lifetime classes separately:
    // a transient consumer must never make a kept allocation outlive (or underlive) its owner.
    let keep_selected: Vec<bool> = jobs.iter().map(keeps).collect();
    let mut kept_plan = plan_decode_offsets(&keys, &keep_selected, share);
    let keeping = kept_plan.bytes;
    let kept_out =
        (keeping > 0).then(|| buffer(keeping, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "ray tracing kept indices")).flatten();
    // (without that buffer, a structure's decoded indices are not kept: the call's buffer has them)
    let in_call = |j: &Job| j.kept.is_none() && !(kept_out.is_some() && keeps(j));
    let call_selected: Vec<bool> = jobs.iter().map(in_call).collect();
    let call_plan = plan_decode_offsets(&keys, &call_selected, share);
    let positions_len: u64 = jobs
        .iter()
        .map(|j| j.positions.iter().map(|p| (u64::from(p.2) * 12).next_multiple_of(256)).sum::<u64>())
        .sum();
    let decoded = call_plan.bytes + positions_len;
    for (i, job) in jobs.iter_mut().enumerate() {
        if kept_out.is_some() && keeps(job) {
            job.decode_offsets = kept_plan.offsets[i].clone();
            job.decode_dispatch = kept_plan.dispatch[i].clone();
        } else {
            job.decode_offsets = call_plan.offsets[i].clone();
            job.decode_dispatch = call_plan.dispatch[i].clone();
        }
    }
    let out = (decoded > 0).then(|| brief_buffer(decoded, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "ray tracing decoded inputs")).flatten();
    let mut passes = false;
    let mut written: Vec<ID3D12Resource> = Vec::new();
    if decoded > 0 && out.is_none() {
        // No buffer: the structures with indices or quantised positions to decode in it get none.
        jobs.retain(|j| {
            if (!in_call(j) || j.decodes.is_empty()) && j.positions.is_empty() {
                return true;
            }
            map().as_mut().and_then(|m| gone(m, j.dest));
            false
        });
        // Removing a call-buffer consumer can also remove the first member of a shared kept
        // group (for example, a kept build that additionally needed a positions decode). Replan
        // the surviving kept jobs so one of them always owns the dispatch that writes the slot.
        if kept_out.is_some() {
            let remaining_keys = job_decode_keys(&jobs);
            let selected: Vec<bool> = jobs.iter().map(keeps).collect();
            kept_plan = plan_decode_offsets(&remaining_keys, &selected, share);
            for (i, job) in jobs.iter_mut().enumerate() {
                if keeps(job) {
                    job.decode_offsets = kept_plan.offsets[i].clone();
                    job.decode_dispatch = kept_plan.dispatch[i].clone();
                }
            }
        }
    }
    // The decoders and the instance pass read title memory (indices, positions, instance
    // descriptions) that the title's shaders may have written earlier on this list, by
    // resources not known here: one global UAV barrier before the first of those passes.
    // (The one before the builds comes after these passes have read.)
    if jobs.iter().any(|j| {
        (j.kept.is_none() && !j.decodes.is_empty()) || !j.positions.is_empty() || j.instances.is_some()
    }) {
        // SAFETY: an open list.
        unsafe { l.list.ResourceBarrier(&[uav_barrier()]) };
    }
    // (a buffer and the next byte of it to write)
    let mut call = out.as_ref().map(|o| {
        // SAFETY: a live buffer. The planned decode outputs occupy its first `call_plan.bytes`.
        (unsafe { o.GetGPUVirtualAddress() }, call_plan.bytes)
    });
    let own = kept_out.as_ref().map(|o| {
        // SAFETY: a live buffer.
        unsafe { o.GetGPUVirtualAddress() }
    });
    if jobs.iter().any(|j| j.kept.is_none() && !j.decodes.is_empty()) {
        ready.decode.bind(l);
        passes = true;
    }
    for job in &mut jobs {
        if job.kept.is_some() {
            continue;
        }
        let keep = kept_out.is_some() && keeps(job);
        let dispatch = &job.decode_dispatch;
        let mut at_kept = Vec::new();
        for (decode_index, &(g, (source, bias), triangles, swap, ib_bytes)) in job.decodes.iter().enumerate() {
            let Some(base) = (if keep { own } else { call.as_ref().map(|v| v.0) }) else { break };
            let to = base + job.decode_offsets[decode_index];
            if dispatch[decode_index] {
                // SAFETY: an open list, live buffers (the copy is held by the list).
                unsafe {
                    let vertex_count = job.geometries[g].Anonymous.Triangles.VertexCount;
                    let constants = [triangles, u32::from(swap), bias as u32, vertex_count, ib_bytes];
                    l.list.SetComputeRoot32BitConstants(0, 5, constants.as_ptr().cast(), 0);
                    l.list.SetComputeRootShaderResourceView(1, source);
                    l.list.SetComputeRootUnorderedAccessView(2, to);
                    l.list.Dispatch(triangles.div_ceil(2).div_ceil(64).max(1), 1, 1);
                }
                C[C_DECODED].fetch_add(1, Ordering::Relaxed);
            }
            // Every geometry gets its planned output, including consumers of a shared decode.
            // SAFETY: `geometry` only puts triangle descriptions in `decodes`.
            unsafe { job.geometries[g].Anonymous.Triangles.IndexBuffer = to };
            at_kept.push((g, to, triangles, swap));
        }
        if keep && let Some(resource) = &kept_out {
            job.kept = Some(Arc::new(Kept { resource: resource.clone(), at: at_kept }));
        }
    }
    if let Some((base, at)) = call.as_mut() {
        if jobs.iter().any(|j| !j.positions.is_empty()) {
            ready.positions.bind(l);
            passes = true;
        }
        for job in &mut jobs {
            for &(g, (source, bias), vertices, stride) in &job.positions {
                // SAFETY: an open list, live buffers (the copy is held by the list).
                unsafe {
                    let constants = [vertices, stride, bias as u32, 0];
                    l.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                    l.list.SetComputeRootShaderResourceView(1, source);
                    l.list.SetComputeRootUnorderedAccessView(2, *base + *at);
                    l.list.Dispatch(vertices.div_ceil(64).max(1), 1, 1);
                    job.geometries[g].Anonymous.Triangles.VertexBuffer.StartAddress = *base + *at;
                }
                *at += (u64::from(vertices) * 12).next_multiple_of(256);
                C[C_POSITIONS].fetch_add(1, Ordering::Relaxed);
                C[C_POSITION_VERTICES].fetch_add(u64::from(vertices), Ordering::Relaxed);
            }
        }
    }
    written.extend(out.into_iter().chain(kept_out));
    // Top levels: the instances with host addresses, and each instance's copy in the top
    // level's instance array.
    let mut tables: Vec<(usize, ID3D12Resource, Arc<Holds>, Arc<Vec<Arc<Range>>>)> = Vec::new();
    for (k, job) in jobs.iter_mut().enumerate() {
        // (an empty top level has its array too: a list recorded while it was empty binds it, and
        // may run after a build with instances)
        if job.top {
            TOP_BUILT.store(true, std::sync::atomic::Ordering::Relaxed);
            job.array = instance_array(job);
        }
        let Some((source, bias)) = job.instances else { continue };
        let Some(array) = job.array.clone() else {
            // No room for its instance array: the top level gets no host structure.
            continue;
        };
        let Some(out) = brief_buffer(u64::from(job.count) * 64, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "ray tracing instances")
        else {
            continue;
        };
        let live = live();
        let (table, offsets, holds) = (&live.table, &live.offsets, live.holds.clone());
        let ranges = live.ranges.clone();
        let bytes = (table.len() as u64 * 8).max(16);
        let Some((table_gpu, data)) = l.scratch(bytes) else { continue };
        // SAFETY: `bytes` of upload memory the list holds; the table fits.
        unsafe { std::ptr::copy_nonoverlapping(table.as_ptr().cast::<u8>(), data, table.len() * 8) };
        let bytes = (offsets.len() as u64 * 4).max(16);
        let Some((offsets_gpu, data)) = l.scratch(bytes) else { continue };
        // SAFETY: `bytes` of upload memory the list holds; the offsets fit.
        unsafe { std::ptr::copy_nonoverlapping(offsets.as_ptr().cast::<u8>(), data, offsets.len() * 4) };
        ready.copies.instances.bind(l);
        l.hold(Box::new(array.clone()));
        #[cfg(feature = "diagnostics")]
        count_instances(&job.described, table, offsets);
        let array_gpu = ready.copies.gpu + array.at;
        // SAFETY: an open list, live buffers.
        unsafe {
            let constants = [job.count, (table.len() / 2) as u32, bias, 0];
            l.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            l.list.SetComputeRootShaderResourceView(1, source - u64::from(bias));
            l.list.SetComputeRootShaderResourceView(2, table_gpu);
            l.list.SetComputeRootShaderResourceView(3, offsets_gpu);
            l.list.SetComputeRootUnorderedAccessView(4, out.GetGPUVirtualAddress());
            l.list.SetComputeRootUnorderedAccessView(
                5,
                ready.counts_gpu + u64::from(larp_shader::emit::sites::RT_COUNTS) * 4,
            );
            l.list.SetComputeRootUnorderedAccessView(6, array_gpu);
            // The array may be written again in place: after any dispatch on this list that
            // read it.
            l.list.ResourceBarrier(&[uav_barrier_for(&ready.copies._pool)]);
            l.list.Dispatch(job.count.div_ceil(64), 1, 1);
        }
        l.keep(&ready.counts);
        POS[X_ARRAYS].fetch_add(1, Ordering::Relaxed);
        passes = true;
        tables.push((k, out.clone(), holds, ranges));
        written.push(out);
    }
    if !written.is_empty() {
        let mut barriers = Vec::with_capacity(written.len() + 2);
        barriers.push(uav_barrier_for(&ready.counts));
        barriers.push(uav_barrier_for(&ready.copies._pool));
        barriers.extend(written.iter().map(|w| {
            transition(w, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)
        }));
        // SAFETY: an open list, live buffers in unordered access.
        unsafe { l.list.ResourceBarrier(&barriers) };
        for w in &written {
            l.keep(w);
        }
    }
    // The builds.
    let mut descs = Vec::new();
    // Each build's scratch: the title's (a host address) or a range of the layer's buffer (an
    // offset in it, for a rehydrate).
    // Each built structure's scratch position (Ok(title_gpu) or Err(layer_offset)),
    // scratch byte size, and destination byte size, paired with `descs`.
    let mut scratch_at: Vec<(Result<u64, u64>, u64, u64)> = Vec::new();
    let mut local_scratch = BatchScratch::default();
    let scratch_limit = scratch_batch_limit();
    // The bottom levels' copies to write (job, range).
    let mut writes: Vec<(usize, Arc<Range>)> = Vec::new();
    // A qword of the call's post-build buffer for each structure given its compacted size
    // ([`takes_size`]; one taken by a structure skipped below stays unused).
    let sized = {
        let m = map_read();
        let mut sized = 0;
        for i in 0..jobs.len() {
            if takes_size(
                jobs[i].flags,
                standing(m.as_ref(), &jobs, i).map(|s| s.compactable),
                !jobs[i].posts.is_empty(),
            ) {
                sized += 1;
            }
        }
        sized
    };
    let post = (sized > 0).then(|| post_build(u64::from(sized))).flatten();
    let mut slots = 0u32;
    // Queue publications once these builds are recorded.
    let mut tops = Vec::new();
    let omm_enabled =
        larp_shader::emit::rt_omm_bake_enabled() && crate::rt_hw::tier_1_2_supported(&ready.device);
    let mut omm_pins: Vec<OmmBuildPin> = Vec::new();
    {
        for (k, job) in jobs.iter_mut().enumerate() {
            let instances = tables.iter().find(|t| t.0 == k);
            if job.top && job.count > 0 && job.array.is_none() {
                // No room for its instance array (counted).
                map().as_mut().and_then(|m| gone(m, job.dest));
                continue;
            }
            if job.top && job.count > 0 && instances.is_none() {
                Refusal::NoCopy.count();
                map().as_mut().and_then(|m| gone(m, job.dest));
                continue;
            }
            // The structure mapped there now (its level, whether it takes updates, its size,
            // buffer and address, its range of a slab, and the flags + geometry signature it was
            // built with): the map is not locked over the host's calls below.
            let mapped = map_read().as_ref().and_then(|m| m.get(&job.dest)).map(|s| {
                (
                    s.top,
                    s.updatable,
                    s.size,
                    s.resource.clone(),
                    s.gpu,
                    s.lease.clone(),
                    s.build_flags,
                    s.geom_sig,
                    s.compactable,
                    s.compacting.strong_count() > 0,
                )
            });
            let mut job_prepared_omm: Option<crate::rt_omm_bake::PreparedBake> = None;
            let mut omm_links: Vec<Option<crate::rt_omm_bake::OmmLink>> = Vec::new();
            if !job.top && omm_enabled && !job.omm_geoms.is_empty() {
                let mut bake_inputs: Vec<crate::rt_omm_bake::BakeGeometryInput> = Vec::new();
                for &(g, title_vb, quantised, title_stride) in &job.omm_geoms {
                    if title_vb == 0 {
                        continue;
                    }
                    let header = if quantised { HEADER } else { 0 };
                    let Some(src) =
                        crate::rt_omm_bake::source_for_vertex_with_header(title_vb, header, title_stride)
                    else {
                        continue;
                    };
                    crate::rt_omm_bake::register_alpha_source(job.dest, g as u32, src);
                    let d = &job.geometries[g];
                    // SAFETY: `d` is `TRIANGLES`.
                    let t = unsafe { d.Anonymous.Triangles };
                    let tri_count = triangles_of(d);
                    let index_width = match t.IndexFormat {
                        DXGI_FORMAT_R16_UINT => 2,
                        DXGI_FORMAT_R32_UINT => 4,
                        _ => 0,
                    };
                    bake_inputs.push(crate::rt_omm_bake::BakeGeometryInput {
                        geometry_index: g as u32,
                        tri_count,
                        vertex_count: t.VertexCount,
                        index_gpu_va: t.IndexBuffer,
                        index_width,
                        decoded_first: None,
                    });
                }
                if !bake_inputs.is_empty() {
                    job_prepared_omm =
                        crate::rt_omm_bake::prepare_pending(&ready.device, job.dest, &bake_inputs);
                }
                omm_links = (0..job.geometries.len() as u32)
                    .map(|g| {
                        job_prepared_omm
                            .as_ref()
                            .and_then(|p| p.link_for(g).map(|(link, _)| link))
                            .or_else(|| crate::rt_omm_bake::omm_of(job.dest, g))
                    })
                    .collect();
            }
            let base_geom_sig = geom_signature(job.top, job.count, &job.geometries);
            let mut chosen_omm: Option<(OmmBuildPin, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO, u64, Vec<u64>)> = None;
            if omm_links.iter().any(Option::is_some) {
                let pin = build_omm_pin(&job.geometries, &omm_links);
                let omm_arrays: Vec<u64> = omm_links
                    .iter()
                    .map(|l| l.as_ref().map_or(0, |o| o.linkage.array))
                    .collect();
                let omm_sig = geom_signature_with_omms(job.top, job.count, &job.geometries, &omm_arrays);
                let mut omm_info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
                let prebuild_inputs = host_inputs(false, job.flags & !0x20, job.count, &pin.descs, 0);
                // SAFETY: `pin.descs` and its pinned `Triangles`/`Linkage` slices live through this call.
                unsafe { ready.device.GetRaytracingAccelerationStructurePrebuildInfo(&prebuild_inputs, &mut omm_info) };
                let omm_updating = (job.flags & 0x20 != 0)
                    && mapped
                        .as_ref()
                        .is_some_and(|s| update_compatible((s.0, s.1, s.6, s.7), job.top, job.flags, omm_sig));
                let full = omm_info.ResultDataMaxSizeInBytes;
                // (the span and the title's range: an array build over either is made
                // without the arrays, not refused below)
                let fits_span = build_writes(omm_updating, mapped.as_ref().map(|s| s.2), full)
                    <= build_room(job.span.as_ref().map(|s| s.1), job.block.as_ref().map(|_| job.range));
                let need_scratch = if omm_updating {
                    omm_info.UpdateScratchDataSizeInBytes
                } else {
                    omm_info.ScratchDataSizeInBytes
                };
                let fits_scratch = job.scratch.is_none_or(|(_, range)| need_scratch <= range);
                if full > 0 && fits_span && fits_scratch {
                    chosen_omm = Some((pin, omm_info, omm_sig, omm_arrays));
                } else if let Some(ref p) = job_prepared_omm {
                    p.note_aborted();
                    job_prepared_omm = None;
                }
            }
            let (mut flags, geom_sig, info, omm_arrays) = match &chosen_omm {
                Some((_, omm_info, omm_sig, arrays)) => (job.flags, *omm_sig, *omm_info, arrays.clone()),
                None => (job.flags, base_geom_sig, job.info, Vec::new()),
            };
            let update = flags & 0x20 != 0;
            if update
                && !mapped
                    .as_ref()
                    .is_some_and(|s| update_compatible((s.0, s.1, s.6, s.7), job.top, flags, geom_sig))
            {
                C[C_UPDATE_WITHOUT].fetch_add(1, Ordering::Relaxed);
                flags &= !0x20;
            }
            let updating = flags & 0x20 != 0;
            // An update leaves its structure as compactable as it was: a compacted one is not
            // compacted again ([`copied`]).
            if updating && job.top {
                // D3D12 takes no update of a top level where an instance gains or loses its
                // structure, which the instance pass does as structures come and go.
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::info!("host ray tracing: the title updates a top level in place"));
            }
            let standing = mapped.as_ref().filter(|_| updating).map(|s| s.8);
            let compactable = flags & ALLOW_COMPACTION != 0 && standing.unwrap_or(true);
            let sizes = takes_size(flags, standing, !job.posts.is_empty()) && slots < sized;
            if updating && !sizes && flags & ALLOW_COMPACTION != 0 {
                C[C_UPDATE_UNSIZED].fetch_add(1, Ordering::Relaxed);
            }
            // (buffer, address, the structure's range of a slab) it is built into. One the
            // title allocated: at its destination, in its block ([`placed`]), the console's
            // structure the same bytes; an update is in place there. A rehydrate's (a prebuilt
            // structure, [`Lease`]): into the mapped one's range where that is one and large
            // enough (the console's rehydrate is in place too, at the same address), else into
            // a new range, and the mapped one's goes back when the new one replaces it. A range
            // a compaction's copy may still read ([`Compaction`]) is not built into: the copy may
            // run on the other queue.
            let placed = match &job.block {
                Some(block) => Some((block.clone(), job.dest, None)),
                None => match mapped.filter(|s| s.0 == job.top && s.2 >= info.ResultDataMaxSizeInBytes && s.5.is_some() && !s.9) {
                    Some(s) => {
                        C[C_IN_PLACE].fetch_add(1, Ordering::Relaxed);
                        Some((s.3, s.4, s.5))
                    }
                    None => Lease::take(info.ResultDataMaxSizeInBytes)
                        .map(|l| (l.resource.clone(), l.gpu, Some(Arc::new(l)))),
                },
            };
            let mut m = map();
            let m = m.get_or_insert_with(BTreeMap::new);
            let Some((resource, gpu, lease)) = placed else {
                if let Some(ref p) = job_prepared_omm {
                    p.note_aborted();
                }
                gone(m, job.dest);
                continue;
            };
            // The bytes a build writes must fit the range the title gave its destination, with or
            // without a span, and in a reserved block the span taken at the call as well
            // ([`build_writes`], [`build_room`]). An update the structure there no longer takes
            // is a full build here and may be larger than the range of a compacted structure.
            {
                let writes = build_writes(
                    updating,
                    m.get(&job.dest).map(|s| s.size),
                    info.ResultDataMaxSizeInBytes,
                );
                let room = build_room(
                    job.span.as_ref().map(|s| s.1),
                    job.block.as_ref().map(|_| job.range),
                );
                if writes > room {
                    if let Some(ref p) = job_prepared_omm {
                        p.note_aborted();
                    }
                    C[C_LARGER].fetch_add(1, Ordering::Relaxed);
                    gone(m, job.dest);
                    continue;
                }
            }
            let need = if updating { info.UpdateScratchDataSizeInBytes } else { info.ScratchDataSizeInBytes };
            let scratch_pos = match job.scratch {
                // (an update the layer makes a full build needs the full build's scratch, more
                // than the title gave it)
                Some((_, range)) if need > range => {
                    if let Some(ref p) = job_prepared_omm {
                        p.note_aborted();
                    }
                    C[C_SCRATCH_SHORT].fetch_add(1, Ordering::Relaxed);
                    gone(m, job.dest);
                    continue;
                }
                Some((at, _)) => Ok(at),
                None => Err(local_scratch.place(need, scratch_limit)),
            };
            if let Some(ref prepared) = job_prepared_omm
                && chosen_omm.is_some()
            {
                if crate::rt_omm_bake::record_prepared_on_host(l, state, prepared) {
                    passes = true;
                    crate::rt_omm_bake::commit_prepared(prepared);
                } else {
                    prepared.note_aborted();
                }
            }
            // (what the structure names from here on, whatever links are made or let go later)
            let omms = chosen_omm.as_ref().and_then(|_| Omms::of(&omm_links));
            let desc_ptr = if let Some((pin, _, _, _)) = chosen_omm {
                for link in omm_links.iter().flatten() {
                    l.keep(&link.array);
                }
                l.hold(Box::new(omm_links));
                let ptr = pin.descs.as_ptr();
                omm_pins.push(pin);
                ptr
            } else {
                job.geometries.as_ptr()
            };
            // SAFETY: a live buffer.
            let instance_descs = instances.map_or(0, |t| unsafe { t.1.GetGPUVirtualAddress() });
            let mut inputs = host_inputs(job.top, flags, job.count, &job.geometries, instance_descs);
            if !job.top {
                inputs.Anonymous.pGeometryDescs = desc_ptr;
            }
            // (a range of a slab keeps its size; an update keeps the structure's)
            let size = match &lease {
                Some(l) => l.len,
                None if updating => m.get(&job.dest).map_or(info.ResultDataMaxSizeInBytes, |s| s.size),
                None => info.ResultDataMaxSizeInBytes,
            };
            scratch_at.push((scratch_pos, need.max(1), size.max(1)));
            l.keep(&resource);
            let span = job.span.as_ref().map(|s| s.0.clone());
            keep_span(l, &span);
            // (a prebuilt structure's range: not handed out again before this list has run,
            // should its memory be taken back first)
            keep_lease(l, &lease);
            let holds = instances.map(|t| t.2.clone());
            if let Some(h) = &holds {
                keep_holds(l, h);
            }
            let ranges = instances.map(|t| t.3.clone());
            if let Some(r) = &ranges {
                l.hold(Box::new(r.clone()));
            }
            // A bottom level's copy: in its own range again where its structure is built in
            // place (an update always is) and the range is large enough, else in a new one. A
            // top level built before keeps the range it was built with, so a structure built
            // in place whose copy moved is read through its old copy until the next top-level
            // build: positions of before, bounded by that copy's own counts.
            let range = if job.top {
                job.array.clone()
            } else {
                let (len, triangles) = copy_len(&job.geometries);
                let own = m
                    .get(&job.dest)
                    .filter(|s| s.gpu == gpu)
                    .and_then(|s| s.range.clone())
                    .filter(|r| r.len >= len);
                let range = if triangles == 0 {
                    None
                } else if let Some(own) = own {
                    POS[X_IN_PLACE].fetch_add(1, Ordering::Relaxed);
                    Some(own)
                } else {
                    allocate(len, triangles, false)
                };
                if let Some(r) = &range {
                    writes.push((k, r.clone()));
                }
                range
            };
            // Its compacted size's qword.
            let slot = post.as_ref().filter(|_| sizes).map(|p| {
                slots += 1;
                (p.clone(), slots - 1)
            });
            let at = slot.as_ref().map(|s| s.1);
            // One kept whole ([`kept_whole`]), built in full or updated: its compacted size is
            // its full size (the prebuild's), written here and not asked of the card, so the
            // title sizes its compaction copy's destination to that and the copy is a clone.
            if let (true, Some((p, s))) = (sized_here(slot.is_some(), flags, keeps_whole), &slot) {
                // SAFETY: the mapping of the call's post-build buffer, a qword a compactable
                // build; no query writes this one, and it is written under the map's lock
                // before `put` below (a compaction copy reads it from the map).
                unsafe {
                    std::ptr::write_volatile(p.data.cast::<u64>().add(*s as usize), info.ResultDataMaxSizeInBytes)
                };
            }
            let generation = if job.top { top_generation(m.get(&job.dest)) } else { 0 };
            if job.top {
                let shown = Arc::new(Shown {
                    resource: resource.clone(),
                    gpu,
                    _lease: lease.clone(),
                    _span: span.clone(),
                    _holds: holds.clone(),
                });
                tops.push((job.dest, generation, shown));
            }
            // (an update keeps the full build's qword of the structure it updates, and its own
            // is its newest update's, [`Structure::compacted_size`])
            if updating && m.get(&job.dest).is_some_and(Structure::resized) {
                C[C_UPDATE_RESIZED].fetch_add(1, Ordering::Relaxed);
            }
            // (with `LARP_RT_COMPACT_LATEST=1`, an update with no qword of its own leaves no
            // size at all: the build's is older than it)
            let (compacted, updated) = if updating {
                let kept = slot.is_some() || !latest_size_only();
                (m.get(&job.dest).filter(|_| kept).and_then(|s| s.compacted.clone()), slot)
            } else {
                (slot, None)
            };
            put_on(
                l,
                m,
                job.dest,
                Structure {
                    resource,
                    gpu,
                    size,
                    lease,
                    span,
                    top: job.top,
                    generation,
                    updatable: flags & ALLOW_UPDATE != 0,
                    build_flags: flags & !0x20,
                    geom_sig,
                    holds,
                    range,
                    ranges,
                    compactable,
                    compacted,
                    updated,
                    indices: job.kept.clone(),
                    compacting: std::sync::Weak::new(),
                    omm_arrays,
                    omms,
                },
            );
            descs.push((
                D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: gpu,
                    Inputs: inputs,
                    SourceAccelerationStructureData: if updating { gpu } else { 0 },
                    ScratchAccelerationStructureData: 0,
                },
                k,
                at,
            ));
            let counter = match (rehydrate, job.top, updating) {
                (true, ..) => C_REHYDRATES,
                (_, true, _) => C_TOPS,
                (_, _, true) => C_UPDATES,
                _ => C_BUILDS,
            };
            C[counter].fetch_add(1, Ordering::Relaxed);
            if matches!(counter, C_BUILDS | C_REHYDRATES) {
                WORLD_BUILDS.fetch_add(1, Ordering::Relaxed);
            }
            #[cfg(feature = "diagnostics")]
            if job.top {
                let described = Arc::new(std::mem::take(&mut job.described));
                with(&TOPS, |m| {
                    let builds = m.entry(job.dest).or_default();
                    builds.push_front(described);
                    builds.truncate(KEPT_BUILDS);
                });
            } else {
                let how = match (rehydrate, updating, job.flags & 0x20 != 0) {
                    (true, ..) => "rehydrated",
                    (_, true, _) => "updated",
                    (_, false, true) => "built (an update without a structure)",
                    _ => "built",
                };
                let geometries = job
                    .geometries
                    .iter()
                    .enumerate()
                    .map(|(g, d)| {
                        // SAFETY: triangle descriptions (`geometry` makes only those).
                        let t = unsafe { d.Anonymous.Triangles };
                        Geometry {
                            vertex_format: t.VertexFormat.0 as u32,
                            stride: t.VertexBuffer.StrideInBytes,
                            vertices: t.VertexCount,
                            index_format: t.IndexFormat.0 as u32,
                            indices: t.IndexCount,
                            transform: t.Transform3x4 != 0,
                            packed: job.decodes.iter().any(|x| x.0 == g),
                            quantised: job.positions.iter().any(|x| x.0 == g),
                            opaque: d.Flags.0 & 1 != 0,
                            source: job.sources[g],
                        }
                    })
                    .collect();
                with(&MADE, |m| m.insert(job.dest, Made { how: how.to_owned(), geometries }));
            }
        }
    }
    if descs.is_empty() {
        return passes;
    }
    // The layer's scratch, for a rehydrate call's builds.
    let scratch_len = local_scratch.peak;
    SCRATCH_MOST.fetch_max(scratch_len, Ordering::Relaxed);
    if scratch_limit != 0 {
        static SAVED_MIB: AtomicU64 = AtomicU64::new(0);
        let saved = (local_scratch.total - scratch_len) >> 20;
        if saved > SAVED_MIB.fetch_max(saved, Ordering::Relaxed) {
            tracing::info!(
                allocated_mib = scratch_len >> 20,
                unshared_mib = local_scratch.total >> 20,
                saved_mib = saved,
                "host ray tracing: temporary scratch reused within a build batch"
            );
        }
    }
    let scratch = if scratch_len == 0 {
        None
    } else {
        let Some(scratch) = brief_buffer(scratch_len, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "ray tracing scratch") else {
            // The structures stay mapped but unbuilt this time: they are taken out.
            let mut m = map();
            for (_, k, _) in &descs {
                m.as_mut().and_then(|m| gone(m, jobs[*k].dest));
            }
            return passes;
        };
        Some(scratch)
    };
    // SAFETY: a live buffer.
    let base = scratch.as_ref().map_or(0, |s| unsafe { s.GetGPUVirtualAddress() });
    // One barrier for the builds and the copies of the positions: both read what shaders
    // wrote earlier on this list (skinned vertices), and a copy written again in place may
    // have been read by a dispatch before it.
    let mut before = vec![uav_barrier()];
    if let Some(p) = &post {
        before.push(transition(&p.resource, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS));
    }
    // SAFETY: an open list; the post-build buffer is new, in the common state.
    unsafe { l4.ResourceBarrier(&before) };
    l.note_rt_write();
    l.used_own_pipeline("[layer: host ray-tracing builds]");
    // The copies of the positions, from what the builds read.
    let copied = !writes.is_empty();
    if copied {
        write_copies(&ready.copies, l, &jobs, &writes);
        passes = true;
    }
    // A workaround for the driver, not a D3D12 hazard ([`barrier_after_copies`]).
    if barrier_here(copied) {
        // SAFETY: an open list.
        unsafe { l4.ResourceBarrier(&[uav_barrier()]) };
    }
    crate::cardzones::own(l, "layer: ray-tracing structure builds");
    // SAFETY: an open list; the structures, scratch and inputs live while the list holds
    // them; the geometry descriptions live through the calls.
    unsafe {
        // (the post-build buffer's GPU address: a live buffer)
        let post_gpu = post.as_ref().map_or(0, |p| p.resource.GetGPUVirtualAddress());
        // Track scratch and destination intervals written since the last UAV barrier in this
        // batch. When the title supplies overlapping scratch ranges (or two builds in one batch
        // target overlapping destinations), insert a UAV barrier so back-to-back AS builds do not
        // race on shared scratch or BVH memory. Disjoint builds emit zero extra barriers.
        let mut active_scratch: Vec<(u64, u64)> = Vec::new();
        let mut active_dest: Vec<(u64, u64)> = Vec::new();
        for ((desc, _, slot), &(at, need, dest_size)) in descs.iter_mut().zip(&scratch_at) {
            let s_addr = match at {
                Ok(title) => title,
                Err(offset) => base + offset,
            };
            let s_range = (s_addr, s_addr.saturating_add(need));
            let d_addr = desc.DestAccelerationStructureData;
            let d_range = (d_addr, d_addr.saturating_add(dest_size));
            if batch_needs_barrier(&mut active_scratch, &mut active_dest, s_range, d_range) {
                l4.ResourceBarrier(&[uav_barrier()]);
            }
            desc.ScratchAccelerationStructureData = s_addr;
            let info = slot
                .filter(|_| !sized_here(true, desc.Inputs.Flags.0 as u32, keeps_whole))
                .map(
                    |s| D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                        DestBuffer: post_gpu + 8 * u64::from(s),
                        InfoType:
                            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
                    },
                );
            l4.BuildRaytracingAccelerationStructure(desc, info.as_ref().map(std::slice::from_ref));
        }
        l4.ResourceBarrier(&[uav_barrier()]);
    }
    for (dest, generation, shown) in tops {
        shown_built(l, dest, generation, shown);
    }
    give_sizes(l, post.as_ref(), &jobs, &descs);
    if let Some(post) = post {
        l.defer_host(move || crate::host::retire(BuildsRan(post.clone())));
    }
    if let Some(scratch) = &scratch {
        l.keep(scratch);
    }
    drop(omm_pins);
    drop(jobs);
    passes
}

/// D3D12's (and the title's build descriptions') `ALLOW_COMPACTION` build flag.
const ALLOW_COMPACTION: u32 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0 as u32;
/// D3D12's (and the title's build descriptions') `ALLOW_UPDATE` build flag.
const ALLOW_UPDATE: u32 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0 as u32;

/// Whether a build call puts a UAV barrier between its copies of the positions
/// ([`write_copies`]) and its first build: on an NVIDIA card under Wine, when the call recorded
/// copies.
///
/// D3D12 needs none there: the copies and the builds share no memory but their inputs
/// (vertices, indices, transforms), which both only read; the copies write only the pool, which
/// no build reads, and the builds write only their structures, scratch and compacted sizes.
///
/// The barrier is for the driver: on NVIDIA under vkd3d-proton, builds recorded right after the
/// copies' dispatches with no barrier between them can hang the card (Xid 109 CTX SWITCH
/// TIMEOUT), and making the copies finish first avoids that hang. Native Windows records none,
/// and other vendors none until such a hang is shown there. It is gated on Wine because
/// vkd3d-proton is the D3D12 there, and no vkd3d-proton or driver release is known to fix the
/// hang, so there is no version to test instead.
///
/// To retire it: on a vkd3d-proton or driver release that names a fix, make this false and run
/// a spot that hung every time without it (a scene with a burst of structure builds, such as
/// an explosion) several times on NVIDIA under vkd3d-proton; with no Xid through them, remove
/// this, [`barrier_here`], their tests and the call in `record_jobs`, and [`host_facts`] and
/// [`HostFacts`] when nothing else asks them.
fn barrier_after_copies(copied: bool, wine: bool, nvidia: bool) -> bool {
    copied && wine && nvidia
}

/// [`barrier_after_copies`] on this host; said once.
fn barrier_here(copied: bool) -> bool {
    let HostFacts { wine, nvidia } = host_facts();
    let barrier = barrier_after_copies(copied, wine, nvidia);
    if barrier {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                "host ray tracing: builds wait for the position copies (NVIDIA under Wine)"
            );
        });
    }
    barrier
}

/// What host workarounds ask of this host: Wine, and the card's vendor.
#[derive(Clone, Copy)]
struct HostFacts {
    /// It runs under Wine.
    wine: bool,
    /// Its card is a discrete NVIDIA one.
    nvidia: bool,
}

/// This host's [`HostFacts`]; asked once.
fn host_facts() -> HostFacts {
    static FACTS: OnceLock<HostFacts> = OnceLock::new();
    *FACTS.get_or_init(|| HostFacts {
        wine: crate::host::on_wine(),
        nvidia: host().is_some_and(|h| h.is_discrete_nvidia()),
    })
}

/// Whether a structure is kept whole: on an NVIDIA card under Wine, one built with
/// `ALLOW_UPDATE`. Its compacted size is answered as its full size (written by the CPU, no
/// post-build query, for its full build and its updates alike) and a compaction copy of it is
/// a clone, so no compacted structure is ever updated in place. D3D12 allows such updates, but
/// on NVIDIA under vkd3d-proton they fault (Xid 13 / 109 with reads of never-bound addresses)
/// once the title updates its compacted skinned structures every frame; other vendors keep the
/// memory compaction saves until the fault is shown there. It is gated on Wine because
/// vkd3d-proton is the D3D12 there, and no vkd3d-proton or driver release is known to fix the
/// fault, so there is no version to test instead. To retire it: on a vkd3d-proton or
/// driver release that names a fix, make this false and run a scene that faulted every time
/// without it (a cutscene whose skinned structures the title updates every frame) several times
/// on NVIDIA under vkd3d-proton; with no Xid through it, remove `kept_whole`, [`keeps_whole`],
/// [`sized_here`], [`AsClone::Whole`], `C_COMPACT_WHOLE` and their uses.
fn kept_whole(updatable: bool, wine: bool, nvidia: bool) -> bool {
    updatable && wine && nvidia
}

/// Whether a build with these flags has its compacted size written by the CPU, so no
/// post-build query is attached to it: one with a compacted size's qword (`slot`) that is kept
/// whole (`whole`, given whether it takes updates: [`keeps_whole`]).
fn sized_here(slot: bool, flags: u32, whole: impl FnOnce(bool) -> bool) -> bool {
    slot && whole(flags & ALLOW_UPDATE != 0)
}

/// Why a compaction copy is made as a clone, each counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AsClone {
    /// Its source was built without `ALLOW_COMPACTION`.
    Unflagged,
    /// Its source is kept whole ([`kept_whole`]).
    Whole,
}

impl AsClone {
    /// Why a compaction copy of a source is made as a clone (`compactable`: built with
    /// `ALLOW_COMPACTION`; `whole`: whether it is kept whole, [`keeps_whole`]); `None`: it
    /// compacts, to the size the card wrote.
    fn of(compactable: bool, whole: impl FnOnce() -> bool) -> Option<Self> {
        if !compactable {
            Some(Self::Unflagged)
        } else if whole() {
            Some(Self::Whole)
        } else {
            None
        }
    }

    /// A compaction copy made as a clone for this reason.
    fn count(self) {
        let at = match self {
            Self::Unflagged => C_COMPACT_UNFLAGGED,
            Self::Whole => C_COMPACT_WHOLE,
        };
        C[at].fetch_add(1, Ordering::Relaxed);
    }
}

/// [`kept_whole`] on this host; said once.
fn keeps_whole(updatable: bool) -> bool {
    let HostFacts { wine, nvidia } = host_facts();
    let whole = kept_whole(updatable, wine, nvidia);
    if whole {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                "host ray tracing: NVIDIA under Wine, structures that take updates are not compacted"
            );
        });
    }
    whole
}

/// A [`PostBuild`] of `qwords` qwords, zeroed; `None` (counted: no buffer) when it cannot be
/// made, and then the call's structures have no compacted size.
fn post_build(qwords: u64) -> Option<Arc<PostBuild>> {
    let (resource, data) = host()?.shared_scratch(crate::hostmem::Pool::RayTracing, qwords * 8).or_else(|| {
        C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
        None
    })?;
    crate::host::name(&resource, || "host ray tracing: compacted sizes".into());
    // SAFETY: the mapping of a buffer of that many bytes.
    unsafe { std::ptr::write_bytes(data, 0, qwords as usize * 8) };
    Some(Arc::new(PostBuild { resource, data, ran: std::sync::atomic::AtomicBool::new(false) }))
}

/// After the builds of [`record_jobs`] on `l` (their post-build information
/// written into `post`, in unordered access), each title ask for a compacted size of a
/// structure built here is answered: the qword copied from `post` into the host copy of the
/// title's destination, declared written, so that the layer puts it back into title memory
/// after the submission, where the title reads it (`gbuf_readback_size_qword_then_alloc_q`,
/// two BVH frames later). As a title copy into that memory is (`list.rs` `copy_owned`): a
/// buffer object there leaves its class first; a destination whose copy is the GPU's own
/// memory, or that has no copy, is not answered (counted).
fn give_sizes(
    l: &HostList,
    post: Option<&Arc<PostBuild>>,
    jobs: &[Job],
    descs: &[(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, usize, Option<u32>)],
) {
    // The build passes already ended with a UAV barrier ([`record_jobs`]), so none is added
    // before the sizes' copies, and after them only the written buffers are named.
    // `LARP_RT_SKIP_POST_UAV=0` brings the global barriers back.
    let narrow = skip_post_uav();
    let mut seen = BTreeSet::new();
    let mut after = Vec::new();
    if let Some(post) = post {
        let barriers = [
            transition(&post.resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE),
            uav_barrier(),
        ];
        // SAFETY: an open list; the buffer was written by this list's builds.
        unsafe { l.list.ResourceBarrier(&barriers[..if narrow { 1 } else { 2 }]) };
        l.keep(&post.resource);
    }
    for (_, k, slot) in descs {
        let job = &jobs[*k];
        if job.posts.is_empty() {
            continue;
        }
        let (Some(post), Some(slot)) = (post, slot) else {
            // Built without ALLOW_COMPACTION, or the call's post-build buffer could not be
            // made.
            let why = if job.flags & ALLOW_COMPACTION == 0 { C_POST_UNFLAGGED } else { C_POST_NO_BUFFER };
            C[why].fetch_add(job.posts.len() as u64, Ordering::Relaxed);
            continue;
        };
        for &dest in &job.posts {
            // At a piece's address (`crate::pieces`): not memory; refused.
            if crate::pieces::holds(dest, 8) {
                crate::pieces::refused(crate::pieces::Refused::PostBuild, dest, 8);
                continue;
            }
            crate::bufobj::destination(dest as usize, 8);
            // The destination is a slot of the title's staging buffer, memory the GPU owns
            // (the write-combined heap): the size is stored there when the list has run, and
            // the slot remembers its answer for the title's own copy of it into the entry's
            // readback buffer ([`size_copied`]), which is what its CPU reads.
            if crate::regions::owned(dest as usize, 8) {
                let from = post.data as usize + 8 * *slot as usize;
                l.defer_write(dest as *mut u8, crate::queue::Written::Mapped(from), 8);
                SLOTS.lock().unwrap_or_else(|e| e.into_inner()).insert(dest, (post.clone(), from));
                continue;
            }
            let Some(copy) = crate::shadow::find(dest, 8).filter(|c| c.left(dest) >= 8 && !c.owned() && !c.uploaded())
            else {
                C[C_POST_NO_COPY].fetch_add(1, Ordering::Relaxed);
                continue;
            };
            copy.refresh(l, dest, 8, Ask::sized(Who::RtRange, 8));
            copy.gpu_writes(l, dest, 8);
            // SAFETY: an open list; both buffers live while the list holds them (the copy is
            // kept by its refresh).
            unsafe { l.list.CopyBufferRegion(&copy.buffer, copy.offset(dest), &post.resource, 8 * u64::from(*slot), 8) };
            if narrow && seen.insert(copy.buffer.as_raw() as usize) {
                after.push(uav_barrier_for(&copy.buffer));
            }
            C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
        }
    }
    if !narrow {
        after.push(uav_barrier());
    }
    if !after.is_empty() {
        // SAFETY: an open list; the list keeps every buffer named (each copy's refresh).
        unsafe { l.list.ResourceBarrier(&after) };
    }
}

fn skip_post_uav() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_RT_SKIP_POST_UAV").is_ok_and(|v| v.trim() == "0"))
}

/// Thread groups a pass of ours dispatches at most in x; its threads step by the threads
/// dispatched (D3D12's limit is 65535).
const MOST_GROUPS: u32 = 65535;

/// The instance counts the title asked top-level sizes for ([`prebuild`]): the host's size to
/// the largest count answered with it. The title sizes a top level's memory once, by a
/// prebuild of its capacity (`xmem_bvh_tlas_prebuild`), and builds any count up to that there.
static TOP_ASKS: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

fn top_asks() -> std::sync::MutexGuard<'static, BTreeMap<u64, u32>> {
    TOP_ASKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The top levels' instance arrays by the structure's name, from its first build until the
/// title gives the memory at that name back ([`arrays_end`]). Taken with no other lock of this
/// module held but the pool's inside it.
static ARRAYS: Mutex<BTreeMap<u64, Arc<Range>>> = Mutex::new(BTreeMap::new());

fn arrays() -> std::sync::MutexGuard<'static, BTreeMap<u64, Arc<Range>>> {
    ARRAYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title gives `len` bytes of structure memory at `at` back: the instance arrays of the
/// top levels named there go (a list or record that holds one keeps it until it is reset or
/// replaced).
fn arrays_end(at: u64, len: u64) {
    let ended: Vec<Arc<Range>> = {
        let mut a = arrays();
        let names: Vec<u64> = a.range(at..at + len.max(1)).map(|(&n, _)| n).collect();
        names.into_iter().filter_map(|n| a.remove(&n)).collect()
    };
    drop(ended);
}

/// The range of top-level `job`'s instance array: one for the structure's name, at one place
/// from its first build on. The structure is built in place at its name, so a list recorded
/// before a build and run after it traces the new structure: the array it bound when it was
/// recorded ([`structure`]) must be the one that build writes, in the same list order. So the
/// array is made for every count the title can build there: the largest count it asked a
/// top-level size for that fits the range it gave the structure ([`TOP_ASKS`]: its capacity),
/// and no less than this build's. A build of more instances than the array holds gets a new
/// one at another place (counted: must be 0; a list recorded before then reads the old one,
/// which is short of the new structure's instances). `None` when the pool has no room
/// (counted): the top level gets no host structure.
fn instance_array(job: &Job) -> Option<Arc<Range>> {
    let len = u64::from(job.count) * 4;
    if let Some(r) = arrays().get(&job.dest).filter(|r| r.len >= len) {
        return Some(r.clone());
    }
    // A build into a block carries its range from the call ([`placed`]); a rehydrate's has no
    // block and asks here (the arena's entries take a lock of the title's).
    let given = match job.block {
        Some(_) => job.range,
        None => range_at(job.dest).map_or(0, |r| r.1),
    };
    let most = top_asks().range(..=given).map(|(_, &count)| count).max().unwrap_or(0);
    let made = allocate(u64::from(most.max(job.count)) * 4, 0, true);
    match &made {
        Some(r) => {
            if arrays().insert(job.dest, r.clone()).is_some() {
                POS[X_ARRAYS_MOVED].fetch_add(1, Ordering::Relaxed);
            }
        }
        None => {
            map().as_mut().and_then(|m| gone(m, job.dest));
        }
    }
    made
}

/// Records [`TRIANGLES`] for each bottom level of `writes` (its job in `jobs`, its range):
/// one dispatch a geometry, from the geometry descriptions as the build takes them (the
/// decoded indices and positions in place of the console's formats).
fn write_copies(copies: &Copies, l: &HostList, jobs: &[Job], writes: &[(usize, Arc<Range>)]) {
    l.used_own_pipeline("[layer: position copies]");
    crate::cardzones::own(l, "layer: position copies for the builds");
    copies.triangles.bind(l);
    let align = |a: u64| (a & !15, (a & 15) as u32);
    for (k, range) in writes {
        let job = &jobs[*k];
        let geometries = job.geometries.len() as u32;
        let mut first = 0u32;
        for (g, d) in job.geometries.iter().enumerate() {
            let triangles = triangles_of(d);
            // SAFETY: triangle descriptions (`geometry` makes only those).
            let t = unsafe { d.Anonymous.Triangles };
            let index_size = match t.IndexFormat {
                DXGI_FORMAT_R16_UINT => 2,
                DXGI_FORMAT_R32_UINT => 4,
                _ => 0,
            };
            // (a view nothing reads, where a geometry has no such buffer: the vertices', or the
            // pool's)
            let any = if t.VertexBuffer.StartAddress != 0 { t.VertexBuffer.StartAddress } else { copies.gpu };
            let (vb, vbias) = align(any);
            let (ib, ibias) = align(if index_size != 0 && t.IndexBuffer != 0 { t.IndexBuffer } else { any });
            let (tf, tbias) = align(if t.Transform3x4 != 0 { t.Transform3x4 } else { any });
            let groups = triangles.div_ceil(64).clamp(1, MOST_GROUPS);
            let constants = [
                triangles,
                first,
                g as u32,
                geometries,
                t.VertexFormat.0 as u32,
                t.VertexBuffer.StrideInBytes as u32,
                t.VertexCount,
                vbias,
                index_size,
                ibias,
                u32::from(t.Transform3x4 != 0),
                tbias,
                groups * 64,
                0,
                0,
                0,
            ];
            // SAFETY: an open list; the inputs live while the list holds them (their copies, the
            // call's decode buffer), the pool as long as the process.
            unsafe {
                l.list.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
                l.list.SetComputeRootShaderResourceView(1, vb);
                l.list.SetComputeRootShaderResourceView(2, ib);
                l.list.SetComputeRootShaderResourceView(3, tf);
                l.list.SetComputeRootUnorderedAccessView(4, copies.gpu + range.at);
                l.list.Dispatch(groups, 1, 1);
            }
            first += triangles;
        }
        l.hold(Box::new(range.clone()));
        POS[X_WRITTEN].fetch_add(1, Ordering::Relaxed);
        POS[X_TRIANGLES].fetch_add(u64::from(first), Ordering::Relaxed);
    }
}

/// Counts (diagnostics) the instances of a top-level build (`described`, as the call read them)
/// whose bottom level has a copy, and those whose bottom level has a host structure without
/// one, by the instance pass's table of (title, host) pairs and the copies' offsets beside it;
/// and those that name no host structure at an address whose structure ended with its memory
/// ([`ENDED`]).
#[cfg(feature = "diagnostics")]
fn count_instances(described: &[[u32; 16]], table: &[u64], offsets: &[u32]) {
    let (mut with, mut without) = (0u64, 0u64);
    let mut unnamed: Vec<u64> = Vec::new();
    for d in described {
        let bottom = u64::from(d[14]) | u64::from(d[15]) << 32;
        if bottom == 0 {
            continue;
        }
        // (the table's title addresses are sorted, as the pass searches them)
        let (mut lo, mut hi) = (0, offsets.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if table[2 * mid] < bottom {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo < offsets.len() && table[2 * lo] == bottom {
            if offsets[lo] != NONE {
                with += 1;
            } else {
                without += 1;
            }
        } else {
            unnamed.push(bottom);
        }
    }
    POS[X_WITH].fetch_add(with, Ordering::Relaxed);
    POS[X_WITHOUT].fetch_add(without, Ordering::Relaxed);
    if !unnamed.is_empty() {
        let n = self::with(&ENDED, |e| unnamed.iter().filter(|a| e.contains_key(a)).count());
        C[C_NAMED_ENDED].fetch_add(n as u64, Ordering::Relaxed);
    }
}

#[inline]
fn ranges_overlap((a0, a1): (u64, u64), (b0, b1): (u64, u64)) -> bool {
    a0 < b1 && b0 < a1
}

/// `LARP_RT_SCRATCH_BATCH_MB` bounds the shared temporary buffer, apart from single builds
/// that need more. Zero keeps each build's scratch range distinct.
fn scratch_batch_limit() -> u64 {
    static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        let mib = std::env::var("LARP_RT_SCRATCH_BATCH_MB")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|&mib| mib <= 512)
            .unwrap_or(0);
        if mib != 0 {
            tracing::info!(mib, "host ray tracing: temporary scratch batch budget (LARP_RT_SCRATCH_BATCH_MB)");
        }
        mib << 20
    })
}

#[derive(Default)]
struct BatchScratch {
    end: u64,
    peak: u64,
    total: u64,
}

impl BatchScratch {
    /// Offsets are used only for layer-owned scratch. Reusing an interval makes the existing
    /// `batch_needs_barrier` check order the overlapping builds before the write.
    fn place(&mut self, need: u64, limit: u64) -> u64 {
        let aligned = need.max(1).next_multiple_of(256);
        let fits = limit == 0 || self.end.saturating_add(aligned) <= limit;
        let start = if fits { self.end } else { 0 };
        self.end = start + aligned;
        self.peak = self.peak.max(self.end);
        self.total += aligned;
        start
    }
}

/// Returns `true` when the next acceleration-structure build in a batch overlaps any scratch or
/// destination interval written since the previous UAV barrier, resetting the active sets to this
/// build so callers emit a `uav_barrier()` before recording it.
fn batch_needs_barrier(
    active_scratch: &mut Vec<(u64, u64)>,
    active_dest: &mut Vec<(u64, u64)>,
    scratch: (u64, u64),
    dest: (u64, u64),
) -> bool {
    let overlaps = active_scratch.iter().any(|&r| ranges_overlap(scratch, r))
        || active_dest.iter().any(|&r| ranges_overlap(dest, r));
    if overlaps {
        active_scratch.clear();
        active_dest.clear();
    }
    active_scratch.push(scratch);
    active_dest.push(dest);
    overlaps
}

/// Checks whether an existing structure `(top, updatable, build_flags, geom_sig)` can legally be
/// updated in place with `PERFORM_UPDATE` (`flags` and `geom_sig`).
///
/// D3D12 and Vulkan (`VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR`, including
/// `VUID-vkCmdBuildAccelerationStructuresKHR-primitiveCount-03769`) require the non-update build
/// flags, level, geometry count/types/flags/formats/counts, transform presence, and primitive or
/// instance counts to match the original build.
#[inline]
fn update_compatible(existing: (bool, bool, u32, u64), top: bool, flags: u32, geom_sig: u64) -> bool {
    existing.0 == top && existing.1 && existing.2 == (flags & !0x20) && existing.3 == geom_sig
}

/// The bytes a build writes at its destination: an update, the standing structure's size
/// (`standing`; a full build's when none is mapped there); a full build, `full`.
#[inline]
fn build_writes(updating: bool, standing: Option<u64>, full: u64) -> u64 {
    if updating {
        standing.unwrap_or(full)
    } else {
        full
    }
}

/// The most bytes a build may write at its destination: the span taken for it in a reserved
/// block (`span`) and the range the title gave the destination (`range`, a build into a block),
/// whichever is smaller. Neither (a rehydrate's): not limited here, its lease's size is.
#[inline]
fn build_room(span: Option<u64>, range: Option<u64>) -> u64 {
    span.unwrap_or(u64::MAX).min(range.unwrap_or(u64::MAX))
}

/// Whether a copy's source `[source, source + source_size)` and destination
/// `[dest, dest + dest_size)` share no byte; false for an empty range or one past the
/// address space.
#[inline]
fn disjoint_copy(source: u64, source_size: u64, dest: u64, dest_size: u64) -> bool {
    source_size != 0
        && dest_size != 0
        && source
            .checked_add(source_size)
            .zip(dest.checked_add(dest_size))
            .is_some_and(|(source_end, dest_end)| source_end <= dest || dest_end <= source)
}

/// The structure each of `jobs` updates in place, from map `m` before the call records them:
/// the one at an update's destination that takes it ([`update_compatible`]). `None` for a full
/// build, and for a job whose destination an earlier job of the call builds again (that one's
/// structure is not made yet).
fn standing<'a>(
    m: Option<&'a BTreeMap<u64, Structure>>,
    jobs: &[Job],
    index: usize,
) -> Option<&'a Structure> {
    let j = jobs.get(index)?;
    if j.flags & 0x20 == 0 || jobs[..index].iter().any(|earlier| earlier.dest == j.dest) {
        return None;
    }
    let s = m?.get(&j.dest)?;
    let sig = geom_signature(j.top, j.count, &j.geometries);
    update_compatible((s.top, s.updatable, s.build_flags, s.geom_sig), j.top, j.flags, sig).then_some(s)
}

/// Whether a build with `flags` writes its compacted size (D3D12 post-build information) into
/// a qword of the call's [`PostBuild`]: built with `ALLOW_COMPACTION`, and, for an update
/// (`standing`: whether the structure it updates may still be compacted), only while that
/// structure may be compacted, whose copy reads its newest size ([`Structure::compacted_size`]),
/// or where the title asks. A compacted structure the title updates every frame asks for
/// nothing: each size it wrote was a query and a copy on the card for no reader.
fn takes_size(flags: u32, standing: Option<bool>, asked: bool) -> bool {
    flags & ALLOW_COMPACTION != 0 && (standing.unwrap_or(true) || asked)
}

/// Stable signature of an RT structure's geometry/instance layout for validating in-place
/// `PERFORM_UPDATE` compatibility.
fn geom_signature(top: bool, count: u32, geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    top.hash(&mut h);
    count.hash(&mut h);
    if !top {
        geometries.len().hash(&mut h);
        for d in geometries {
            d.Type.0.hash(&mut h);
            d.Flags.0.hash(&mut h);
            if d.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                // SAFETY: `d.Type` is `D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES`.
                let t = unsafe { d.Anonymous.Triangles };
                t.VertexFormat.0.hash(&mut h);
                t.VertexCount.hash(&mut h);
                t.IndexFormat.0.hash(&mut h);
                t.IndexCount.hash(&mut h);
                (t.Transform3x4 != 0).hash(&mut h);
            } else if d.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS {
                // SAFETY: `d.Type` is `D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS`.
                let a = unsafe { d.Anonymous.AABBs };
                a.AABBCount.hash(&mut h);
            }
        }
    }
    h.finish()
}

fn geom_signature_with_omms(
    top: bool,
    count: u32,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    omm_arrays: &[u64],
) -> u64 {
    let base = geom_signature(top, count, geometries);
    if omm_arrays.is_empty() || !omm_arrays.iter().any(|&a| a != 0) {
        return base;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base.hash(&mut h);
    omm_arrays.hash(&mut h);
    h.finish()
}

struct OmmBuildPin {
    descs: Box<[D3D12_RAYTRACING_GEOMETRY_DESC]>,
    _tris: Box<[D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC]>,
    _links: Box<[larp_shader::emit::omm::d3d12::Linkage]>,
}

fn link_desc(
    desc: &mut D3D12_RAYTRACING_GEOMETRY_DESC,
    triangles: *const D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
    linkage: *const larp_shader::emit::omm::d3d12::Linkage,
) {
    use larp_shader::emit::omm::d3d12 as ommd;
    desc.Type = D3D12_RAYTRACING_GEOMETRY_TYPE(ommd::GEOMETRY_TYPE_OMM_TRIANGLES);
    // SAFETY: `desc.Anonymous` is at least two pointers wide (`ommd::OmmTriangles`);
    // `triangles` and `linkage` live through every use of `desc`.
    unsafe {
        std::ptr::write(
            (&raw mut desc.Anonymous).cast::<ommd::OmmTriangles>(),
            ommd::OmmTriangles { triangles: triangles.cast(), linkage },
        );
    }
}

fn build_omm_pin(
    base: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    links: &[Option<crate::rt_omm_bake::OmmLink>],
) -> OmmBuildPin {
    let linked_count = links.iter().filter(|l| l.is_some()).count();
    let mut tris_vec = Vec::with_capacity(linked_count);
    let mut links_vec = Vec::with_capacity(linked_count);
    let mut indices = Vec::with_capacity(base.len());
    for (g, link) in base.iter().zip(links) {
        if let Some(link) = link {
            // SAFETY: base geometries are `TRIANGLES`.
            tris_vec.push(unsafe { g.Anonymous.Triangles });
            links_vec.push(link.linkage);
            indices.push(Some(tris_vec.len() - 1));
        } else {
            indices.push(None);
        }
    }
    let tris_box = tris_vec.into_boxed_slice();
    let links_box = links_vec.into_boxed_slice();
    let mut descs = base.to_vec();
    for (g, slot) in descs.iter_mut().zip(indices) {
        if let Some(i) = slot {
            let t = std::ptr::from_ref(&tris_box[i]);
            let l = std::ptr::from_ref(&links_box[i]);
            link_desc(g, t, l);
        }
    }
    OmmBuildPin {
        descs: descs.into_boxed_slice(),
        _tris: tris_box,
        _links: links_box,
    }
}

/// Records the wait `wait` on one side of a structure copy, under Wine only.
/// vkd3d-proton turns the UAV barriers around the copy into a barrier on the
/// build and trace stages. The Vulkan spec allows that, but on NVIDIA's
/// driver it did not hold the copy back: loads that compact many structures
/// faulted the card (an MMU fault at an address never mapped) until a barrier
/// named the copy stage. On Windows the UAV barriers are enough, and nothing
/// is recorded.
fn structure_copy_wait(l: &HostList, wait: crate::barriers::Wait) {
    if crate::host::on_wine() {
        crate::barriers::wait(l, wait);
    }
}

fn uav_barrier() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
        },
    }
}

fn uav_barrier_for(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // SAFETY: borrowed pointer; barrier does not release it (same as host::transition).
                pResource: unsafe { std::mem::transmute_copy(resource) },
            }),
        },
    }
}

/// Deduplicated resources that need a UAV barrier ahead of
/// `CopyRaytracingAccelerationStructure` and its accompanying positions-pool
/// copy dispatch in [`copied`]: always `from`, `dest` when distinct from `from`
/// (ordering against prior reads/writes to a reused destination buffer on the
/// same list), and `pool` when the positions copy dispatch runs (RAW/WAR on
/// `ready.copies._pool`).
fn pre_copy_uav_targets<T: Copy + Eq>(from: T, dest: T, pool: Option<T>) -> ([T; 3], usize) {
    let mut out = [from; 3];
    let mut len = 1;
    if dest != from {
        out[len] = dest;
        len += 1;
    }
    if let Some(p) = pool
        && !out[..len].contains(&p)
    {
        out[len] = p;
        len += 1;
    }
    (out, len)
}

// ---- our passes ----

/// A compute pass of ours.
struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

impl Pass {
    fn bind(&self, l: &HostList) {
        // SAFETY: an open list; the objects live as long as the process.
        unsafe {
            l.list.SetComputeRootSignature(&self.root);
            l.list.SetPipelineState(&self.pso);
        }
    }
}

/// Root parameters: `constants` constants at b0, then root SRVs and UAVs from register 0 each.
struct RootShape {
    constants: u32,
    srvs: u32,
    uavs: u32,
}

const DECODE_ROOT: RootShape = RootShape { constants: 5, srvs: 1, uavs: 1 };
const POSITIONS_ROOT: RootShape = RootShape { constants: 4, srvs: 1, uavs: 1 };
/// [`INSTANCES`]: the copies' offsets beside the table (t2), the instance array (u2).
const INSTANCES_ROOT: RootShape = RootShape { constants: 4, srvs: 3, uavs: 3 };
const TRIANGLES_ROOT: RootShape = RootShape { constants: 16, srvs: 3, uavs: 1 };
const COPY_ROOT: RootShape = RootShape { constants: 4, srvs: 0, uavs: 1 };

/// One of our passes, `source` compiled for a root signature of `shape`.
fn pass(device: &ID3D12Device, what: &str, source: &str, shape: &RootShape) -> Option<Pass> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if compiled.is_err() {
        let text = errors.map(|e| {
            // SAFETY: the blob's own bytes.
            let b = unsafe { std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()) };
            String::from_utf8_lossy(b).into_owned()
        });
        tracing::warn!(what, errors = text.unwrap_or_default(), "host ray tracing: a pass of ours does not compile");
        return None;
    }
    let code = code?;
    let mut params = vec![crate::host::root_param_constants(0, shape.constants)];
    params.extend((0..shape.srvs).map(|r| crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, r)));
    params.extend((0..shape.uavs).map(|r| crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, r)));
    let root = crate::host::root_signature_from_params(device, &params).ok()?;
    // SAFETY: the blob's own bytes; the root signature outlives the call.
    let pso = unsafe {
        let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
            ..Default::default()
        })
    };
    match pso {
        Ok(pso) => Some(Pass { root, pso }),
        Err(e) => {
            tracing::warn!(what, error = %e, "host ray tracing: a pass of ours has no pipeline");
            None
        }
    }
}

/// The bytes [`DECODE`] writes for `triangles` triangles, on 256 bytes: 12 a pair.
fn decoded_indices(triangles: u32) -> u64 {
    (u64::from(triangles.div_ceil(2)) * 12).next_multiple_of(256)
}

/// Every input that can change the packed-index decode shader's output.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct DecodeKey {
    source: u64,
    bias: u64,
    triangles: u32,
    swap: bool,
    vertex_count: u32,
    ib_bytes: u32,
}

/// Per-job offsets and the entries that actually need a dispatch.
struct DecodePlan {
    offsets: Vec<Vec<u64>>,
    dispatch: Vec<Vec<bool>>,
    bytes: u64,
}

/// Plans packed-index outputs in job order. A selected decode reuses an earlier slot only when
/// every shader input matches. Callers make a separate plan for transient and kept allocations.
fn job_decode_keys(jobs: &[Job]) -> Vec<Vec<DecodeKey>> {
    jobs.iter()
        .map(|job| {
            job.decodes
                .iter()
                .map(|&(g, (source, bias), triangles, swap, ib_bytes)| {
                    // SAFETY: `geometry` only puts triangle descriptions in `decodes`.
                    let vertex_count = unsafe { job.geometries[g].Anonymous.Triangles.VertexCount };
                    DecodeKey { source, bias, triangles, swap, vertex_count, ib_bytes }
                })
                .collect()
        })
        .collect()
}

fn plan_decode_offsets(keys: &[Vec<DecodeKey>], selected: &[bool], share: bool) -> DecodePlan {
    assert_eq!(keys.len(), selected.len());
    let mut offsets = vec![Vec::new(); keys.len()];
    let mut dispatch = vec![Vec::new(); keys.len()];
    let mut shared: HashMap<DecodeKey, u64> = HashMap::new();
    let mut bytes = 0u64;

    for (job, job_keys) in keys.iter().enumerate() {
        if !selected[job] {
            continue;
        }
        for &key in job_keys {
            let (at, first) = if share {
                if let Some(&at) = shared.get(&key) {
                    (at, false)
                } else {
                    let at = bytes;
                    bytes += decoded_indices(key.triangles);
                    shared.insert(key, at);
                    (at, true)
                }
            } else {
                let at = bytes;
                bytes += decoded_indices(key.triangles);
                (at, true)
            };
            offsets[job].push(at);
            dispatch[job].push(first);
        }
    }

    DecodePlan { offsets, dispatch, bytes }
}

/// Experimental packed-index sharing; disabled unless explicitly enabled for an A/B run.
fn share_packed_indices() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_RT_SHARE_PACKED_INDICES"))
}

#[cfg(test)]
mod packed_index_sharing_tests {
    use super::{DecodeKey, decoded_indices, plan_decode_offsets};

    fn key() -> DecodeKey {
        DecodeKey {
            source: 0x1000,
            bias: 12,
            triangles: 4,
            swap: false,
            vertex_count: 64,
            ib_bytes: 384,
        }
    }

    #[test]
    fn exact_shader_inputs_share_one_output_across_jobs() {
        let k = key();
        let plan = plan_decode_offsets(&[vec![k, k], vec![k]], &[true, true], true);
        let one = decoded_indices(k.triangles);
        assert_eq!(plan.bytes, one);
        assert_eq!(plan.offsets, vec![vec![0, 0], vec![0]]);
        assert_eq!(plan.dispatch, vec![vec![true, false], vec![false]]);
    }

    #[test]
    fn every_shader_input_is_part_of_the_sharing_key() {
        let k = key();
        let decoys = [
            DecodeKey { source: k.source + 16, ..k },
            DecodeKey { bias: k.bias + 4, ..k },
            DecodeKey { triangles: k.triangles + 1, ..k },
            DecodeKey { swap: true, ..k },
            DecodeKey { vertex_count: k.vertex_count + 1, ..k },
            DecodeKey { ib_bytes: k.ib_bytes + 4, ..k },
        ];
        let keys = std::iter::once(k).chain(decoys).collect::<Vec<_>>();
        let plan = plan_decode_offsets(&[keys.clone()], &[true], true);
        let one = decoded_indices(k.triangles);
        assert_eq!(plan.bytes, one + decoys.iter().map(|d| decoded_indices(d.triangles)).sum::<u64>());
        assert_eq!(plan.offsets[0].iter().copied().collect::<std::collections::HashSet<_>>().len(), keys.len());
        assert!(plan.dispatch[0].iter().all(|dispatch| *dispatch));
    }

    #[test]
    fn opt_out_keeps_one_dispatch_and_slot_per_geometry() {
        let k = key();
        let plan = plan_decode_offsets(&[vec![k, k], vec![k]], &[true, true], false);
        let one = decoded_indices(k.triangles);
        assert_eq!(plan.bytes, 3 * one);
        assert_eq!(plan.offsets, vec![vec![0, one], vec![2 * one]]);
        assert!(plan.dispatch.iter().flatten().all(|dispatch| *dispatch));
    }

    #[test]
    fn kept_and_transient_plans_do_not_share_lifetimes() {
        let k = key();
        let kept = plan_decode_offsets(&[vec![k]], &[true], true);
        let transient = plan_decode_offsets(&[vec![k]], &[true], true);
        assert_eq!(kept.offsets[0], vec![0]);
        assert_eq!(transient.offsets[0], vec![0]);
        assert_eq!(kept.bytes, decoded_indices(k.triangles));
        assert_eq!(transient.bytes, decoded_indices(k.triangles));
    }

    #[test]
    fn replanning_after_a_consumer_is_removed_promotes_the_next_dispatch() {
        let k = key();
        let before = plan_decode_offsets(&[vec![k], vec![k]], &[true, true], true);
        assert_eq!(before.dispatch, vec![vec![true], vec![false]]);

        // The first job may be removed when its other decoded input could not be allocated.
        let after = plan_decode_offsets(&[vec![k]], &[true], true);
        assert_eq!(after.dispatch, vec![vec![true]]);
        assert_eq!(after.bytes, decoded_indices(k.triangles));
    }
}

/// The console's packed index buffer (DXGI format 53) as 16-bit
/// indices (R16_UINT, what the title's prebuilds are told; an index is one of the buffer's
/// 16-bit values), in triangle order, one pair of triangles a thread: the pair's six indices are
/// three whole dwords at 12 bytes a pair, so no two threads write one dword (a store to a
/// `RWByteAddressBuffer` is of dwords). The last pair of an odd count has a second triangle of
/// 0 0 0, past the build's index count. At `bias` bytes into t0: a 12-byte header (dword 0 bits
/// 16:0 the block records, dword 1 the triangle dwords), the 16-byte block records, a dword per
/// triangle (corners in bits 6:0, 13:7, 20:14, block in 31:21), then the 16-bit indices; a
/// block's base in indices is its record's dword 0 bit 14 << 16 | dword 1 bits 15:0. A triangle
/// past the triangle dwords is 0 0 0. `swap`: corners 0 and 2 change places (the geometry's
/// stride bit 15).
const DECODE: &str = r"
cbuffer C : register(b0) { uint triangles; uint swap; uint bias; uint vertex_count; uint ib_bytes; };
ByteAddressBuffer ib : register(t0);
RWByteAddressBuffer outb : register(u0);
uint u16at(uint o) {
    uint a = bias + o;
    uint w = ib.Load(a & ~3u);
    return (w >> ((a & 2u) * 8u)) & 0xFFFFu;
}
uint3 corners(uint t, uint first, uint words, uint blocks, uint at) {
    if (t >= triangles || t >= words) return uint3(0u, 0u, 0u);
    uint tri = ib.Load(bias + first + 4u * t);
    uint id = tri >> 21;
    if (id >= blocks) return uint3(0u, 0u, 0u);
    uint2 rec = ib.Load2(bias + 12u + 16u * id);
    uint base = (((rec.x >> 14) & 1u) << 16) | (rec.y & 0xFFFFu);
    uint c0 = tri & 0x7Fu;
    uint c1 = (tri >> 7) & 0x7Fu;
    uint c2 = (tri >> 14) & 0x7Fu;
    if (swap != 0u) { uint c = c0; c0 = c2; c2 = c; }
    uint max_c = max(c0, max(c1, c2));
    uint max_off = 2u * (base + max_c);
    uint stream_bytes = ib_bytes - at;
    if (stream_bytes < 4u || (max_off & ~3u) > stream_bytes - 4u) return uint3(0u, 0u, 0u);
    uint3 v = uint3(u16at(at + 2u * (base + c0)), u16at(at + 2u * (base + c1)), u16at(at + 2u * (base + c2)));
    if (v.x >= vertex_count || v.y >= vertex_count || v.z >= vertex_count) {
        return uint3(0u, 0u, 0u);
    }
    return v;
}
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint p = id.x;
    if (2u * p >= triangles) return;
    uint blocks = ib.Load(bias) & 0x1FFFFu;
    uint words = ib.Load(bias + 4u);
    uint first = 12u + 16u * blocks;
    if (vertex_count == 0u || first > ib_bytes || words > ((ib_bytes - first) >> 2)) {
        outb.Store3(12u * p, uint3(0u, 0u, 0u));
        return;
    }
    uint at = first + 4u * words;
    uint3 a = corners(2u * p, first, words, blocks, at);
    uint3 b = corners(2u * p + 1u, first, words, blocks, at);
    outb.Store3(12u * p, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
}
";

/// Bytes of vertex format 16's header before the vertex buffer ([`POSITIONS`]).
const HEADER: u64 = 32;

/// [`POSITIONS`] on the CPU, for the report: one vertex (dwords `d0`, `d1`) with its geometry's
/// header (8 dwords).
#[cfg(feature = "diagnostics")]
fn quantised(header: &[u32; 8], d0: u32, d1: u32) -> [f64; 3] {
    let q = [d0 >> 8, ((d1 & 0xFFFF) << 8) | (d0 & 0xFF), d1 >> 16];
    let p: [f32; 3] = std::array::from_fn(|i| q[i] as f32 * f32::from_bits(header[4 + i]) + f32::from_bits(header[i]));
    let p = p.map(f64::from);
    match header[3] {
        0 => [p[2], p[1], p[0]],
        1 => [p[1], p[2], p[0]],
        _ => p,
    }
}

/// The console's vertex format 16, a quantised position of 8 bytes, as the console's builder
/// decodes it (`LeafRehydration` block 404), written as R32G32B32_FLOAT
/// for every vertex of a geometry, one vertex a thread. [`HEADER`] bytes before the vertex
/// buffer (at `bias` bytes into t0): the offset (3 floats) and a mode dword, then the scale (3
/// floats) at -16. A vertex is two dwords d0, d1 at the stride's step: a = d0 bits 31:8, b = d1
/// bits 15:0 << 8 | d0 bits 7:0, c = d1 bits 31:16, as unsigned integers;
/// p = (a, b, c) * scale + offset per component. The mode orders p's components as x, y, z:
/// 0 (p2, p1, p0), 1 (p1, p2, p0), any other (p0, p1, p2).
const POSITIONS: &str = r"
cbuffer C : register(b0) { uint vertices; uint stride; uint bias; uint unused; };
ByteAddressBuffer vb : register(t0);
RWByteAddressBuffer outb : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= vertices) return;
    uint4 head = vb.Load4(bias);
    float3 offset = asfloat(head.xyz);
    float3 scale = asfloat(vb.Load3(bias + 16u));
    uint2 d = vb.Load2(bias + 32u + stride * v);
    float3 q = float3(float(d.x >> 8), float(((d.y & 0xFFFFu) << 8) | (d.x & 0xFFu)), float(d.y >> 16));
    float3 p = q * scale + offset;
    float3 o = head.w == 0u ? p.zyx : (head.w == 1u ? p.yzx : p);
    uint3 u = asuint(o);
    uint3 m = u & 0x7FFFFFFFu;
    // Map NaN, +/-Inf, or |coord| > 1e10 (0x501502F9) to quiet NaN (DXR inactive triangle).
    if (m.x > 0x501502F9u || m.y > 0x501502F9u || m.z > 0x501502F9u) {
        u = uint3(0x7FC00000u, 0x7FC00000u, 0x7FC00000u);
    }
    outb.Store3(12u * v, u);
}
";

/// The title's instance descriptions (64 bytes, the bottom level's title address at +56) with
/// that address replaced by its host structure's, found in the table of (title, host) pairs
/// sorted by title address, and with the flags byte (+55) cut to the four D3D12 instance flags
/// (the title's `rt_instance_flags_to_d3d12` can set 0xC0 there, which is no D3D12 flag). An instance whose structure is not there gets mask 0 and no
/// structure (it stays in its place, so instance indices do not move), and is counted. An
/// instance whose transform holds a value that is no number, infinite or past 1e10, or that
/// flattens it to nothing (a ray goes into an instance by the transform's inverse, and that one
/// has none), gets mask 0 and the identity: a top level built over one sends rays into boxes
/// that are no numbers, and cards were reported to stop for good in the passes that trace it. It
/// keeps its structure, so that an update finds it as the build left it.
///
/// With `NO_HITS` defined ([`no_hits`]) every instance gets mask 0.
///
/// Beside the table, a dword an entry (t2), the pool
/// offset of the entry's copy or [`NONE`]; instance i's goes to dword i of the instance array
/// (u2), [`NONE`] for an instance that names no bottom level or one with no host structure.
const INSTANCES: &str = r"
cbuffer C : register(b0) { uint count; uint entries; uint bias; uint unused; };
ByteAddressBuffer src : register(t0);
ByteAddressBuffer table : register(t1);
RWByteAddressBuffer outb : register(u0);
RWByteAddressBuffer misses : register(u1);
ByteAddressBuffer copies : register(t2);
RWByteAddressBuffer arrayb : register(u2);
bool before(uint2 a, uint2 b) { return a.y < b.y || (a.y == b.y && a.x < b.x); }
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    if (i >= count) return;
    uint at = bias + 64u * i;
    uint4 d0 = src.Load4(at);
    uint4 d1 = src.Load4(at + 16u);
    uint4 d2 = src.Load4(at + 32u);
    uint4 d3 = src.Load4(at + 48u);
    // Of the flags byte only the four D3D12 instance flags: the title's can hold 0xC0.
    d3.y &= 0x0FFFFFFFu;
    // (0x501502F9: 1e10, as the positions' pass has it)
    bool bad = any((d0 & 0x7FFFFFFFu) > 0x501502F9u) || any((d1 & 0x7FFFFFFFu) > 0x501502F9u)
        || any((d2 & 0x7FFFFFFFu) > 0x501502F9u);
    if (!bad) bad = abs(dot(asfloat(d0.xyz), cross(asfloat(d1.xyz), asfloat(d2.xyz)))) < 1e-20;
    if (bad) {
        d0 = asuint(float4(1.0, 0.0, 0.0, 0.0));
        d1 = asuint(float4(0.0, 1.0, 0.0, 0.0));
        d2 = asuint(float4(0.0, 0.0, 1.0, 0.0));
        d3.x &= 0x00FFFFFFu;
    }
#ifdef NO_HITS
    d3.x &= 0x00FFFFFFu;
#endif
    uint2 blas = d3.zw;
    uint copy = 4294967295u;
    if (blas.x != 0u || blas.y != 0u) {
        uint lo = 0u;
        uint hi = entries;
        while (lo < hi) {
            uint mid = (lo + hi) / 2u;
            if (before(table.Load2(16u * mid), blas)) lo = mid + 1u; else hi = mid;
        }
        bool found = false;
        if (lo < entries) {
            uint2 k = table.Load2(16u * lo);
            found = k.x == blas.x && k.y == blas.y;
        }
        if (found) {
            d3.zw = table.Load2(16u * lo + 8u);
            copy = copies.Load(4u * lo);
        } else {
            d3.x &= 0x00FFFFFFu;
            d3.zw = uint2(0u, 0u);
            uint was;
            misses.InterlockedAdd(0, 1u, was);
        }
    }
    outb.Store4(64u * i, d0);
    outb.Store4(64u * i + 16u, d1);
    outb.Store4(64u * i + 32u, d2);
    outb.Store4(64u * i + 48u, d3);
    arrayb.Store(4u * i, copy);
}
";

/// A bottom level's copy of its triangles' positions ([`Range`]), one geometry a dispatch,
/// from the inputs its build reads: vertices at `vbias` bytes into t0 (stride, count, the DXGI
/// format the build takes: the decoded format 16 is R32G32B32_FLOAT), indices at `ibias` into
/// t1 (2 or 4 bytes; 0: none, the vertices in threes), the Transform3x4 at `tbias` into t2
/// (when `transform`), into u0 from the range's start. A vertex is decoded as D3D12 reads it:
/// UNORM n / (2^b - 1), SNORM max(n / (2^(b-1) - 1), -1), a two-component format's z 0, a
/// fourth component not read. An index past the vertices reads the last vertex (a root view
/// has no bounds). Thread 0 writes the geometry's dword of the header (and the first
/// geometry's the count, the last's the total); the threads step by `threads`.
const TRIANGLES: &str = r"
cbuffer C : register(b0) {
    uint triangles; uint first; uint geometry; uint geometries;
    uint format; uint stride; uint vertices; uint vbias;
    uint index_size; uint ibias; uint transform; uint tbias;
    uint threads; uint unused0; uint unused1; uint unused2;
};
ByteAddressBuffer vb : register(t0);
ByteAddressBuffer ib : register(t1);
ByteAddressBuffer tf : register(t2);
RWByteAddressBuffer outb : register(u0);
uint byte_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 3u) * 8u)) & 0xFFu; }
uint half_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu; }
float unorm16(uint h) { return float(h) / 65535.0; }
float snorm16(uint h) { return max(float(asint(h << 16u) >> 16) / 32767.0, -1.0); }
float unorm8(uint b) { return float(b) / 255.0; }
float snorm8(uint b) { return max(float(asint(b << 24u) >> 24) / 127.0, -1.0); }
float3 vertex(uint v) {
    uint a = vbias + stride * min(v, vertices - 1u);
    if (format == 6u) return asfloat(vb.Load3(a));
    if (format == 10u) return f16tof32(uint3(half_at(a), half_at(a + 2u), half_at(a + 4u)));
    if (format == 34u) return float3(f16tof32(uint2(half_at(a), half_at(a + 2u))), 0.0);
    if (format == 13u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), snorm16(half_at(a + 4u)));
    if (format == 37u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), 0.0);
    if (format == 11u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), unorm16(half_at(a + 4u)));
    if (format == 35u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), 0.0);
    if (format == 24u) {
        uint w = vb.Load(a);
        return float3(float(w & 0x3FFu), float((w >> 10) & 0x3FFu), float((w >> 20) & 0x3FFu)) / 1023.0;
    }
    if (format == 28u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), unorm8(byte_at(a + 2u)));
    if (format == 31u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), snorm8(byte_at(a + 2u)));
    if (format == 49u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), 0.0);
    if (format == 51u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), 0.0);
    return float3(0.0, 0.0, 0.0);
}
uint index_of(uint k) {
    if (index_size == 0u) return k;
    if (index_size == 2u) {
        uint a = ibias + 2u * k;
        return (ib.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu;
    }
    return ib.Load(ibias + 4u * k);
}
float3 placed(float3 p, float4 r0, float4 r1, float4 r2) {
    if (transform == 0u) return p;
    return float3(dot(r0.xyz, p) + r0.w, dot(r1.xyz, p) + r1.w, dot(r2.xyz, p) + r2.w);
}
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x == 0u) {
        if (geometry == 0u) outb.Store(0u, geometries);
        outb.Store(4u + 4u * geometry, first);
        if (geometry + 1u == geometries) outb.Store(8u + 4u * geometry, first + triangles);
    }
    float4 r0 = float4(0.0, 0.0, 0.0, 0.0);
    float4 r1 = float4(0.0, 0.0, 0.0, 0.0);
    float4 r2 = float4(0.0, 0.0, 0.0, 0.0);
    if (transform != 0u && id.x < triangles) {
        r0 = asfloat(tf.Load4(tbias));
        r1 = asfloat(tf.Load4(tbias + 16u));
        r2 = asfloat(tf.Load4(tbias + 32u));
    }
    uint area = 4u * (geometries + 2u);
    for (uint t = id.x; t < triangles; t += threads) {
        float3 p0 = placed(vertex(index_of(3u * t)), r0, r1, r2);
        float3 p1 = placed(vertex(index_of(3u * t + 1u)), r0, r1, r2);
        float3 p2 = placed(vertex(index_of(3u * t + 2u)), r0, r1, r2);
        uint at = area + 36u * (first + t);
        outb.Store3(at, asuint(p0));
        outb.Store3(at + 12u, asuint(p1));
        outb.Store3(at + 24u, asuint(p2));
    }
}
";

/// A range of the pool copied to another: `quads` 16-byte units from byte `source` to byte
/// `dest` of u0, the threads stepping by `threads`.
const COPY: &str = r"
cbuffer C : register(b0) { uint source; uint dest; uint quads; uint threads; };
RWByteAddressBuffer pool : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    for (uint q = id.x; q < quads; q += threads) {
        pool.Store4(dest + 16u * q, pool.Load4(source + 16u * q));
    }
}
";

// ---- what the report says of the structures the committed hits' samples name ----

/// A bottom level's geometry as the host built it.
#[cfg(feature = "diagnostics")]
#[derive(Clone)]
struct Geometry {
    vertex_format: u32,
    stride: u64,
    vertices: u32,
    /// The host's (a packed buffer: R16 after the decode).
    index_format: u32,
    indices: u32,
    transform: bool,
    /// From the title's packed format 53, decoded.
    packed: bool,
    /// From the title's quantised vertex format 16, decoded.
    quantised: bool,
    opaque: bool,
    source: Source,
}

/// Where a geometry's triangles are in title memory, as its build named them: what the report
/// needs to read one triangle again.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct Source {
    vertices_at: u64,
    indices_at: u64,
    /// 0: none.
    transform_at: u64,
    /// The low 15 bits, as the build masks it (bit 15 is `swap`).
    stride: u64,
    vertex_format: u32,
    /// The title's: 0 none, 57 R16, 42 R32, 53 packed.
    index_format: u32,
    /// Packed indices: corners 0 and 2 change places.
    swap: bool,
    vertices: u32,
    indices: u32,
}

/// How a bottom level's host structure was last made, and its geometries.
#[cfg(feature = "diagnostics")]
struct Made {
    how: String,
    geometries: Vec<Geometry>,
}

#[cfg(feature = "diagnostics")]
static MADE: Mutex<Option<HashMap<u64, Made>>> = Mutex::new(None);
/// Title addresses whose structure ended with its memory ([`released`]) and where none was
/// made since ([`put`]): an instance that names one ([`count_instances`]) is the title naming a
/// prebuilt structure after its resource's memory was taken back.
#[cfg(feature = "diagnostics")]
static ENDED: Mutex<Option<HashMap<u64, ()>>> = Mutex::new(None);
/// Top levels by title address: the instance descriptions as each of their last
/// [`KEPT_BUILDS`] builds read them, the last first. A top level is built every frame from
/// another instance list, so a sample's instance is looked for by its ID among these. The
/// samples are the first lanes after the report before cleared them, so their build is a
/// whole report interval back: about 65 frames in one run (a report every 5 s at 13 frames a
/// second), one build of a top level a frame.
#[cfg(feature = "diagnostics")]
static TOPS: Mutex<Option<HashMap<u64, std::collections::VecDeque<Arc<Vec<[u32; 16]>>>>>> = Mutex::new(None);
#[cfg(feature = "diagnostics")]
const KEPT_BUILDS: usize = 192;
/// The top level last bound to each (program, structure view).
#[cfg(feature = "diagnostics")]
static BOUND_TOPS: Mutex<Option<HashMap<(usize, u32), u64>>> = Mutex::new(None);

/// Opaque bits of rehydrated leaves, by [`leaf_flags`]:
/// structures read, their leaves, leaves whose opaque bit is set, leaves opaque whose geometry
/// is not, leaves not opaque whose geometry is, leaves naming a geometry past the call's,
/// structures not readable, structures whose leaf arrays lie in a buffer the card owns.
#[cfg(feature = "diagnostics")]
const L_STRUCTURES: usize = 0;
#[cfg(feature = "diagnostics")]
const L_LEAVES: usize = 1;
#[cfg(feature = "diagnostics")]
const L_OPAQUE: usize = 2;
#[cfg(feature = "diagnostics")]
const L_LEAF_ONLY: usize = 3;
#[cfg(feature = "diagnostics")]
const L_GEOMETRY_ONLY: usize = 4;
#[cfg(feature = "diagnostics")]
const L_NO_GEOMETRY: usize = 5;
#[cfg(feature = "diagnostics")]
const L_UNREADABLE: usize = 6;
#[cfg(feature = "diagnostics")]
const L_TAKEN: usize = 7;
/// [`L_STRUCTURES`].. since the last report (the report takes them) and since the start.
#[cfg(feature = "diagnostics")]
static LEAVES: [[AtomicU64; 8]; 2] = [const { [const { AtomicU64::new(0) }; 8] }; 2];
/// One line for each of the first [`MISMATCHED_KEPT`] structures with a leaf whose opaque bit
/// differs from its geometry's flag, and how many of them the report has said.
#[cfg(feature = "diagnostics")]
static MISMATCHED: Mutex<(Vec<String>, usize)> = Mutex::new((Vec::new(), 0));
#[cfg(feature = "diagnostics")]
const MISMATCHED_KEPT: usize = 8;
/// A leaf count above this is taken as a header misread.
#[cfg(feature = "diagnostics")]
const MOST_LEAVES: u32 = 1 << 22;

/// Counts the opaque bits of the leaves of the dehydrated source of the rehydrate description
/// at `desc` (the `i`th of its call; `cpu` the call's array of header CPU addresses, or 0)
/// against `job`'s geometries' flags as the host build takes them (`D3D12_RAYTRACING_GEOMETRY_
/// FLAG_OPAQUE`, [`geometry`]). The console's `LeafRehydration` stores each leaf's flags byte
/// as its node's flags, and its bit 0 is the node's opaque bit.
/// Where the DLL's Rehydrate takes them: the header at
/// `cpu[i]`, else at the source (desc +0x20); its +0xC the leaf count, its +0x34 the offset of
/// the leaf arrays from the source. Leaves in groups of 2048: group g's arrays at source +
/// [+0x34] + g * 0x20000, for n leaves: the geometry index (24 bits) of leaf l at 3l, its
/// flags byte at 3n + l. Read with [`peek`]'s reader: the report's reads, not the layer's.
#[cfg(feature = "diagnostics")]
fn leaf_flags(job: &Job, desc: u64, cpu: u64, i: u64) {
    let add = |k: usize, v: u64| {
        for c in &LEAVES {
            c[k].fetch_add(v, Ordering::Relaxed);
        }
    };
    let taken = |at: u64, len: usize| crate::regions::touches_taken(at as usize, len);
    let geometry_opaque: Vec<bool> = job.geometries.iter().map(|g| g.Flags.0 & 1 != 0).collect();
    let source = peek::<u64>(desc + 0x20).unwrap_or(0);
    let header = if cpu != 0 { peek::<u64>(cpu + 8 * i).unwrap_or(0) } else { source };
    if header != 0 && taken(header, 0x38) {
        add(L_TAKEN, 1);
        return;
    }
    let Some(h) = peek::<[u32; 14]>(header) else {
        add(L_UNREADABLE, 1);
        return;
    };
    let (leaves, base) = (h[3], h[13]);
    if source == 0 || leaves > MOST_LEAVES {
        add(L_UNREADABLE, 1);
        return;
    }
    let mut bytes = Vec::new();
    let (mut opaque, mut leaf_only, mut geometry_only, mut none) = (0u64, 0u64, 0u64, 0u64);
    for g in 0..leaves.div_ceil(2048) {
        let n = (leaves - g * 2048).min(2048) as usize;
        let at = source + u64::from(base) + u64::from(g) * 0x20000;
        if taken(at, 4 * n) {
            add(L_TAKEN, 1);
            return;
        }
        bytes.resize(4 * n, 0);
        if !crate::host::read_title(at as *const u8, &mut bytes) {
            add(L_UNREADABLE, 1);
            return;
        }
        for l in 0..n {
            let geometry = u32::from_le_bytes([bytes[3 * l], bytes[3 * l + 1], bytes[3 * l + 2], 0]);
            let leaf = bytes[3 * n + l] & 1 != 0;
            opaque += u64::from(leaf);
            match geometry_opaque.get(geometry as usize) {
                None => none += 1,
                Some(&g) if g != leaf => {
                    if leaf {
                        leaf_only += 1;
                    } else {
                        geometry_only += 1;
                    }
                }
                Some(_) => {}
            }
        }
    }
    add(L_STRUCTURES, 1);
    add(L_LEAVES, u64::from(leaves));
    add(L_OPAQUE, opaque);
    add(L_LEAF_ONLY, leaf_only);
    add(L_GEOMETRY_ONLY, geometry_only);
    add(L_NO_GEOMETRY, none);
    if leaf_only + geometry_only > 0 {
        let mut m = MISMATCHED.lock().unwrap_or_else(|e| e.into_inner());
        if m.0.len() < MISMATCHED_KEPT {
            m.0.push(format!(
                "    structure {:#x}: {} geometries ({} opaque), {leaves} leaves ({opaque} opaque), {} differ from their \
                 geometry's flag: {leaf_only} leaf opaque and geometry not, {geometry_only} geometry opaque and leaf \
                 not; {none} name no geometry",
                job.dest,
                geometry_opaque.len(),
                geometry_opaque.iter().filter(|&&o| o).count(),
                leaf_only + geometry_only,
            ));
        }
    }
}

/// `f` on one of the maps above (taken after [`map`]'s lock where both are held).
#[cfg(feature = "diagnostics")]
fn with<K, V, R>(m: &Mutex<Option<HashMap<K, V>>>, f: impl FnOnce(&mut HashMap<K, V>) -> R) -> R {
    f(m.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

/// The samples of the committed hits of site `n` (ordinal, a site with a candidate body; `k`
/// its view's place in program `program`, `label` its name in the report) as report lines,
/// from the counts buffer's mapping `counts` (whose sample count it clears). Under each hit:
/// the instance it names, found by its ID among the kept top-level builds ([`find`]), and its
/// triangle checked against title memory ([`check`]); then what the layer knows of each
/// instance found.
#[cfg(feature = "diagnostics")]
fn samples(counts: *mut u32, program: usize, hash: u64, n: usize, k: usize, label: &str) -> Vec<String> {
    use larp_shader::emit::sites::{SAMPLE_DWORDS, SAMPLE_SITES, SAMPLES_AT, SAMPLES_KEPT, SITE_SAMPLES};
    if n as u32 >= SAMPLE_SITES {
        return Vec::new();
    }
    let area = (SAMPLES_AT + n as u32 * SITE_SAMPLES) as usize;
    // SAFETY: the mapping holds COUNT_DWORDS dwords, the site's area among them.
    let dword = |i: usize| unsafe { counts.add(i).read_volatile() };
    let f = |w: u32| f32::from_bits(w);
    let bound = with(&BOUND_TOPS, |m| m.get(&(program, k as u32)).copied());
    let mut lines = Vec::new();
    // The instances found, with the geometry the sample names.
    let mut named: Vec<(Found, u32)> = Vec::new();
    let first = area + 1;
    let seen = dword(area);
    let records = seen.min(SAMPLES_KEPT) as usize;
    if seen > 0 {
        lines.push(format!("    {hash:016x} {label}, committed hit: {seen} lanes, the first {records}:"));
    }
    for r in 0..records {
        let w: Vec<u32> = (0..SAMPLE_DWORDS as usize).map(|i| dword(first + r * SAMPLE_DWORDS as usize + i)).collect();
        lines.push(format!(
            "      origin ({}, {}, {}) direction ({}, {}, {}) t min {} t max {}; query: t {} instance index {} ID {} \
             geometry {} primitive {} {} face",
            f(w[0]),
            f(w[1]),
            f(w[2]),
            f(w[3]),
            f(w[4]),
            f(w[5]),
            f(w[6]),
            f(w[7]),
            f(w[8]),
            w[9],
            w[10],
            w[11],
            w[12],
            if w[13] != 0 { "front" } else { "back" }
        ));
        let (index, id, geometry) = (w[9], w[10], w[11]);
        let Some(found) = find(bound, index, id) else {
            lines.push(format!("        instance index {index} ID {id}: no kept build of a top level has that ID at that index"));
            continue;
        };
        lines.push(format!("        instance index {index} ID {id}: {}; {}", found.at(), check(&found, &w)));
        if !named.iter().any(|(n, g)| n.top == found.top && n.back == found.back && n.index == index && *g == geometry) {
            named.push((found, geometry));
        }
    }
    // (a count of 0 again: the next lanes are kept)
    // SAFETY: as above.
    unsafe { counts.add(area).write_volatile(0) };
    if named.is_empty() {
        return lines;
    }
    lines.push(match bound {
        Some(top) => format!("      top level last bound to this view: {top:#x}"),
        None => "      (no top level bound to this site's view is known)".to_owned(),
    });
    for (found, geometry) in named {
        let d = found.d;
        let bottom = u64::from(d[14]) | u64::from(d[15]) << 32;
        let rows: Vec<String> = (0..3)
            .map(|r| format!("({}, {}, {}, {})", f(d[4 * r]), f(d[4 * r + 1]), f(d[4 * r + 2]), f(d[4 * r + 3])))
            .collect();
        lines.push(format!(
            "      instance {} ({}): transform {}; ID {} mask {:#x} contribution {} flags {:#x}; bottom level {bottom:#x}",
            found.index,
            found.at(),
            rows.join(" "),
            d[12] & 0xFF_FFFF,
            d[12] >> 24,
            d[13] & 0xFF_FFFF,
            d[13] >> 24,
        ));
        let Some(m) = with(&MADE, |m| m.get(&bottom).map(|m| (m.how.clone(), m.geometries.clone()))) else {
            lines.push("        bottom level: no host structure is known at that address".to_owned());
            continue;
        };
        let m = Made { how: m.0, geometries: m.1 };
        let g = match m.geometries.get(geometry as usize) {
            Some(g) => format!(
                "geometry {geometry}: vertex format {}{} stride {} vertices {}, index format {}{} indices {}, {}, {}; in \
                 title memory: vertices at {:#x}, indices at {:#x} (format {}{}), transform {}",
                g.vertex_format,
                if g.quantised { " (decoded from the quantised format 16)" } else { "" },
                g.stride,
                g.vertices,
                g.index_format,
                if g.packed { " (decoded from the packed format)" } else { "" },
                g.indices,
                if g.transform { "a Transform3x4" } else { "no transform" },
                if g.opaque { "opaque" } else { "not opaque" },
                g.source.vertices_at,
                g.source.indices_at,
                g.source.index_format,
                if g.source.swap { ", corners 0 and 2 swapped" } else { "" },
                if g.source.transform_at != 0 { format!("at {:#x}", g.source.transform_at) } else { "none".to_owned() },
            ),
            None => format!("geometry {geometry}: not among them"),
        };
        lines.push(format!("        bottom level: {}, {} geometries; {g}", m.how, m.geometries.len()));
    }
    lines
}

/// A sample's instance as a kept top-level build describes it.
#[cfg(feature = "diagnostics")]
struct Found {
    top: u64,
    /// Builds before the top level's last (0: the last).
    back: usize,
    /// Of the top level's kept builds, those with the sample's ID at that index.
    with_id: usize,
    /// Those all describe the instance alike, so which of them the sample saw does not matter.
    alike: bool,
    kept: usize,
    index: u32,
    /// The top level is the one last bound to the sample's view.
    bound: bool,
    /// The instance's description as that build read it.
    d: [u32; 16],
}

#[cfg(feature = "diagnostics")]
impl Found {
    /// Which build it is, for the report.
    fn at(&self) -> String {
        format!(
            "{} of top level {:#x}{} ({} of its {} kept builds have that ID there{})",
            if self.back == 0 { "the last build".to_owned() } else { format!("{} builds before the last", self.back) },
            self.top,
            if self.bound { "" } else { ", not the one last bound to this view" },
            self.with_id,
            self.kept,
            if self.with_id < 2 {
                ""
            } else if self.alike {
                ", all with the same description"
            } else {
                ", not all with the same description"
            },
        )
    }
}

/// The latest kept build with instance ID `id` at instance index `index`: among the builds of
/// the top level last bound to the view (`bound`) first, then among the other top levels'.
#[cfg(feature = "diagnostics")]
fn find(bound: Option<u64>, index: u32, id: u32) -> Option<Found> {
    with(&TOPS, |m| {
        let mut others: Vec<u64> = m.keys().copied().filter(|&t| Some(t) != bound).collect();
        others.sort_unstable();
        bound.into_iter().chain(others).find_map(|top| {
            let builds = m.get(&top)?;
            let at = |b: &Arc<Vec<[u32; 16]>>| b.get(index as usize).filter(|d| d[12] & 0xFF_FFFF == id).copied();
            let (back, d) = builds.iter().enumerate().find_map(|(i, b)| at(b).map(|d| (i, d)))?;
            Some(Found {
                top,
                back,
                with_id: builds.iter().filter(|b| at(*b).is_some()).count(),
                alike: builds.iter().filter_map(at).all(|other| other == d),
                kept: builds.len(),
                index,
                bound: Some(top) == bound,
                d,
            })
        })
    })
}

/// A query hit's triangle (sample record `w`) read from title memory, placed by its geometry's
/// Transform3x4 and by the found instance's transform, and the sample's ray intersected with
/// it on the CPU in double precision, beside the query's t and face. Title memory now is not
/// necessarily what the build read (a structure may have been rebuilt since, or its buffers
/// reused); the bottom level's geometries are those of its last build.
#[cfg(feature = "diagnostics")]
fn check(found: &Found, w: &[u32]) -> String {
    let f = |i: usize| f64::from(f32::from_bits(w[i]));
    let (geometry, primitive) = (w[11], w[12]);
    let bottom = u64::from(found.d[14]) | u64::from(found.d[15]) << 32;
    let source = with(&MADE, |m| m.get(&bottom).map(|m| m.geometries.get(geometry as usize).map(|g| g.source)));
    let source = match source {
        None => return format!("triangle: no host structure is known at the bottom level's address {bottom:#x}"),
        Some(None) => return format!("triangle: geometry {geometry} is not among the bottom level's"),
        Some(Some(s)) => s,
    };
    let (indices, v) = match triangle(&source, primitive) {
        Ok(t) => t,
        Err(e) => return format!("triangle (geometry {geometry} primitive {primitive}): {e}"),
    };
    let instance: [f64; 12] = std::array::from_fn(|i| f64::from(f32::from_bits(found.d[i])));
    let world = v.map(|p| apply(&instance, p));
    let (o, d, t_min, t_max) = ([f(0), f(1), f(2)], [f(3), f(4), f(5)], f(6), f(7));
    let cpu = match intersect(o, d, world) {
        None => "no intersection".to_owned(),
        Some((t, b1, b2, clockwise)) => {
            // D3D12 decides the face in object space: an instance transform that mirrors does
            // not turn it round; the instance flag TRIANGLE_FRONT_COUNTERCLOCKWISE (0x2) does.
            let front = clockwise ^ (det3(&instance) < 0.0) ^ (found.d[13] >> 24 & 2 != 0);
            format!(
                "t {t:.6}{} (barycentrics {b1:.4}, {b2:.4}) {} face",
                if t < t_min || t > t_max { ", outside t min..t max" } else { "" },
                if front { "front" } else { "back" }
            )
        }
    };
    let p = |p: [f64; 3]| format!("({:.4}, {:.4}, {:.4})", p[0], p[1], p[2]);
    format!(
        "triangle (geometry {geometry} primitive {primitive}, indices {} {} {}; world-space vertices from title memory \
         as it holds them now) {} {} {}; CPU: {cpu}; query: t {} {} face",
        indices[0],
        indices[1],
        indices[2],
        p(world[0]),
        p(world[1]),
        p(world[2]),
        f32::from_bits(w[8]),
        if w[13] != 0 { "front" } else { "back" },
    )
}

/// Reads a `T` of title memory for the report, with no count of a read inside a buffer the
/// card owns: the count is of the layer's reads, and this one is the report's.
#[cfg(feature = "diagnostics")]
fn peek<T: Copy + Default>(at: u64) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    crate::host::read_title(at as *const u8, bytes).then_some(v)
}

/// Triangle `p` of a geometry from title memory: its three indices and its vertices in the
/// bottom level's space (the geometry's Transform3x4 applied), or what failed.
#[cfg(feature = "diagnostics")]
fn triangle(s: &Source, p: u32) -> Result<([u32; 3], [[f64; 3]; 3]), String> {
    let triangles = if s.index_format == 0 { s.vertices / 3 } else { s.indices / 3 };
    if p >= triangles {
        return Err(format!("primitive {p} is past the geometry's {triangles} triangles"));
    }
    let unreadable = |at: u64| format!("indices at {at:#x} not readable");
    let i: [u32; 3] = match s.index_format {
        0 => [3 * p, 3 * p + 1, 3 * p + 2],
        57 => {
            let at = s.indices_at + 6 * u64::from(p);
            peek::<[u16; 3]>(at).ok_or_else(|| unreadable(at))?.map(u32::from)
        }
        42 => {
            let at = s.indices_at + 12 * u64::from(p);
            peek::<[u32; 3]>(at).ok_or_else(|| unreadable(at))?
        }
        53 => packed(s, p)?,
        other => return Err(format!("index format {other} not decoded")),
    };
    if component(s.vertex_format).is_none() {
        return Err(format!("vertex format {} not decoded", s.vertex_format));
    }
    // Format 16: its header, before the vertices ([`POSITIONS`]).
    let header = if s.vertex_format == 16 {
        let at = s.vertices_at.saturating_sub(HEADER);
        Some(peek::<[u32; 8]>(at).ok_or_else(|| format!("the format 16 header at {at:#x} not readable"))?)
    } else {
        None
    };
    let mut v = [[0.0; 3]; 3];
    for (c, &x) in i.iter().enumerate() {
        if x >= s.vertices {
            return Err(format!("indices {i:?}: {x} is past the geometry's {} vertices", s.vertices));
        }
        let at = s.vertices_at + s.stride * u64::from(x);
        let mut b = [0u8; 12];
        if at == 0 || !crate::host::read_title(at as *const u8, &mut b[..vertex_bytes(s.vertex_format) as usize]) {
            return Err(format!("indices {i:?}: vertex {x} at {at:#x} not readable"));
        }
        v[c] = match &header {
            Some(h) => {
                let d = |k: usize| u32::from_le_bytes([b[4 * k], b[4 * k + 1], b[4 * k + 2], b[4 * k + 3]]);
                quantised(h, d(0), d(1))
            }
            None => position(s.vertex_format, &b)
                .ok_or_else(|| format!("vertex format {} not decoded", s.vertex_format))?,
        };
    }
    if s.transform_at != 0 {
        let t = peek::<[f32; 12]>(s.transform_at)
            .ok_or_else(|| format!("the Transform3x4 at {:#x} not readable", s.transform_at))?;
        let m = t.map(f64::from);
        v = v.map(|x| apply(&m, x));
    }
    Ok((i, v))
}

/// Triangle `p` of a packed index buffer (format 53) from title memory, decoded as [`DECODE`]
/// decodes it, with the corner swap.
#[cfg(feature = "diagnostics")]
fn packed(s: &Source, p: u32) -> Result<[u32; 3], String> {
    let ib = s.indices_at;
    let unreadable = |at: u64| format!("packed indices: {at:#x} not readable");
    let [head, words] = peek::<[u32; 2]>(ib).ok_or_else(|| unreadable(ib))?;
    if p >= words {
        return Err(format!(
            "primitive {p} is past the packed buffer's {words} triangle dwords (decoded as 0 0 0, an inactive triangle)"
        ));
    }
    let first = ib + 12 + 16 * u64::from(head & 0x1_FFFF);
    let tri_at = first + 4 * u64::from(p);
    let tri = peek::<u32>(tri_at).ok_or_else(|| unreadable(tri_at))?;
    let record_at = ib + 12 + 16 * u64::from(tri >> 21);
    let record = peek::<[u32; 2]>(record_at).ok_or_else(|| unreadable(record_at))?;
    let base = u64::from((((record[0] >> 14) & 1) << 16) | (record[1] & 0xFFFF));
    let at = first + 4 * u64::from(words);
    let mut c = [tri & 0x7F, (tri >> 7) & 0x7F, (tri >> 14) & 0x7F];
    if s.swap {
        c.swap(0, 2);
    }
    let mut i = [0u32; 3];
    for (k, corner) in c.into_iter().enumerate() {
        let a = at + 2 * (base + u64::from(corner));
        i[k] = u32::from(peek::<u16>(a).ok_or_else(|| unreadable(a))?);
    }
    Ok(i)
}

/// A vertex position of a format [`component`] takes but 16 ([`quantised`]), from its bytes: x,
/// y, z, with D3D12's third component 0 for a two-component format (a fourth is not read).
#[cfg(feature = "diagnostics")]
fn position(format: u32, b: &[u8; 12]) -> Option<[f64; 3]> {
    let u16at = |i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let float = |i: usize| f64::from(f32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]));
    let float16 = |i: usize| half(u16at(i));
    let unorm16 = |i: usize| f64::from(u16at(i)) / 65535.0;
    let snorm16 = |i: usize| (f64::from(u16at(i) as i16) / 32767.0).max(-1.0);
    let unorm8 = |i: usize| f64::from(b[i]) / 255.0;
    let snorm8 = |i: usize| (f64::from(b[i] as i8) / 127.0).max(-1.0);
    let (n, c): (usize, &dyn Fn(usize) -> f64) = match format {
        6 => (3, &float),
        10 => (3, &float16),
        34 => (2, &float16),
        13 => (3, &snorm16),
        37 => (2, &snorm16),
        11 => (3, &unorm16),
        35 => (2, &unorm16),
        28 => (3, &unorm8),
        49 => (2, &unorm8),
        31 => (3, &snorm8),
        51 => (2, &snorm8),
        24 => {
            let w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            return Some([0, 10, 20].map(|s| f64::from((w >> s) & 0x3FF) / 1023.0));
        }
        _ => return None,
    };
    Some(std::array::from_fn(|i| if i < n { c(i) } else { 0.0 }))
}

/// An IEEE half.
#[cfg(feature = "diagnostics")]
fn half(h: u16) -> f64 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((h >> 10) & 0x1F);
    let mantissa = f64::from(h & 0x3FF);
    sign * match exponent {
        0 => mantissa * 2f64.powi(-24),
        31 if mantissa == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        e => (1.0 + mantissa / 1024.0) * 2f64.powi(e - 15),
    }
}

/// A 3x4 row-major affine transform applied to `p`.
#[cfg(feature = "diagnostics")]
fn apply(m: &[f64; 12], p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| m[4 * r] * p[0] + m[4 * r + 1] * p[1] + m[4 * r + 2] * p[2] + m[4 * r + 3])
}

/// The determinant of a 3x4 transform's 3x3 part.
#[cfg(feature = "diagnostics")]
fn det3(m: &[f64; 12]) -> f64 {
    dot([m[0], m[1], m[2]], cross([m[4], m[5], m[6]], [m[8], m[9], m[10]]))
}

#[cfg(feature = "diagnostics")]
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[cfg(feature = "diagnostics")]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[cfg(feature = "diagnostics")]
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The ray `o + t d` against triangle `v` (Moller-Trumbore): t, the barycentrics of vertices
/// 1 and 2, and whether the corners run clockwise seen along the ray (D3D12's front face, in
/// its left-handed space, before the instance's flags); `None` where the ray's line passes
/// outside the triangle or along its plane.
#[cfg(feature = "diagnostics")]
fn intersect(o: [f64; 3], d: [f64; 3], v: [[f64; 3]; 3]) -> Option<(f64, f64, f64, bool)> {
    let (e1, e2) = (sub(v[1], v[0]), sub(v[2], v[0]));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det == 0.0 {
        return None;
    }
    let s = sub(o, v[0]);
    let b1 = dot(s, p) / det;
    let q = cross(s, e1);
    let b2 = dot(d, q) / det;
    if !(0.0..=1.0).contains(&b1) || b2 < 0.0 || b1 + b2 > 1.0 {
        return None;
    }
    // det = -d . (e1 x e2): positive when the corners run clockwise seen along d.
    Some((dot(e2, q) / det, b1, b2, det > 0.0))
}

// ---- the report ----

/// The positions' line of the report: the pool, the copies and arrays in
/// it, what was written, and what a replacement that reads positions counted
/// ([`POSITION_COUNTS_AT`], `delta` the counts buffer's dwords since the last report).
#[cfg(feature = "diagnostics")]
fn positions_report(frames: f64, delta: &[u32]) {
    let x: Vec<u64> = POS.iter().map(|v| v.swap(0, Ordering::Relaxed)).collect();
    let per = |i: usize| x[i] as f64 / frames;
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let Some((size, used, most, copies, copy_bytes, triangles, arrays, array_bytes)) = ranges()
        .as_ref()
        .map(|p| (p.size, p.used, p.most, p.copies, p.copy_bytes, p.triangles, p.arrays, p.array_bytes))
    else {
        return;
    };
    let d = |i: u32| delta.get((POSITION_COUNTS_AT + i) as usize).copied().unwrap_or(0);
    let blocks: Vec<String> = ["site 1", "sites 2 and 5", "site 3", "sites 4 and 6"]
        .iter()
        .enumerate()
        .map(|(b, name)| {
            let b = 3 * b as u32;
            format!(
                "{name}: lanes {:.0}, with positions {:.0}, normals of length 0 {:.0}",
                f64::from(d(b)) / frames,
                f64::from(d(b + 1)) / frames,
                f64::from(d(b + 2)) / frames
            )
        })
        .collect();
    tracing::debug!(
        "  host ray tracing, vertex positions: pool {:.0} MB, {:.1} MB in use, at most {:.1} \
         MB; copies alive {copies} ({:.1} MB, {triangles} triangles), instance arrays alive {arrays} ({:.2} MB); per \
         frame: copies written {:.2} (in their own range again {:.2}) with {:.0} triangles, copies of a copy {:.2}, \
         copies refused (no room) {:.2}, instance arrays written {:.2}, arrays refused (no room: no host top level) \
         {:.2}, arrays made anew at another place for a top level that had one {:.2} (must be 0); instances whose bottom level has a copy {:.1}, whose bottom level has a host structure without one \
         {:.1}; read by replacements, lanes per frame: {}; at the facing test {:.0}, passing it {:.0}",
        mb(size),
        mb(used),
        mb(most),
        mb(copy_bytes),
        mb(array_bytes),
        per(X_WRITTEN),
        per(X_IN_PLACE),
        per(X_TRIANGLES),
        per(X_COPIED),
        per(X_REFUSED),
        per(X_ARRAYS),
        per(X_ARRAYS_REFUSED),
        per(X_ARRAYS_MOVED),
        per(X_WITH),
        per(X_WITHOUT),
        blocks.join("; "),
        f64::from(d(12)) / frames,
        f64::from(d(13)) / frames,
    );
}

/// Counter values at the last report: the sites' cells, instance misses.
#[cfg(feature = "diagnostics")]
static LAST: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The title's failed allocations of structure memory at the last report.
#[cfg(feature = "diagnostics")]
static FAILURES_SEEN: AtomicU64 = AtomicU64::new(0);

/// The report's lines (diagnostics): what the hooks built, refused and bound, and the counts
/// of the sites with a candidate body.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    let c: Vec<u64> = C.iter().map(|v| v.swap(0, Ordering::Relaxed)).collect();
    let pc: Vec<Vec<u64>> = P.iter().map(|p| p.iter().map(|v| v.swap(0, Ordering::Relaxed)).collect()).collect();
    let declared = std::mem::take(&mut *DECLARED.lock().unwrap_or_else(|e| e.into_inner()));
    let per = |i: usize| c[i] as f64 / frames;
    let tier = TIER.load(Ordering::Relaxed);
    let Some(ready) = made() else {
        tracing::debug!(
            "  host ray tracing: not running (builder hooked {}, tier {}.{}); prebuilds answered by the console \
             library per frame {:.2}",
            crate::bvh::hooked(),
            tier / 10,
            tier % 10,
            per(C_PREBUILD_CONSOLE),
        );
        return;
    };
    let (alive, bytes, tops) = map_read().as_ref().map_or((0, 0, 0), |m| {
        (m.len(), m.values().map(|s| s.size).sum::<u64>(), m.values().filter(|s| s.top).count())
    });
    let refused: Vec<String> = Refusal::ALL
        .iter()
        .enumerate()
        .filter(|(i, _)| c[C_REFUSED + i] > 0)
        .map(|(i, r)| format!("{} {:.2}", r.name(), per(C_REFUSED + i)))
        .collect();
    // SAFETY: the counts buffer's mapping, COUNTS_DWORDS dwords; shaders add to it while it
    // is read (a count may be one behind).
    let now: Vec<u32> = unsafe {
        std::slice::from_raw_parts(ready.counts_data as *const u32, COUNTS_DWORDS as usize).to_vec()
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.len() != now.len() {
        *last = vec![0; now.len()];
    }
    let delta: Vec<u32> = now.iter().zip(last.iter()).map(|(n, l)| n.wrapping_sub(*l)).collect();
    *last = now;
    let misses = delta[larp_shader::emit::sites::RT_COUNTS as usize];
    let leaves: Vec<u64> = LEAVES[0].iter().map(|v| v.swap(0, Ordering::Relaxed)).collect();
    let all: Vec<u64> = LEAVES[1].iter().map(|v| v.load(Ordering::Relaxed)).collect();
    let lp = |k: usize| format!("{:.1} ({})", leaves[k] as f64 / frames, all[k]);
    tracing::debug!(
        "  host ray tracing (tier {}.{}), per frame: builds {:.2}, updates {:.2}, top-level builds \
         {:.2} (the table of the bottom levels made again {:.2} times; let go stale {} times since the start), rehydrates {:.2}, copies {:.2}, rehydrates in the range of the structure they replace {:.2}, packed index buffers decoded {:.2} (taken from their full build by updates {:.2}), quantised \
         (format 16) geometries decoded {:.2} with {:.0} vertices; updates without a structure (full builds) {:.2}, \
         updates given no compacted size (not compacted again, not asked) {:.2}, \
         copies without a source {:.2}, copies refused as overlapping {:.2}; refused: {}; instances naming no host structure {:.1}; structures alive \
         {alive} ({tops} top levels), {:.1} MB; the layer's scratch (rehydrates) at most {:.1} MB a call; frees {:.2} of a structure, {:.2} \
         of other memory; no buffer {:.2}, not one of our lists {:.2}; rehydrated leaves' opaque bit against \
         their geometry's flag, per frame (since the start): structures read {}, leaves {}, opaque {}, differing \
         {} of which leaf opaque and geometry not {} and geometry opaque and leaf not {}, naming no geometry {}; \
         structures not read: unreadable {}, in a buffer the card owns {}",
        tier / 10,
        tier % 10,
        per(C_BUILDS),
        per(C_UPDATES),
        per(C_TOPS),
        TABLES.swap(0, Ordering::Relaxed) as f64 / frames,
        TABLES_LET_GO.load(Ordering::Relaxed),
        per(C_REHYDRATES),
        per(C_COPIES),
        per(C_IN_PLACE),
        per(C_DECODED),
        per(C_DECODES_KEPT),
        per(C_POSITIONS),
        per(C_POSITION_VERTICES),
        per(C_UPDATE_WITHOUT),
        per(C_UPDATE_UNSIZED),
        per(C_COPY_WITHOUT),
        per(C_COPY_OVERLAP),
        if refused.is_empty() { "none".to_owned() } else { refused.join(", ") },
        f64::from(misses) / frames,
        bytes as f64 / (1 << 20) as f64,
        SCRATCH_MOST.load(Ordering::Relaxed) as f64 / (1 << 20) as f64,
        per(C_FREED),
        per(C_FREED_OTHER),
        per(C_NO_MEMORY),
        per(C_NO_LIST),
        lp(L_STRUCTURES),
        lp(L_LEAVES),
        lp(L_OPAQUE),
        format!(
            "{:.1} ({})",
            (leaves[L_LEAF_ONLY] + leaves[L_GEOMETRY_ONLY]) as f64 / frames,
            all[L_LEAF_ONLY] + all[L_GEOMETRY_ONLY]
        ),
        lp(L_LEAF_ONLY),
        lp(L_GEOMETRY_ONLY),
        lp(L_NO_GEOMETRY),
        lp(L_UNREADABLE),
        lp(L_TAKEN),
    );
    {
        let (leases, leased, slabs, slab_bytes, own) = slab_counts();
        let mb = |b: u64| b as f64 / (1 << 20) as f64;
        tracing::debug!(
            "  host ray tracing, prebuilt structures (rehydrated, ended with their memory): ranges held {leases} ({:.1} MB) \
             in {slabs} buffers of the layer's ({:.1} MB; of them {own} of one structure); per frame: buffers made \
             {:.2}, released {:.2}; structures ended with their memory {:.2} (of them in no such buffer {:.2}); \
             rehydrates at an address where a structure stands {:.2}; instances of top-level builds naming a \
             structure ended with its memory {:.2} (must be 0)",
            mb(leased),
            mb(slab_bytes),
            per(C_SLABS_MADE),
            per(C_SLABS_RELEASED),
            per(C_ENDED_WITH_MEMORY),
            per(C_ENDED_UNLEASED),
            per(C_REHYDRATE_OVER),
            per(C_NAMED_ENDED),
        );
    }
    {
        let t: [u64; 3] = std::array::from_fn(|i| TRANSFORM_CHECK[i].swap(0, Ordering::Relaxed));
        let check = format!(
            "checked at the list's submission: the same as at the call {:.1}, changed since the call {:.1} (must be \
             0), not readable {:.1}",
            t[T_SAME] as f64 / frames,
            t[T_CHANGED] as f64 / frames,
            t[T_UNREADABLE] as f64 / frames
        );
        tracing::debug!(
            "  host ray tracing, geometry transforms per frame: {:.1} put in the lists' upload memory as the title's \
             bytes at its build and rehydrate calls ({:.1} KB); {check}",
            per(C_TRANSFORMS),
            per(C_TRANSFORMS) * 48.0 / 1024.0,
        );
    }
    if larp_shader::emit::rt_omm_bake_enabled() || larp_shader::emit::omm::linked() > 0 {
        tracing::debug!("  host ray tracing, OMMs: {}", crate::rt_omm_bake::summary());
    }
    let [host_slots, empty_slots, retired, run, unready, dispatches, none_shown] = heap_counts();
    tracing::debug!(
        "  host ray tracing: structures in view-heap slots (since the start): slots showing a host top level \
         {host_slots}, the empty one {empty_slots}; made while the host side was not ready {unready}; remakes after \
         a build retired {retired}, run {run}; dispatches of programs that pick structures from the heap \
         {dispatches}, with no slot showing one {none_shown}"
    );
    {
        let mut unbuilt = std::mem::take(&mut *UNBUILT.lock().unwrap_or_else(|e| e.into_inner()));
        unbuilt.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let walks = {
            let text: Vec<String> = unbuilt.iter().map(|u| format!("{} {:.2}", u.0, u.1 as f64 / frames)).collect();
            if text.is_empty() { "none".to_owned() } else { text.join(", ") }
        };
        let mb = |i: usize| c[i] as f64 / (1 << 20) as f64;
        tracing::debug!(
            "  host ray tracing, the title's calls per frame: builds {:.2}, rehydrates {:.2}, copies {:.2}; \
             compaction copies {:.2} \
             ({:.2} MB compacted to {:.2} MB over these frames), compaction copies made as clones: source without \
             ALLOW_COMPACTION {:.2}, its compacted size not read back yet {:.2}, source kept whole (NVIDIA, Wine) \
             {:.2}; updates of a structure whose update before left another compacted size than its build's {:.2} \
             (taken to be 0); copies of another mode {:.2}; the \
             title's asks for a compacted size {:.2}, given (copied into its readback) {:.2}, not given: structure \
             without ALLOW_COMPACTION {:.2}, no post-build buffer {:.2}, destination with no copy the title reads \
             {:.2}, the rest (no host structure built) {:.2}; asks of another type {:.2}; dispatches of programs \
             that walk the console's structures, which nothing builds: {}",
            per(C_CALL_BUILDS),
            per(C_CALL_REHYDRATES),
            per(C_CALL_COPIES),
            per(C_COMPACTED),
            mb(C_COMPACTED_FROM),
            mb(C_COMPACTED_TO),
            per(C_COMPACT_UNFLAGGED),
            per(C_COMPACT_UNREAD),
            per(C_COMPACT_WHOLE),
            per(C_UPDATE_RESIZED),
            per(C_COPY_OTHER_MODE),
            per(C_POST_ASKED),
            per(C_POST_GIVEN),
            per(C_POST_UNFLAGGED),
            per(C_POST_NO_BUFFER),
            per(C_POST_NO_COPY),
            c[C_POST_ASKED]
                .saturating_sub(c[C_POST_GIVEN] + c[C_POST_UNFLAGGED] + c[C_POST_NO_BUFFER] + c[C_POST_NO_COPY])
                as f64
                / frames,
            per(C_POST_OTHER_TYPE),
            walks,
        );
    }
    {
        let zero: Vec<String> = Refusal::ALL
            .iter()
            .enumerate()
            .filter(|(i, _)| c[C_PREBUILD_ZERO + i] > 0)
            .map(|(i, r)| format!("{} {:.2}", r.name(), per(C_PREBUILD_ZERO + i)))
            .collect();
        tracing::debug!(
            "  host ray tracing, the title's prebuilds per frame: answered with the host's sizes, bottom levels \
             {:.2}, top levels {:.2}; answered 0 (the title allocates and builds nothing): {}; by the console \
             library {:.2}; with a stream description {:.2}",
            per(C_PREBUILD_BOTTOM),
            per(C_PREBUILD_TOP),
            if zero.is_empty() { "none".to_owned() } else { zero.join(", ") },
            per(C_PREBUILD_CONSOLE),
            per(C_PREBUILD_STREAM),
        );
    }
    {
        let (arena, arena_bytes, other, other_bytes) = block_counts();
        let mb = |b: u64| b as f64 / (1 << 20) as f64;
        let failed = crate::bvh::alloc_failures();
        let failed_delta = failed.map(|n| n.saturating_sub(FAILURES_SEEN.swap(n, Ordering::Relaxed)));
        tracing::debug!(
            "  host ray tracing, the title's structure memory (host buffers named by their card address): blocks \
             alive, the arena's {arena} ({:.1} MB), the others' (top levels, cube, quad) {other} ({:.1} MB); per \
             frame: blocks made {:.2}, released {:.2}, made by the title's function for want of a buffer {:.2}; \
             builds and copies refused: the host's size larger than the range the title gave {:.2} (must be 0), at an \
             address in no range the title handed out {:.2}; frees of an address neither a range of the arena nor \
             a block {:.2}; structure buffers kept aside for meeting streamed memory's range {:.2}, met it when it \
             was reserved {} (must be 0); the title's failed allocations {}; builds refused for their scratch in \
             the title's buffer: none named {:.2}, not memory the card owns {:.2}, smaller than the host's need \
             {:.2}, a host address not on 256 bytes {:.2} (all must be 0)",
            mb(arena_bytes),
            mb(other_bytes),
            per(C_BLOCKS_MADE),
            per(C_BLOCKS_RELEASED),
            per(C_BLOCKS_TITLE),
            per(C_LARGER),
            per(C_UNPLACED),
            per(C_FREED_NEITHER),
            per(C_ASIDE),
            MET_AT_OPEN.load(Ordering::Relaxed),
            match (failed, failed_delta) {
                (Some(n), Some(d)) => format!("{:.2} per frame ({n} since the start)", d as f64 / frames),
                _ => "not known for this build".to_owned(),
            },
            per(C_SCRATCH_NONE),
            per(C_SCRATCH_NOT_OWNED),
            per(C_SCRATCH_SHORT),
            per(C_SCRATCH_UNALIGNED),
        );
    }
    for (class, what) in [(Class::Positions, "the positions' pool"), (Class::Structures, "blocks of the title's structure memory")] {
        let n = crate::sparse::counts(class);
        let mb = |b: u64| b as f64 / (1 << 20) as f64;
        tracing::debug!(
            "  host ray tracing, {what} as reserved buffers mapped where they are used (tiled resources tier {}): \
             reserved buffers alive {} ({:.1} MB reserved, {:.1} MB with memory, {} chunks mapped); per frame: \
             chunks mapped {:.2}, unmapped {:.2}; since the start: spans refused for want of heap memory {} (must \
             be 0), buffers made whole in place of reserved ones {}",
            n.tier,
            n.buffers,
            mb(n.reserved),
            mb(n.held),
            n.mapped,
            n.maps as f64 / frames,
            n.unmaps as f64 / frames,
            n.refused,
            n.whole,
        );
    }
    positions_report(frames, &delta);
    {
        let mut m = MISMATCHED.lock().unwrap_or_else(|e| e.into_inner());
        let said = m.1;
        if m.0.len() > said {
            tracing::debug!(
                "  host ray tracing, rehydrated structures whose leaves' opaque bit differs from their geometry's \
                 flag (the first {MISMATCHED_KEPT}):\n{}",
                m.0[said..].join("\n")
            );
            m.1 = m.0.len();
        }
    }
    // Per program: its bindings, then each site's agreement.
    let mut programs = Vec::new();
    let mut examples: Vec<String> = Vec::new();
    for (k, n) in pc.iter().enumerate() {
        let Some(hash) = larp_shader::emit::sites::program_hash(k) else { break };
        let mut sites = Vec::new();
        for s in 0..larp_shader::emit::sites::sites_listed() {
            let Some((h, site, of, entry)) = larp_shader::emit::sites::counter_site(s) else { break };
            if h != hash {
                continue;
            }
            // Numbered from 1, as the design numbers them, with the entry offset.
            let label = format!("site {} of {of} (E {entry:#x})", site + 1);
            let cell = |i: usize| delta.get(4 * s + i).copied().unwrap_or(0);
            // (a site without a candidate body counts nothing)
            if !larp_shader::emit::sites::has_body(s) {
                continue;
            }
            // The structure slot the site's view is bound at (`structure` keys by it).
            let view = larp_shader::emit::sites::view_slot(s as u32).unwrap_or(0) as usize;
            // (lanes traced, candidates, commits, committed hits)
            let lanes = cell(0);
            if lanes == 0 {
                continue;
            }
            let per = |i: usize| f64::from(cell(i)) / f64::from(lanes);
            sites.push(format!(
                "{label} (candidate body): {lanes} lanes traced, {} candidates ({:.2} per lane), {} commits ({:.2} per lane), committed hits {:.2}%",
                cell(1),
                per(1),
                cell(2),
                per(2),
                100.0 * per(3)
            ));
            examples.extend(samples(ready.counts_data as *mut u32, k, hash, s, view, &label));
        }
        if n.iter().all(|&v| v == 0) && sites.is_empty() {
            continue;
        }
        let per = |i: usize| n[i] as f64 / frames;
        programs.push(format!(
            "{hash:016x}: structure views bound to a host top level {:.2}, to the empty one {:.2}, dispatches \
             dropped before the host side was ready {:.2}, bound with its walks {:.2}; sites with a candidate \
             body (lanes over these frames): {}",
            per(P_BOUND_HOST),
            per(P_BOUND_EMPTY),
            per(P_DROPPED),
            per(P_WALKS_BOUND),
            if sites.is_empty() { "none".to_owned() } else { sites.join("; ") }
        ));
    }
    for (hash, n) in &declared {
        let per = |i: usize| n[i] as f64 / frames;
        programs.push(format!(
            "{hash}: (a replacement with declared structure views) structure views bound to a host top level \
             {:.2}, to the empty one {:.2}, dispatches dropped before the host side was ready {:.2}",
            per(P_BOUND_HOST),
            per(P_BOUND_EMPTY),
            per(P_DROPPED),
        ));
    }
    tracing::debug!(
        "  host ray tracing, query programs per frame: {}",
        if programs.is_empty() { "none".to_owned() } else { programs.join(" | ") }
    );
    if !examples.is_empty() {
        tracing::debug!("  host ray tracing, committed hits' samples (lanes since the last report):\n{}", examples.join("\n"));
    }
}

#[cfg(test)]
mod meshlet_bounds_tests {
    #[test]
    fn decode_and_positions_shaders_compile() {
        use super::{D3DCompile, DECODE, ID3DBlob, PCSTR, POSITIONS, s};

        for (name, src) in [("DECODE", DECODE), ("POSITIONS", POSITIONS)] {
            let mut code: Option<ID3DBlob> = None;
            let mut errors: Option<ID3DBlob> = None;
            // SAFETY: static source string and entry/target literals live for the call.
            let res = unsafe {
                D3DCompile(
                    src.as_ptr().cast(),
                    src.len(),
                    PCSTR::null(),
                    None,
                    None,
                    s!("main"),
                    s!("cs_5_1"),
                    0,
                    0,
                    &mut code,
                    Some(&mut errors),
                )
            };
            assert!(res.is_ok(), "{name} shader failed to compile: {res:?}");
            let blob = code.expect("compiled DXBC blob");
            // SAFETY: valid COM blob returned by D3DCompile.
            assert!(unsafe { blob.GetBufferSize() } > 0);
        }
    }

    #[test]
    fn decode_and_positions_enforce_bounds_and_nan_sanitize_on_gpu() {
        use super::{DECODE, DECODE_ROOT, POSITIONS, POSITIONS_ROOT, Pass, pass};
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

        let Some(host) = crate::host::host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let decode = pass(&host.device, "test decode", DECODE, &DECODE_ROOT)
            .expect("DECODE PSO");
        let positions = pass(&host.device, "test positions", POSITIONS, &POSITIONS_ROOT)
            .expect("POSITIONS PSO");

        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        // SAFETY: standalone D3D12 objects created on the live host device for this test.
        let (queue, alloc, list, fence): (
            ID3D12CommandQueue,
            ID3D12CommandAllocator,
            ID3D12GraphicsCommandList,
            ID3D12Fence,
        ) = unsafe {
            let q = host.device.CreateCommandQueue(&queue_desc).unwrap();
            let a = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let l: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)
                .unwrap();
            l.Close().unwrap();
            let f = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (q, a, l, f)
        };

        let make_buf = |heap_type: D3D12_HEAP_TYPE,
                        size: u64,
                        flags: D3D12_RESOURCE_FLAGS,
                        state: D3D12_RESOURCE_STATES|
         -> ID3D12Resource {
            let heap = D3D12_HEAP_PROPERTIES { Type: heap_type, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            };
            let mut out: Option<ID3D12Resource> = None;
            // SAFETY: valid buffer creation parameters.
            unsafe {
                host.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out)
                    .unwrap();
            }
            out.unwrap()
        };

        let mut fence_val = 0u64;
        // The input at every SRV, and each UAV 256 bytes after the one before.
        let mut run_pass = |p: &Pass, shape: &super::RootShape, input: &[u8], constants: &[u32], out_len: usize| -> Vec<u8> {
            let in_size = input.len().max(256) as u64;
            let out_size = out_len.max(256 * shape.uavs as usize) as u64;
            let upload = make_buf(
                D3D12_HEAP_TYPE_UPLOAD,
                in_size,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let poison = make_buf(
                D3D12_HEAP_TYPE_UPLOAD,
                out_size,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let output = make_buf(
                D3D12_HEAP_TYPE_DEFAULT,
                out_size,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let readback = make_buf(
                D3D12_HEAP_TYPE_READBACK,
                out_size,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            // SAFETY: mapped CPU pointers match buffer sizes; command list submitted and awaited before readback.
            unsafe {
                let mut ptr = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut ptr)).unwrap();
                std::ptr::write_bytes(ptr.cast::<u8>(), 0, in_size as usize);
                std::ptr::copy_nonoverlapping(input.as_ptr(), ptr.cast::<u8>(), input.len());
                upload.Unmap(0, None);

                let mut pptr = std::ptr::null_mut();
                poison.Map(0, None, Some(&mut pptr)).unwrap();
                std::ptr::write_bytes(pptr.cast::<u8>(), 0xEE, out_size as usize);
                poison.Unmap(0, None);

                alloc.Reset().unwrap();
                list.Reset(&alloc, Some(&p.pso)).unwrap();
                list.CopyBufferRegion(&output, 0, &poison, 0, out_size);
                list.ResourceBarrier(&[crate::host::transition(
                    &output,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
                list.SetComputeRootSignature(&p.root);
                list.SetComputeRoot32BitConstants(
                    0,
                    constants.len() as u32,
                    constants.as_ptr().cast(),
                    0,
                );
                for k in 0..shape.srvs {
                    list.SetComputeRootShaderResourceView(1 + k, upload.GetGPUVirtualAddress());
                }
                for k in 0..shape.uavs {
                    list.SetComputeRootUnorderedAccessView(1 + shape.srvs + k, output.GetGPUVirtualAddress() + 256 * u64::from(k));
                }
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[crate::host::transition(
                    &output,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                list.CopyBufferRegion(&readback, 0, &output, 0, out_size);
                list.Close().unwrap();

                let cmd: ID3D12CommandList = windows::core::Interface::cast(&list).unwrap();
                queue.ExecuteCommandLists(&[Some(cmd)]);
                fence_val += 1;
                queue.Signal(&fence, fence_val).unwrap();
                while fence.GetCompletedValue() < fence_val {
                    std::thread::yield_now();
                }

                let mut rptr = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut rptr)).unwrap();
                let mut res = vec![0u8; out_len];
                std::ptr::copy_nonoverlapping(rptr.cast::<u8>(), res.as_mut_ptr(), out_len);
                readback.Unmap(0, None);
                res
            }
        };

        let run_decode = |run: &mut dyn FnMut(&Pass, &super::RootShape, &[u8], &[u32], usize) -> Vec<u8>,
                          ib: &[u8],
                          ib_bytes: u32,
                          bias: u32,
                          triangles: u32,
                          swap: bool,
                          vertex_count: u32|
         -> Vec<u16> {
            let bytes = run(
                &decode,
                &DECODE_ROOT,
                ib,
                &[triangles, u32::from(swap), bias, vertex_count, ib_bytes],
                12,
            );
            bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect()
        };

        let pack_tri = |block: u32, c0: u32, c1: u32, c2: u32| -> u32 {
            (block << 21) | (c2 << 14) | (c1 << 7) | c0
        };
        let build_meshlet = |bias: usize,
                             blocks: u32,
                             words: u32,
                             base: u32,
                             tris: &[u32],
                             indices: &[u16]|
         -> (Vec<u8>, u32) {
            let mut buf = vec![0u8; bias];
            buf.extend_from_slice(&blocks.to_le_bytes());
            buf.extend_from_slice(&words.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            // 16-byte block record: dword0 bit14 = base>>16, dword1 low16 = base & 0xFFFF.
            let r0 = ((base >> 16) & 1) << 14;
            let r1 = base & 0xFFFF;
            buf.extend_from_slice(&r0.to_le_bytes());
            buf.extend_from_slice(&r1.to_le_bytes());
            buf.extend_from_slice(&0u64.to_le_bytes());
            for &t in tris {
                buf.extend_from_slice(&t.to_le_bytes());
            }
            for &idx in indices {
                buf.extend_from_slice(&idx.to_le_bytes());
            }
            while buf.len() % 4 != 0 {
                buf.push(0);
            }
            let ib_bytes = (buf.len() - bias) as u32;
            // Append non-zero sentinel indices past ib_bytes so an unchecked OOB read
            // would decode non-zero values rather than zeros.
            for sentinel in 1u16..=64 {
                buf.extend_from_slice(&sentinel.to_le_bytes());
            }
            (buf, ib_bytes)
        };

        // 1. Valid 2-triangle decode with bias=4, both unswapped and swapped.
        let tris = [pack_tri(0, 0, 1, 2), pack_tri(0, 1, 2, 3)];
        let (valid_buf, valid_len) = build_meshlet(4, 1, 2, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, false, 50),
            vec![10, 20, 30, 20, 30, 40]
        );
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, true, 50),
            vec![30, 20, 10, 40, 30, 20]
        );

        // 2. Hostile header: blocks exceeds ib_bytes.
        let (hostile_blocks, hb_len) = build_meshlet(0, 1000, 2, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_blocks, hb_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 3. Hostile header: words = u32::MAX (overflows 4 * words without subtraction check).
        let (hostile_overflow, ho_len) =
            build_meshlet(0, 1, u32::MAX, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_overflow, ho_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 4. Hostile header: words fits u32 multiply but exceeds ib_bytes.
        let (hostile_words, hw_len) = build_meshlet(0, 1, 64, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_words, hw_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 5. Hostile block base pointing past ib_bytes into trailing sentinel indices.
        let (hostile_base, base_len) = build_meshlet(0, 1, 2, 16, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_base, base_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 6. Hostile triangle referencing block id >= blocks.
        let bad_id_tris = [pack_tri(1, 0, 1, 2), pack_tri(0, 1, 2, 3)];
        let (bad_id_buf, bad_id_len) = build_meshlet(0, 1, 2, 0, &bad_id_tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &bad_id_buf, bad_id_len, 0, 2, false, 50),
            vec![0, 0, 0, 20, 30, 40]
        );

        // 7. VertexCount guard: index 40 >= 35 turns tri 1 degenerate; vertex_count == 0 turns all degenerate.
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, false, 35),
            vec![10, 20, 30, 0, 0, 0]
        );
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, false, 0),
            vec![0; 6]
        );

        // 8. Truncated header (ib_bytes < 12).
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, 8, 4, 2, false, 50),
            vec![0; 6]
        );

        // 9. POSITIONS sanitization: finite passes through; NaN, Inf, and |coord| > 1e10 map to quiet NaN.
        let build_pos = |offset: [f32; 3], scale: [f32; 3]| -> Vec<u8> {
            let mut b = Vec::with_capacity(40);
            for f in offset {
                b.extend_from_slice(&f.to_le_bytes());
            }
            b.extend_from_slice(&2u32.to_le_bytes()); // mode 2: identity xyz
            for f in scale {
                b.extend_from_slice(&f.to_le_bytes());
            }
            b.extend_from_slice(&0u32.to_le_bytes());
            // Vertex 0: q = (1, 1, 1) -> d0 = (1<<8) | 1, d1 = 1<<16.
            b.extend_from_slice(&((1u32 << 8) | 1u32).to_le_bytes());
            b.extend_from_slice(&(1u32 << 16).to_le_bytes());
            b
        };
        let to_u32s = |bytes: Vec<u8>| -> Vec<u32> {
            bytes
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        };
        let ok_pos = to_u32s(run_pass(
            &positions,
            &POSITIONS_ROOT,
            &build_pos([1.0, 2.0, 3.0], [0.5, 0.5, 0.5]),
            &[1, 8, 0, 0],
            12,
        ));
        assert_eq!(
            ok_pos,
            vec![1.5f32.to_bits(), 2.5f32.to_bits(), 3.5f32.to_bits()]
        );
        for bad_offset in [
            [f32::NAN, 0.0, 0.0],
            [0.0, f32::INFINITY, 0.0],
            [0.0, 0.0, -2.0e10],
        ] {
            let out = to_u32s(run_pass(
                &positions,
                &POSITIONS_ROOT,
                &build_pos(bad_offset, [1.0, 1.0, 1.0]),
                &[1, 8, 0, 0],
                12,
            ));
            assert_eq!(out, vec![0x7FC0_0000; 3], "failed to sanitize {bad_offset:?}");
        }

        // 10. INSTANCES: a transform with a value no structure can take is the identity with mask
        // 0, its id, contribution and flags kept; any other passes through, a flattened one too.
        let instances = pass(&host.device, "test instances", super::INSTANCES, &super::INSTANCES_ROOT).expect("INSTANCES PSO");
        let described = |transform: [f32; 12]| -> Vec<u8> {
            let mut b: Vec<u8> = transform.iter().flat_map(|f| f.to_le_bytes()).collect();
            for d in [0xFF00_1234u32, 0x0300_0056, 0, 0] {
                b.extend_from_slice(&d.to_le_bytes());
            }
            b
        };
        let good = [1.5f32, 0.0, 0.25, -4096.0, 0.0, 2.0, 0.0, 12.0, 0.0, 0.0, 0.5, 300.0];
        let identity = [1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut cases = vec![(good, good, 0xFF00_1234u32)];
        for (at, bad) in [(0, f32::NAN), (3, f32::INFINITY), (6, f32::NEG_INFINITY), (11, -2.0e10)] {
            let mut t = good;
            t[at] = bad;
            cases.push((t, identity, 0x0000_1234));
        }
        // Flattened to nothing along an axis, and shrunk to a point; a thin one passes.
        let scaled = |x: f32, y: f32, z: f32| [x, 0.0, 0.0, 5.0, 0.0, y, 0.0, 6.0, 0.0, 0.0, z, 7.0];
        cases.push((scaled(1.0, 0.0, 1.0), identity, 0x0000_1234));
        cases.push((scaled(0.0, 0.0, 0.0), identity, 0x0000_1234));
        cases.push((scaled(1.0, 1e-5, -1.0), scaled(1.0, 1e-5, -1.0), 0xFF00_1234));
        for (given, wanted, word) in cases {
            let out = to_u32s(run_pass(&instances, &super::INSTANCES_ROOT, &described(given), &[1, 0, 0, 0], 64));
            assert_eq!(out[..12], wanted.map(f32::to_bits), "transform of {given:?}");
            assert_eq!(out[12..], [word, 0x0300_0056, 0, 0], "fields of {given:?}");
        }
        // 11. With rays that meet nothing, the mask alone goes.
        let masked = pass(&host.device, "test instances", &super::instances_source(true), &super::INSTANCES_ROOT).expect("INSTANCES PSO");
        let out = to_u32s(run_pass(&masked, &super::INSTANCES_ROOT, &described(good), &[1, 0, 0, 0], 64));
        assert_eq!(out[..12], good.map(f32::to_bits));
        assert_eq!(out[12..], [0x0000_1234, 0x0300_0056, 0, 0]);
    }
}

#[cfg(test)]
mod live_parts_tests {
    use super::live_parts;

    #[test]
    fn live_parts_keeps_entry_arrays_aligned_and_filters_optional_holds() {
        let buffers = [1u8, 2, 3, 4];
        let leases = [10u8];
        let spans = [20u8];
        let ranges = [30u8, 40];
        let items = [
            (
                true,
                0x01,
                0x101,
                99,
                &buffers[0],
                Some(&leases[0]),
                Some(&spans[0]),
                Some(&ranges[0]),
            ),
            (false, 0x10, 0x110, 1, &buffers[1], None, None, None),
            (
                false,
                0x20,
                0x220,
                2,
                &buffers[2],
                Some(&leases[0]),
                None,
                Some(&ranges[0]),
            ),
            (
                false,
                0x30,
                0x330,
                3,
                &buffers[3],
                None,
                Some(&spans[0]),
                Some(&ranges[1]),
            ),
        ];
        let (table, offsets, buffers, leases, spans, ranges) = live_parts(items, 3, |r| usize::from(*r));
        assert_eq!(table, [0x10, 0x110, 0x20, 0x220, 0x30, 0x330]);
        assert_eq!(offsets, [1, 2, 3]);
        assert_eq!(buffers, [2, 3, 4]);
        assert_eq!(leases, [10]);
        assert_eq!(spans, [20]);
        assert_eq!(ranges, [30, 40]);
    }

    #[test]
    fn live_parts_holds_shared_slab_once_without_dropping_ranges() {
        let slab = 7u8;
        let ranges = [10u8, 20];
        let items = [
            (false, 0x10, 0x110, 1, &slab, None::<&u8>, None::<&u8>, Some(&ranges[0])),
            (false, 0x20, 0x220, 2, &slab, None, None, Some(&ranges[1])),
        ];
        let (table, offsets, buffers, _, _, ranges) = live_parts(items, 2, |r| usize::from(*r));
        assert_eq!(table, [0x10, 0x110, 0x20, 0x220]);
        assert_eq!(offsets, [1, 2]);
        assert_eq!(buffers, [7]);
        assert_eq!(ranges, [10, 20]);
    }

    #[test]
    fn triangles_shader_hoists_transform_loads_and_compiles() {
        use super::{D3DCompile, ID3DBlob, PCSTR, TRIANGLES, s};

        let loop_pos = TRIANGLES.find("for (uint t = id.x;").expect("triangle loop present");
        let (before_loop, in_loop) = TRIANGLES.split_at(loop_pos);
        assert!(before_loop.contains("if (transform != 0u && id.x < triangles)"));
        assert_eq!(before_loop.matches("tf.Load4(").count(), 3);
        assert_eq!(in_loop.matches("tf.Load4(").count(), 0);

        // Compile the built-in cs_5_1 shader via D3DCompile to verify syntax and
        // register bindings without needing a GPU device.
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                TRIANGLES.as_ptr().cast(),
                TRIANGLES.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        assert!(res.is_ok(), "TRIANGLES shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    /// The size check `record_jobs` makes before a build is recorded: `update_compatible` decides
    /// whether the update stays an update, `build_writes` the bytes it writes, `build_room` the
    /// bytes it may write. With no span (`LARP_WINE_NO_SPARSE`, whole buffers) the title's range
    /// alone must still bound it.
    #[test]
    fn a_build_never_writes_past_the_range_the_title_gave_it() {
        use super::{build_room, build_writes, geom_signature, update_compatible};

        // (existing structure, flags asked, geometry signature, standing size, full build size,
        // span bytes, the title's range) -> recorded or refused, as `record_jobs` decides it.
        let decide = |existing: (bool, bool, u32, u64),
                      flags: u32,
                      sig: u64,
                      standing: u64,
                      full: u64,
                      span: Option<u64>,
                      range: Option<u64>| {
            let updating = flags & 0x20 != 0 && update_compatible(existing, false, flags, sig);
            build_writes(updating, Some(standing), full) <= build_room(span, range)
        };
        let sig = geom_signature(false, 3, &[]);
        let other = geom_signature(false, 4, &[]);
        let existing = (false, true, 0x05, sig);
        const KIB4: u64 = 4096;
        const KIB8: u64 = 8192;

        // No span, 4 KiB of range, a 4 KiB standing structure, an 8 KiB full build: an update in
        // place fits exactly.
        assert!(decide(existing, 0x25, sig, KIB4, KIB8, None, Some(KIB4)));
        // The geometry changed: the update is a full build, 8 KiB into 4 KiB of range: refused.
        assert!(!decide(existing, 0x25, other, KIB4, KIB8, None, Some(KIB4)));
        // A smaller span wins over the title's range.
        assert_eq!(build_room(Some(2048), Some(KIB4)), 2048);
        assert!(!decide(existing, 0x25, sig, KIB4, KIB8, Some(2048), Some(KIB4)));
        // No block and no span (a rehydrate's): not limited by this check.
        assert_eq!(build_room(None, None), u64::MAX);
        assert!(decide(existing, 0x05, sig, KIB4, KIB8, None, None));

        // The reported case: a 64,896-byte rebuild of a structure the title compacted into
        // 42,112 bytes. Refused with no span, and with a 65,536-byte span that would let it in.
        const COMPACTED: u64 = 42_112;
        const REBUILD: u64 = 64_896;
        assert!(!decide(existing, 0x25, other, COMPACTED, REBUILD, None, Some(COMPACTED)));
        assert!(!decide(existing, 0x25, other, COMPACTED, REBUILD, Some(65_536), Some(COMPACTED)));
        // Control: the compatible update writes the compacted size, an exact fit.
        assert!(decide(existing, 0x25, sig, COMPACTED, REBUILD, None, Some(COMPACTED)));
        assert!(decide(existing, 0x25, sig, COMPACTED, REBUILD, Some(65_536), Some(COMPACTED)));
        // An update with nothing standing there is a full build's size.
        assert_eq!(build_writes(true, None, REBUILD), REBUILD);
    }

    /// The range the title gave a structure bounds a full build on every host, not on one
    /// vendor's adapter: the decision takes the span and the range and nothing of the host. The
    /// reported case is NVIDIA under Wine, whole buffers with no span, where an update the
    /// structure no longer takes became a full build larger than the compacted range.
    #[test]
    fn the_title_range_bounds_a_full_build_with_no_span_on_every_host() {
        use super::{build_room, build_writes};

        const COMPACTED: u64 = 42_112;
        const REBUILD: u64 = 64_896;
        // A build into a block with no span: the room is the title's range, whatever the adapter.
        assert_eq!(build_room(None, Some(COMPACTED)), COMPACTED);
        // The update became a full build: more than the range, so `record_jobs` refuses it.
        assert!(build_writes(false, Some(COMPACTED), REBUILD) > build_room(None, Some(COMPACTED)));
        // The update that is still an update writes the standing size and fits.
        assert!(build_writes(true, Some(COMPACTED), REBUILD) <= build_room(None, Some(COMPACTED)));
        // A range the title's arena no longer has (0) admits no build.
        assert!(build_writes(false, None, REBUILD) > build_room(None, Some(0)));
    }

    #[test]
    fn copies_require_disjoint_gpu_ranges_in_both_directions() {
        use super::disjoint_copy;

        // The same address, a tail overlap and a head overlap.
        assert!(!disjoint_copy(0x1000, 0x400, 0x1000, 0x100));
        assert!(!disjoint_copy(0x1000, 0x400, 0x1300, 0x200));
        assert!(!disjoint_copy(0x1000, 0x400, 0x0f00, 0x200));
        // Adjacent on either side.
        assert!(disjoint_copy(0x1000, 0x400, 0x1400, 0x200));
        assert!(disjoint_copy(0x1000, 0x400, 0x0f00, 0x100));
        // Past the address space, or empty.
        assert!(!disjoint_copy(u64::MAX - 1, 2, 1, 1));
        assert!(!disjoint_copy(1, 1, u64::MAX - 1, 2));
        assert!(!disjoint_copy(1, 0, 2, 1));
        assert!(!disjoint_copy(1, 1, 2, 0));
    }

    #[test]
    fn counts_buffer_uses_device_local_vram_without_diagnostics_and_covers_all_slots() {
        use super::{
            COUNT_DWORDS, COUNTS_BYTES, COUNTS_DWORDS, CountsHeap, POSITION_COUNTS, POSITION_COUNTS_AT,
            counts_heap_for,
        };

        assert_eq!(counts_heap_for(false), CountsHeap::DeviceLocal);
        assert_eq!(counts_heap_for(true), CountsHeap::CpuShared);
        #[cfg(not(feature = "diagnostics"))]
        assert_eq!(counts_heap_for(cfg!(feature = "diagnostics")), CountsHeap::DeviceLocal);
        #[cfg(feature = "diagnostics")]
        assert_eq!(counts_heap_for(cfg!(feature = "diagnostics")), CountsHeap::CpuShared);

        // Buffer must cover both translated-site + instance-miss counters and the 16 replacement
        // position counters starting at byte 34000 (RT_COUNTS_AT).
        assert_eq!(COUNTS_BYTES, u64::from(COUNTS_DWORDS) * 4);
        assert!(COUNTS_BYTES >= u64::from(COUNT_DWORDS) * 4);
        assert!(COUNTS_BYTES >= 34000 + u64::from(POSITION_COUNTS) * 4);
        assert_eq!(POSITION_COUNTS_AT * 4, 34000);
    }
}

#[cfg(test)]
mod omm_link_tests {
    use super::{geom_signature, geom_signature_with_omms, link_desc, update_compatible};
    use larp_shader::emit::omm::d3d12 as ommd;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    #[test]
    fn link_desc_rewrites_triangles_to_omm_triangles_without_moving_pointers() {
        let tris = D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
            Transform3x4: 0,
            IndexFormat: DXGI_FORMAT_R16_UINT,
            VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
            IndexCount: 300,
            VertexCount: 100,
            IndexBuffer: 0x1000,
            VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                StartAddress: 0x2000,
                StrideInBytes: 12,
            },
        };
        let linkage = ommd::Linkage {
            array: 0x3000,
            ..Default::default()
        };
        let mut desc = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_NONE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 { Triangles: tris },
        };
        link_desc(&mut desc, &raw const tris, &raw const linkage);
        assert_eq!(desc.Type.0, ommd::GEOMETRY_TYPE_OMM_TRIANGLES);
        // SAFETY: `link_desc` writes `OmmTriangles` into `desc.Anonymous`.
        let written = unsafe { std::ptr::read((&raw const desc.Anonymous).cast::<ommd::OmmTriangles>()) };
        assert_eq!(written.triangles, (&raw const tris).cast());
        assert_eq!(written.linkage, &raw const linkage);
    }

    #[test]
    fn geom_signature_with_omms_forces_rebuild_when_arrays_change() {
        let geom = [D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_NONE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    VertexCount: 100,
                    IndexFormat: DXGI_FORMAT_R16_UINT,
                    IndexCount: 300,
                    ..Default::default()
                },
            },
        }];
        let base = geom_signature(false, 1, &geom);
        assert_eq!(geom_signature_with_omms(false, 1, &geom, &[]), base);
        assert_eq!(geom_signature_with_omms(false, 1, &geom, &[0]), base);
        let with_omm = geom_signature_with_omms(false, 1, &geom, &[0x4000]);
        assert_ne!(with_omm, base);
        assert!(!update_compatible((false, true, 0x05, base), false, 0x25, with_omm));
        assert!(update_compatible((false, true, 0x05, with_omm), false, 0x25, with_omm));
    }
}

#[cfg(test)]
mod kept_whole_tests {
    use std::cell::Cell;

    use super::{ALLOW_UPDATE, AsClone, kept_whole, sized_here};

    #[test]
    fn a_compaction_copy_of_a_source_kept_whole_is_a_clone_and_of_one_not_it_compacts() {
        assert_eq!(AsClone::of(true, || true), Some(AsClone::Whole));
        assert_eq!(AsClone::of(true, || false), None);
    }

    #[test]
    fn an_unflagged_source_is_counted_unflagged_kept_whole_or_not() {
        assert_eq!(AsClone::of(false, || false), Some(AsClone::Unflagged));
        assert_eq!(AsClone::of(false, || true), Some(AsClone::Unflagged));
    }

    #[test]
    fn a_compaction_copy_of_an_unflagged_source_never_asks_whether_it_is_kept_whole() {
        let asked = Cell::new(false);
        let whole = || {
            asked.set(true);
            true
        };
        assert_eq!(AsClone::of(false, whole), Some(AsClone::Unflagged));
        assert!(!asked.get());
    }

    #[test]
    fn a_build_with_no_compacted_size_qword_never_asks_whether_it_is_kept_whole() {
        let asked = Cell::new(false);
        let whole = |_| {
            asked.set(true);
            true
        };
        assert!(!sized_here(false, ALLOW_UPDATE, whole));
        assert!(!asked.get());
    }

    #[test]
    fn a_build_with_a_qword_is_sized_here_exactly_when_it_is_kept_whole() {
        assert!(sized_here(true, ALLOW_UPDATE, |updatable| updatable));
        assert!(!sized_here(true, 0, |updatable| updatable));
        assert!(!sized_here(true, ALLOW_UPDATE, |_| false));
    }

    #[test]
    fn on_nvidia_under_wine_a_structure_that_takes_updates_is_kept_whole() {
        assert!(kept_whole(true, true, true));
    }

    #[test]
    fn static_structures_native_windows_and_other_vendors_keep_compaction() {
        assert!(!kept_whole(false, true, true));
        assert!(!kept_whole(true, false, true));
        assert!(!kept_whole(true, true, false));
        assert!(!kept_whole(false, false, false));
    }
}

#[cfg(test)]
mod barrier_after_copies_tests {
    use super::{BatchScratch, barrier_after_copies, batch_needs_barrier};

    #[test]
    fn on_nvidia_under_wine_a_call_with_copies_asks_for_a_barrier() {
        assert!(barrier_after_copies(true, true, true));
    }

    #[test]
    fn calls_without_copies_put_none() {
        assert!(!barrier_after_copies(false, true, true));
        assert!(!barrier_after_copies(false, false, false));
    }

    #[test]
    fn native_windows_puts_none() {
        assert!(!barrier_after_copies(true, false, true));
        assert!(!barrier_after_copies(true, false, false));
    }

    #[test]
    fn other_vendors_under_wine_put_none() {
        assert!(!barrier_after_copies(true, true, false));
    }

    #[test]
    fn bounded_scratch_reuses_a_range_only_with_the_batch_barrier() {
        let mut scratch = BatchScratch::default();
        let (mut active_scratch, mut active_dest) = (Vec::new(), Vec::new());
        for (step, expected) in [0, 512, 0, 512].into_iter().enumerate() {
            let offset = scratch.place(400, 1024);
            let dest = 4096 + step as u64 * 512;
            assert_eq!(offset, expected);
            assert_eq!(
                batch_needs_barrier(&mut active_scratch, &mut active_dest, (offset, offset + 400), (dest, dest + 512)),
                step == 2
            );
        }
        assert_eq!((scratch.peak, scratch.total), (1024, 2048));
    }

    #[test]
    fn scratch_keeps_room_for_a_single_large_build_and_supports_unshared_batches() {
        let mut scratch = BatchScratch::default();
        assert_eq!(scratch.place(512, 1024), 0);
        assert_eq!(scratch.place(1400, 1024), 0);
        assert_eq!(scratch.place(200, 1024), 0);
        assert_eq!(scratch.peak, 1536);

        let mut unshared = BatchScratch::default();
        assert_eq!(unshared.place(400, 0), 0);
        assert_eq!(unshared.place(400, 0), 512);
        assert_eq!((unshared.peak, unshared.total), (1024, 1024));
    }

    #[test]
    fn batch_needs_barrier_only_on_scratch_or_dest_overlap() {
        let mut scratch = Vec::new();
        let mut dest = Vec::new();

        // Disjoint scratch and destination ranges emit zero barriers.
        assert!(!batch_needs_barrier(&mut scratch, &mut dest, (0x1000, 0x2000), (0x10000, 0x11000)));
        assert!(!batch_needs_barrier(&mut scratch, &mut dest, (0x2000, 0x3000), (0x11000, 0x12000)));
        assert_eq!(scratch.len(), 2);
        assert_eq!(dest.len(), 2);

        // Overlapping title-supplied scratch range triggers a barrier and resets active sets.
        assert!(batch_needs_barrier(&mut scratch, &mut dest, (0x1800, 0x2800), (0x12000, 0x13000)));
        assert_eq!(scratch, vec![(0x1800, 0x2800)]);
        assert_eq!(dest, vec![(0x12000, 0x13000)]);

        // Previous ranges before the barrier no longer collide.
        assert!(!batch_needs_barrier(&mut scratch, &mut dest, (0x1000, 0x1800), (0x10000, 0x11000)));

        // Overlapping destination range (e.g. build + update on same AS) triggers a barrier.
        assert!(batch_needs_barrier(&mut scratch, &mut dest, (0x4000, 0x5000), (0x12800, 0x13800)));
        assert_eq!(scratch, vec![(0x4000, 0x5000)]);
        assert_eq!(dest, vec![(0x12800, 0x13800)]);
    }

    #[test]
    fn update_compatible_rejects_flag_and_geometry_mismatches() {
        use super::{
            D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_DESC_0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_NONE, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT,
            geom_signature, update_compatible,
        };

        let make_tri = |vcount, icount, ifmt, transform, flags| D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: flags,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: transform,
                    IndexFormat: ifmt,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: icount,
                    VertexCount: vcount,
                    IndexBuffer: 0,
                    VertexBuffer: Default::default(),
                },
            },
        };

        let base_geom = [make_tri(100, 300, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let sig_base = geom_signature(false, 1, &base_geom);
        let existing = (false, true, 0x05, sig_base); // ALLOW_UPDATE | PREFER_FAST_TRACE

        // Exact match with PERFORM_UPDATE (0x20) set is allowed.
        assert!(update_compatible(existing, false, 0x25, sig_base));
        // Moving vertex/index addresses (not hashed) with identical topology stays compatible.
        assert!(update_compatible(existing, false, 0x25, geom_signature(false, 1, &base_geom)));
        // Mismatched non-update build flags (e.g. PREFER_FAST_BUILD vs PREFER_FAST_TRACE) rejected.
        assert!(!update_compatible(existing, false, 0x29, sig_base));
        // Mismatched level or non-updatable structure rejected.
        assert!(!update_compatible(existing, true, 0x25, sig_base));
        assert!(!update_compatible((false, false, 0x05, sig_base), false, 0x25, sig_base));
        // Any topology/format/flag/transform-presence change invalidates the signature.
        let diff_vcount = [make_tri(101, 300, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_icount = [make_tri(100, 303, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_ifmt = [make_tri(100, 300, DXGI_FORMAT_R32_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_xform = [make_tri(100, 300, DXGI_FORMAT_R16_UINT, 0x1000, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_gflag = [make_tri(100, 300, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_NONE)];
        for alt in [&diff_vcount, &diff_icount, &diff_ifmt, &diff_xform, &diff_gflag] {
            let sig = geom_signature(false, 1, alt);
            assert!(!update_compatible(existing, false, 0x25, sig));
        }
        // TLAS instance count mismatch also rejected (VUID-vkCmdBuildAccelerationStructuresKHR-primitiveCount-03769).
        let tlas_sig_10 = geom_signature(true, 10, &[]);
        let tlas_sig_11 = geom_signature(true, 11, &[]);
        assert!(update_compatible((true, true, 0x01, tlas_sig_10), true, 0x21, tlas_sig_10));
        assert!(!update_compatible((true, true, 0x01, tlas_sig_10), true, 0x21, tlas_sig_11));
    }

    #[test]
    fn pre_copy_uav_targets_includes_dest_and_positions_pool_without_duplicates() {
        use super::pre_copy_uav_targets;

        // Distinct AS buffers + positions copy: barriers all three in one batch.
        let (targets, len) = pre_copy_uav_targets(1u32, 2, Some(3));
        assert_eq!(&targets[..len], &[1, 2, 3]);

        // Distinct AS buffers without positions copy: barriers source and destination.
        let (targets, len) = pre_copy_uav_targets(1u32, 2, None);
        assert_eq!(&targets[..len], &[1, 2]);

        // Suballocated source and destination in the same buffer + positions copy: deduplicates AS buffer.
        let (targets, len) = pre_copy_uav_targets(1u32, 1, Some(3));
        assert_eq!(&targets[..len], &[1, 3]);

        // Same AS buffer and no positions copy: single barrier.
        let (targets, len) = pre_copy_uav_targets(1u32, 1, None);
        assert_eq!(&targets[..len], &[1]);
    }
}

/// When a prebuilt structure's record starts to name its compacted copy ([`Compaction`]).
#[cfg(test)]
mod compaction_tests {
    use super::*;

    const SIZE: u64 = 64 << 10;
    const COMPACTED: u64 = 1 << 10;

    /// One test at a time: they share the map of structures.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records a prebuilt structure at `at`, in `lease`, whose compacted size was written and
    /// whose build's submission has finished.
    fn record(at: u64, lease: &Arc<Lease>) {
        record_built(at, lease, true);
    }

    /// [`record`], the build's submission finished or (`ran` false) still running.
    fn record_built(at: u64, lease: &Arc<Lease>, ran: bool) -> Arc<PostBuild> {
        let post = post_build(1).unwrap();
        // SAFETY: the mapping of a buffer of one qword.
        unsafe { std::ptr::write_volatile(post.data.cast::<u64>(), COMPACTED) };
        post.ran.store(ran, Ordering::Release);
        let s = Structure {
            resource: lease.resource.clone(),
            gpu: lease.gpu,
            size: SIZE,
            lease: Some(lease.clone()),
            span: None,
            top: false,
            updatable: false,
            build_flags: ALLOW_COMPACTION,
            geom_sig: 7,
            holds: None,
            range: None,
            ranges: None,
            compactable: true,
            compacted: Some((post.clone(), 0)),
            updated: None,
            indices: None,
            generation: 0,
            compacting: std::sync::Weak::new(),
            omm_arrays: Vec::new(),
            omms: None,
        };
        put(map().get_or_insert_with(BTreeMap::new), at, s);
        post
    }

    fn lease() -> Arc<Lease> {
        Arc::new(Lease::take(SIZE).unwrap())
    }

    /// The card address the record at `at` names.
    fn named(at: u64) -> Option<u64> {
        map_read().as_ref().and_then(|m| m.get(&at)).map(|s| s.gpu)
    }

    fn wanted(at: u64) -> Option<u64> {
        map_read().as_ref().and_then(|m| m.get(&at)).and_then(Structure::compaction_size)
    }

    /// What a top level built now would name for `at`, and whether it holds `lease`.
    fn top_level_now(at: u64, lease: &Arc<Lease>) -> (u64, bool) {
        let live = live();
        let gpu = live.table.chunks(2).find(|e| e[0] == at).unwrap()[1];
        (gpu, live.holds.leases.iter().any(|l| Arc::ptr_eq(l, lease)))
    }

    fn end(at: u64) {
        let gone = map().as_mut().and_then(|m| gone(m, at));
        drop(gone);
    }

    #[test]
    fn a_compaction_lands_when_its_submission_has_finished_and_once() {
        let _one = alone();
        let Some(host) = host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let at = 0x5000_0000_1000;
        let old = lease();
        record(at, &old);
        let list = host.new_list().unwrap();
        let started = start_compactions(&list, vec![(at, COMPACTED)]);
        assert_eq!(started.len(), 1);
        let new = started[0].new.gpu;
        assert_ne!(new, old.gpu);
        // Recorded, not run: a top level of this list or any other names the old range and
        // holds it, and no second copy is made of the structure.
        assert_eq!(top_level_now(at, &old), (old.gpu, true));
        assert_eq!(wanted(at), None);
        assert!(start_compactions(&list, vec![(at, COMPACTED)]).is_empty());
        drop(started);
        list.close();
        assert_eq!(named(at), Some(old.gpu));

        host.execute(&[&list]);
        assert_eq!(named(at), Some(new));
        assert_eq!(top_level_now(at, &old), (new, false));
        assert_eq!(wanted(at), None);

        // The same list again: the record stays.
        host.execute(&[&list]);
        assert_eq!(named(at), Some(new));
        // The list reads the old range each time it runs: it holds it until its reset.
        assert!(Arc::strong_count(&old) > 1);
        list.release();
        assert_eq!(Arc::strong_count(&old), 1);
        end(at);
    }

    #[test]
    fn rx_9000_cards_compact_only_when_asked() {
        assert!(!compaction_asked(None, false));
        assert!(!compaction_asked(None, true));
        for rdna4 in [false, true] {
            assert!(compaction_asked(Some("1"), rdna4));
            assert!(!compaction_asked(Some(" 0 "), rdna4));
        }
    }

    #[test]
    fn a_size_read_while_its_build_still_runs_starts_no_compaction() {
        let _one = alone();
        let Some(host) = host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let at = 0x5000_0000_4000;
        let old = lease();
        let post = record_built(at, &old, false);
        // The size is there (the title's own copies may use it), the build's list still runs.
        assert_eq!(map_read().as_ref().and_then(|m| m.get(&at)).and_then(Structure::compacted_size), Some(COMPACTED));
        assert_eq!(wanted(at), None);
        // Its list, as a build's call leaves it: nothing at the close, the mark once it has run.
        let list = host.new_list().unwrap();
        list.defer_host(move || crate::host::retire(BuildsRan(post.clone())));
        list.close();
        assert_eq!(wanted(at), None);
        host.execute(&[&list]);
        assert_eq!(wanted(at), Some(COMPACTED));
        list.release();
        end(at);
    }

    #[test]
    fn a_list_never_submitted_leaves_the_structure_as_it_was() {
        let _one = alone();
        let Some(host) = host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let at = 0x5000_0000_2000;
        let old = lease();
        record(at, &old);
        let list = host.new_list().unwrap();
        let new = Arc::downgrade(&start_compactions(&list, vec![(at, COMPACTED)])[0].new);
        list.close();
        list.release();
        assert_eq!(named(at), Some(old.gpu));
        assert!(new.upgrade().is_none(), "the range it was to take goes back");
        // Another list may compact it.
        assert_eq!(wanted(at), Some(COMPACTED));
        let list = host.new_list().unwrap();
        assert_eq!(start_compactions(&list, vec![(at, COMPACTED)]).len(), 1);
        list.close();
        host.execute(&[&list]);
        assert_ne!(named(at), Some(old.gpu));
        list.release();
        end(at);
    }

    #[test]
    fn a_structure_made_anew_before_the_copy_ran_is_kept() {
        let _one = alone();
        let Some(host) = host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let at = 0x5000_0000_3000;
        // Made anew in the same range, as a rebuild in place is; in another; and not at all.
        let old = lease();
        for again in [Some(old.clone()), Some(lease()), None] {
            record(at, &old);
            let list = host.new_list().unwrap();
            let new = Arc::downgrade(&start_compactions(&list, vec![(at, COMPACTED)])[0].new);
            list.close();
            match &again {
                Some(lease) => record(at, lease),
                None => end(at),
            }
            host.execute(&[&list]);
            assert_eq!(named(at), again.as_ref().map(|l| l.gpu));
            // The new one may be compacted in its turn.
            assert_eq!(wanted(at), again.as_ref().map(|_| COMPACTED));
            // The copy that ran wrote a range still its own.
            assert!(new.upgrade().is_some());
            list.release();
            assert!(new.upgrade().is_none());
        }
        end(at);
    }
}
