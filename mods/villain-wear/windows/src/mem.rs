//! Fault-safe memory reads, writes, and Win32 virtual memory queries for Villain Wear.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Memory::{
    MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY, VirtualQuery,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId};

/// Readable-region cache (Kerosene 0.14.0 `metaped.cpp` `Regions` pattern) so hot script-thread
/// walkers read directly behind our VEH fault guard instead of issuing kernel `ReadProcessMemory`+`VirtualQuery`
/// syscalls per field when walking >48 heap allocations. Kept sorted for O(log N) lookup under shared `RwLock`.
const REGION_CAP: usize = 256;
struct RegionCache {
    entries: [(usize, usize); REGION_CAP],
    len: usize,
    evict: usize,
}

impl RegionCache {
    const fn new() -> Self {
        Self { entries: [(0, 0); REGION_CAP], len: 0, evict: 0 }
    }

    fn contains(&self, lo: usize, hi: usize) -> bool {
        let slice = &self.entries[..self.len];
        let idx = slice.partition_point(|&(a, _)| a <= lo);
        idx > 0 && slice[idx - 1].1 >= hi
    }

    fn insert(&mut self, lo: usize, hi: usize) {
        if self.contains(lo, hi) {
            return;
        }
        if self.len == REGION_CAP {
            let drop_at = self.evict % self.len;
            self.evict = self.evict.wrapping_add(1);
            self.entries.copy_within(drop_at + 1..self.len, drop_at);
            self.len -= 1;
        }
        let pos = self.entries[..self.len].partition_point(|&(a, _)| a < lo);
        if pos < self.len && self.entries[pos].0 == lo {
            self.entries[pos].1 = self.entries[pos].1.max(hi);
            return;
        }
        self.entries.copy_within(pos..self.len, pos + 1);
        self.entries[pos] = (lo, hi);
        self.len += 1;
    }

    fn clear(&mut self) {
        self.len = 0;
        self.evict = 0;
    }
}

static READ_REGIONS: RwLock<RegionCache> = RwLock::new(RegionCache::new());

pub fn bytes(address: usize, out: &mut [u8]) -> bool {
    if address < 0x1_0000 || address >= 0x7FFF_FFFF_0000 {
        return false;
    }
    if out.is_empty() {
        return true;
    }
    let Some(end) = address.checked_add(out.len()) else {
        return false;
    };
    let in_cache = READ_REGIONS.try_read().is_ok_and(|g| g.contains(address, end));
    if in_cache {
        let ok = crate::guard::guarded(|| unsafe {
            std::ptr::copy_nonoverlapping(address as *const u8, out.as_mut_ptr(), out.len());
        })
        .is_ok();
        if ok {
            return true;
        }
        if let Ok(mut g) = READ_REGIONS.write() {
            g.clear();
        }
    }
    let mut read = 0;
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address as *const c_void,
            out.as_mut_ptr().cast(),
            out.len(),
            &mut read,
        )
    };
    if ok != 0 && read == out.len() {
        if let Some((lo, hi, true, _)) = vma_of(address) {
            if end <= hi {
                if let Ok(mut g) = READ_REGIONS.try_write() {
                    g.insert(lo, hi);
                }
            }
        }
        true
    } else {
        false
    }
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

fn prot_rw(prot: u32) -> (bool, bool) {
    if prot & (PAGE_GUARD | PAGE_NOACCESS) != 0 {
        return (false, false);
    }
    let base = prot & 0xFF;
    let r = matches!(
        base,
        PAGE_READONLY
            | PAGE_READWRITE
            | PAGE_WRITECOPY
            | PAGE_EXECUTE_READ
            | PAGE_EXECUTE_READWRITE
            | PAGE_EXECUTE_WRITECOPY
    );
    let w = matches!(
        base,
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
    );
    (r, w)
}

/// Process virtual memory mappings cache: sorted disjoint `(start, end, readable, writable)`.
/// Lazily populated via O(1) `VirtualQuery(address)` on demand instead of walking the entire
/// 47-bit Windows address space on the game's script thread (which caused 200-300 ms stalls
/// every 1 s under Vodka).
pub struct Vmas {
    entries: Mutex<Vec<(usize, usize, bool, bool)>>,
}

impl Vmas {
    /// Creates an empty on-demand VMA cache (0 syscalls up front).
    pub fn read() -> Option<Self> {
        Some(Self { entries: Mutex::new(Vec::with_capacity(64)) })
    }

    fn scan_all() -> Vec<(usize, usize, bool, bool)> {
        let mut out = Vec::new();
        let mut addr: usize = 0x1_0000;
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let sz = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
        while unsafe { VirtualQuery(addr as *const c_void, &mut mbi, sz) } == sz {
            let lo = mbi.BaseAddress as usize;
            let hi = lo.saturating_add(mbi.RegionSize);
            if hi <= addr {
                break;
            }
            if mbi.State == MEM_COMMIT && lo >= 0x1_0000 {
                let (r, w) = prot_rw(mbi.Protect);
                if r {
                    out.push((lo, hi, r, w));
                }
            }
            addr = hi;
            if addr >= 0x7FFF_FFFF_0000 {
                break;
            }
        }
        out.sort_unstable_by_key(|v| v.0);
        out
    }

    pub fn of(&self, address: usize) -> Option<(usize, usize, bool, bool)> {
        if address < 0x1_0000 || address >= 0x7FFF_FFFF_0000 {
            return None;
        }
        if let Ok(entries) = self.entries.lock() {
            let i = entries.partition_point(|v| v.0 <= address);
            if let Some(&v) = i.checked_sub(1).and_then(|idx| entries.get(idx)) {
                if address < v.1 {
                    return v.2.then_some(v);
                }
            }
        }
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let sz = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
        if unsafe { VirtualQuery(address as *const c_void, &mut mbi, sz) } != sz {
            return None;
        }
        let lo = mbi.BaseAddress as usize;
        let hi = lo.saturating_add(mbi.RegionSize);
        if hi <= lo {
            return None;
        }
        let (r, w) = if mbi.State == MEM_COMMIT { prot_rw(mbi.Protect) } else { (false, false) };
        let entry = (lo, hi, r, w);
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() < 4096 {
                let i = entries.partition_point(|v| v.0 < lo);
                let dup = entries.get(i).is_some_and(|v| v.0 == lo)
                    || i.checked_sub(1).and_then(|p| entries.get(p)).is_some_and(|v| lo < v.1);
                if !dup {
                    entries.insert(i, entry);
                }
            }
        }
        r.then_some(entry)
    }
}

const SNAPSHOT_MAX_AGE_MS: u64 = 1000;
static SNAPSHOT: Mutex<Option<(Instant, Arc<Vmas>)>> = Mutex::new(None);

/// The shared snapshot, read again when it is older than `max_ms`.
/// On Windows `Vmas::of` lazily queries `VirtualQuery` on any uncached address, so newly streamed blocks are
/// discovered immediately without discarding the whole cache every 100 ms during retry passes (`max_ms == 0`
/// still forces a fresh cache for tests).
pub fn vmas_snapshot_within(max_ms: u64) -> Option<Arc<Vmas>> {
    let effective_ms = if max_ms == 0 { 0 } else { max_ms.max(SNAPSHOT_MAX_AGE_MS) };
    if let Some((at, v)) = SNAPSHOT.lock().ok().and_then(|g| g.clone()) {
        if Instant::now().duration_since(at).as_millis() < u128::from(effective_ms) {
            return Some(v);
        }
    }
    let fresh = Arc::new(Vmas::read()?);
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = Some((Instant::now(), fresh.clone()));
    }
    Some(fresh)
}

/// Tests: memory they just allocated is in the shared snapshot (the Linux backend's `read_snapshot_now`).
#[cfg(test)]
pub(crate) fn read_snapshot_now() {
    let _ = vmas_snapshot_within(0);
}

pub fn vmas_snapshot() -> Option<Arc<Vmas>> {
    let now = Instant::now();
    if let Some((at, v)) = SNAPSHOT.lock().ok().and_then(|g| g.clone()) {
        if now.duration_since(at).as_millis() < SNAPSHOT_MAX_AGE_MS as u128 {
            return Some(v);
        }
    }
    let fresh = Arc::new(Vmas::read()?);
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = Some((Instant::now(), fresh.clone()));
    }
    Some(fresh)
}

pub fn vma_of(address: usize) -> Option<(usize, usize, bool, bool)> {
    if address < 0x1_0000 {
        return None;
    }
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let sz = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
    if unsafe { VirtualQuery(address as *const c_void, &mut mbi, sz) } != sz || mbi.State != MEM_COMMIT {
        return None;
    }
    let lo = mbi.BaseAddress as usize;
    let hi = lo.saturating_add(mbi.RegionSize);
    let (r, w) = prot_rw(mbi.Protect);
    Some((lo, hi, r, w))
}

pub fn vmas(writable_only: bool) -> Vec<(usize, usize)> {
    Vmas::scan_all()
        .into_iter()
        .filter(|&(_, _, r, w)| r && (!writable_only || w))
        .map(|(lo, hi, _, _)| (lo, hi))
        .collect()
}

pub fn is_readable(address: usize, len: usize) -> bool {
    if address < 0x1_0000 || len == 0 {
        return false;
    }
    let Some((_, hi, r, _)) = vma_of(address) else {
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

pub fn write_bytes(address: usize, data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    if !is_writable(address, data.len()) {
        return false;
    }
    let mut written = 0;
    let ok = unsafe {
        WriteProcessMemory(
            GetCurrentProcess(),
            address as *mut c_void,
            data.as_ptr().cast(),
            data.len(),
            &mut written,
        )
    };
    ok != 0 && written == data.len()
}

pub fn write_bytes_in(vmas: &Vmas, address: usize, data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    let Some((_, hi, _, w)) = vmas.of(address) else {
        return false;
    };
    if !w || address.saturating_add(data.len()) > hi {
        return false;
    }
    let mut written = 0;
    let ok = unsafe {
        WriteProcessMemory(
            GetCurrentProcess(),
            address as *mut c_void,
            data.as_ptr().cast(),
            data.len(),
            &mut written,
        )
    };
    ok != 0 && written == data.len()
}

pub fn current_tid() -> u32 {
    unsafe { GetCurrentThreadId() }
}

pub fn tick_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Every range in use (committed or reserved), sorted: a fixed-address allocation fails on either.
pub fn mapped_ranges() -> Vec<(usize, usize)> {
    use windows_sys::Win32::System::Memory::MEM_FREE;
    let mut out = Vec::new();
    let mut addr: usize = 0x1_0000;
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let sz = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
    while unsafe { VirtualQuery(addr as *const c_void, &mut mbi, sz) } == sz {
        let lo = mbi.BaseAddress as usize;
        let hi = lo.saturating_add(mbi.RegionSize);
        if hi <= addr {
            break;
        }
        if mbi.State != MEM_FREE && lo >= 0x1_0000 {
            out.push((lo, hi));
        }
        addr = hi;
        if addr >= 0x7FFF_FFFF_0000 {
            break;
        }
    }
    out.sort_unstable();
    out
}

/// Commits `len` zeroed read-write bytes at exactly `at`, failing (and committing nothing) when anything is there.
pub fn alloc_fixed_rw(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{VirtualAlloc, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
    // SAFETY: a fresh anonymous commit at an address nothing owns (the call fails otherwise).
    let p = unsafe { VirtualAlloc(at as *const c_void, len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    p as usize == at
}

/// Makes `len` bytes at `at` (inside a block of ours) inaccessible, as a guard.
pub fn protect_none(at: usize, len: usize) {
    use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_NOACCESS};
    let mut old = 0u32;
    // SAFETY: the caller owns the range (a block from `alloc_fixed_rw`).
    unsafe { VirtualProtect(at as *const c_void, len, PAGE_NOACCESS, &mut old) };
}
