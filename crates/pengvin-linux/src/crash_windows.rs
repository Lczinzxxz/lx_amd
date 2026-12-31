use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::winapi;

static LOG_PENDING_FLAG: std::sync::OnceLock<&'static AtomicBool> = std::sync::OnceLock::new();
static LOG_PENDING_BYTES: std::sync::OnceLock<&'static AtomicUsize> = std::sync::OnceLock::new();

pub fn register_log_pending(flag: &'static AtomicBool, queued_bytes: &'static AtomicUsize) {
    let _ = LOG_PENDING_FLAG.set(flag);
    let _ = LOG_PENDING_BYTES.set(queued_bytes);
}

pub fn install(_log_path: Option<&Path>) -> Result<(), String> {
    crate::fault::register(
        crate::fault::Order::Crash,
        &[
            winapi::EXCEPTION_ACCESS_VIOLATION,
            winapi::EXCEPTION_ILLEGAL_INSTRUCTION,
        ],
        note_exception,
    )
}

// Resolve names before the title runs. Calling into the loader from VEH
// could block on a loader lock already held by the interrupted thread.
static MODULES: std::sync::OnceLock<Vec<(usize, String)>> = std::sync::OnceLock::new();

// The native CRT can abort without going through a title exit API or VEH.
// Return to the CRT after recording the stack so it still terminates as usual.
extern "C" fn note_abort(_signal: libc::c_int) {
    note_exit("SIGABRT", None);
}

pub fn snapshot_modules() {
    MODULES.get_or_init(|| {
        // SAFETY: this static callback uses the CRT signal ABI. Preserve any
        // existing handler or explicit ignore disposition.
        unsafe {
            let previous = libc::signal(libc::SIGABRT, note_abort as *const () as libc::sighandler_t);
            if previous != libc::SIG_DFL && previous != libc::SIG_ERR as libc::sighandler_t {
                libc::signal(libc::SIGABRT, previous);
            }
        }

        let mut handles = vec![std::ptr::null_mut(); 256];
        loop {
            let mut needed = 0;
            let bytes = size_of_val(handles.as_slice()) as u32;
            // SAFETY: bytes is the exact byte capacity of the output slice.
            if unsafe {
                winapi::K32EnumProcessModules(winapi::GetCurrentProcess(), handles.as_mut_ptr(), bytes, &mut needed)
            } == 0
            {
                return Vec::new();
            }
            handles.resize(needed as usize / size_of::<winapi::HMODULE>(), std::ptr::null_mut());
            if needed <= bytes {
                break;
            }
        }
        let mut modules = Vec::new();
        for handle in handles {
            let mut buf = [0u16; 1024];
            // SAFETY: the API takes a buffer length in wide characters.
            let n = unsafe { winapi::GetModuleFileNameW(handle, buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if n != 0 && n < buf.len() {
                let basename = buf[..n].rsplit(|&u| u == 92 || u == 47).next().unwrap_or_default();
                modules.push((handle as usize, String::from_utf16_lossy(basename)));
            }
        }
        modules.sort_unstable_by_key(|v| v.0);
        modules
    });
}

/// The modules the process has loaded, by where they are, as last listed.
pub fn loaded_modules() -> Vec<(usize, String)> {
    snapshot_modules();
    MODULES.get().cloned().unwrap_or_default()
}

fn module(base: usize) -> &'static str {
    MODULES
        .get()
        .and_then(|list| {
            list.binary_search_by_key(&base, |v| v.0)
                .ok()
                .map(|i| list[i].1.as_str())
        })
        .filter(|name| name.len() <= 80)
        .unwrap_or("?")
}

/// Some title failures end through a termination API without an unhandled
/// Windows exception. Record only code locations, before shutdown drains logs.
pub fn note_exit(api: &str, code: Option<u32>) {
    use std::io::Write;

    if code == Some(0) || MODULES.get().is_none() {
        return;
    }
    let mut buf = [0u8; 1536];
    let capacity = buf.len();
    let mut out = &mut buf[..];
    let tid = crate::sys::tid();
    let _ = write!(out, "Windows title exit: api={api} tid={tid}");
    if let Some(status) = code {
        let _ = write!(out, " code={status}");
    }
    let mut frames = [0usize; 16];
    let n = crate::thread::unwind::capture(1, &mut frames);
    for &pc in &frames[..n] {
        let mut region = winapi::MEMORY_BASIC_INFORMATION::default();
        // SAFETY: VirtualQuery only inspects the mapping of a captured PC.
        if unsafe { winapi::VirtualQuery(pc as *const _, &mut region, size_of_val(&region)) } == 0 {
            continue;
        }
        let base = region.AllocationBase as usize;
        let _ = write!(out, " {pc:#x}({}+{:#x})", module(base), pc.wrapping_sub(base));
    }
    let _ = writeln!(out);
    let used = capacity - out.len();
    winapi::write_stderr_raw(&buf[..used]);
}

// Last in our VEH chain, still before Windows' own structured handlers.
// Report code locations only, then leave dispatch untouched.
unsafe fn note_exception(code: u32, record: &winapi::EXCEPTION_RECORD, ctx: &mut winapi::CONTEXT) -> bool {
    use std::io::Write;

    static SEEN: AtomicUsize = AtomicUsize::new(0);
    let n = SEEN.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if n > 16 && !n.is_power_of_two() {
        return false;
    }
    let (op, address) = if code == winapi::EXCEPTION_ACCESS_VIOLATION && record.NumberParameters >= 2 {
        let op = match record.ExceptionInformation[0] {
            0 => "read",
            1 => "write",
            8 => "execute",
            _ => "access",
        };
        (op, record.ExceptionInformation[1])
    } else {
        ("instruction", ctx.Rip as usize)
    };
    // SAFETY: VirtualQuery only inspects the address. No dereference of faulting memory.
    let (saved, thread) = unsafe { (winapi::GetLastError(), winapi::GetCurrentThreadId()) };
    let region = |at: usize| {
        let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
        unsafe {
            winapi::VirtualQuery(at as *const _, &mut info, size_of::<winapi::MEMORY_BASIC_INFORMATION>());
        }
        info
    };
    let ip = region(ctx.Rip as usize);
    let target = region(address);
    let mut buf = [0u8; 2048];
    let capacity = buf.len();
    let mut out = &mut buf[..];
    let _ = writeln!(
        out,
        "Windows exception (first chance) #{n} code={code:#x} tid={thread} rip={:#x} ip_base={:#x} rsp={:#x} {op}={address:#x} base={:#x} state={:#x} protect={:#x} type={:#x}",
        ctx.Rip,
        ip.AllocationBase as usize,
        ctx.Rsp,
        target.AllocationBase as usize,
        target.State,
        target.Protect,
        target.Type
    );
    let base = ip.AllocationBase as usize;
    let _ = write!(
        out,
        "  module={}+{:#x} stack code candidates:",
        module(base),
        (ctx.Rip as usize).wrapping_sub(base)
    );
    // A leaf in a system DLL often has the return PC at RSP. Limit the
    // sample to the current page and log only executable addresses. These
    // are possible return addresses only. Never print raw stack data.
    let mut stack = [0u8; 512];
    let limit = stack.len().min(4096 - (ctx.Rsp as usize & 4095));
    if let Ok(read) = crate::sys::read_own(ctx.Rsp as usize, &mut stack[..limit]) {
        let mut found = 0;
        for (slot, bytes) in stack[..read].as_chunks::<8>().0.iter().enumerate() {
            let pc = usize::from_le_bytes(*bytes);
            if !(0x10000..0x8000_0000_0000).contains(&pc) {
                continue;
            }
            let code = region(pc);
            if code.State == winapi::MEM_COMMIT && code.Protect & 0xf0 != 0 {
                let base = code.AllocationBase as usize;
                let _ = write!(
                    out,
                    " [sp+{:#x}]={pc:#x}({}+{:#x})",
                    slot * 8,
                    module(base),
                    pc.wrapping_sub(base)
                );
                found += 1;
                if found == 8 {
                    break;
                }
            }
        }
    }
    let _ = writeln!(out);
    let used = capacity - out.len();
    winapi::write_stderr_raw(&buf[..used]);
    // SAFETY: preserve the interrupted thread's last-error value.
    unsafe { winapi::SetLastError(saved) };
    false
}

pub fn instruction_bytes_in_page(at: usize) -> Vec<u8> {
    let mut buf = [0u8; 16];
    if crate::fault::read(at, &mut buf) {
        buf.to_vec()
    } else {
        Vec::new()
    }
}

pub struct MapRegion<'a> {
    pub start: usize,
    pub end: usize,
    pub perms: &'a str,
    pub path: &'a str,
}

pub fn parse_maps_line(_line: &str) -> Option<MapRegion<'_>> {
    None
}

pub fn describe_address_in_maps(address: usize, _maps: &str) -> String {
    format!("{address:#x}")
}

pub fn describe_address(address: usize) -> String {
    let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: valid out-pointer.
    let got = unsafe {
        winapi::VirtualQuery(
            address as *const _,
            &mut mbi,
            size_of::<winapi::MEMORY_BASIC_INFORMATION>(),
        )
    };
    if got == 0 {
        return format!("{address:#x} (unmapped)");
    }
    let pending = LOG_PENDING_FLAG.get().is_some_and(|f| f.load(Ordering::Relaxed));
    format!(
        "{address:#x} (base={:#x}, size={:#x}, state={:#x}, protect={:#x}{})",
        mbi.BaseAddress as usize,
        mbi.RegionSize,
        mbi.State,
        mbi.Protect,
        if pending { ", log pending" } else { "" }
    )
}

pub fn leave_shared_memory_out_of_cores() -> Result<(), String> {
    Ok(())
}

/// What the title is doing, for whoever watches it from outside. On Linux a second process keeps
/// this past a crash; that process is not ported, so here the stage only goes to the crash log.
pub mod external {
    /// The crash process keeps these ranges readable on Linux; not ported.
    pub fn handed_out(_start: usize, _len: usize) {}

    pub fn given_back(_start: usize, _len: usize) {}

    /// Work waited for that was never sent, which the crash process tells of on Linux; here none is told.
    pub fn ahead_of_sent() -> Option<(u64, u64)> {
        None
    }

    pub fn unsent(_address: u64, _target: u64, _told: &str) {}

    use std::sync::atomic::{AtomicU32, Ordering};

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(u32)]
    pub enum Stage {
        #[default]
        Starting = 0,
        Running = 1,
        Suspending = 2,
        Exiting = 3,
        SavePending = 4,
        RelaunchFailed = 5,
        Interrupted = 6,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(u32)]
    pub enum Operation {
        #[default]
        None = 0,
        Read = 1,
        Write = 2,
        Execute = 3,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(u32)]
    pub enum Watchdog {
        #[default]
        None = 0,
        Frames = 1,
        GpuWait = 2,
    }

    pub struct Thrown<'a> {
        pub code: u32,
        pub operation: Operation,
        pub address: u64,
        pub watchdog: Watchdog,
        pub gpr: &'a [u64; 16],
        pub rip: u64,
        pub flags: u64,
    }

    static STAGE: AtomicU32 = AtomicU32::new(0);

    pub fn stage(stage: Stage) {
        STAGE.store(stage as u32, Ordering::Release);
    }

    pub fn presented() {}

    // The watcher outside the title, which reads these on Linux, does not exist on Windows.
    pub(crate) struct Waiting;

    pub(crate) fn waiting(_programs: [u32; 4]) -> Option<Waiting> {
        None
    }

    pub fn polled(_address: u64, _target: u64, _value: u64, _submitted: u64) {}

    pub fn overdue() {}

    pub fn mod_archive() {}

    static IMAGES: std::sync::Mutex<Vec<(u64, String)>> = std::sync::Mutex::new(Vec::new());

    /// An image loaded by hand, which Windows' module list does not have.
    pub fn image(base: u64, path: &[u8]) {
        let path = String::from_utf8_lossy(path);
        let name = path.rsplit(['\\', '/']).next().unwrap_or_default().to_owned();
        let mut images = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
        images.retain(|(known, _)| *known != base);
        images.push((base, name));
    }

    /// The images `image` was told of, by base and file name. Empty while another thread adds one:
    /// the caller reports a crash and must not wait.
    pub fn images() -> Vec<(u64, String)> {
        IMAGES.try_lock().map(|images| images.clone()).unwrap_or_default()
    }
    pub fn mod_fault() {}
    pub fn exception(_thrown: &Thrown<'_>) {}
    pub fn panicked(_place: &str) {}
}
