//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
/// The heap size taken by default on cards of [`SMALL_CARD`] or more.
const HEAP_DEFAULT: u64 = HEAP;
/// The heap size taken by default on a card with under [`SMALL_CARD`] of its own memory (as
/// upstream, and `LARP_HEAP_MB=auto`): a heap goes back only when every piece of it is free,
/// so a smaller one empties sooner and the spare kept empty is half as large. Still twice
/// [`MOST`].
const SMALL_CARD_HEAP: u64 = 64 << 20;
// Checked when the crate builds: twice the largest piece, and a whole number of steps.
const _: () = assert!(SMALL_CARD_HEAP >= 2 * MOST && SMALL_CARD_HEAP.is_multiple_of(STEP));
const SMALL_CARD: u64 = 10 << 30;

/// The heaps' size for the run ([`size_heaps`]).
static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// The heap size for a card of `dedicated` bytes of its own memory (0: unknown) and what
/// `LARP_HEAP_MB` asks: MB (32 to 512, a multiple of 32), which rules; else (unset, `auto`
/// or not a valid size) [`SMALL_CARD_HEAP`] on a card under [`SMALL_CARD`], and
/// [`HEAP_DEFAULT`] on any other, or where the card is not known.
fn heap_size_for(dedicated: u64, asked: Option<&str>) -> u64 {
    asked
        .map(str::trim)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|mb| (32..=512).contains(mb) && mb.is_multiple_of(32))
        .map_or_else(
            || if dedicated != 0 && dedicated < SMALL_CARD { SMALL_CARD_HEAP } else { HEAP_DEFAULT },
            |mb| mb << 20,
        )
}

/// Settles the heaps' size once, at the first heap, by `LARP_HEAP_MB` and the device's card.
fn size_heaps(device: &ID3D12Device) {
    SIZE.get_or_init(|| {
        let asked = std::env::var("LARP_HEAP_MB").ok();
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
        // SAFETY: plain queries of the device's adapter.
        let dedicated = unsafe {
            CreateDXGIFactory1::<IDXGIFactory4>()
                .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
                .and_then(|a| a.GetDesc1())
                .map_or(0, |d| d.DedicatedVideoMemory as u64)
        };
        let budget = crate::cardmem::adapter_memory_with_requested_budget(dedicated);
        let size = heap_size_for(budget, asked.as_deref());
        tracing::info!(mb = size >> 20, card_mb = dedicated >> 20, budget_mb = budget >> 20,
            "placed buffers: heaps of this size (LARP_HEAP_MB)");
        size
    });
}

/// The heaps' size ([`size_heaps`], settled before the first heap is made).
fn heap_size() -> u64 {
    SIZE.get().copied().unwrap_or(HEAP_DEFAULT)
}
const MOST: u64 = 32 << 20;

/// The piece a buffer of `size` bytes takes (whole 64 KiB steps); `None`
/// where it is larger than [`MOST`] (the caller commits it).
fn piece_len(size: u64) -> Option<u64> {
    let len = size.max(1).next_multiple_of(STEP);
    (len <= MOST).then_some(len)
}
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// GPU memory for long-lived tiles of reserved buffers.
    CardTiles = 4,
    /// The card's memory, as [`Kind::Card`], for buffers that live a submission or two
    /// (ray tracing's scratch, decoded inputs and instances), in heaps of their own
    /// ([`brief_kind`], `LARP_CARD_SPLIT=1`): among the long-lived pieces they leave holes,
    /// and a heap made for a burst of them keeps the long-lived pieces placed in it meanwhile.
    CardBrief = 5,
    /// The card's memory: ray tracing's tiles, which stay where they are, in heaps of
    /// [`FIXED_TILE_HEAP`] (`LARP_RT_TILE_HEAP_SMALL=1`).
    CardTilesFixed = 6,
    /// Sparse chunks of streamed geometry in their own smaller heaps.
    CardGeometryTiles = 7,
}

/// The size of [`Kind::CardTilesFixed`]'s heaps.
const FIXED_TILE_HEAP: u64 = 4 << 20;
/// The size of a dedicated geometry heap, following Vodka 7132b81.
const GEOMETRY_TILE_HEAP: u64 = 16 << 20;

/// The number of [`Kind`]s.
const KINDS: usize = 8;
/// The kinds whose heaps lie in the card's memory.
const CARD_KINDS: [Kind; 5] = [Kind::Card, Kind::CardTiles, Kind::CardBrief, Kind::CardTilesFixed, Kind::CardGeometryTiles];

/// The kind short-lived card buffers are cut from under `LARP_CARD_SPLIT`'s value (larp-amd
/// 5414ec2's `Kind::Brief`, there on unless `0`; here only `1` asks it).
fn brief_kind_asked(value: Option<&str>) -> Kind {
    if value.is_some_and(|v| v.trim() == "1") { Kind::CardBrief } else { Kind::Card }
}

/// The kind of ray tracing's short-lived buffers.
pub(crate) fn brief_kind() -> Kind {
    static KIND: std::sync::OnceLock<Kind> = std::sync::OnceLock::new();
    *KIND.get_or_init(|| {
        let kind = brief_kind_asked(std::env::var("LARP_CARD_SPLIT").ok().as_deref());
        tracing::info!(separate = kind == Kind::CardBrief, "placed buffers: short-lived card buffers' heap layout (LARP_CARD_SPLIT)");
        kind
    })
}

impl Kind {
    /// Whether its heaps lie in the card's memory.
    fn in_card(self) -> bool {
        CARD_KINDS.contains(&self)
    }

    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self.in_card() { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }
}

/// `LARP_RESIDENCY_BUFFER_HEAPS`: the residency priority asked for the card's buffer heaps.
/// `high`: between `NORMAL` and `HIGH` ([`crate::residency::Priority::Elevated`]);
/// `critical`: D3D12's `HIGH`, as render targets. Anything else, or unset: none.
fn buffer_priority_asked(value: Option<&str>) -> Option<crate::residency::Priority> {
    let value = value?.trim();
    if value.eq_ignore_ascii_case("high") {
        Some(crate::residency::Priority::Elevated)
    } else if value.eq_ignore_ascii_case("critical") {
        Some(crate::residency::Priority::Critical)
    } else {
        None
    }
}

/// `crate::live`'s `bufprio` over the variable: 0 not said, 1 `off`, 2 `high`.
static LIVE_PRIORITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn chosen_priority(live: u8, variable: Option<crate::residency::Priority>) -> Option<crate::residency::Priority> {
    match live {
        1 => None,
        2 => Some(crate::residency::Priority::Elevated),
        _ => variable,
    }
}

fn buffer_heap_priority() -> Option<crate::residency::Priority> {
    chosen_priority(LIVE_PRIORITY.load(Ordering::Relaxed), variable_priority())
}

fn variable_priority() -> Option<crate::residency::Priority> {
    static ASKED: std::sync::OnceLock<Option<crate::residency::Priority>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let asked = buffer_priority_asked(std::env::var("LARP_RESIDENCY_BUFFER_HEAPS").ok().as_deref());
        if let Some(priority) = asked {
            tracing::info!(?priority, "placed buffers: the card's heaps get a residency priority (LARP_RESIDENCY_BUFFER_HEAPS)");
        }
        asked
    })
}

/// Room under the budget before the priority is set again, and the least time between two.
const REPROMOTE_HEADROOM: u64 = 128 << 20;
const REPROMOTE_APART_MS: u64 = 5_000;

/// When the card heaps' priority is set again: once the card's use, after having been past
/// the system's budget, is [`REPROMOTE_HEADROOM`] under it (xiaohu 320bd55).
#[derive(Default)]
struct Repromote {
    over: bool,
    last_ms: Option<u64>,
}

impl Repromote {
    fn step(&mut self, now: u64, budget: u64, used: u64) -> bool {
        if budget == 0 {
            return false;
        }
        if used > budget {
            self.over = true;
            return false;
        }
        let due = self.over
            && budget - used >= REPROMOTE_HEADROOM
            && self.last_ms.is_none_or(|at| now.saturating_sub(at) >= REPROMOTE_APART_MS);
        if due {
            self.over = false;
            self.last_ms = Some(now);
        }
        due
    }
}

/// From the host's sweep, once a second: with `LARP_RESIDENCY_BUFFER_HEAPS`, after an
/// over-budget episode the live card heaps are given their priority again, asking the
/// system to bring back what it moved out. Off, nothing is read.
pub(crate) fn repromote_after_over_budget() {
    let Some(priority) = buffer_heap_priority() else { return };
    let Some(figures) = crate::cardmem::figures() else { return };
    static STATE: Mutex<Repromote> = Mutex::new(Repromote { over: false, last_ms: None });
    let due = STATE.lock().unwrap_or_else(|e| e.into_inner()).step(crate::host::now_ms(), figures.system, figures.used);
    if !due {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let live = live_card_heaps();
    for heap in &live {
        crate::residency::set_heap(&host.device, heap, priority);
    }
    tracing::info!(heaps = live.len(), "placed buffers: residency priority set again after an over-budget episode");
}

/// The card heaps standing. Cloned under the lock, for driver calls made after it is let go.
fn live_card_heaps() -> Vec<ID3D12Heap> {
    let pools = pools();
    pools
        .iter()
        .enumerate()
        .filter(|&(kind, _)| CARD_KINDS.iter().any(|&k| k as usize == kind))
        .flat_map(|(_, p)| p.heaps.iter().flatten().map(|h| h.heap.clone()))
        .collect()
}

/// `crate::live`'s `bufprio` (`Some(true)`: `high`; `None`: as the variable says). Where the
/// priority asked changes, every card heap standing is given it, `NORMAL` for none; heaps
/// made from now on get it as they are made.
pub(crate) fn set_live_buffer_priority(high: Option<bool>) {
    let before = buffer_heap_priority();
    LIVE_PRIORITY.store(high.map_or(0, |high| 1 + u8::from(high)), Ordering::Relaxed);
    let after = buffer_heap_priority();
    if before == after {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let priority = after.unwrap_or(crate::residency::Priority::Normal);
    let live = live_card_heaps();
    for heap in &live {
        crate::residency::set_heap(&host.device, heap, priority);
    }
    tracing::info!(heaps = live.len(), ?priority, "placed buffers: residency priority changed (LARP_SWITCH_FILE)");
}

/// Reserved geometry and acceleration-structure tiles can otherwise pin
/// heaps after their short-lived scratch buffers are released.
pub(crate) fn tiles_kind() -> Kind {
    static KIND: std::sync::OnceLock<Kind> = std::sync::OnceLock::new();
    *KIND.get_or_init(|| {
        let separate = std::env::var("LARP_TILE_HEAPS").is_ok_and(|value| value.trim() == "1");
        tracing::info!(separate, "placed buffers: reserved tile heap layout");
        if separate { Kind::CardTiles } else { Kind::Card }
    })
}

/// The size of the heaps of `kind`.
fn size_of_kind(kind: Kind) -> u64 {
    match kind {
        Kind::CardTilesFixed => rt_tile_heap_size(),
        Kind::CardGeometryTiles => geometry_tile_heap_size(),
        _ => heap_size(),
    }
}

/// Assign dedicated tile heaps only when a whole chunk can fit.
fn fixed_tile_kind(kind: Kind, pool: crate::hostmem::Pool, len: u64, rt_size: u64, geometry_size: u64) -> Kind {
    if !kind.in_card() {
        return kind;
    }
    match pool {
        crate::hostmem::Pool::RayTracing if rt_size != 0 && len <= rt_size => Kind::CardTilesFixed,
        crate::hostmem::Pool::Geometry if geometry_size != 0 && len <= geometry_size => Kind::CardGeometryTiles,
        _ => kind,
    }
}

fn geometry_tile_heap_size() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        let asked = std::env::var("LARP_GEOMETRY_HEAP_MB").ok();
        let size = match asked.as_deref().map(str::trim) {
            Some("1") => 1 << 20,
            Some("2") => 2 << 20,
            Some("8") => 8 << 20,
            _ => GEOMETRY_TILE_HEAP,
        };
        if size != GEOMETRY_TILE_HEAP {
            tracing::info!(mib = size >> 20, "placed buffers: using smaller heaps for geometry tiles");
        }
        size
    })
}

fn small_geometry_heaps() -> u64 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if crate::perf_flags::env_bool_opt_in(&ON, "LARP_GEOMETRY_HEAP_SMALL", "geometry tiles in separate small heaps") {
        geometry_tile_heap_size()
    } else {
        0
    }
}

fn rt_tile_heap_size() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        if std::env::var_os("LARP_RT_TILE_HEAP_MB").is_some_and(|value| value == "2") {
            tracing::info!("placed buffers: using 2 MiB heaps for small ray tracing tiles");
            2 << 20
        } else {
            FIXED_TILE_HEAP
        }
    })
}

fn small_tile_heaps() -> u64 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if crate::perf_flags::env_bool_opt_in(&ON, "LARP_RT_TILE_HEAP_SMALL", "ray tracing tiles in separate small heaps") {
        rt_tile_heap_size()
    } else {
        0
    }
}

struct Heap {
    heap: ID3D12Heap,
    /// Its bytes ([`size_of_kind`]).
    size: u64,
    free: Free,
    /// When this heap was left with every piece free (ms, `host::now_ms`).
    /// `None` while a piece is in use.
    empty_since: Option<u64>,
    /// Made ahead (`crate::ahead`, `LARP_UPLOAD_AHEAD=1`) and no piece taken from it
    /// yet: counted in the reserve until one is or it goes.
    ahead: bool,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free.empty(self.size)
    }
}

/// A heap's free pieces, apart from the heap (no device needed to test them).
struct Free {
    /// Offset to length, none touching another.
    pieces: BTreeMap<u64, u64>,
    /// Their bytes.
    bytes: u64,
}

impl Free {
    /// A new heap of `size` bytes whose first piece, `len` bytes at 0, is taken.
    fn first_taken(size: u64, len: u64) -> Free {
        let mut pieces = BTreeMap::new();
        if size > len {
            pieces.insert(len, size - len);
        }
        Free {
            pieces,
            bytes: size - len,
        }
    }

    /// A new heap of `size` bytes with every piece free.
    fn whole(size: u64) -> Free {
        Free { pieces: BTreeMap::from([(0, size)]), bytes: size }
    }

    /// The first free piece at least `len` long: its offset and length.
    fn fit(&self, len: u64) -> Option<(u64, u64)> {
        self.pieces
            .iter()
            .find(|&(_, &n)| n >= len)
            .map(|(&at, &n)| (at, n))
    }

    /// Try the narrowest hole in the chosen heap so a larger one stays usable.
    fn tight_fit(&self, len: u64) -> Option<(u64, u64)> {
        self.pieces.iter()
            .map(|(&at, &size)| (at, size))
            .filter(|&(_, size)| size >= len)
            .min_by_key(|&(at, size)| (size, at))
    }

    /// `len` bytes taken from the front of the free piece of `n` at `at` ([`Free::fit`]'s).
    fn take(&mut self, at: u64, n: u64, len: u64) {
        self.pieces.remove(&at);
        if n > len {
            self.pieces.insert(at + len, n - len);
        }
        self.bytes -= len;
    }

    /// A piece free again: joined with the free pieces beside it.
    fn give_back(&mut self, mut at: u64, mut len: u64) {
        self.bytes += len;
        if let Some((&before, &n)) = self.pieces.range(..at).next_back()
            && before + n == at
        {
            self.pieces.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = self.pieces.get(&(at + len)) {
            self.pieces.remove(&(at + len));
            len += n;
        }
        self.pieces.insert(at, len);
    }

    /// Every piece of a heap of `size` bytes is free.
    fn empty(&self, size: u64) -> bool {
        self.bytes == size
    }
}

#[test]
fn tight_card_hole_keeps_a_large_span_free() {
    let mut free = Free { pieces: BTreeMap::from([(0, 14), (32, 7), (65, 12)]), bytes: 33 };
    assert_eq!(free.fit(7), Some((0, 14)));
    let (at, size) = free.tight_fit(7).unwrap();
    assert_eq!((at, size), (32, 7));
    free.take(at, size, 7);
    assert_eq!(free.bytes, 26);
    assert_eq!(free.tight_fit(12), Some((65, 12)));
    assert_eq!(free.tight_fit(15), None);
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Said once: no more heaps of this kind can be made.
    refused: bool,
    /// After a transient out-of-memory (larp #4620): no new heap before this moment, then one retry.
    retry_at: Option<std::time::Instant>,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

static POOLS: Mutex<[Pool; KINDS]> = Mutex::new([const { Pool { heaps: Vec::new(), refused: false, retry_at: None } }; KINDS]);

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; KINDS]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit within it; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Two takes short of room at once make a heap each; one
/// that empties goes by the rule for empty heaps, as any other.
///
/// With `LARP_UPLOAD_AHEAD=1`, upload memory's heaps ([`gated`]) are made by one
/// thread at a time, and ahead where the kind is past three quarters taken with
/// no spare (`crate::ahead`, [`upload_heap_ahead`]): a take short of room while
/// another thread makes one waits for it to be installed and looks again, and
/// makes one itself only if there is still no room (or the wait ran out). The
/// maker's ticket is let go once its heap is installed, or on any return without
/// one. Off, as above.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    size_heaps(device);
    let gated = gated(kind);
    static TIGHT_CARD_HOLES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let tight = kind == Kind::Card && crate::perf_flags::env_bool_opt_in(
        &TIGHT_CARD_HOLES,
        "LX_DXR_TIGHT_CARD_HOLES",
        "placed buffers: prefer the smallest fitting gap within the chosen card heap",
    );
    // This thread's turn to make one, once it has it (`crate::ahead`).
    let mut turn: Option<Option<crate::ahead::Ticket>> = None;
    loop {
        {
            let mut pools = pools();
            let pool = &mut pools[kind as usize];
            if let Some(piece) = cut(pool, len, tight) {
                let ahead = gated && wants_ahead(pool);
                drop(pools);
                if ahead {
                    crate::ahead::ask(upload_heap_ahead);
                }
                return Some(piece);
            }
            if pool.refused {
                return None;
            }
            if let Some(until) = pool.retry_at
                && std::time::Instant::now() < until
            {
                return None;
            }
            if !gated || turn.is_some() {
                break;
            }
        }
        match crate::ahead::turn(UPLOAD_GATE) {
            crate::ahead::Turn::Make(ticket) => turn = Some(ticket),
            crate::ahead::Turn::Again => {}
        }
    }
    let heap = make_heap(device, kind)?;
    if gated {
        crate::ahead::made(crate::ahead::What::Heap, false);
    }
    let made = Heap {
        heap: heap.clone(),
        size: size_of_kind(kind),
        free: Free::first_taken(size_of_kind(kind), len),
        empty_since: None,
        ahead: false,
    };
    let number = install(kind, made);
    drop(turn);
    Some((heap, number, 0))
}

/// The name of upload memory's heaps at `crate::ahead`'s gate.
const UPLOAD_GATE: &str = "heaps of upload memory";

/// Whether heaps of `kind` are made by one thread at a time and ahead
/// (`crate::ahead`, `LARP_UPLOAD_AHEAD`): upload memory's.
fn gated(kind: Kind) -> bool {
    kind == Kind::Upload && crate::ahead::on()
}

/// A piece of `len` bytes cut from the fullest heap of `pool` that has a free
/// piece that long, first fit within it; `None` where none has.
fn cut(pool: &mut Pool, len: u64, tight: bool) -> Option<(ID3D12Heap, usize, u64)> {
    let (_, i, at, n) = pool
        .heaps
        .iter()
        .enumerate()
        .filter_map(|(i, h)| {
            let h = h.as_ref()?;
            let (at, n) = h.free.fit(len)?;
            Some((h.free.bytes, i, at, n))
        })
        .min_by_key(|&(free, ..)| free)?;
    let h = pool.heaps[i].as_mut()?;
    let (at, n) = if tight { h.free.tight_fit(len).unwrap_or((at, n)) } else { (at, n) };
    h.free.take(at, n, len);
    h.empty_since = None;
    if std::mem::take(&mut h.ahead) {
        crate::ahead::spent(heap_size());
    }
    Some((h.heap.clone(), i, at))
}

/// When a heap made ahead went with no piece taken from it (ms of
/// `crate::host::now_ms`; 0: never): the low-RAM mode's sweep lets a quiet spare
/// go, and one made again at once would only go again.
static AHEAD_UNUSED_GONE: AtomicU64 = AtomicU64::new(0);
/// How long after that none is made ahead.
const AHEAD_REST_MS: u64 = 60_000;

/// Whether `pool` wants a heap made ahead (`crate::ahead`): past three quarters
/// of its heaps' bytes taken, none of them empty (the spare), the reserve's
/// bound and the PC's memory allow one, and none made ahead went unused within
/// [`AHEAD_REST_MS`].
fn wants_ahead(pool: &Pool) -> bool {
    let gone = AHEAD_UNUSED_GONE.load(Ordering::Relaxed);
    if gone != 0 && crate::host::now_ms() < gone + AHEAD_REST_MS {
        return false;
    }
    let (all, free, spare) = pool
        .heaps
        .iter()
        .flatten()
        .fold((0, 0, false), |(all, free, spare), h| (all + heap_size(), free + h.free.bytes, spare || h.empty()));
    crate::ahead::may_make(crate::ahead::past(all - free, all), spare, heap_size())
}

/// A heap of `kind` made on the host, with no lock held: counted, named. `None`
/// where the host made none (said, and the kind's creation paused or stopped).
#[track_caller]
fn make_heap(device: &ID3D12Device, kind: Kind) -> Option<ID3D12Heap> {
    size_heaps(device);
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size_of_kind(kind),
        Properties: match kind {
            Kind::Card | Kind::CardTiles | Kind::CardBrief | Kind::CardTilesFixed | Kind::CardGeometryTiles => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = crate::oomretry::once_more("a heap of placed buffers", heap_size(), || unsafe { device.CreateHeap(&desc, &mut heap) });
    let failure = made.as_ref().err().map(|e| e.code());
    let Some(heap) = made.ok().and(heap) else {
        let mut pools = pools();
        let pool = &mut pools[kind as usize];
        if failure == Some(HRESULT(crate::object::E_OUTOFMEMORY)) {
            // Memory pressure often eases: the next heap is tried again after a second (larp #4620).
            if pool.retry_at.is_none() {
                tracing::warn!(kind = kind as usize, "no heap for placed buffers now (out of memory): trying again in a second");
            }
            pool.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        } else if !pool.refused {
            pool.refused = true;
            tracing::warn!(kind = kind as usize, "no heap for placed buffers: buffers of this kind are committed from now on");
        }
        return None;
    };
    if kind.in_card()
        && let Some(priority) = buffer_heap_priority()
    {
        // No-op under `LARP_RESIDENCY_PRIORITY=0`; its errors are ignored there.
        crate::residency::set_heap(device, &heap, priority);
    }
    crate::made::at("heap of placed buffers", size_of_kind(kind));
    crate::hostmem::heap_of_pieces(kind.place(), size_of_kind(kind));
    crate::host::name(&heap, || "a heap of placed buffers".into());
    Some(heap)
}

/// Installs `made`, a heap of `kind`, in its pool under the lock, in the first
/// free number: the number.
fn install(kind: Kind, made: Heap) -> usize {
    let mut pools = pools();
    let pool = &mut pools[kind as usize];
    pool.retry_at = None;
    match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    }
}

/// The job of `crate::ahead`'s thread for upload memory's heaps: where the kind
/// still wants one ([`wants_ahead`]) and no other thread makes one, a heap made
/// and installed empty, the kind's spare. The takes short of room meanwhile wait
/// for it ([`take`]); the first piece cut from it takes it out of the reserve
/// ([`cut`]).
fn upload_heap_ahead() {
    let Some(host) = crate::host::host() else { return };
    let Some(ticket) = crate::ahead::try_ticket(UPLOAD_GATE) else { return };
    {
        let mut pools = pools();
        let pool = &mut pools[Kind::Upload as usize];
        if pool.refused || !wants_ahead(pool) {
            return;
        }
        if let Some(until) = pool.retry_at
            && std::time::Instant::now() < until
        {
            return;
        }
    }
    let Some(heap) = make_heap(&host.device, Kind::Upload) else { return };
    let size = heap_size();
    crate::ahead::held(size);
    crate::ahead::made(crate::ahead::What::Heap, true);
    let made = Heap { heap, size, free: Free::whole(size), empty_since: Some(crate::host::now_ms()), ahead: true };
    install(Kind::Upload, made);
    drop(ticket);
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back").
fn put_back(kind: usize, heap: usize, at: u64, len: u64) {
    let released = {
        let mut pools = pools();
        let pool = &mut pools[kind];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.free.give_back(at, len);
        if h.empty() {
            h.empty_since = Some(crate::host::now_ms());
        }
        let other_empty = || pool.heaps.iter().enumerate().any(|(i, h)| i != heap && h.as_ref().is_some_and(Heap::empty));
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) && other_empty() {
            pool.heaps[heap].take()
        } else {
            None
        }
    };
    if let Some(heap) = released {
        release_later(kind, heap);
    }
}

/// A heap on its way to the release thread.
struct Retired(usize, Heap);
// SAFETY: D3D12 heaps are free-threaded, and nothing else holds this one.
unsafe impl Send for Retired {}

/// Releasing a heap may block in the driver for tens of milliseconds, and
/// [`put_back`] runs on whatever thread let its buffer go: the release goes
/// to a thread below normal priority, one heap waiting at most. At or past
/// the card memory target, and with no thread or no place, it is made here.
fn release_later(kind: usize, heap: Heap) {
    if crate::cardmem::figures().is_some_and(|f| f.budget != 0 && f.used >= f.target()) {
        release(kind, Some(heap));
        return;
    }
    queue_heap_release(kind, heap);
}

enum ReleaseWork {
    Heap(Retired),
    Sweep,
}

fn release_worker() -> Option<&'static std::sync::mpsc::SyncSender<ReleaseWork>> {
    use std::sync::{OnceLock, mpsc};
    static RELEASER: OnceLock<Option<mpsc::SyncSender<ReleaseWork>>> = OnceLock::new();
    RELEASER.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<ReleaseWork>(1);
        let work = move || {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            // SAFETY: lowers this thread's own priority.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            for work in receive {
                match work {
                    ReleaseWork::Heap(Retired(kind, heap)) => release(kind, Some(heap)),
                    // Read the last budget sample without querying the driver
                    // or contending with the renderer for a fresh sample.
                    ReleaseWork::Sweep => sweep_idle_spares(crate::cardmem::last_figures()),
                }
            }
        };
        std::thread::Builder::new().name("larp-heap-release".into()).spawn(work).ok().map(|_| send)
    }).as_ref()
}

/// A heap that is already detached must still be destroyed if enqueuing it fails.
fn queue_heap_release(kind: usize, heap: Heap) {
    use std::sync::mpsc::TrySendError;
    let job = ReleaseWork::Heap(Retired(kind, heap));
    let refused = match release_worker() {
        Some(send) => send.try_send(job).err().map(|e| match e {
            TrySendError::Full(work) | TrySendError::Disconnected(work) => work,
        }),
        None => Some(job),
    };
    if let Some(ReleaseWork::Heap(Retired(kind, heap))) = refused {
        release(kind, Some(heap));
    }
}

/// Lets go at once of every heap with nothing placed in it (`crate::oomretry`), if the pools'
/// lock is free: none otherwise, so a creation made under the lock does not wait on itself.
pub(crate) fn let_go_empty_now() -> usize {
    let taken: Vec<(usize, Heap)> = {
        let mut pools = match POOLS.try_lock() {
            Ok(pools) => pools,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return 0,
        };
        pools
            .iter_mut()
            .enumerate()
            .flat_map(|(kind, pool)| {
                pool.heaps
                    .iter_mut()
                    .filter(|h| h.as_ref().is_some_and(Heap::empty))
                    .filter_map(Option::take)
                    .map(move |h| (kind, h))
            })
            .collect()
    };
    let gone = taken.len();
    for (kind, h) in taken {
        release(kind, Some(h));
    }
    gone
}

/// A heap taken off its pool, released (outside the pools' lock): counted,
/// and its memory the host's again.
fn release(kind: usize, released: Option<Heap>) {
    if let Some(h) = released {
        let place = if CARD_KINDS.iter().any(|&k| k as usize == kind) {
            crate::hostmem::Place::Card
        } else {
            crate::hostmem::Place::Pc
        };
        crate::hostmem::heap_of_pieces_gone(place, h.size);
        if h.ahead {
            crate::ahead::spent(heap_size());
            AHEAD_UNUSED_GONE.store(crate::host::now_ms().max(1), Ordering::Relaxed);
        }
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        let size = h.size;
        let started = std::time::Instant::now();
        drop(h);
        let elapsed = started.elapsed();
        if elapsed.as_millis() >= 50 {
            tracing::info!(kind, mib = size >> 20, elapsed_ms = elapsed.as_millis(), "placed buffers: slow driver heap destruction");
        }
    }
}

/// How long a card heap's spare stays empty before [`trim_idle_card_spares`]
/// may release it: buffers made and let go every frame keep reusing it.
const SPARE_IDLE_MS: u64 = 5_000;
const OVER_BUDGET_SPARE_IDLE_MS: u64 = 1_000;

fn card_spare_idle_ms(system_budget: u64, used: u64) -> u64 {
    if system_budget != 0 && used.saturating_sub(system_budget) >= HEAP {
        OVER_BUDGET_SPARE_IDLE_MS
    } else {
        SPARE_IDLE_MS
    }
}

fn spare_idle(empty_since: Option<u64>, now: u64, idle_ms: u64) -> bool {
    empty_since.is_some_and(|since| now.saturating_sub(since) >= idle_ms)
}

impl Pool {
    /// Detach a spare under the pools' lock for release outside it.
    fn take_idle_spare(&mut self, now: u64, idle_ms: u64) -> Option<Heap> {
        self.heaps
            .iter_mut()
            .find(|h| h.as_ref().is_some_and(|h| h.empty() && spare_idle(h.empty_since, now, idle_ms)))
            .and_then(Option::take)
    }
}

/// LARP_SPARE_TRIM=0 keeps the spares on the card and on the host.
fn spare_trim_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_SPARE_TRIM").is_ok_and(|v| v.trim() == "0"))
}

/// While the card's memory in use is at the layer's target or past it, the
/// spare card heap of each card kind (kept empty for the next buffers, see
/// "Heaps go back") is released once it has been idle. An actual DXGI
/// overage of at least one heap shortens the idle window. Under the pools'
/// lock, so an allocation racing it either takes the
/// heap (and clears its age) or makes another. From the host's sweep, once
/// a second.
fn trim_idle_card_spares(figures: Option<crate::cardmem::Figures>) {
    if !spare_trim_on() {
        return;
    }
    // Under pressure and after a shop, a spare goes below the target too.
    let releasing = crate::relief::releasing();
    let Some(figures) = figures.filter(|f| releasing || f.used >= f.target()) else {
        return;
    };
    let now = crate::host::now_ms();
    let idle_ms = if releasing { OVER_BUDGET_SPARE_IDLE_MS } else { card_spare_idle_ms(figures.system, figures.used) };
    for kind in CARD_KINDS.map(|k| k as usize) {
        let released = {
            let mut pools = pools();
            pools[kind].take_idle_spare(now, idle_ms)
        };
        let Some(heap) = released else { continue };
        let n = SPARES_TRIMMED.fetch_add(1, Ordering::Relaxed) + 1;
        if idle_ms == OVER_BUDGET_SPARE_IDLE_MS {
            tracing::info!(kind, used_mib = figures.used >> 20, budget_mib = figures.system >> 20,
                "placed buffers: detached an empty heap under VRAM pressure");
        } else {
            tracing::debug!(kind, trimmed = n, "placed buffers: detached an idle spare card heap (LARP_SPARE_TRIM)");
        }
        release(kind, Some(heap));
    }
}

fn sweep_idle_spares(figures: Option<crate::cardmem::Figures>) {
    trim_idle_card_spares(figures);
    crate::texheap::release_empty_under_pressure(figures);
}

/// Request periodic cleanup before detaching anything. A busy worker can
/// leave the spares for the next sweep without blocking submission.
pub(crate) fn schedule_idle_spare_sweep() {
    use std::sync::mpsc::TrySendError;
    static BACKGROUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let background = crate::perf_flags::env_bool_opt_in(
        &BACKGROUND,
        "LX_DXR_BACKGROUND_SPARE_TRIM",
        "the whole periodic empty-heap sweep runs on the release worker",
    );
    if background
        && let Some(sender) = release_worker()
        && matches!(sender.try_send(ReleaseWork::Sweep), Ok(()) | Err(TrySendError::Full(_)))
    {
        return;
    }
    sweep_idle_spares(crate::cardmem::figures());
}

/// Spare card heaps [`trim_idle_card_spares`] released.
static SPARES_TRIMMED: AtomicU64 = AtomicU64::new(0);

const LOW_COMMIT: u64 = 2 << 30;

fn low_host_commit(available_commit: u64, on_wine: bool) -> bool {
    !on_wine && available_commit < LOW_COMMIT
}

/// From the existing memory sweep, with the native Windows commit sample.
/// Each host kind retains at most one empty heap. Age it as on the card
/// so short idle gaps in uploads and readbacks keep reusing their heaps.
pub(crate) fn reclaim_idle_host_spares(available_commit: u64) {
    let low = low_host_commit(available_commit, crate::host::on_wine());
    // With the low-RAM mode on (`crate::lowram`) an idle spare goes whatever the commit.
    if !low && !crate::lowram::on() {
        return;
    }
    static WARNED: std::sync::Once = std::sync::Once::new();
    if low {
        WARNED.call_once(|| {
            tracing::warn!(available_commit_mib = available_commit >> 20, "Windows commit headroom is low");
        });
    }
    if !spare_trim_on() {
        return;
    }
    let now = crate::host::now_ms();
    let kinds = [Kind::Upload, Kind::ReadBack, Kind::Shared];
    let retired = {
        let Ok(mut pools) = POOLS.try_lock() else { return };
        kinds.map(|kind| pools[kind as usize].take_idle_spare(now, SPARE_IDLE_MS))
    };
    let heaps = retired.iter().flatten().count();
    for (kind, heap) in kinds.into_iter().zip(retired) {
        release(kind as usize, heap);
    }
    if heaps != 0 {
        tracing::info!(
            heaps,
            heap_mib = (heaps as u64 * heap_size()) >> 20,
            available_commit_mib = available_commit >> 20,
            "released idle host buffer heaps"
        );
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            crate::vramtrace::piece_given(piece.kind as usize, piece.heap, piece.pool, piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = piece_len(size)?;
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    crate::vramtrace::piece_taken(kind as usize, number, pool, len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        crate::vramtrace::piece_given(self.kind as usize, self.number, self.pool, self.len);
        put_back(self.kind as usize, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let kind = fixed_tile_kind(kind, pool, len, small_tile_heaps(), small_geometry_heaps());
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    crate::vramtrace::piece_taken(kind as usize, number, pool, len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// The heaps' size, and every heap held: its kind's number, its own and its free bytes
/// (`crate::vramtrace`).
pub(crate) fn occupancy() -> (u64, Vec<(usize, usize, u64, u64)>) {
    let pools = pools();
    let heaps = pools
        .iter()
        .enumerate()
        .flat_map(|(kind, p)| p.heaps.iter().enumerate().filter_map(move |(i, h)| h.as_ref().map(|h| (kind, i, h.free.bytes, h.size))))
        .collect();
    (heap_size(), heaps)
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod split_tests {
    use super::{CARD_KINDS, KINDS, Kind, brief_kind_asked};

    #[test]
    fn short_lived_buffers_share_the_card_heaps_unless_asked_apart() {
        for off in [None, Some(""), Some("0"), Some("on")] {
            assert!(brief_kind_asked(off) == Kind::Card, "{off:?}");
        }
        assert!(brief_kind_asked(Some(" 1 ")) == Kind::CardBrief);
    }

    #[test]
    fn their_heaps_are_the_cards() {
        assert!(Kind::CardBrief.in_card() && !Kind::Upload.in_card());
        assert!(CARD_KINDS.iter().all(|&k| (k as usize) < KINDS));
        assert_eq!(Kind::CardGeometryTiles as usize, KINDS - 1);
    }
}

#[cfg(test)]
mod fixed_tile_tests {
    use super::{FIXED_TILE_HEAP, GEOMETRY_TILE_HEAP, Kind, fixed_tile_kind};
    use crate::hostmem::Pool;

    #[test]
    fn dedicated_tile_heaps_keep_ray_tracing_and_geometry_separate() {
        assert!(fixed_tile_kind(Kind::Card, Pool::RayTracing, 1 << 16, 0, GEOMETRY_TILE_HEAP) == Kind::Card);
        assert!(fixed_tile_kind(Kind::CardTiles, Pool::RayTracing, FIXED_TILE_HEAP, FIXED_TILE_HEAP, GEOMETRY_TILE_HEAP) == Kind::CardTilesFixed);
        assert!(fixed_tile_kind(Kind::CardTiles, Pool::RayTracing, 2 << 20, 2 << 20, GEOMETRY_TILE_HEAP) == Kind::CardTilesFixed);
        assert!(fixed_tile_kind(Kind::Card, Pool::RayTracing, FIXED_TILE_HEAP, 2 << 20, GEOMETRY_TILE_HEAP) == Kind::Card);
        assert!(fixed_tile_kind(Kind::CardTiles, Pool::Geometry, 4 << 20, FIXED_TILE_HEAP, 0) == Kind::CardTiles);
        assert!(fixed_tile_kind(Kind::CardTiles, Pool::Geometry, 8 << 20, FIXED_TILE_HEAP, 8 << 20) == Kind::CardGeometryTiles);
        assert!(fixed_tile_kind(Kind::CardTiles, Pool::Geometry, GEOMETRY_TILE_HEAP, FIXED_TILE_HEAP, GEOMETRY_TILE_HEAP) == Kind::CardGeometryTiles);
        assert!(fixed_tile_kind(Kind::CardTiles, Pool::Geometry, GEOMETRY_TILE_HEAP, FIXED_TILE_HEAP, 8 << 20) == Kind::CardTiles);
        assert!(fixed_tile_kind(Kind::Upload, Pool::Geometry, 4 << 20, FIXED_TILE_HEAP, GEOMETRY_TILE_HEAP) == Kind::Upload);
    }
}

#[cfg(test)]
mod priority_tests {
    use super::{REPROMOTE_APART_MS, REPROMOTE_HEADROOM, Repromote, buffer_priority_asked};
    use crate::residency::Priority;

    #[test]
    fn buffer_heaps_get_no_priority_unless_asked() {
        for none in [None, Some(""), Some("0"), Some("1"), Some("low"), Some("off")] {
            assert_eq!(buffer_priority_asked(none), None, "{none:?}");
        }
        assert_eq!(buffer_priority_asked(Some(" HIGH ")), Some(Priority::Elevated));
        assert_eq!(buffer_priority_asked(Some("critical")), Some(Priority::Critical));
    }

    #[test]
    fn a_live_switch_rules_over_the_variable() {
        use super::chosen_priority;
        assert_eq!(chosen_priority(0, None), None);
        assert_eq!(chosen_priority(0, Some(Priority::Critical)), Some(Priority::Critical));
        assert_eq!(chosen_priority(1, Some(Priority::Critical)), None);
        assert_eq!(chosen_priority(2, None), Some(Priority::Elevated));
    }

    #[test]
    fn the_priority_is_set_again_once_after_the_card_is_well_under_budget() {
        let budget = 8 << 30;
        let under = budget - REPROMOTE_HEADROOM;
        let mut r = Repromote::default();
        assert!(!r.step(0, budget, under), "never over");
        assert!(!r.step(1_000, budget, budget + 1));
        assert!(!r.step(2_000, budget, budget - 1), "not enough room");
        assert!(r.step(3_000, budget, under));
        assert!(!r.step(4_000, budget, under), "once an episode");
        assert!(!r.step(5_000, budget, budget + 1));
        assert!(!r.step(6_000, budget, under), "too soon");
        assert!(r.step(3_000 + REPROMOTE_APART_MS, budget, under));
        assert!(!r.step(20_000, 0, 0), "no budget known");
    }
}

#[cfg(test)]
mod size_tests {
    use super::{HEAP_DEFAULT, SMALL_CARD_HEAP, heap_size_for};

    #[test]
    fn small_cards_get_smaller_buffer_heaps_that_still_hold_the_largest_buffer() {
        assert_eq!(heap_size_for(6 << 30, Some("auto")), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(8 << 30, Some("auto")), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(8 << 30, None), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(8 << 30, Some("33")), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(16 << 30, None), HEAP_DEFAULT);
        assert_eq!(heap_size_for(16 << 30, Some("auto")), HEAP_DEFAULT);
        assert_eq!(heap_size_for(0, None), HEAP_DEFAULT);
        assert_eq!(heap_size_for(8 << 30, Some("256")), 256 << 20);
        assert_eq!(heap_size_for(16 << 30, Some("64")), 64 << 20);
        assert_eq!(heap_size_for(16 << 30, Some("33")), HEAP_DEFAULT);
    }
}

#[cfg(test)]
mod spare_tests {
    use super::{
        HEAP, LOW_COMMIT, OVER_BUDGET_SPARE_IDLE_MS, SPARE_IDLE_MS, card_spare_idle_ms,
        low_host_commit, spare_idle,
    };

    #[test]
    fn only_a_measured_budget_overage_shortens_card_spare_reuse() {
        let budget = 6 << 30;
        assert_eq!(card_spare_idle_ms(0, budget), SPARE_IDLE_MS);
        assert_eq!(card_spare_idle_ms(budget, budget - HEAP), SPARE_IDLE_MS);
        assert_eq!(card_spare_idle_ms(budget, budget + HEAP - 1), SPARE_IDLE_MS);
        let idle_ms = card_spare_idle_ms(budget, budget + HEAP);
        assert_eq!(idle_ms, OVER_BUDGET_SPARE_IDLE_MS);
        assert!(!spare_idle(None, 9_000, idle_ms));
        assert!(!spare_idle(Some(3_000), 3_999, idle_ms));
        assert!(spare_idle(Some(3_000), 4_000, idle_ms));
    }

    #[test]
    fn host_spares_use_measured_native_commit_pressure() {
        assert!(low_host_commit(LOW_COMMIT - 1, false));
        assert!(low_host_commit(0, false));
        assert!(!low_host_commit(LOW_COMMIT, false));
        assert!(!low_host_commit(LOW_COMMIT + 1, false));
        assert!(!low_host_commit(0, true));
    }

    #[test]
    fn a_spare_is_trimmed_only_after_staying_empty() {
        assert!(!spare_idle(None, 20_000, SPARE_IDLE_MS));
        assert!(!spare_idle(Some(1_000), 999, SPARE_IDLE_MS));
        assert!(!spare_idle(Some(1_000), 1_000 + SPARE_IDLE_MS - 1, SPARE_IDLE_MS));
        assert!(spare_idle(Some(1_000), 1_000 + SPARE_IDLE_MS, SPARE_IDLE_MS));
    }

    #[test]
    #[ignore = "requires the system D3D12 WARP adapter"]
    fn warp_host_spare_waits_for_last_resource_and_idle_age() {
        use super::*;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

        // SAFETY: plain DXGI queries followed by device creation on WARP.
        let device: ID3D12Device = unsafe {
            let factory = CreateDXGIFactory1::<IDXGIFactory4>().expect("DXGI factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("WARP adapter");
            let mut device = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("WARP device");
            device.expect("device")
        };
        let make = || buffer(
            &device,
            Kind::ReadBack,
            crate::hostmem::Pool::ReadBack,
            STEP,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_FLAG_NONE,
        ).expect("placed readback");
        let first = make();
        let held = make();
        drop(first);

        let trim = |now| pools()[Kind::ReadBack as usize].take_idle_spare(now, SPARE_IDLE_MS);
        assert!(trim(u64::MAX).is_none(), "a live resource still holds a piece");
        drop(held);
        let returned = pools()[Kind::ReadBack as usize].heaps.iter().flatten()
            .find_map(|heap| heap.empty_since)
            .expect("last resource returned its piece");
        assert!(trim(returned + SPARE_IDLE_MS - 1).is_none(), "the spare is still warm");
        let heap = trim(returned + SPARE_IDLE_MS).expect("the idle spare can be detached");
        release(Kind::ReadBack as usize, Some(heap));
        assert!(trim(u64::MAX).is_none(), "the spare was removed from its pool");

        let next = make();
        assert!(trim(u64::MAX).is_none(), "a required allocation recreated the heap");
        drop(next);
        release(Kind::ReadBack as usize, trim(u64::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_whole_steps_up_to_the_largest() {
        assert_eq!(piece_len(0), Some(STEP));
        assert_eq!(piece_len(STEP + 1), Some(2 * STEP));
        assert_eq!(piece_len(MOST - 1), Some(MOST));
        assert_eq!(piece_len(MOST), Some(MOST));
        // Larger buffers are committed, not placed.
        assert_eq!(piece_len(MOST + 1), None);
    }

    /// A heap as large as its largest piece: that piece fills it and
    /// leaves no free piece behind.
    #[test]
    fn a_heap_filled_by_one_piece_is_empty_once_it_is_back() {
        let mut free = Free::first_taken(MOST, MOST);
        assert!(free.pieces.is_empty());
        assert!(!free.empty(MOST));
        assert_eq!(free.fit(STEP), None);
        free.give_back(0, MOST);
        assert!(free.empty(MOST));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &MOST)]);
    }

    #[test]
    fn a_heap_is_empty_only_after_its_last_piece_is_back() {
        let mut free = Free::first_taken(HEAP, STEP);
        let mut taken = vec![(0, STEP)];
        for len in [3 * STEP, 8 * STEP, 100 * STEP] {
            let (at, n) = free.fit(len).expect("room");
            free.take(at, n, len);
            taken.push((at, len));
        }
        // The rest of the heap, so that no byte is free.
        let (at, n) = free.fit(STEP).expect("room");
        free.take(at, n, n);
        taken.push((at, n));
        assert_eq!(free.bytes, 0);
        // Back out of order, the last one between two free pieces.
        for &i in &[0, 2, 4, 1] {
            let (at, len) = taken[i];
            free.give_back(at, len);
            assert!(!free.empty(HEAP));
        }
        let (at, len) = taken[3];
        free.give_back(at, len);
        assert!(free.empty(HEAP));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &HEAP)]);
    }
}
