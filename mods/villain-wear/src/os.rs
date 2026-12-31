//! What Villain Wear asks of the system: the process's memory map, a block at an address, the time
//! of day and the thread's name for itself.

/// One mapped range: start, end, readable, writable. A reserved range is neither.
pub type Range = (usize, usize, bool, bool);

#[cfg(unix)]
mod system {
    use super::Range;

    pub fn ranges() -> Option<Vec<Range>> {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        let mut out = Vec::new();
        for line in maps.lines() {
            let mut parts = line.split_whitespace();
            let (Some(range), Some(perms)) = (parts.next(), parts.next()) else { continue };
            let Some((lo, hi)) = range.split_once('-') else { continue };
            let (Ok(lo), Ok(hi)) = (usize::from_str_radix(lo, 16), usize::from_str_radix(hi, 16)) else { continue };
            let p = perms.as_bytes();
            out.push((lo, hi, p.first() == Some(&b'r'), p.get(1) == Some(&b'w')));
        }
        Some(out)
    }

    /// A zeroed block of `bytes` at `at` with a guard of `guard` bytes at each end, if that range is free.
    pub fn block(at: usize, bytes: usize, guard: usize) -> bool {
        // SAFETY: a new anonymous mapping, refused where anything is mapped; only its own ends are protected.
        unsafe {
            let p = libc::mmap(at as *mut libc::c_void, bytes, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE, -1, 0);
            if p == libc::MAP_FAILED {
                return false;
            }
            if p as usize != at {
                libc::munmap(p, bytes);
                return false;
            }
            if guard != 0 {
                close(at, guard);
                close(at + bytes - guard, guard);
            }
        }
        true
    }

    /// Nobody may touch `len` bytes at `at` any more.
    /// # Safety
    /// The range is the caller's own, from `block`.
    pub unsafe fn close(at: usize, len: usize) {
        // SAFETY: as above.
        unsafe { libc::mprotect(at as *mut libc::c_void, len, libc::PROT_NONE) };
    }

    /// The library `addr` is in has this export.
    pub fn export_beside(addr: usize, name: &std::ffi::CStr) -> Option<usize> {
        // SAFETY: dladdr only reads the loader's tables; RTLD_NOLOAD opens nothing new and dlclose undoes its reference.
        unsafe {
            let mut info: libc::Dl_info = std::mem::zeroed();
            if libc::dladdr(addr as *const libc::c_void, &mut info) == 0 || info.dli_fname.is_null() {
                return None;
            }
            let h = libc::dlopen(info.dli_fname, libc::RTLD_LAZY | libc::RTLD_NOLOAD);
            if h.is_null() {
                return None;
            }
            let s = libc::dlsym(h, name.as_ptr());
            libc::dlclose(h);
            (!s.is_null()).then_some(s as usize)
        }
    }

    pub fn started() -> Option<String> {
        // /proc/self/stat field 22 (starttime, clock ticks since boot); the fields after the `)` of the name start at 3
        let t = std::fs::read_to_string("/proc/self/stat").ok()?;
        let after = &t[t.rfind(')')? + 1..];
        after.split_whitespace().nth(19).map(str::to_string)
    }

    pub fn tid() -> u32 {
        // SAFETY: takes nothing and only answers.
        unsafe { libc::syscall(libc::SYS_gettid) as u32 }
    }

    /// This thread has a title thread block (`GS:` base set).
    pub fn has_title_block() -> bool {
        const ARCH_GET_GS: libc::c_int = 0x1004;
        let mut base: u64 = 0;
        // SAFETY: reads this thread's own GS base into a local.
        let ok = unsafe { libc::syscall(libc::SYS_arch_prctl, ARCH_GET_GS, &mut base as *mut u64) } == 0;
        ok && base != 0
    }

    pub fn ticks_here() {}

    /// Year, month, day, hour, minute, second here.
    pub fn local(secs: u64) -> Option<[i32; 6]> {
        let secs = secs as libc::time_t;
        // SAFETY: zeroed is a valid `tm`, and both pointers are to locals.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&secs, &mut tm).is_null() {
                return None;
            }
            tm
        };
        Some([tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec])
    }
}

#[cfg(windows)]
mod system {
    use super::Range;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    #[repr(C)]
    #[derive(Default)]
    struct Region {
        base: usize,
        allocation: usize,
        allocation_protect: u32,
        partition: u16,
        size: usize,
        state: u32,
        protect: u32,
        kind: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millis: u16,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualQuery(at: *const c_void, out: *mut Region, len: usize) -> usize;
        fn VirtualAlloc(at: *mut c_void, len: usize, kind: u32, protect: u32) -> *mut c_void;
        fn VirtualProtect(at: *mut c_void, len: usize, protect: u32, old: *mut u32) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn GetLocalTime(out: *mut SystemTime);
        fn GetModuleHandleExW(flags: u32, at: *const c_void, out: *mut *mut c_void) -> i32;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *const c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(process: *mut c_void, made: *mut u64, ended: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, out: *mut Memory, size: u32) -> i32;
    }

    const COMMITTED: u32 = 0x1000;
    const FREE: u32 = 0x1_0000;
    const NO_ACCESS: u32 = 1;
    const READ_WRITE: u32 = 4;
    const GUARDED: u32 = 0x100;

    /// The map, neighbours of one kind joined as Linux joins them: the title's memory is many views side by side.
    pub fn ranges() -> Option<Vec<Range>> {
        let (mut out, mut at) = (Vec::<Range>::new(), 0x1_0000usize);
        loop {
            let mut region = Region::default();
            // SAFETY: only asks about the address; the answer goes to a local of the size given.
            if unsafe { VirtualQuery(at as *const c_void, &mut region, size_of::<Region>()) } == 0 {
                break;
            }
            let Some(end) = region.base.checked_add(region.size).filter(|&end| end > at) else { break };
            if region.state != FREE {
                let open = region.state == COMMITTED && region.protect & GUARDED == 0;
                let protect = region.protect & 0xff;
                let writes = open && matches!(protect, 0x04 | 0x08 | 0x40 | 0x80);
                let reads = writes || open && matches!(protect, 0x02 | 0x20);
                match out.last_mut() {
                    Some(last) if last.1 == at && (last.2, last.3) == (reads, writes) => last.1 = end,
                    _ => out.push((at, end, reads, writes)),
                }
            }
            at = end;
        }
        (!out.is_empty()).then_some(out)
    }

    /// A zeroed block of `bytes` at `at` with a guard of `guard` bytes at each end, if that range is free.
    pub fn block(at: usize, bytes: usize, guard: usize) -> bool {
        // SAFETY: a new allocation, refused where anything is; only its own ends are protected.
        unsafe {
            if VirtualAlloc(at as *mut c_void, bytes, 0x3000, READ_WRITE) as usize != at {
                return false;
            }
            if guard != 0 {
                close(at, guard);
                close(at + bytes - guard, guard);
            }
        }
        true
    }

    /// Nobody may touch `len` bytes at `at` any more.
    /// # Safety
    /// The range is the caller's own, from `block`.
    pub unsafe fn close(at: usize, len: usize) {
        let mut old = 0;
        // SAFETY: as above.
        unsafe { VirtualProtect(at as *mut c_void, len, NO_ACCESS, &mut old) };
    }

    /// The library `addr` is in has this export.
    pub fn export_beside(addr: usize, name: &std::ffi::CStr) -> Option<usize> {
        const BY_ADDRESS_UNCOUNTED: u32 = 4 | 2;
        let mut module = std::ptr::null_mut();
        // SAFETY: looks the address up among the loaded libraries and takes no reference; a name in a loaded library.
        let at = unsafe {
            if GetModuleHandleExW(BY_ADDRESS_UNCOUNTED, addr as *const c_void, &mut module) == 0 {
                return None;
            }
            GetProcAddress(module, name.as_ptr().cast())
        } as usize;
        (at != 0).then_some(at)
    }

    /// (Made, ended, in the kernel, outside it), in 100 ns.
    fn times() -> Option<[u64; 4]> {
        let mut t = [0u64; 4];
        let [a, b, c, d] = &mut t;
        // SAFETY: this process, and a local of 8 bytes for each answer (FILETIME is two halves of one).
        (unsafe { GetProcessTimes(GetCurrentProcess(), a, b, c, d) } != 0).then_some(t)
    }

    pub fn started() -> Option<String> {
        times().map(|t| format!("{:016X}", t[0]))
    }

    pub fn cpu_time_us() -> Option<u64> {
        times().map(|t| (t[2] + t[3]) / 10)
    }

    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        size: u32,
        faults: u32,
        peak_working: usize,
        working: usize,
        rest: [usize; 6],
    }

    pub fn rss_bytes() -> Option<u64> {
        let mut m = Memory { size: size_of::<Memory>() as u32, ..Default::default() };
        // SAFETY: this process, and a local of the size given.
        (unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.size) } != 0).then_some(m.working as u64)
    }

    pub fn tid() -> u32 {
        // SAFETY: takes nothing and only answers.
        unsafe { GetCurrentThreadId() }
    }

    /// The thread the host ticks mods on, which is the title's script thread. Every Windows thread has a
    /// `GS:` base, so that says nothing here.
    static TICKS: AtomicU32 = AtomicU32::new(0);

    pub fn ticks_here() {
        TICKS.store(tid(), Relaxed);
    }

    pub fn has_title_block() -> bool {
        TICKS.load(Relaxed) == tid()
    }

    /// Year, month, day, hour, minute, second here, of now.
    pub fn local(_secs: u64) -> Option<[i32; 6]> {
        let mut now = SystemTime::default();
        // SAFETY: fills the local it is given.
        unsafe { GetLocalTime(&mut now) };
        Some([now.year, now.month, now.day, now.hour, now.minute, now.second].map(i32::from))
    }
}

pub use system::*;
