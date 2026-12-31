//! Windows: the title's memory in pages of 2 MiB, as Linux gives it (`MADV_HUGEPAGE`, `um/dense.rs`): a look into memory
//! whose page the processor has forgotten costs a walk, and 4 KiB pages are far more than it remembers. Windows gives them
//! only to accounts with the right "Lock pages in memory"; without it nothing changes.
//!
//! A large page has one access, is not watched and is given back whole ([`small_parts`] is the rest of a range).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use crate::winapi;

pub const LARGE: usize = 2 << 20;
const MEM_LARGE_PAGES: u32 = 0x2000_0000;

/// Private memory of the title in large pages, by address, each an allocation of its own.
static BLOCKS: RwLock<BTreeSet<usize>> = RwLock::new(BTreeSet::new());
static ANY: AtomicBool = AtomicBool::new(false);

fn right() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(take_right)
}

fn asked(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v != "0")
}

fn blocks_in(range: &Range<usize>) -> Vec<usize> {
    if !ANY.load(Ordering::Acquire) {
        return Vec::new();
    }
    let from = range.start.saturating_sub(LARGE - 1);
    BLOCKS.read().unwrap_or_else(|e| e.into_inner()).range(from..range.end).copied().collect()
}

/// Makes the whole large pages of `range` that hold nothing yet, a part of a placeholder. Whether `range` has any now.
pub(super) fn take(range: Range<usize>, make: bool) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static NONE_LEFT: AtomicBool = AtomicBool::new(false);
    let mut at = range.start.next_multiple_of(LARGE);
    if make && at + LARGE <= range.end && *ON.get_or_init(|| asked("PENGVIN_TEST_LARGE_PRIVATE") && right()) && let Some(alloc) = winapi::virtual_alloc2() {
        while at + LARGE <= range.end && !NONE_LEFT.load(Ordering::Relaxed) {
            let place = at as *mut c_void;
            let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
            // SAFETY: asks about an address; then cuts and fills a placeholder of ours, under the table's lock.
            let made = unsafe {
                winapi::VirtualQuery(place, &mut info, size_of_val(&info));
                if info.State == winapi::MEM_RESERVE && info.BaseAddress as usize + info.RegionSize >= at + LARGE {
                    winapi::VirtualFree(place, LARGE, winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER);
                    let pages = winapi::MEM_RESERVE | winapi::MEM_COMMIT | winapi::MEM_REPLACE_PLACEHOLDER | MEM_LARGE_PAGES;
                    Some(!alloc(winapi::GetCurrentProcess(), place, LARGE, pages, winapi::PAGE_READWRITE, std::ptr::null_mut(), 0).is_null())
                } else {
                    None
                }
            };
            match made {
                Some(true) => {
                    BLOCKS.write().unwrap_or_else(|e| e.into_inner()).insert(at);
                    ANY.store(true, Ordering::Release);
                    let given = GIVEN.fetch_add(LARGE as u64, Ordering::Relaxed) + LARGE as u64;
                    if given % (256 << 20) == 0 {
                        tracing::info!(in_all_mb = given >> 20, "large pages: the title's private memory");
                    }
                }
                Some(false) => {
                    tracing::warn!(error = %std::io::Error::last_os_error(), "large pages: no more for private memory");
                    NONE_LEFT.store(true, Ordering::Relaxed);
                }
                None => {}
            }
            at += LARGE;
        }
    }
    !blocks_in(&range).is_empty()
}

/// Empties `range`: whole large pages go back to Windows and leave placeholders, parts of one are cleared and stay. What
/// is left to give back.
pub(super) fn give_back(range: Range<usize>) -> Vec<Range<usize>> {
    let left = small_parts(range.clone());
    for block in blocks_in(&range) {
        if range.start <= block && block + LARGE <= range.end {
            // SAFETY: an allocation of ours that the title gives back.
            if unsafe { winapi::VirtualFree(block as *mut c_void, LARGE, winapi::MEM_RELEASE | winapi::MEM_PRESERVE_PLACEHOLDER) } != 0 {
                BLOCKS.write().unwrap_or_else(|e| e.into_inner()).remove(&block);
                continue;
            }
        }
        let (from, to) = (range.start.max(block), range.end.min(block + LARGE));
        // SAFETY: committed memory of ours whose contents the title gives up.
        unsafe { std::ptr::write_bytes(from as *mut u8, 0, to - from) };
    }
    left
}

/// After `range` was freed.
pub(super) fn let_go(range: Range<usize>) {
    let blocks = blocks_in(&range);
    if !blocks.is_empty() {
        let mut held = BLOCKS.write().unwrap_or_else(|e| e.into_inner());
        blocks.iter().for_each(|block| _ = held.remove(block));
    }
}

/// The parts of `range` that lie in no large page of private memory.
pub(super) fn small_parts(range: Range<usize>) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut from = range.start;
    for block in blocks_in(&range) {
        if from < block {
            parts.push(from..block);
        }
        from = from.max(block + LARGE);
    }
    if from < range.end {
        parts.push(from..range.end);
    }
    parts
}

static ANY_SECTION: AtomicBool = AtomicBool::new(false);
static SECTIONS: RwLock<Vec<usize>> = RwLock::new(Vec::new());

/// What a view of `len` bytes of `section` from `offset` at `at` is asked for with: large pages where all of it is whole ones.
/// Such a view has one access for each large page.
pub fn view(section: crate::BackingHandle, at: usize, offset: u64, len: usize) -> u32 {
    let whole = (at as u64 | offset | len as u64) % LARGE as u64 == 0;
    if whole && any() && SECTIONS.read().unwrap_or_else(|e| e.into_inner()).contains(&(section as usize)) { MEM_LARGE_PAGES } else { 0 }
}

/// A large view at the title's addresses.
#[derive(Clone, Copy)]
struct View {
    end: usize,
    section: usize,
    offset: u64,
}

/// By start. Held while such a view is taken away or shown anew, so that only one of the two happens to it.
static VIEWS: Mutex<BTreeMap<usize, View>> = Mutex::new(BTreeMap::new());

pub(super) fn shown(section: crate::BackingHandle, at: usize, offset: u64, bytes: usize) {
    let view = View { end: at + bytes, section: section as usize, offset };
    VIEWS.lock().unwrap_or_else(|e| e.into_inner()).insert(at, view);
    static SHOWN: AtomicU64 = AtomicU64::new(0);
    let all = SHOWN.fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64;
    if all % (512 << 20) == 0 {
        tracing::info!(in_all_mb = all >> 20, "large pages: shown at the title's addresses");
    }
}

/// Runs `change`, which takes the view at `at` away.
pub(super) fn gone<R>(at: usize, change: impl FnOnce() -> R) -> R {
    let mut views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    views.remove(&at);
    change()
}

/// The view shown anew just now, and how many were.
static MOVING: AtomicUsize = AtomicUsize::new(0);
static MOVED: AtomicU64 = AtomicU64::new(0);

/// Shows the large view that holds `at` in ordinary pages from now on: a page of it is to be guarded. `show` maps a
/// section from an offset at an address that a placeholder of that size takes. False where `at` lies in no large view, or
/// where `busy` says that its addresses are with the kernel now.
pub(super) fn to_small(at: usize, busy: impl Fn(Range<usize>) -> bool, show: impl FnOnce(usize, usize, u64, usize) -> bool) -> bool {
    let mut views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((&start, &view)) = views.range(..=at).next_back().filter(|(_, view)| at < view.end) else {
        return false;
    };
    if busy(start..view.end) {
        return false;
    }
    MOVED.fetch_add(1, Ordering::SeqCst);
    MOVING.store(start | 1, Ordering::SeqCst);
    let done = show(view.section, start, view.offset, view.end - start);
    views.remove(&start);
    MOVING.store(0, Ordering::SeqCst);
    drop(views);
    let moved = MOVED.load(Ordering::Relaxed);
    if !done || moved.is_power_of_two() {
        tracing::info!(done, moved, at = format_args!("{start:#x}"), mb = (view.end - start) >> 20, "large pages: a view with a guarded page is shown in ordinary ones");
    }
    done
}

/// A thread met no memory at `at`. True once it may try again: the address was between two views.
pub(crate) fn met_a_gap(at: usize, write: bool) -> bool {
    if MOVED.load(Ordering::SeqCst) == 0 {
        return false;
    }
    let mut waited = false;
    loop {
        let moving = MOVING.load(Ordering::SeqCst) & !1;
        if moving == 0 || at < moving {
            break;
        }
        waited = true;
        std::hint::spin_loop();
    }
    let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: asks about an address.
    unsafe { winapi::VirtualQuery(at as *const c_void, &mut info, size_of_val(&info)) };
    let open = info.State == winapi::MEM_COMMIT
        && (info.Protect == winapi::PAGE_READWRITE || !write && info.Protect == winapi::PAGE_READONLY);
    static MET: AtomicU64 = AtomicU64::new(0);
    if open && MET.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(waited, "large pages: a thread met a view between two kinds of pages and went on");
    }
    open
}

/// Whether sections of large pages are asked for.
pub(super) fn heaps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked("PENGVIN_TEST_LARGE_HEAP") && right())
}

pub fn any() -> bool {
    ANY_SECTION.load(Ordering::Relaxed)
}

/// Views of `section` are to be watched for writes: shown in ordinary pages from now on.
pub fn watched(section: crate::BackingHandle) {
    closed(section);
}

pub fn closed(section: crate::BackingHandle) {
    let mut sections = SECTIONS.write().unwrap_or_else(|e| e.into_inner());
    sections.retain(|&s| s != section as usize);
}

/// A section of `bytes`, whole large pages, that no file backs. Only views asked for with [`view`]'s flag show them so;
/// other views show them as 4 KiB pages, which may be watched and cut [measured, `win/large.c`]. `None` where Windows gives none; ordinary pages do then.
pub fn section(bytes: u64) -> Option<winapi::HANDLE> {
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static CHUNKS: OnceLock<bool> = OnceLock::new();
    // The chunks of 256 MiB hold half of what the title reads, and a few blocks the feed watches [measured 27 Dec].
    let chunks = || *CHUNKS.get_or_init(|| std::env::var("PENGVIN_TEST_LARGE_HEAP").is_ok_and(|v| v == "2"));
    if bytes < LARGE as u64 || !heaps() || bytes == 256 << 20 && !chunks() {
        return None;
    }
    let whole = bytes.next_multiple_of(LARGE as u64);
    // SAFETY: no file, no name: memory only this process has.
    let made = unsafe {
        winapi::CreateFileMappingW(
            winapi::INVALID_HANDLE_VALUE,
            std::ptr::null_mut(),
            winapi::PAGE_READWRITE | winapi::SEC_COMMIT | winapi::SEC_LARGE_PAGES,
            (whole >> 32) as u32,
            whole as u32,
            std::ptr::null(),
        )
    };
    if made.is_null() {
        tracing::warn!(mb = bytes >> 20, error = %std::io::Error::last_os_error(), "large pages: none for this section");
        return None;
    }
    let given = GIVEN.fetch_add(whole, Ordering::Relaxed) + whole;
    tracing::info!(section = made as usize, mb = whole >> 20, in_all_mb = given >> 20, "large pages: a section of title memory");
    SECTIONS.write().unwrap_or_else(|e| e.into_inner()).push(made as usize);
    ANY_SECTION.store(true, Ordering::Relaxed);
    Some(made)
}

fn take_right() -> bool {
    #[repr(C)]
    struct Privileges {
        count: u32,
        id: [u32; 2],
        attributes: u32,
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn LookupPrivilegeValueW(system: *const u16, name: *const u16, id: *mut [u32; 2]) -> i32;
        fn AdjustTokenPrivileges(
            token: *mut c_void,
            disable: i32,
            new: *const Privileges,
            bytes: u32,
            old: *mut c_void,
            needed: *mut u32,
        ) -> i32;
    }
    const ADJUST: u32 = 0x20;
    const ENABLED: u32 = 2;
    let name = winapi::to_wide("SeLockMemoryPrivilege");
    let mut token = std::ptr::null_mut();
    let mut asked = Privileges { count: 1, id: [0; 2], attributes: ENABLED };
    // SAFETY: structures of their sizes; the token is closed again. An account without the right gets a success with
    // ERROR_NOT_ALL_ASSIGNED as the last error.
    unsafe {
        if OpenProcessToken(winapi::GetCurrentProcess(), ADJUST, &mut token) == 0 {
            return false;
        }
        let got = LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut asked.id) != 0
            && AdjustTokenPrivileges(token, 0, &asked, 0, std::ptr::null_mut(), std::ptr::null_mut()) != 0
            && winapi::GetLastError() == 0;
        winapi::CloseHandle(token);
        got
    }
}
