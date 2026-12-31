//! The title's three start heaps on demand (`dev.gpu.start_heaps_on_demand`).
//!
//! It asks for them once as it starts (`0x141e1cf60`): 1,172, 563 and 596 MiB on Series X. Backed
//! whole, all of that is driver memory from the first second, and up to 815 MiB of it is never
//! written. Here a heap starts as plain committed memory, which takes RAM only where it is touched
//! and which the card is not shown. A 2 MiB piece gets the driver's memory right before the first
//! block on it is handed out, and keeps it.
//!
//! Until then only the heap's allocator (`sysMemSimpleAllocator`) writes there: the 16-byte header
//! in front of every block, under the lock it keeps at `+0x1260`. The same lock is held here while
//! a piece changes hands, and what lies around the new block is carried over. A thread whose own
//! block starts on such a piece reads its header under that lock too.

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use pengvin_gpu::mapping_record as record;

pengvin_core::switch!(ON_DEMAND = "dev.gpu.start_heaps_on_demand", Nvk, Launch,
    "The title's three start heaps take RAM only where something is placed, not all they reserve.");

pub fn on_demand() -> bool {
    ON_DEMAND.on()
}

const PIECE: usize = 2 << 20;
const SMALL: usize = 4096;
/// Of a block's header, right in front of the block: its size is at `+4`, with a flag in bit 0.
const HEADER: usize = 0x10;
const LOCK: usize = 0x1260;

/// The title's own functions.
#[derive(Debug, Clone, Copy)]
pub struct Title {
    /// What every allocation of a `sysMemSimpleAllocator` goes through, past the check for size 0.
    pub allocate: usize,
    pub lock: usize,
    pub unlock: usize,
}

static TITLE: OnceLock<Title> = OnceLock::new();

pub fn set_title(title: Title) {
    let _ = TITLE.set(title);
}

struct Heap {
    at: usize,
    bytes: usize,
    /// The pieces that stay as they are: in the driver's memory, or plain for good where it had none,
    /// since their blocks have owners by then, who write to them at any time.
    settled: Box<[AtomicBool]>,
    backed_bytes: AtomicUsize,
}

/// The title makes them once and never frees them.
static HEAPS: [OnceLock<Heap>; 3] = [const { OnceLock::new() }; 3];

/// Whether the heap at `at` gets its memory piece by piece from here on; if not, the caller backs it whole.
pub(crate) fn takes(at: usize, bytes: usize) -> bool {
    if TITLE.get().is_none() || !ON_DEMAND.on() || !at.is_multiple_of(PIECE) {
        return false;
    }
    let mut heap = Some(Heap {
        at,
        bytes,
        settled: (0..bytes.div_ceil(PIECE)).map(|_| AtomicBool::new(false)).collect(),
        backed_bytes: AtomicUsize::new(0),
    });
    for slot in &HEAPS {
        slot.get_or_init(|| heap.take().expect("taken by one slot"));
        if heap.is_none() {
            tracing::info!(at = format_args!("{at:#x}"), mb = bytes >> 20, "a start heap takes memory where something is placed");
            return true;
        }
    }
    false
}

/// In place of the entry every allocation of these heaps goes through (`0x144db8170`).
pub extern "win64" fn allocate(allocator: usize, size: u64, align: u64) -> usize {
    if size == 0 {
        return 0;
    }
    let title = TITLE.get().expect("set before the entry is replaced");
    // SAFETY: the title's function of this signature, by `set_title`.
    let allocate = unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, u64, u64) -> usize>(title.allocate) };
    let at = allocate(allocator, size, align);
    if at != 0 && let Some(heap) = HEAPS.iter().map_while(OnceLock::get).find(|heap| at.wrapping_sub(heap.at) < heap.bytes) {
        heap.back(title, allocator, at);
    }
    at
}

impl Heap {
    /// Has the pieces under the block just handed out at `at` in the driver's memory before its owner sees it.
    fn back(&self, title: &Title, allocator: usize, at: usize) {
        let waits = |piece: usize| !self.settled[piece].load(Ordering::Acquire);
        // SAFETY: called where the piece with the header can't change hands: it is settled, or the lock is held.
        let block = || at - HEADER..at + (unsafe { ((at - HEADER + 4) as *const u32).read() } & !1) as usize;
        let under = |block: &Range<usize>| (block.start - self.at) / PIECE..(block.end - self.at).div_ceil(PIECE).min(self.settled.len());
        if !waits((at - HEADER - self.at) / PIECE) && !under(&block()).any(waits) {
            return;
        }
        // SAFETY: the title's functions, by `set_title`, on its own allocator's lock; a thread may take it again.
        let call = |f: usize| unsafe { std::mem::transmute::<usize, extern "win64" fn(usize)>(f) }(allocator + LOCK);
        call(title.lock);
        let block = block();
        let pieces = under(&block);
        let mut next = pieces.start;
        while next < pieces.end {
            if !waits(next) {
                next += 1;
                continue;
            }
            let first = next;
            while next < pieces.end && waits(next) {
                next += 1;
            }
            let run = self.at + first * PIECE..self.at + (next * PIECE).min(self.bytes);
            if show(&run, &block) {
                self.backed_bytes.fetch_add(run.len(), Ordering::Relaxed);
            }
            for piece in first..next {
                self.settled[piece].store(true, Ordering::Release);
            }
        }
        call(title.unlock);
    }
}

/// Puts the driver's memory at `run`, with the headers around `block` as they were. `block` starts with its own header.
/// False where it stays plain memory.
fn show(run: &Range<usize>, block: &Range<usize>) -> bool {
    let around = [run.start..run.end.min(block.start + HEADER), run.start.max(block.end)..run.end];
    let mut kept: Vec<(usize, Box<[u8]>)> = Vec::new();
    for part in around {
        let mut from = part.start;
        while from < part.end {
            let to = ((from / SMALL + 1) * SMALL).min(part.end);
            // SAFETY: committed memory of the heap, which only the allocator writes, under the lock held here.
            let bytes = unsafe { std::slice::from_raw_parts(from as *const u8, to - from) };
            if bytes.iter().any(|&byte| byte != 0) {
                kept.push((from, bytes.into()));
            }
            from = to;
        }
    }
    let Some((id, _)) = pengvin_gpu::um::pool_in_ram(run.len() as u64, pengvin_gpu::um::Origin::TitleCommitted) else {
        refused(run);
        return false;
    };
    record::asked(
        record::Kind::Committed,
        [record::Range { to: run.start as u64, len: run.len() as u64, source: record::Source::Pool(id) }],
    );
    if !pengvin_gpu::um::defer_in_order(|| pengvin_gpu::um::show_pages(id, 0, run.len(), run.start)) {
        pengvin_gpu::um::pool_gone(id);
        refused(run);
        return false;
    }
    for (at, bytes) in kept {
        // SAFETY: the driver's memory just shown there, still under the lock.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
    }
    true
}

fn refused(run: &Range<usize>) {
    tracing::warn!(at = format_args!("{:#x}", run.start), kb = run.len() >> 10, "a start heap's piece stays plain memory: the driver has none for it");
    pengvin_gpu::um::refuse();
}

/// What the heaps reserve and what they took so far, when that changed.
pub(crate) fn tell(when: &str) {
    static TOLD: AtomicUsize = AtomicUsize::new(0);
    let heaps = || HEAPS.iter().map_while(OnceLock::get);
    let backed: usize = heaps().map(|heap| heap.backed_bytes.load(Ordering::Relaxed)).sum();
    if TOLD.swap(backed, Ordering::Relaxed) == backed {
        return;
    }
    tracing::info!(
        when,
        reserved_mb = heaps().map(|heap| heap.bytes).sum::<usize>() >> 20,
        backed_mb = backed >> 20,
        "the start heaps' memory"
    );
}
