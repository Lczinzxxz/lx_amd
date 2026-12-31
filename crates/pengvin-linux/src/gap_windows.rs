//! Other threads wait a moment for new memory while an address of the title's is free for the driver to map at.
//!
//! Card memory comes to lie where the title wants it by letting go of the reservation there and holding every other
//! stretch with room, for a few milliseconds. A thread that asks Windows for memory "anywhere" in that moment got the
//! title's address (5 of 468 starts, three of them crashed). So the calls of this process that ask for that are held
//! until the driver is done, for at most [`LONGEST`]: a thread that waits with a lock the mapping needs costs that much,
//! never a deadlock. What the graphics kernel maps by itself goes past this.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::winapi;

const LONGEST: Duration = Duration::from_millis(40);

/// The thread whose mapping leaves an address free; 0 for none.
static MAPPING: AtomicU32 = AtomicU32::new(0);
static WAITED: AtomicUsize = AtomicUsize::new(0);
static GAVE_UP: AtomicUsize = AtomicUsize::new(0);
/// Calls of other threads under way that Windows chooses an address for.
static UNDER_WAY: AtomicUsize = AtomicUsize::new(0);
/// The copies of the calls as Windows has them.
static KEPT: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// Our driver's two calls around the same moment: what it asks the graphics kernel for goes past the four calls held here.
static DRIVER: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// # Safety
/// Both are functions of the C calling convention without arguments or result, in a library that stays loaded.
pub unsafe fn driver(open: usize, close: usize) {
    DRIVER[1].store(close, Ordering::Relaxed);
    DRIVER[0].store(open, Ordering::Release);
}

fn tell_driver(what: usize) {
    if DRIVER[0].load(Ordering::Acquire) != 0 {
        // SAFETY: as promised to [`driver`].
        unsafe { std::mem::transmute::<usize, extern "C" fn()>(DRIVER[what].load(Ordering::Relaxed))() };
    }
}

/// The address is free while this lives.
pub(crate) struct Gap(bool);

impl Gap {
    pub(crate) fn open() -> Gap {
        // SAFETY: a plain call.
        let me = unsafe { winapi::GetCurrentThreadId() };
        // The driver's requests under way are waited for first, while the others still get theirs.
        let first = MAPPING.load(Ordering::SeqCst) == 0;
        if first {
            tell_driver(0);
        }
        let ours = MAPPING.compare_exchange(0, me, Ordering::SeqCst, Ordering::SeqCst).is_ok();
        if first && !ours {
            tell_driver(1);
        }
        // One that had looked just before is let end: the address is still taken.
        let started = Instant::now();
        while ours && UNDER_WAY.load(Ordering::SeqCst) != 0 && started.elapsed() < LONGEST {
            std::thread::yield_now();
        }
        Gap(ours)
    }
}

impl Drop for Gap {
    fn drop(&mut self) {
        if self.0 {
            MAPPING.store(0, Ordering::SeqCst);
            tell_driver(1);
        }
    }
}

/// How many calls waited, and how many of them for all of [`LONGEST`].
pub(crate) fn waits() -> (usize, usize) {
    (WAITED.load(Ordering::Relaxed), GAVE_UP.load(Ordering::Relaxed))
}

/// Allocates nothing and takes no lock.
fn wait() {
    let mapping = MAPPING.load(Ordering::SeqCst);
    // SAFETY: a plain call.
    if mapping == 0 || mapping == unsafe { winapi::GetCurrentThreadId() } {
        return;
    }
    WAITED.fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    while MAPPING.load(Ordering::SeqCst) != 0 {
        if started.elapsed() >= LONGEST {
            GAVE_UP.fetch_add(1, Ordering::Relaxed);
            return;
        }
        std::thread::yield_now();
    }
}

/// Around a call that Windows chooses an address for: none is under way while an address of the title's is free.
fn around<R>(call: impl FnOnce() -> R) -> R {
    UNDER_WAY.fetch_add(1, Ordering::SeqCst);
    if MAPPING.load(Ordering::SeqCst) != 0 {
        UNDER_WAY.fetch_sub(1, Ordering::SeqCst);
        wait();
        UNDER_WAY.fetch_add(1, Ordering::SeqCst);
    }
    let result = call();
    UNDER_WAY.fetch_sub(1, Ordering::SeqCst);
    result
}

/// Whether the caller leaves the address to Windows.
unsafe fn anywhere(base: *const usize) -> bool {
    // SAFETY: the caller's own pointer, which Windows reads next.
    !base.is_null() && unsafe { base.read_unaligned() } == 0
}


macro_rules! held {
    ($name:ident, $at:literal, $base:ident, ($($arg:ident: $of:ty),*)) => {
        #[allow(clippy::too_many_arguments)]
        unsafe extern "system" fn $name($($arg: $of),*) -> i32 {
            // SAFETY: Windows' own copy of the call with the arguments it was given.
            unsafe {
                let call: unsafe extern "system" fn($($of),*) -> i32 = std::mem::transmute(KEPT[$at].load(Ordering::Acquire));
                if anywhere($base) { around(|| call($($arg),*)) } else { call($($arg),*) }
            }
        }
    };
}

held!(allocate, 0, base, (process: isize, base: *mut usize, zero: usize, bytes: *mut usize, kind: u32, protect: u32));
held!(allocate_ex, 1, base, (process: isize, base: *mut usize, bytes: *mut usize, kind: u32, protect: u32, more: *mut c_void, count: u32));
held!(map, 2, base, (section: isize, process: isize, base: *mut usize, zero: usize, commit: usize, offset: *mut i64, bytes: *mut usize, inherit: u32, kind: u32, protect: u32));
held!(map_ex, 3, base, (section: isize, process: isize, base: *mut usize, offset: *mut i64, bytes: *mut usize, kind: u32, protect: u32, more: *mut c_void, count: u32));

/// A new thread: the kernel finds the address of its stack by itself (2 MiB of one took the title's place).
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn thread(
    out: *mut isize, access: u32, more: *mut c_void, process: isize, start: *mut c_void, argument: *mut c_void, flags: u32,
    zero: usize, stack: usize, most: usize, list: *mut c_void,
) -> i32 {
    // SAFETY: Windows' own copy of the call with the arguments it was given.
    unsafe {
        let call: unsafe extern "system" fn(*mut isize, u32, *mut c_void, isize, *mut c_void, *mut c_void, u32, usize, usize, usize, *mut c_void) -> i32 =
            std::mem::transmute(KEPT[4].load(Ordering::Acquire));
        around(|| call(out, access, more, process, start, argument, flags, zero, stack, most, list))
    }
}

/// The start of each of Windows' system calls: `mov r10, rcx; mov eax, <number>; test byte ptr [7FFE0308h], 1`.
fn number(code: &[u8; 16]) -> Option<u32> {
    let known = code[..4] == [0x4C, 0x8B, 0xD1, 0xB8] && code[8..] == [0xF6, 0x04, 0x25, 0x08, 0x03, 0xFE, 0x7F, 0x01];
    known.then(|| u32::from_le_bytes([code[4], code[5], code[6], code[7]]))
}

/// Puts the wait in front of the five calls, before the program has many threads. A call that something else changed
/// already is left alone. (Test) `PENGVIN_TEST_GAP=0` leaves all as they are.
pub fn guard() {
    if std::env::var_os("PENGVIN_TEST_GAP").is_some_and(|asked| asked == "0") {
        return;
    }
    let calls: [(&std::ffi::CStr, usize); 5] = [
        (c"NtAllocateVirtualMemory", allocate as *const () as usize),
        (c"NtAllocateVirtualMemoryEx", allocate_ex as *const () as usize),
        (c"NtMapViewOfSection", map as *const () as usize),
        (c"NtMapViewOfSectionEx", map_ex as *const () as usize),
        (c"NtCreateThreadEx", thread as *const () as usize),
    ];
    const EXECUTE_READ_WRITE: u32 = 0x40;
    // SAFETY: the code read and written lies in ntdll's own calls, whose first 16 bytes are compared before; the copies
    // are whole before a call leads to them.
    unsafe {
        let ntdll = winapi::GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        let page = winapi::VirtualAlloc(std::ptr::null_mut(), 4096, winapi::MEM_RESERVE | winapi::MEM_COMMIT, EXECUTE_READ_WRITE).cast::<u8>();
        if ntdll.is_null() || page.is_null() {
            return;
        }
        for (at, (name, ours)) in calls.into_iter().enumerate() {
            let there = winapi::GetProcAddress(ntdll, name.as_ptr().cast()) as *mut u8;
            if there.is_null() {
                continue;
            }
            let Some(number) = number(&there.cast::<[u8; 16]>().read_unaligned()) else { continue };
            let copy = page.add(at * 32);
            let [a, b, c, d] = number.to_le_bytes();
            // mov r10, rcx; mov eax, number; syscall; ret
            copy.cast::<[u8; 11]>().write_unaligned([0x4C, 0x8B, 0xD1, 0xB8, a, b, c, d, 0x0F, 0x05, 0xC3]);
            KEPT[at].store(copy as usize, Ordering::Release);
            let mut before = 0;
            if winapi::VirtualProtect(there.cast(), 16, EXECUTE_READ_WRITE, &mut before) == 0 {
                continue;
            }
            // mov rax, ours; jmp rax
            let mut jump = [0x48, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xE0];
            jump[2..10].copy_from_slice(&ours.to_le_bytes());
            there.cast::<[u8; 12]>().write_unaligned(jump);
            winapi::VirtualProtect(there.cast(), 16, before, &mut before);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_wait_and_the_mapping_thread_does_not() {
        guard();
        assert!(KEPT.iter().all(|kept| kept.load(Ordering::Relaxed) != 0), "all four calls are known");
        let take = || unsafe {
            let started = Instant::now();
            let at = winapi::VirtualAlloc(std::ptr::null_mut(), 1 << 20, winapi::MEM_RESERVE, winapi::PAGE_NOACCESS);
            assert!(!at.is_null());
            winapi::VirtualFree(at, 0, winapi::MEM_RELEASE);
            started.elapsed()
        };
        assert!(take() < Duration::from_millis(5));
        let gap = Gap::open();
        assert!(take() < Duration::from_millis(5));
        let other = std::thread::spawn(take);
        std::thread::sleep(Duration::from_millis(12));
        drop(gap);
        let waited = other.join().unwrap();
        assert!(waited >= Duration::from_millis(5) && waited < LONGEST, "{waited:?}");
        // Never longer than the most.
        let _gap = Gap::open();
        let waited = std::thread::spawn(take).join().unwrap();
        assert!(waited >= LONGEST / 2 && waited < LONGEST * 3, "{waited:?}");
    }
}
