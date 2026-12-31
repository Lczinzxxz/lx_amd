use std::ffi::CStr;
use std::io;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::winapi;

/// The calling thread's Windows thread ID.
pub fn tid() -> u32 {
    // SAFETY: GetCurrentThreadId takes no arguments and cannot fail.
    unsafe { winapi::GetCurrentThreadId() }
}

/// Every running thread of the process passes a full barrier before this comes back.
pub fn process_barrier() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FlushProcessWriteBuffers();
    }
    // SAFETY: no arguments; cannot fail.
    unsafe { FlushProcessWriteBuffers() };
    true
}

/// Short waits (`park_timeout`, a condition variable's or a channel's timeout, the old `Sleep`) end
/// on the system timer's next tick, 15.6 ms apart unless a program asks for less. Ask for 1 ms once
/// for the whole run, and have Windows 11 keep to it while the window is covered or in the
/// background, where it otherwise ignores the request.
pub fn prepare_process_timers() {
    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetProcessInformation(
            process: winapi::HANDLE,
            class: i32,
            information: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
        fn SetPriorityClass(process: winapi::HANDLE, class: u32) -> i32;
    }
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const IGNORE_TIMER_RESOLUTION: u32 = 4;
    // Told off as well: Windows' saving of power for a program that is not in front.
    const EXECUTION_SPEED: u32 = 1;
    let state = PowerThrottling { version: 1, control_mask: IGNORE_TIMER_RESOLUTION | EXECUTION_SPEED, state_mask: 0 };
    // SAFETY: the pseudo-handle and a struct of the size passed. A Windows that does not know the
    // flag refuses the call, which then changes nothing.
    unsafe {
        winapi::timeBeginPeriod(1);
        SetProcessInformation(
            winapi::GetCurrentProcess(),
            PROCESS_POWER_THROTTLING,
            (&raw const state).cast(),
            size_of::<PowerThrottling>() as u32,
        );
        // (Test) `PENGVIN_TEST_CLASS=1`: the whole program goes a little before others.
        if std::env::var_os("PENGVIN_TEST_CLASS").is_some_and(|asked| asked == "1") {
            const ABOVE_NORMAL: u32 = 0x8000;
            SetPriorityClass(winapi::GetCurrentProcess(), ABOVE_NORMAL);
        }
    }
}

pub fn page_size() -> usize {
    static PAGE: OnceLock<usize> = OnceLock::new();
    *PAGE.get_or_init(|| {
        let mut info = winapi::SYSTEM_INFO::default();
        // SAFETY: info is a valid writable local.
        unsafe { winapi::GetSystemInfo(&mut info) };
        (info.dwPageSize as usize).max(4096)
    })
}

pub fn uid() -> u32 {
    0
}

pub fn euid() -> u32 {
    0
}

pub fn egid() -> u32 {
    0
}

/// A 1024-bit CPU mask matching `cpu::MAX_CPUS`.
pub type CpuMask = [u64; 16];

fn with_thread_handle<T>(
    tid: i32,
    access: u32,
    f: impl FnOnce(winapi::HANDLE) -> io::Result<T>,
) -> io::Result<T> {
    if tid == 0 {
        // SAFETY: pseudo-handle for current thread does not need closing.
        let h = unsafe { winapi::GetCurrentThread() };
        return f(h);
    }
    // SAFETY: opening a thread by numeric ID and closing it after `f`.
    let h = unsafe { winapi::OpenThread(access, winapi::FALSE, tid as u32) };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    let res = f(h);
    // SAFETY: handle opened above.
    unsafe { winapi::CloseHandle(h) };
    res
}

pub fn affinity(tid: i32) -> io::Result<CpuMask> {
    with_thread_handle(tid, winapi::THREAD_QUERY_LIMITED_INFORMATION, |h| {
        let mut ga = winapi::GROUP_AFFINITY::default();
        // SAFETY: ga is a valid writable local.
        if unsafe { winapi::GetThreadGroupAffinity(h, &mut ga) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut mask = [0u64; 16];
        let g = ga.Group as usize;
        if g < mask.len() {
            mask[g] = ga.Mask as u64;
        }
        Ok(mask)
    })
}

pub fn set_affinity(tid: i32, mask: &CpuMask) -> io::Result<()> {
    let Some((group, bits)) = mask.iter().enumerate().find(|&(_, &w)| w != 0) else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let ga = winapi::GROUP_AFFINITY {
        Mask: *bits as usize,
        Group: group as u16,
        Reserved: [0; 3],
    };
    with_thread_handle(tid, winapi::THREAD_SET_LIMITED_INFORMATION, |h| {
        // SAFETY: ga is a valid read-only GROUP_AFFINITY.
        if unsafe { winapi::SetThreadGroupAffinity(h, &ga, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

fn nice_to_win_priority(nice: i32) -> i32 {
    match nice {
        i32::MIN..=-15 => winapi::THREAD_PRIORITY_TIME_CRITICAL,
        -14..=-10 => winapi::THREAD_PRIORITY_HIGHEST,
        -9..=-3 => winapi::THREAD_PRIORITY_ABOVE_NORMAL,
        -2..=2 => winapi::THREAD_PRIORITY_NORMAL,
        3..=9 => winapi::THREAD_PRIORITY_BELOW_NORMAL,
        10..=14 => winapi::THREAD_PRIORITY_LOWEST,
        _ => winapi::THREAD_PRIORITY_IDLE,
    }
}

fn win_priority_to_nice(prio: i32) -> i32 {
    match prio {
        p if p >= winapi::THREAD_PRIORITY_TIME_CRITICAL => -15,
        p if p >= winapi::THREAD_PRIORITY_HIGHEST => -10,
        p if p >= winapi::THREAD_PRIORITY_ABOVE_NORMAL => -5,
        p if p <= winapi::THREAD_PRIORITY_IDLE => 19,
        p if p <= winapi::THREAD_PRIORITY_LOWEST => 10,
        p if p <= winapi::THREAD_PRIORITY_BELOW_NORMAL => 5,
        _ => 0,
    }
}

/// `tid`, or the calling thread's for 0.
fn named(tid: u32) -> u32 {
    // SAFETY: a plain call.
    if tid == 0 { unsafe { winapi::GetCurrentThreadId() } } else { tid }
}

pub fn priority(tid: u32) -> io::Result<i32> {
    if let Some(wanted) = crate::fair::wanted(named(tid)) {
        return Ok(win_priority_to_nice(wanted));
    }
    with_thread_handle(tid as i32, winapi::THREAD_QUERY_LIMITED_INFORMATION, |h| {
        // SAFETY: valid thread handle.
        let p = unsafe { winapi::GetThreadPriority(h) };
        if p == winapi::THREAD_PRIORITY_ERROR_RETURN {
            return Err(io::Error::last_os_error());
        }
        Ok(win_priority_to_nice(p))
    })
}

pub fn set_priority(tid: u32, nice: i32) -> io::Result<()> {
    // Below normal, the thread is looked after: Windows would give it nothing on a full processor.
    if crate::fair::note(named(tid), nice_to_win_priority(nice)) {
        return Ok(());
    }
    with_thread_handle(tid as i32, winapi::THREAD_SET_LIMITED_INFORMATION, |h| {
        // SAFETY: valid thread handle and Windows priority constant.
        if unsafe { winapi::SetThreadPriority(h, nice_to_win_priority(nice)) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

pub fn timer_slack() -> io::Result<u64> {
    Ok(1_000_000)
}

pub fn set_timer_slack(ns: u64) -> io::Result<()> {
    if ns <= 1_000_000 {
        // SAFETY: requests 1 ms system timer resolution for accurate frame pacing.
        unsafe { winapi::timeBeginPeriod(1) };
    }
    Ok(())
}

pub fn set_fair_slice(_tid: u32, _slice_ns: u64) -> io::Result<()> {
    Ok(())
}

pub fn set_thread_name(name: &CStr) -> io::Result<()> {
    let Some(func) = winapi::set_thread_description() else {
        return Ok(());
    };
    let text = name.to_string_lossy();
    let wide = winapi::to_wide(&text);
    // SAFETY: current thread pseudo-handle and NUL-terminated UTF-16 string.
    let hr = unsafe { func(winapi::GetCurrentThread(), wide.as_ptr()) };
    if hr < 0 {
        Err(io::Error::from_raw_os_error(hr))
    } else {
        Ok(())
    }
}

pub fn unshare_user_net() -> io::Result<()> {
    // Loopback isolation on Windows is enforced in `net` + `pengvin-win32::winsock`.
    Ok(())
}

pub fn stack() -> io::Result<Range<usize>> {
    let mut low: usize = 0;
    let mut high: usize = 0;
    // SAFETY: valid out-pointers for stack bounds.
    unsafe { winapi::GetCurrentThreadStackLimits(&mut low, &mut high) };
    if low >= high {
        return Err(io::Error::from(io::ErrorKind::Other));
    }
    Ok(low..high)
}

pub fn read_own(at: usize, into: &mut [u8]) -> io::Result<usize> {
    let mut read = 0usize;
    // SAFETY: kernel validates the source address and writes at most `into.len()` bytes.
    let ok = unsafe {
        winapi::ReadProcessMemory(
            winapi::GetCurrentProcess(),
            at as *const _,
            into.as_mut_ptr().cast(),
            into.len(),
            &mut read,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(read)
}

pub fn write_profile() {
    #[cfg(profile_generate)]
    {
        unsafe extern "C" {
            fn __llvm_profile_write_file() -> i32;
        }
        // SAFETY: the profile runtime's own entry point, linked into these builds.
        unsafe { __llvm_profile_write_file() };
    }
}

static EXIT_FLUSH: AtomicUsize = AtomicUsize::new(0);
static ATEXIT_INSTALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn atexit_flush() {
    flush_before_exit();
}

unsafe extern "C" {
    fn atexit(func: extern "C" fn()) -> i32;
}

fn install_atexit() {
    if !ATEXIT_INSTALLED.swap(true, Ordering::AcqRel) {
        // SAFETY: `atexit_flush` is a plain `extern "C" fn()`.
        unsafe { atexit(atexit_flush) };
    }
}

pub(crate) fn ensure_exit_flush() {
    install_atexit();
}

pub fn register_exit_flush(f: fn()) {
    EXIT_FLUSH.store(f as usize, Ordering::Release);
    install_atexit();
}

pub fn flush_before_exit() {
    crate::input::pad::stop_active_hid_rumble();
    let ptr = EXIT_FLUSH.load(Ordering::Acquire);
    if ptr != 0 {
        // SAFETY: `ptr` was stored from a valid `fn()` by `register_exit_flush`.
        let f: fn() = unsafe { std::mem::transmute(ptr) };
        f();
    }
}

static QUIET_CARD: AtomicUsize = AtomicUsize::new(0);

/// `f` lets the card finish and keeps new work from it; [`exit_now`] runs it, for at most two seconds.
pub fn register_card_quiet(f: fn()) {
    QUIET_CARD.store(f as usize, Ordering::Release);
}

/// A process ended with work on the card stayed in Windows' kernel for good, twice in one day (24 December 2026), with
/// its RAM, its card memory, the program's file and the save's lock.
pub fn quiet_card() {
    let f = QUIET_CARD.swap(0, Ordering::AcqRel);
    if f == 0 {
        return;
    }
    // SAFETY: stored from a valid `fn()` by `register_card_quiet`.
    let f: fn() = unsafe { std::mem::transmute(f) };
    let (done, finished) = std::sync::mpsc::channel();
    let started = std::time::Instant::now();
    let spawned = std::thread::Builder::new().name("card quiet".into()).spawn(move || {
        f();
        let _ = done.send(());
    });
    let quiet = spawned.is_ok() && finished.recv_timeout(std::time::Duration::from_secs(2)).is_ok();
    tracing::info!(quiet, ms = started.elapsed().as_millis() as u64, "the card's work before the end");
}

pub fn exit_now(code: i32) -> ! {
    crate::crash::note_exit("_exit", Some(code as u32));
    quiet_card();
    flush_before_exit();
    end_process(code as u32)
}

/// Ends the process as `_exit` does: no DLL runs its clean-up. `ExitProcess` first ends every other thread and then
/// runs those on the last one; a lock that an ended thread held ([`quiet_card`] holds the card's queues for good) is
/// then waited for without end, and Windows lets nobody end a process that is ending: the title stayed with all its
/// RAM until the PC was restarted.
pub fn end_process(code: u32) -> ! {
    write_profile();
    // On a thread of its own: another may hold stdout's lock.
    let (done, flushed) = std::sync::mpsc::channel();
    let flush = move || {
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = done.send(());
    };
    if std::thread::Builder::new().spawn(flush).is_ok() {
        let _ = flushed.recv_timeout(std::time::Duration::from_millis(500));
    }
    loop {
        // SAFETY: ends this process; it returns only when that is already under way.
        unsafe { winapi::TerminateProcess(winapi::GetCurrentProcess(), code) };
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Windows has no such limit on open files.
pub fn allow_open_files(wanted: u64) -> std::io::Result<(u64, u64)> {
    Ok((wanted, wanted))
}

/// `exit()` for the title: the log and the card's work are finished, then [`end_process`].
pub fn exit_process(code: i32) -> ! {
    quiet_card();
    flush_before_exit();
    end_process(code as u32)
}

pub fn abort_now() -> ! {
    crate::crash::note_exit("abort", None);
    flush_before_exit();
    std::process::abort()
}

/// The bytes free to this user on the disk holding `dir`, or `u64::MAX`.
pub fn disk_free(dir: &std::path::Path) -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
    }
    let path = crate::winapi::to_wide(&dir.to_string_lossy());
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path and a live out-value; the others may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    if ok == 0 { u64::MAX } else { free }
}
