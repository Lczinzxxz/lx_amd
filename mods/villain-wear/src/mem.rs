//! PengVIn ABI v1.1 fault-safe reads, writes, and address-space queries for Villain Wear.

use std::sync::OnceLock;
use std::time::Instant;

pub fn bytes(address: usize, out: &mut [u8]) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    if let Some(h) = crate::host() {
        return h.memory().read(address, out);
    }
    if out.is_empty() {
        return true;
    }
    let Some((_, hi, r, _)) = snapshot_of(address) else {
        return false;
    };
    if !r || address.saturating_add(out.len()) > hi {
        return false;
    }
    crate::guard::guarded(|| unsafe {
        std::ptr::copy_nonoverlapping(address as *const u8, out.as_mut_ptr(), out.len());
    })
    .is_ok()
}

pub fn u8(address: usize) -> Option<u8> {
    let mut b = [0; 1];
    bytes(address, &mut b).then(|| b[0])
}

pub fn u16(address: usize) -> Option<u16> {
    let mut b = [0; 2];
    bytes(address, &mut b).then(|| u16::from_le_bytes(b))
}

pub fn u32(address: usize) -> Option<u32> {
    let mut b = [0; 4];
    bytes(address, &mut b).then(|| u32::from_le_bytes(b))
}

pub fn u64(address: usize) -> Option<u64> {
    let mut b = [0; 8];
    bytes(address, &mut b).then(|| u64::from_le_bytes(b))
}

/// Returns `(start, end, readable, writable)` of the `/proc/self/maps` VMA containing `address`.
/// The process's mappings at one moment, sorted: (start, end, readable, writable).
pub struct Vmas(Vec<(usize, usize, bool, bool)>);

impl Vmas {
    /// One read of `/proc/self/maps`. The title's process has many mappings, so a caller looking up
    /// many addresses reads this once and asks `of` for each.
    pub fn read() -> Option<Self> {
        #[cfg(unix)]
        let mut out = parse_maps(&std::fs::read("/proc/self/maps").ok()?);
        #[cfg(not(unix))]
        let mut out = crate::os::ranges()?;
        out.sort_unstable_by_key(|v| v.0);
        Some(Self(out))
    }

    pub fn of(&self, address: usize) -> Option<(usize, usize, bool, bool)> {
        if address < 0x1_0000 {
            return None;
        }
        let i = self.0.partition_point(|v| v.0 <= address).checked_sub(1)?;
        let v = self.0[i];
        (address < v.1).then_some(v)
    }
}

/// The `(start, end, readable, writable)` of every line of a maps file. A line is read straight from its bytes
/// (`lo-hi perms ...`, the shape the kernel writes); one that is not of that shape goes through the general split.
#[cfg(any(unix, test))]
fn parse_maps(maps: &[u8]) -> Vec<(usize, usize, bool, bool)> {
    fn hex(b: &[u8]) -> Option<usize> {
        if b.is_empty() || b.len() > 16 {
            return None;
        }
        let mut v = 0usize;
        for &c in b {
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return None,
            };
            v = v.checked_mul(16)?.checked_add(usize::from(d))?;
        }
        Some(v)
    }
    fn fast(line: &[u8]) -> Option<(usize, usize, bool, bool)> {
        let dash = line.iter().position(|&c| c == b'-')?;
        let sp = dash + 1 + line[dash + 1..].iter().position(|&c| c == b' ')?;
        let perms = line.get(sp + 1..sp + 5)?;
        let lo = hex(&line[..dash])?;
        let hi = hex(&line[dash + 1..sp])?;
        Some((lo, hi, perms[0] == b'r', perms[1] == b'w'))
    }
    let mut out = Vec::with_capacity(maps.len() / 64);
    for line in maps.split(|&c| c == b'\n') {
        if let Some(v) = fast(line) {
            out.push(v);
            continue;
        }
        let text = String::from_utf8_lossy(line);
        let mut parts = text.split_whitespace();
        let (Some(range), Some(perms)) = (parts.next(), parts.next()) else { continue };
        let Some((lo_s, hi_s)) = range.split_once('-') else { continue };
        let (Ok(lo), Ok(hi)) = (usize::from_str_radix(lo_s, 16), usize::from_str_radix(hi_s, 16)) else { continue };
        let p = perms.as_bytes();
        out.push((lo, hi, p.first() == Some(&b'r'), p.get(1) == Some(&b'w')));
    }
    out
}

/// How long a shared [`Vmas`] snapshot answers before it is read again (ms).
const SNAPSHOT_MAX_AGE_MS: u64 = 1000;
/// A miss re-reads the snapshot unless it is younger than this (ms): bounds the cost of asking about unmapped memory.
const SNAPSHOT_MISS_MIN_AGE_MS: u64 = 5;

/// Whether the shared snapshot must be read again: too old, or it missed the address and is not brand new.
fn snapshot_stale(age_ms: u64, hit: bool) -> bool {
    age_ms >= SNAPSHOT_MAX_AGE_MS || (!hit && age_ms >= SNAPSHOT_MISS_MIN_AGE_MS)
}

/// What `snapshot_of` does with the shared snapshot it found.
#[derive(Debug, PartialEq, Eq)]
enum SnapshotAction {
    /// Answer from it as is.
    Answer,
    /// Answer from it now and read `/proc/self/maps` again off-thread.
    AnswerAndRefresh,
    /// A miss on an old snapshot: answer unreadable now and read `/proc/self/maps` again off-thread.
    ReadNow,
}

fn snapshot_action(age_ms: u64, hit: bool) -> SnapshotAction {
    match (snapshot_stale(age_ms, hit), hit) {
        (false, _) => SnapshotAction::Answer,
        (true, true) => SnapshotAction::AnswerAndRefresh,
        (true, false) => SnapshotAction::ReadNow,
    }
}

static SNAPSHOT: std::sync::Mutex<Option<(Instant, std::sync::Arc<Vmas>)>> = std::sync::Mutex::new(None);
static REFRESHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn trigger_async_refresh() {
    use std::sync::atomic::Ordering::*;
    if REFRESHING.compare_exchange(false, true, AcqRel, Acquire).is_err() {
        return;
    }
    if std::thread::Builder::new()
        .name("vw-vmas-refresh".into())
        .spawn(|| {
            let started = Instant::now();
            if let Some(fresh) = Vmas::read() {
                if let Ok(mut g) = SNAPSHOT.lock() {
                    // a read the script thread made while this one ran is newer: keep it
                    if g.as_ref().is_none_or(|(at, _)| *at < started) {
                        *g = Some((Instant::now(), std::sync::Arc::new(fresh)));
                    }
                }
            }
            REFRESHING.store(false, Release);
        })
        .is_err()
    {
        REFRESHING.store(false, Release);
    }
}

fn snapshot_of(address: usize) -> Option<(usize, usize, bool, bool)> {
    let now = Instant::now();
    let cur = SNAPSHOT.lock().ok().and_then(|g| g.clone());
    if let Some((at, v)) = &cur {
        let found = v.of(address);
        let age = now.duration_since(*at).as_millis() as u64;
        let action = snapshot_action(age, found.is_some());
        if action == SnapshotAction::Answer {
            return found;
        }
        // an old snapshot that still holds the address answers now and is read again off-thread: the synchronous
        // read cost 45-50 ms on the script thread about once a second (12-17 log). Writes run behind the fault
        // guard, so a mapping that changed since is refused safely. Only the very first call (no snapshot yet) reads here.
        if action == SnapshotAction::AnswerAndRefresh {
            trigger_async_refresh();
            return found;
        }
        // a miss on an old snapshot: the address is reported unreadable this time and the off-thread read fills the
        // snapshot for the next call, instead of parsing `/proc/self/maps` here
        trigger_async_refresh();
        return None;
    }
    let fresh = std::sync::Arc::new(Vmas::read()?);
    let found = fresh.of(address);
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = Some((Instant::now(), fresh));
    }
    found
}

/// Tests: memory they just allocated is not in an older snapshot, and a miss right after a read does not read again.
#[cfg(test)]
pub(crate) fn read_snapshot_now() {
    if let (Some(fresh), Ok(mut g)) = (Vmas::read(), SNAPSHOT.lock()) {
        *g = Some((Instant::now(), std::sync::Arc::new(fresh)));
    }
}

/// Returns a shared snapshot of `/proc/self/maps`, refreshing off-thread when older than
/// `SNAPSHOT_MAX_AGE_MS` (1 s) so `mesh_patch` never stalls the script thread for 50-80 ms
/// parsing ~75,000 mappings.
/// The shared snapshot, read again off-thread when it is older than `max_ms` (the mesh patch right after a dress: the
/// streamed blocks of a new piece are in no older snapshot, and a 1 s old one held fursuits back; owner 12-17).
pub fn vmas_snapshot_within(max_ms: u64) -> Option<std::sync::Arc<Vmas>> {
    if let Some((at, _)) = SNAPSHOT.lock().ok().and_then(|g| g.clone()) {
        if Instant::now().duration_since(at).as_millis() >= u128::from(max_ms) {
            trigger_async_refresh();
        }
    }
    vmas_snapshot()
}

pub fn vmas_snapshot() -> Option<std::sync::Arc<Vmas>> {
    let now = Instant::now();
    if let Some((at, v)) = SNAPSHOT.lock().ok().and_then(|g| g.clone()) {
        if now.duration_since(at).as_millis() >= SNAPSHOT_MAX_AGE_MS as u128 {
            trigger_async_refresh();
        }
        return Some(v);
    }
    let fresh = std::sync::Arc::new(Vmas::read()?);
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = Some((Instant::now(), fresh.clone()));
    }
    Some(fresh)
}

pub fn vma_of(address: usize) -> Option<(usize, usize, bool, bool)> {
    snapshot_of(address)
}

pub fn is_readable(address: usize, len: usize) -> bool {
    if address < 0x1_0000 || len == 0 {
        return false;
    }
    if let Some(h) = crate::host() {
        return h.memory().is_readable(address, len);
    }
    let Some((_, hi, r, _)) = snapshot_of(address) else {
        return false;
    };
    r && address.saturating_add(len) <= hi
}

pub fn is_writable(address: usize, len: usize) -> bool {
    if address < 0x1_0000 || len == 0 {
        return false;
    }
    let Some((_, hi, _, w)) = vma_of(address) else {
        return false;
    };
    w && address.saturating_add(len) <= hi
}

/// Writes `data` to `address` using a pre-read [`Vmas`] table (avoids re-reading `/proc/self/maps` per write).
/// Through the ABI host, `host.memory().write` is already hardware fault-guarded and notifies the host's VRAM pager.
pub fn write_bytes_in(vmas: &Vmas, address: usize, data: &[u8]) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    if data.is_empty() {
        return true;
    }
    if let Some(h) = crate::host() {
        return unsafe { h.memory().write(address, data) };
    }
    let Some((_, hi, _, w)) = vmas.of(address) else {
        return false;
    };
    if !w || address.saturating_add(data.len()) > hi {
        return false;
    }
    crate::guard::guarded(|| unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), address as *mut u8, data.len());
    })
    .is_ok()
}

/// Writes `data` to `address` only if the range is already writable; runs behind the host's fault guard
/// and automatically notifies VRAM write tracking via `host.memory().write`.
pub fn write_bytes(address: usize, data: &[u8]) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    if data.is_empty() {
        return true;
    }
    if let Some(h) = crate::host() {
        return unsafe { h.memory().write(address, data) };
    }
    let Some((_, hi, _, w)) = snapshot_of(address) else {
        return false;
    };
    if !w || address.saturating_add(data.len()) > hi {
        return false;
    }
    crate::guard::guarded(|| unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), address as *mut u8, data.len());
    })
    .is_ok()
}

pub fn vmas(writable_only: bool) -> Vec<(usize, usize)> {
    let all = crate::os::ranges().unwrap_or_default();
    all.into_iter().filter(|&(lo, hi, r, w)| r && (w || !writable_only) && lo >= 0x1_0000 && hi > lo).map(|(lo, hi, ..)| (lo, hi)).collect()
}

/// Every mapped range, whatever its protection (reserved `---p` ranges included): for finding address space that is free.
pub fn mapped_ranges() -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = crate::os::ranges().unwrap_or_default().into_iter().map(|(lo, hi, ..)| (lo, hi)).filter(|&(lo, hi)| hi > lo).collect();
    out.sort_unstable();
    out
}

pub fn current_tid() -> u32 {
    crate::os::tid()
}

pub fn tick_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn parse_maps_reads_kernel_lines_and_odd_ones() {
        let text = "00400000-0040b000 r-xp 00000000 08:01 1234 /usr/bin/cat\n7ffd1000-7ffd3000 rw-p 00000000 00:00 0   [stack]\n\nbad line\nzz-yy r--p x\n10-20 ---p\nFFFF0000-100000000 r--s 0 0:0 0 /tmp/ünï\n";
        let got = parse_maps(text.as_bytes());
        assert_eq!(
            got,
            vec![(0x400000, 0x40b000, true, false), (0x7ffd1000, 0x7ffd3000, true, true), (0x10, 0x20, false, false), (0xFFFF0000, 0x1_0000_0000, true, false)]
        );
        #[cfg(unix)]
        {
        let live = std::fs::read("/proc/self/maps").unwrap();
        let slow: Vec<_> = String::from_utf8_lossy(&live)
            .lines()
            .filter_map(|l| {
                let mut p = l.split_whitespace();
                let (r, perms) = (p.next()?, p.next()?);
                let (a, b) = r.split_once('-')?;
                Some((usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?, perms.starts_with('r'), perms.as_bytes().get(1) == Some(&b'w')))
            })
            .collect();
        assert_eq!(parse_maps(&live), slow);
        }
    }

    #[test]
    fn a_young_snapshot_answers_hits_and_misses_without_a_read() {
        assert!(!snapshot_stale(0, true));
        assert!(!snapshot_stale(999, true));
        assert!(!snapshot_stale(0, false), "a miss right after a read does not read again");
    }

    #[test]
    fn an_old_snapshot_or_a_miss_reads_again() {
        assert!(snapshot_stale(1000, true));
        assert!(snapshot_stale(5, false), "new memory the game just mapped is found on a miss");
    }

    #[test]
    fn an_old_snapshot_that_holds_the_address_answers_and_only_a_miss_reads_here() {
        use SnapshotAction::*;
        for (age, hit, want) in [
            (0, true, Answer),
            (999, true, Answer),
            (0, false, Answer),
            (4, false, Answer),
            (1000, true, AnswerAndRefresh),
            (60_000, true, AnswerAndRefresh),
            (5, false, ReadNow),
            (1000, false, ReadNow),
        ] {
            assert_eq!(snapshot_action(age, hit), want, "age {age} ms, hit {hit}");
        }
    }

    #[test]
    fn writes_to_our_own_memory_use_the_snapshot() {
        // a static buffer: mapped at start, so in any snapshot (a heap buffer can sit in a thread arena mapped after
        // another test's snapshot, which a miss then answers as unmapped)
        struct Buf(std::cell::UnsafeCell<[u8; 64]>);
        unsafe impl Sync for Buf {}
        static BUF: Buf = Buf(std::cell::UnsafeCell::new([0; 64]));
        let a = BUF.0.get() as usize;
        assert!(write_bytes(a, &[7; 8]));
        assert!(write_bytes(a + 8, &[9; 8]), "second write from the same snapshot");
        let got = unsafe { (&*BUF.0.get())[..16].to_vec() };
        assert_eq!(got, [7, 7, 7, 7, 7, 7, 7, 7, 9, 9, 9, 9, 9, 9, 9, 9]);
        assert!(!write_bytes(0x10, &[1]), "low addresses are never written");
    }
}

/// Maps `len` zeroed read-write bytes at exactly `at`, failing (and mapping nothing) when anything is there.
pub fn alloc_fixed_rw(at: usize, len: usize) -> bool {
    crate::os::block(at, len, 0)
}

/// Makes `len` bytes at `at` (inside a mapping of ours) inaccessible, as a guard.
pub fn protect_none(at: usize, len: usize) {
    // SAFETY: the caller owns the range (a block from `alloc_fixed_rw`).
    unsafe { crate::os::close(at, len) };
}
