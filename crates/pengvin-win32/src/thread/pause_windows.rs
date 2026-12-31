//! Patches written while every other title thread is stopped, as `pause.rs` does with signals on
//! Linux: here the system suspends each thread and tells where it stands. A title thread that
//! starts meanwhile waits before it runs anything ([`pengvin_linux::thread::hold_title_starts`]).
//! While the threads are stopped the writer allocates nothing and takes no lock: a stopped thread
//! may hold any.

use std::ops::Range;

use pengvin_linux::thread::Info;
use pengvin_linux::winapi;
use pengvin_probe::Mutex;

/// One patch, lent for the call.
#[derive(Clone, Copy, Debug)]
pub struct Patch<'a> {
    pub at: usize,
    /// What the site must hold, as long as `bytes`.
    pub expected: Option<&'a [u8]>,
    pub bytes: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No patches, an empty or wrapping one, an expected of another length, or a page not mapped.
    Invalid,
    /// An expected differs from what its site holds; nothing was written.
    Mismatch,
    /// A thread was inside a patch at every stop, or a thread could not be stopped.
    Busy,
    /// A page refused write access; nothing was written.
    Failed,
}

/// One pause at a time: a second caller waits here.
static ONE: Mutex<()> = Mutex::new(());

/// A patch, copied before the threads stop.
struct Site {
    window: Range<usize>,
    expected: Option<Vec<u8>>,
    bytes: Vec<u8>,
    previous: Vec<u8>,
}

enum Once {
    Written { left_writable: bool },
    Inside,
    Refused(Refused),
}

/// A thread the pause stops, by a handle of the system's; closed when it drops.
struct Stop {
    thread: winapi::HANDLE,
    suspended: bool,
}

impl Drop for Stop {
    fn drop(&mut self) {
        // SAFETY: the handle this was made with.
        unsafe { winapi::CloseHandle(self.thread) };
    }
}

/// Writes every patch, in order, with every other title thread stopped, and gives back what each
/// site held. While a stopped thread is inside a patch's bytes the threads go on, the caller
/// yields and stops them again: `attempts` stops in all, at least one. Pages keep their
/// protection.
///
/// # Safety
/// Every patch is code or data the caller may rewrite: what the title finds there afterwards is
/// what it runs.
pub unsafe fn patch_paused(patches: &[Patch<'_>], attempts: u32) -> Result<Vec<Vec<u8>>, Refused> {
    let me = pengvin_linux::thread::tid();
    // SAFETY: the caller's contract.
    unsafe { patch_stopping(patches, attempts, |info| info.tid != me && info.class.runs_title()) }
}

/// [`patch_paused`], stopping the registered threads `stops` picks.
unsafe fn patch_stopping(
    patches: &[Patch<'_>],
    attempts: u32,
    stops: impl Fn(&Info) -> bool,
) -> Result<Vec<Vec<u8>>, Refused> {
    let page = pengvin_linux::mem::page_size();
    let mut sites = Vec::with_capacity(patches.len());
    for patch in patches {
        let len = patch.bytes.len();
        let window = patch.at..patch.at.checked_add(len).ok_or(Refused::Invalid)?;
        if window.end.checked_next_multiple_of(page).is_none()
            || len == 0
            || patch.at == 0
            || patch.expected.is_some_and(|expected| expected.len() != len)
        {
            return Err(Refused::Invalid);
        }
        sites.push(Site {
            window,
            expected: patch.expected.map(<[u8]>::to_vec),
            bytes: patch.bytes.to_vec(),
            previous: vec![0; len],
        });
    }
    if sites.is_empty() {
        return Err(Refused::Invalid);
    }
    let pages = pages_of(&sites);
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for attempt in 0..attempts.max(1) {
        if attempt > 0 {
            std::thread::yield_now();
        }
        // Held so no protection changes through the table between the look and the write.
        let once = pengvin_linux::mem::with_table_held(|| {
            // SAFETY: the caller's contract.
            unsafe { stopped_once(&mut sites, &pages, &stops) }
        });
        match once {
            Once::Inside => {}
            Once::Written { left_writable } => {
                if left_writable {
                    tracing::warn!(?pages, "patch_paused: a page's protection could not be put back; it is left writable");
                }
                return Ok(sites.into_iter().map(|site| site.previous).collect());
            }
            Once::Refused(why) => return Err(why),
        }
    }
    Err(Refused::Busy)
}

/// The whole pages under the sites, overlapping ones merged.
fn pages_of(sites: &[Site]) -> Vec<Range<usize>> {
    let page = pengvin_linux::mem::page_size();
    let mut pages: Vec<Range<usize>> = sites
        .iter()
        .map(|site| site.window.start & !(page - 1)..site.window.end.next_multiple_of(page))
        .collect();
    pages.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(pages.len());
    for range in pages {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// One stop: the threads stopped, the patches written unless a thread is inside one.
unsafe fn stopped_once(sites: &mut [Site], pages: &[Range<usize>], stops: &impl Fn(&Info) -> bool) -> Once {
    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const THREAD_GET_CONTEXT: u32 = 0x0008;
    let mut parts = Vec::new();
    for range in pages {
        match pengvin_linux::mem::kernel_protections(range) {
            Ok(found) => parts.extend(found),
            Err(_) => return Once::Refused(Refused::Invalid),
        }
    }
    pengvin_linux::thread::hold_title_starts();
    let mut list: Vec<Stop> = pengvin_linux::thread::live()
        .filter(stops)
        .filter_map(|info| {
            // SAFETY: opens a thread of our own process; one that is gone gives null.
            let thread = unsafe {
                winapi::OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT, 0, info.tid)
            };
            (!thread.is_null()).then_some(Stop { thread, suspended: false })
        })
        .collect();
    // SAFETY: nothing between the first suspend and the last resume allocates or locks; the
    // caller's contract for the sites.
    let once = unsafe {
        for stop in &mut list {
            stop.suspended = winapi::SuspendThread(stop.thread) != u32::MAX;
        }
        let once = write_stopped(sites, &parts, &list);
        for stop in &mut list {
            if stop.suspended {
                winapi::ResumeThread(stop.thread);
            }
        }
        once
    };
    pengvin_linux::thread::release_title_starts();
    once
}

fn reprotect(range: &Range<usize>, protection: u32) -> bool {
    let mut old = 0u32;
    // SAFETY: a mapped range of whole pages; a protection change invalidates no reference.
    unsafe {
        winapi::VirtualProtect(range.start as *mut std::ffi::c_void, range.len(), protection, &mut old) != 0
    }
}

/// With every thread stopped: allocates nothing and takes no lock.
///
/// # Safety
/// The sites are the caller's to rewrite; `parts` covers their pages.
unsafe fn write_stopped(sites: &mut [Site], parts: &[(Range<usize>, i32)], list: &[Stop]) -> Once {
    const CONTEXT_CONTROL: u32 = 0x0010_0001;
    for stop in list.iter().filter(|stop| stop.suspended) {
        // SAFETY: plain data, filled in by the call below.
        let mut context: winapi::CONTEXT = unsafe { std::mem::zeroed() };
        context.ContextFlags = CONTEXT_CONTROL;
        // The suspend is only asked for until the context has been read. A thread that has ended
        // meanwhile has none, and runs nothing.
        // SAFETY: a thread suspended above, and a context of ours.
        if unsafe { winapi::GetThreadContext(stop.thread, &mut context) } == 0 {
            continue;
        }
        if sites.iter().any(|site| site.window.contains(&(context.Rip as usize))) {
            return Once::Inside;
        }
    }
    for (opened, (range, _)) in parts.iter().enumerate() {
        if !reprotect(range, winapi::PAGE_EXECUTE_READWRITE) {
            for (range, protection) in &parts[..opened] {
                reprotect(range, *protection as u32);
            }
            return Once::Refused(Refused::Failed);
        }
    }
    // SAFETY: every site is mapped, readable and writable now, and nothing else runs over it.
    let matched = sites.iter().all(|site| {
        site.expected
            .as_deref()
            .is_none_or(|expected| unsafe { site_bytes(&site.window) } == expected)
    });
    if matched {
        for site in sites.iter_mut() {
            // SAFETY: as above.
            let bytes = unsafe { site_bytes(&site.window) };
            site.previous.copy_from_slice(bytes);
            bytes.copy_from_slice(&site.bytes);
            // SAFETY: the bytes just written.
            unsafe {
                winapi::FlushInstructionCache(
                    winapi::GetCurrentProcess(),
                    site.window.start as *const std::ffi::c_void,
                    site.window.len(),
                );
            }
        }
    }
    let mut left_writable = false;
    for (range, protection) in parts {
        left_writable |= !reprotect(range, *protection as u32);
    }
    if matched {
        Once::Written { left_writable }
    } else {
        Once::Refused(Refused::Mismatch)
    }
}

/// # Safety
/// `window` is mapped, readable and writable, and nothing else uses it while the slice lives.
unsafe fn site_bytes<'a>(window: &Range<usize>) -> &'a mut [u8] {
    // SAFETY: the caller's contract.
    unsafe { std::slice::from_raw_parts_mut(window.start as *mut u8, window.len()) }
}
