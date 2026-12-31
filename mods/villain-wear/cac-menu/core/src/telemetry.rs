//! Counters for a hook that is entered from the game's threads: how often, from which threads, whether
//! two entries overlap in time, how many are in flight at once, and how often consecutive entries come
//! from different threads. Lock-free (atomics only), so recording never blocks or allocates on the
//! game's thread and the same code is tested here with real concurrent threads.
//!
//! Built after the first runtime run showed the every-frame hook entered from five different thread ids
//! within 100 ms: this tells sequential migration from overlapping execution.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::{Acquire, AcqRel, Relaxed, SeqCst}};

/// Distinct threads tracked; further ones are only counted in `unlisted`.
pub const MAX_THREADS: usize = 16;

/// Upper edges (exclusive) of the timing buckets, in microseconds; the last bucket is open-ended.
/// Under 1 ms between two entries means a second callback within the same frame.
const EDGES_US: [u64; 6] = [100, 1_000, 4_000, 8_000, 16_000, 33_000];
const BUCKETS: usize = EDGES_US.len() + 1;

/// A lock-free histogram of durations.
pub struct Histogram {
    buckets: [AtomicU64; BUCKETS],
}

impl Histogram {
    pub const fn new() -> Histogram {
        const ZERO: AtomicU64 = AtomicU64::new(0);
        Histogram { buckets: [ZERO; BUCKETS] }
    }

    pub fn record_ns(&self, ns: u64) {
        let us = ns / 1_000;
        let i = EDGES_US.iter().position(|&e| us < e).unwrap_or(BUCKETS - 1);
        self.buckets[i].fetch_add(1, SeqCst);
    }

    pub fn counts(&self) -> [u64; BUCKETS] {
        let mut out = [0; BUCKETS];
        for (o, b) in out.iter_mut().zip(&self.buckets) {
            *o = b.load(SeqCst);
        }
        out
    }

    /// `<0.1ms:3 <1ms:0 <4ms:7 <8ms:2 <16ms:560 <33ms:30 >=33ms:1`
    pub fn line(&self) -> String {
        let c = self.counts();
        let mut parts: Vec<String> = EDGES_US
            .iter()
            .zip(&c)
            .map(|(e, n)| format!("<{}ms:{n}", *e as f64 / 1000.0))
            .collect();
        parts.push(format!(">={}ms:{}", EDGES_US[BUCKETS - 2] / 1000, c[BUCKETS - 1]));
        parts.join(" ")
    }
}

impl Default for Histogram {
    fn default() -> Self {
        Histogram::new()
    }
}

struct Slot {
    tid: AtomicU32,
    count: AtomicU64,
    first_seq: AtomicU64,
    last_seq: AtomicU64,
    /// Entries of this thread that are in flight now (more than 1 means re-entry).
    inflight: AtomicU32,
}

pub struct FrameStats {
    entered: AtomicU64,
    overlapped: AtomicU64,
    recursive: AtomicU64,
    in_flight: AtomicU32,
    high_water: AtomicU32,
    migrations: AtomicU64,
    last_tid: AtomicU32,
    /// Entries that gave way to another entry (the caller reports them with `note_lost`).
    lost: AtomicU64,
    unlisted: AtomicU64,
    /// Time from the end of one entry to the start of the next (only entries that did not overlap).
    pub gap: Histogram,
    /// Time spent inside an entry.
    pub busy: Histogram,
    last_exit_ns: AtomicU64,
    slots: [Slot; MAX_THREADS],
}

/// What one entry learned when it was recorded.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// 1-based number of this entry over all threads.
    pub seq: u64,
    /// The first entry ever seen from this thread.
    pub first_on_thread: bool,
    /// The previous entry came from this other thread.
    pub migrated_from: Option<u32>,
    /// Another thread's entry was still in flight when this one began.
    pub overlapped_with: Option<u32>,
    /// This thread's own earlier entry was still in flight (the hook was re-entered).
    pub recursive: bool,
    /// The thread's slot; pass it to `exit`. `None` for a thread beyond `MAX_THREADS`.
    pub slot: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub entered: u64,
    pub overlapped: u64,
    pub recursive: u64,
    /// Entries that found the work already being done and returned at once.
    pub lost: u64,
    pub high_water: u32,
    pub migrations: u64,
    pub unlisted: u64,
    /// `(thread id, entries)` in the order the threads were first seen.
    pub threads: Vec<(u32, u64)>,
}

impl FrameStats {
    pub const fn new() -> FrameStats {
        const SLOT: Slot = Slot {
            tid: AtomicU32::new(0),
            count: AtomicU64::new(0),
            first_seq: AtomicU64::new(0),
            last_seq: AtomicU64::new(0),
            inflight: AtomicU32::new(0),
        };
        FrameStats {
            entered: AtomicU64::new(0),
            overlapped: AtomicU64::new(0),
            recursive: AtomicU64::new(0),
            in_flight: AtomicU32::new(0),
            high_water: AtomicU32::new(0),
            migrations: AtomicU64::new(0),
            last_tid: AtomicU32::new(0),
            lost: AtomicU64::new(0),
            unlisted: AtomicU64::new(0),
            gap: Histogram::new(),
            busy: Histogram::new(),
            last_exit_ns: AtomicU64::new(0),
            slots: [SLOT; MAX_THREADS],
        }
    }

    /// Records the start of an entry from thread `tid` (never 0). Pair every call with `exit(entry.slot)`.
    ///
    /// Overlap is judged from per-thread in-flight counts, not from "who entered last": another thread
    /// has an entry in flight at the moment this one counts itself in. Two entries beginning at the same
    /// instant each see the other, so both report an overlap.
    pub fn enter(&self, tid: u32) -> Entry {
        debug_assert!(tid != 0);
        let seq = self.entered.fetch_add(1, Relaxed) + 1;
        let now = self.in_flight.fetch_add(1, SeqCst) + 1;
        if self.high_water.load(Relaxed) < now {
            self.high_water.fetch_max(now, Relaxed);
        }
        let previous = self.last_tid.swap(tid, Relaxed);
        let migrated_from = (previous != 0 && previous != tid).then_some(previous);
        if migrated_from.is_some() {
            self.migrations.fetch_add(1, Relaxed);
        }
        let mut first_on_thread = false;
        let mut slot = None;
        for (i, s) in self.slots.iter().enumerate() {
            let cur = s.tid.load(Acquire);
            let mine = if cur == tid {
                true
            } else if cur == 0 {
                match s.tid.compare_exchange(0, tid, AcqRel, Acquire) {
                    Ok(_) => {
                        first_on_thread = true;
                        true
                    }
                    Err(won) => won == tid,
                }
            } else {
                false
            };
            if mine {
                s.count.fetch_add(1, Relaxed);
                if first_on_thread {
                    s.first_seq.store(seq, Relaxed);
                }
                s.last_seq.store(seq, Relaxed);
                slot = Some(i);
                break;
            }
        }
        let (overlapped_with, recursive) = match slot {
            Some(i) => {
                let own_before = self.slots[i].inflight.fetch_add(1, SeqCst);
                let other = if now == 1 && own_before == 0 && self.in_flight.load(SeqCst) == 1 {
                    None
                } else {
                    self.slots
                        .iter()
                        .enumerate()
                        .find(|(j, s)| *j != i && s.inflight.load(SeqCst) > 0)
                        .map(|(_, s)| s.tid.load(Acquire))
                };
                (other, own_before > 0)
            }
            None => {
                self.unlisted.fetch_add(1, Relaxed);
                // Beyond the table: only the total tells (some other entry was in flight).
                (if now > 1 { Some(0) } else { None }, false)
            }
        };
        if overlapped_with.is_some() {
            self.overlapped.fetch_add(1, Relaxed);
        }
        if recursive {
            self.recursive.fetch_add(1, Relaxed);
        }
        Entry { seq, first_on_thread, migrated_from, overlapped_with, recursive, slot }
    }

    /// Records the end of an entry; `slot` is `Entry::slot`.
    pub fn exit(&self, slot: Option<usize>) {
        if let Some(i) = slot {
            self.slots[i].inflight.fetch_sub(1, SeqCst);
        }
        self.in_flight.fetch_sub(1, SeqCst);
    }

    /// `enter` plus the gap since the previous entry ended, measured on the caller's clock (`now_ns`,
    /// any monotonic nanosecond count). Only an entry that overlaps nobody records a gap.
    pub fn enter_at(&self, tid: u32, now_ns: u64) -> Entry {
        let e = self.enter(tid);
        let last = self.last_exit_ns.load(Relaxed);
        if e.overlapped_with.is_none() && !e.recursive && last > 0 {
            self.gap.record_ns(now_ns.saturating_sub(last));
        }
        e
    }

    /// `exit` plus the time the entry took.
    pub fn exit_at(&self, slot: Option<usize>, started_ns: u64, now_ns: u64) {
        self.busy.record_ns(now_ns.saturating_sub(started_ns));
        self.last_exit_ns.fetch_max(now_ns.max(1), Relaxed);
        self.exit(slot);
    }

    /// Counts an entry that returned at once because another was doing the work.
    pub fn note_lost(&self) {
        self.lost.fetch_add(1, Relaxed);
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            entered: self.entered.load(SeqCst),
            overlapped: self.overlapped.load(SeqCst),
            recursive: self.recursive.load(SeqCst),
            lost: self.lost.load(SeqCst),
            high_water: self.high_water.load(SeqCst),
            migrations: self.migrations.load(SeqCst),
            unlisted: self.unlisted.load(SeqCst),
            threads: self.slots.iter().filter(|s| s.tid.load(SeqCst) != 0).map(|s| (s.tid.load(SeqCst), s.count.load(SeqCst))).collect(),
        }
    }

    /// Entry numbers of the first and last entry seen from `tid`.
    pub fn span(&self, tid: u32) -> Option<(u64, u64)> {
        self.slots.iter().find(|s| s.tid.load(SeqCst) == tid).map(|s| (s.first_seq.load(SeqCst), s.last_seq.load(SeqCst)))
    }
}

impl Default for FrameStats {
    fn default() -> Self {
        FrameStats::new()
    }
}

impl Snapshot {
    /// One log line.
    pub fn line(&self) -> String {
        let threads: Vec<String> = self.threads.iter().map(|(t, c)| format!("{t}:{c}")).collect();
        format!(
            "{} entries, {} overlapped (another thread inside), {} re-entered, {} gave way to a running entry, in-flight high water {}, {} thread changes between entries, threads [{}]{}",
            self.entered,
            self.overlapped,
            self.recursive,
            self.lost,
            self.high_water,
            self.migrations,
            threads.join(" "),
            if self.unlisted > 0 { format!(" (+{} entries from unlisted threads)", self.unlisted) } else { String::new() }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    fn pair(s: &FrameStats, tid: u32) -> Entry {
        let e = s.enter(tid);
        s.exit(e.slot);
        e
    }

    #[test]
    fn sequential_entries_from_one_thread() {
        let s = FrameStats::new();
        for i in 1..=5u64 {
            let e = pair(&s, 7);
            assert_eq!(e, Entry { seq: i, first_on_thread: i == 1, migrated_from: None, overlapped_with: None, recursive: false, slot: Some(0) });
        }
        let snap = s.snapshot();
        assert_eq!((snap.entered, snap.overlapped, snap.recursive, snap.high_water, snap.migrations), (5, 0, 0, 1, 0));
        assert_eq!(snap.threads, vec![(7, 5)]);
        assert_eq!(s.span(7), Some((1, 5)));
    }

    #[test]
    fn sequential_migration_is_not_overlap() {
        let s = FrameStats::new();
        for tid in [4, 4, 8, 8, 4, 12] {
            pair(&s, tid);
        }
        let snap = s.snapshot();
        assert_eq!(snap.migrations, 3);
        assert_eq!((snap.overlapped, snap.high_water), (0, 1));
        assert_eq!(snap.threads, vec![(4, 3), (8, 2), (12, 1)]);
    }

    #[test]
    fn overlap_and_reentry_are_told_apart() {
        let s = FrameStats::new();
        let a = s.enter(1);
        assert_eq!(a.overlapped_with, None);
        let b = s.enter(2); // another thread while 1 is still in flight
        assert_eq!(b.overlapped_with, Some(1));
        s.exit(b.slot);
        s.exit(a.slot);
        let c = s.enter(2);
        let d = s.enter(2); // the same thread again, inside itself
        assert!(!c.recursive && d.recursive && d.overlapped_with.is_none());
        s.exit(d.slot);
        s.exit(c.slot);
        let snap = s.snapshot();
        assert_eq!((snap.overlapped, snap.recursive, snap.high_water), (1, 1, 2));
    }

    #[test]
    fn a_finished_entry_is_never_blamed_for_a_later_overlap() {
        // 1 in, 2 in, 2 out, 3 in: 3 overlaps with 1 (still inside), not with 2 (gone).
        let s = FrameStats::new();
        let a = s.enter(1);
        let b = s.enter(2);
        s.exit(b.slot);
        let c = s.enter(3);
        assert_eq!(c.overlapped_with, Some(1));
        s.exit(c.slot);
        s.exit(a.slot);
        // Everything has left: a new entry overlaps with nobody.
        assert_eq!(pair(&s, 4).overlapped_with, None);
        assert_eq!(s.snapshot().high_water, 2);
    }

    #[test]
    fn nothing_is_left_in_flight_after_balanced_use() {
        let s = FrameStats::new();
        let a = s.enter(1);
        let b = s.enter(2);
        s.exit(a.slot);
        s.exit(b.slot);
        for tid in [1, 2, 3] {
            let e = s.enter(tid);
            assert_eq!((e.overlapped_with, e.recursive), (None, false), "tid {tid}");
            s.exit(e.slot);
        }
        assert_eq!(s.in_flight.load(SeqCst), 0);
    }

    #[test]
    fn more_threads_than_slots_are_counted_not_lost() {
        let s = FrameStats::new();
        for tid in 1..=(MAX_THREADS as u32 + 4) {
            pair(&s, tid);
        }
        let snap = s.snapshot();
        assert_eq!(snap.threads.len(), MAX_THREADS);
        assert_eq!(snap.unlisted, 4);
        assert_eq!(snap.entered, MAX_THREADS as u64 + 4);
        assert_eq!(s.in_flight.load(SeqCst), 0);
    }

    #[test]
    fn real_threads_overlapping_are_detected_and_totals_hold() {
        let s = Arc::new(FrameStats::new());
        let gate = Arc::new(Barrier::new(4));
        let hs: Vec<_> = (1..=4u32)
            .map(|tid| {
                let (s, gate) = (s.clone(), gate.clone());
                std::thread::spawn(move || {
                    let e = s.enter(tid);
                    gate.wait(); // all four are inside at once
                    s.exit(e.slot);
                    for _ in 0..1000 {
                        let e = s.enter(tid);
                        s.exit(e.slot);
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let snap = s.snapshot();
        assert_eq!(snap.entered, 4 * 1001);
        assert_eq!(snap.high_water, 4);
        assert!(snap.overlapped >= 3);
        assert_eq!(snap.threads.iter().map(|(_, c)| c).sum::<u64>(), 4 * 1001);
        assert_eq!(snap.threads.len(), 4);
        // Balanced: nothing is in flight, so a lone entry overlaps with nobody.
        assert_eq!(s.in_flight.load(SeqCst), 0);
        assert_eq!(pair(&s, 9).overlapped_with, None);
    }

    #[test]
    fn contended_slot_claims_give_each_thread_one_slot() {
        let s = Arc::new(FrameStats::new());
        let gate = Arc::new(Barrier::new(8));
        let hs: Vec<_> = (1..=8u32)
            .map(|tid| {
                let (s, gate) = (s.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    for _ in 0..500 {
                        let e = s.enter(tid);
                        s.exit(e.slot);
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let snap = s.snapshot();
        let mut tids: Vec<u32> = snap.threads.iter().map(|(t, _)| *t).collect();
        tids.sort();
        assert_eq!(tids, (1..=8).collect::<Vec<_>>());
        assert!(snap.threads.iter().all(|(_, c)| *c == 500));
        assert_eq!(snap.unlisted, 0);
    }

    #[test]
    fn histogram_buckets_by_duration() {
        let h = Histogram::new();
        for us in [10u64, 99, 100, 999, 1_000, 3_999, 4_000, 7_999, 15_999, 16_000, 32_999, 33_000, 500_000] {
            h.record_ns(us * 1_000);
        }
        assert_eq!(h.counts(), [2, 2, 2, 2, 1, 2, 2]);
        assert!(h.line().starts_with("<0.1ms:2 <1ms:2 <4ms:2") && h.line().ends_with(">=33ms:2"), "{}", h.line());
    }

    #[test]
    fn gaps_and_busy_time_are_measured_and_overlaps_have_no_gap() {
        let s = FrameStats::new();
        let a = s.enter_at(1, 1_000_000);
        s.exit_at(a.slot, 1_000_000, 1_200_000); // busy 0.2 ms
        let b = s.enter_at(1, 17_000_000); // gap 15.8 ms
        s.exit_at(b.slot, 17_000_000, 17_050_000); // busy 0.05 ms
        let c = s.enter_at(2, 17_100_000); // gap 0.05 ms
        let d = s.enter_at(3, 17_100_000); // overlaps c: no gap recorded
        assert_eq!(d.overlapped_with, Some(2));
        s.exit_at(d.slot, 17_100_000, 17_300_000);
        s.exit_at(c.slot, 17_100_000, 17_400_000);
        assert_eq!(s.gap.counts(), [1, 0, 0, 0, 1, 0, 0]); // first entry has no gap; 0.05 ms and 15.8 ms
        assert_eq!(s.busy.counts().iter().sum::<u64>(), 4);
        assert_eq!(s.in_flight.load(SeqCst), 0);
    }

    #[test]
    fn lost_entries_are_counted_and_summary_names_everything() {
        let s = FrameStats::new();
        pair(&s, 456);
        pair(&s, 460);
        s.note_lost();
        let l = s.snapshot().line();
        assert!(
            l.contains("2 entries") && l.contains("0 overlapped") && l.contains("1 gave way") && l.contains("456:1 460:1") && l.contains("1 thread changes"),
            "{l}"
        );
    }
}
