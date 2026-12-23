//! Diagnostics: how long the card itself works on our submissions, by its own
//! timestamps (`VICTORY_CARD_SPANS=1`). The clock of the frame line
//! (`card_clock_line`) counts from the call that sends a submission to the
//! moment a thread of ours wakes behind its last signal: the time the system
//! takes to hand a submission to the card and to report it done is in it, 40
//! times a frame. Here two lists made once stand around each submission.
//! The upload and compare lists mark their own duration in the same slot.

use std::collections::VecDeque;
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::{Host, HostList};

/// Bounded pool. A busy pool drops a measurement instead of blocking the
/// queue or reserving more command lists.
const SPANS: usize = 64;
const PRELUDE_PAIRS: usize = 8;
const PRELUDE_BASE: usize = 6;
const STAMPS: usize = PRELUDE_BASE + 2 * PRELUDE_PAIRS;
const PAIR_BYTES: u64 = 16;

#[derive(Clone, Copy)]
pub(super) enum Auxiliary {
    Upload,
    Compare,
    Prelude(usize),
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Pass {
    Compute = 1,
    Mesh = 2,
    Raster = 4,
}

struct Pending {
    slot: usize,
    fence: u64,
    passes: Option<u8>,
}

/// Timestamps reserved for one submission. The host signals the slot only
/// after the direct queue has run all its lists.
pub(super) struct Sample {
    slot: usize,
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    pub(super) outer: [ID3D12CommandList; 2],
    preludes: bool,
}

impl Sample {
    fn query(&self, kind: Auxiliary) -> Option<u32> {
        let index = match kind {
            Auxiliary::Upload => 2,
            Auxiliary::Compare => 4,
            Auxiliary::Prelude(i) if self.preludes && i < PRELUDE_PAIRS => PRELUDE_BASE + 2 * i,
            Auxiliary::Prelude(_) => return None,
        };
        Some((self.slot * STAMPS + index) as u32)
    }

    /// The direct queue has been signalled behind the lists referring to this slot.
    pub(super) fn sent(self, fence: u64, prelude_count: usize, runs: &[&HostList]) {
        let passes = trace_passes().then(|| {
            runs.iter().fold(0, |mask, list| mask | list.passes.load(std::sync::atomic::Ordering::Relaxed))
        });
        let mut made = SPANS_MADE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(Some(spans)) = made.as_mut() {
            spans.pending.push_back(Pending { slot: self.slot, fence, passes });
            if self.preludes {
                spans.unmeasured_preludes += prelude_count.saturating_sub(PRELUDE_PAIRS) as u64;
            }
        }
    }

    /// # Safety
    /// The list is open and will run on the host's direct queue.
    pub(super) unsafe fn begin(&self, list: &ID3D12GraphicsCommandList, kind: Auxiliary) {
        if let Some(index) = self.query(kind) {
            unsafe { list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
        }
    }

    /// # Safety
    /// As for `begin`; the same pair must be used.
    pub(super) unsafe fn end(&self, list: &ID3D12GraphicsCommandList, kind: Auxiliary) {
        let Some(index) = self.query(kind) else { return };
        unsafe {
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, index + 1);
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, index, 2, &self.back, u64::from(index) * 8);
        }
    }
}

fn elapsed(start: u64, end: u64) -> u64 {
    if start == 0 { 0 } else { end.saturating_sub(start) }
}

/// The stamps of one queue's submissions.
pub(super) struct Spans {
    _allocator: ID3D12CommandAllocator,
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// Timestamp pairs for the submission, upload, compare and preludes.
    data: usize,
    lists: Vec<ID3D12CommandList>,
    ticks_per_ms: f64,
    next: usize,
    pending: VecDeque<Pending>,
    missed: u64,
    unmeasured_preludes: u64,
    sums: Sums,
}

// SAFETY: free-threaded objects and a mapping only read behind a lock.
unsafe impl Send for Spans {}

impl Spans {
    fn collect(&mut self, complete: u64) {
        while self.pending.front().is_some_and(|sample| sample.fence <= complete) {
            let Pending { slot, passes, .. } = self.pending.pop_front().unwrap();
            // SAFETY: the range is in the mapping and the queue has
            // completed the resolves for both words before its signal.
            let points: [u64; STAMPS] = std::array::from_fn(|n| unsafe {
                (self.data as *const u64).add(STAMPS * slot + n).read_volatile()
            });
            let work = self.sums.add(points[0], points[1]);
            let compare = elapsed(points[4], points[5]);
            self.sums.upload += elapsed(points[2], points[3]);
            self.sums.compare += compare;
            let preludes = self.sums.add_preludes(&points[PRELUDE_BASE..]);
            if let (Some(mask), Some(ticks)) = (passes, work) {
                self.sums.add_passes(mask, ticks.saturating_sub(compare + preludes));
            }
        }
    }
}

/// What the stamps read so far add up to.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Sums {
    /// Submissions, ticks the card worked on them, ticks between them.
    count: u64,
    busy: u64,
    between: u64,
    upload: u64,
    compare: u64,
    preludes: u64,
    prelude_count: u64,
    /// Unstamped and mixed submissions have their own buckets.
    passes: [u64; 5],
    pass_count: [u64; 5],
    /// Ticks of the longest one, and the last one's end.
    longest: u64,
    last: u64,
}

impl Sums {
    fn add_preludes(&mut self, points: &[u64]) -> u64 {
        let mut ticks = 0;
        for pair in points.chunks_exact(2) {
            if pair[0] != 0 && pair[1] >= pair[0] {
                ticks += pair[1] - pair[0];
                self.prelude_count += 1;
            }
        }
        self.preludes += ticks;
        ticks
    }

    fn add_passes(&mut self, mask: u8, ticks: u64) {
        let class = match mask {
            0 => 0,
            1 => 1,
            2 => 2,
            4 => 3,
            _ => 4,
        };
        self.passes[class] += ticks;
        self.pass_count[class] += 1;
    }

    /// A submission that ran from `start` to `end` (card ticks), after those
    /// before it. The start's stamp may be of before the last one's end: the
    /// part before that end is the last one's.
    fn add(&mut self, start: u64, end: u64) -> Option<u64> {
        if start == 0 || end < start {
            return None;
        }
        let start = start.max(self.last);
        let took = end.saturating_sub(start);
        if self.last != 0 {
            self.between += start - self.last;
        }
        self.count += 1;
        self.busy += took;
        self.longest = self.longest.max(took);
        self.last = end.max(self.last);
        Some(took)
    }
}

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CARD_SPANS").is_some_and(|v| v == "1"))
}

fn trace_preludes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_CARD_PRELUDES"))
}

pub(super) fn trace_passes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| on() && crate::switch::on("VICTORY_CARD_PASSES"))
}

static SPANS_MADE: Mutex<Option<Option<Spans>>> = Mutex::new(None);

impl Host {
    /// The lists that go in front of and behind a submission about to be
    /// sent to the drawing queue, if stamps are asked for. The caller
    /// holds the submission lock until this slot is signalled.
    pub(super) fn span_sample(&self) -> Option<Sample> {
        if !on() {
            return None;
        }
        let mut made = SPANS_MADE.lock().unwrap_or_else(|e| e.into_inner());
        let spans = made
            .get_or_insert_with(|| {
                self.make_spans()
                    .inspect_err(|e| tracing::warn!(error = %e, "no stamps around submissions"))
                    .ok()
            })
            .as_mut()?;
        if spans.pending.len() == SPANS {
            // SAFETY: a plain query on a live fence.
            let complete = unsafe { self.fence.GetCompletedValue() };
            if complete == u64::MAX {
                return None;
            }
            spans.collect(complete);
            if spans.pending.len() == SPANS {
                spans.missed += 1;
                return None;
            }
        }
        let i = spans.next;
        spans.next = (i + 1) % SPANS;
        // The slot is only put into the completion queue when its true
        // signal is known. Until then the submission lock holds it.
        // SAFETY: this slot is free, and still has no recorded writer.
        unsafe { std::ptr::write_bytes((spans.data as *mut u64).add(STAMPS * i), 0, STAMPS) };
        Some(Sample {
            slot: i,
            heap: spans.heap.clone(),
            back: spans.back.clone(),
            outer: [spans.lists[2 * i].clone(), spans.lists[2 * i + 1].clone()],
            preludes: trace_preludes(),
        })
    }

    fn make_spans(&self) -> windows::core::Result<Spans> {
        let device = &self.device;
        // SAFETY: plain object creation; lists of one allocator recorded one
        // after the other.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: (STAMPS * SPANS) as u32,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let bytes = PAIR_BYTES * (STAMPS / 2 * SPANS) as u64;
            let back = self.read_back_buffer(bytes).ok_or_else(windows::core::Error::empty)?;
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            std::ptr::write_bytes(data.cast::<u8>(), 0, bytes as usize);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let mut lists = Vec::with_capacity(2 * SPANS);
            for i in 0..2 * SPANS as u32 {
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                let index = i / 2 * STAMPS as u32 + i % 2;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, index);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, index, 1, &back, u64::from(index) * 8);
                list.Close()?;
                lists.push(list.cast()?);
            }
            Ok(Spans {
                _allocator: allocator,
                heap,
                back,
                data: data as usize,
                lists,
                ticks_per_ms: self.queue.GetTimestampFrequency()? as f64 / 1000.0,
                next: 0,
                pending: VecDeque::with_capacity(SPANS),
                missed: 0,
                unmeasured_preludes: 0,
                sums: Sums::default(),
            })
        }
    }
}

/// The GPU timestamps the title was given since the last frame-rate line:
/// how many, how often a later one was 1 ms or more after the one before
/// (written with another submission), and where the first few lie.
#[cfg(feature = "diagnostics")]
static STAMPED: Mutex<(u64, u64, u64, Vec<usize>)> = Mutex::new((0, 0, 0, Vec::new()));

/// The title's GPU timestamp at `at` was given the value `now` (ticks of 10
/// ns).
#[cfg(feature = "diagnostics")]
pub(crate) fn stamped(at: usize, now: u64) {
    if !on() {
        return;
    }
    let mut s = STAMPED.lock().unwrap_or_else(|e| e.into_inner());
    s.0 += 1;
    s.1 += u64::from(now.saturating_sub(s.2) > 100_000);
    s.2 = now;
    if s.3.len() < 64 && !s.3.contains(&at) {
        s.3.push(at);
        tracing::info!(address = format_args!("{at:#x}"), now, "a GPU timestamp of the title");
    }
}

/// The viewports' sizes seen (each said once): whether the title draws its
/// scene at sizes of its choice.
#[cfg(feature = "diagnostics")]
pub(crate) fn viewport(width: u32, height: u32) {
    if !on() || width < 1024 || height < 576 {
        return;
    }
    static SEEN: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 200 && !seen.contains(&(width, height)) {
        seen.push((width, height));
        tracing::info!(width, height, "a viewport of the title");
    }
}

/// Reports the completed samples per frame in the window.
pub(super) fn line(frames: f64, host: &Host) {
    if !on() {
        return;
    }
    #[cfg(feature = "diagnostics")]
    {
        let mut s = STAMPED.lock().unwrap_or_else(|e| e.into_inner());
        if s.0 > 0 {
            tracing::info!(
                "GPU timestamps the title asked for per frame: {:.1}, in {:.1} groups written at one time",
                s.0 as f64 / frames,
                s.1 as f64 / frames
            );
        }
        (s.0, s.1) = (0, 0);
    }
    let mut made = SPANS_MADE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(spans)) = made.as_mut() else {
        return;
    };
    // SAFETY: a plain query on a live fence.
    let complete = unsafe { host.fence.GetCompletedValue() };
    if complete != u64::MAX {
        spans.collect(complete);
    }
    let last = spans.sums.last;
    let s = std::mem::replace(&mut spans.sums, Sums { last, ..Sums::default() });
    let missed = std::mem::take(&mut spans.missed);
    let unmeasured_preludes = std::mem::take(&mut spans.unmeasured_preludes);
    let ms = |ticks: u64| ticks as f64 / spans.ticks_per_ms / frames;
    if s.count > 0 {
        tracing::info!(
            submissions_per_frame = format_args!("{:.2}", s.count as f64 / frames),
            main_queue_ms = format_args!("{:.2}", ms(s.busy)),
            title_and_preludes_ms = format_args!("{:.2}", ms(s.busy.saturating_sub(s.compare))),
            preludes_ms = format_args!("{:.2}", ms(s.preludes)),
            preludes_sampled = s.prelude_count,
            preludes_unmeasured = unmeasured_preludes,
            upload_and_hash_ms = format_args!("{:.2}", ms(s.upload)),
            compare_ms = format_args!("{:.2}", ms(s.compare)),
            between_ms = format_args!("{:.2}", ms(s.between)),
            longest_ms = format_args!("{:.2}", s.longest as f64 / spans.ticks_per_ms),
            samples = s.count,
            missed,
            pending = spans.pending.len(),
            "benchmark GPU spans"
        );
        if trace_passes() {
            let [other, compute, mesh, raster, mixed] = s.passes;
            tracing::info!(
                compute_ms = format_args!("{:.2}", ms(compute)),
                mesh_ms = format_args!("{:.2}", ms(mesh)),
                raster_ms = format_args!("{:.2}", ms(raster)),
                mixed_ms = format_args!("{:.2}", ms(mixed)),
                other_ms = format_args!("{:.2}", ms(other)),
                submissions = ?s.pass_count,
                "benchmark GPU submission classes"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sums;

    #[test]
    fn submissions_add_up_without_counting_anything_twice() {
        let mut s = Sums::default();
        s.add(100, 150);
        s.add(140, 200); // began before the last one ended
        s.add(260, 270);
        assert_eq!((s.count, s.busy, s.between, s.longest, s.last), (3, 110, 60, 50, 270));
        // Never written, or nonsense: nothing.
        s.add(0, 0);
        s.add(300, 290);
        assert_eq!(s.count, 3);
        // Whole inside the last one.
        s.add(265, 268);
        assert_eq!((s.count, s.busy, s.between), (4, 110, 60));
        assert_eq!(s.add_preludes(&[0, 0, 100, 115, 120, 118, 150, 153]), 18);
        assert_eq!((s.preludes, s.prelude_count), (18, 2));
        use super::Pass;
        s.add_passes(Pass::Compute as u8, 20);
        s.add_passes(Pass::Mesh as u8, 10);
        s.add_passes(Pass::Raster as u8, 8);
        s.add_passes(Pass::Mesh as u8 | Pass::Raster as u8, 45);
        s.add_passes(0, 5);
        assert_eq!(s.passes, [5, 20, 10, 8, 45]);
        assert_eq!(s.pass_count, [1; 5]);
    }
}
