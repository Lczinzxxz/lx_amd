//! On Windows x64, structured exception handling (SEH) and C++ unwinding run natively
//! inside the Windows kernel/`ntdll.dll` once `.pdata` is registered with `RtlAddFunctionTable`.
//! We only install our VEH `Order::Instructions` handler (for Intel CPUs missing Zen 2
//! instructions like `CLZERO`/`MONITORX`/`MWAITX`/`SSE4a`) and crash reporter here.

use std::cell::Cell;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use anyhow::Result;
use pengvin_linux::fault::Order;
use pengvin_linux::winapi::{self, CONTEXT, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_RECORD};

// As in `fault.rs`, PengVIn's own numbers.
const PAGE_ARRIVES_WITHIN: Duration = Duration::from_millis(100);
const PAGE_LOOKED_FOR_EVERY: Duration = Duration::from_micros(50);
const SAME_ACCESS_WITHIN: Duration = Duration::from_millis(5);

const WRITE: usize = 1;
const FETCH: usize = 8;

#[derive(Clone, Copy)]
struct Resumed {
    rip: u64,
    address: usize,
    since: Instant,
    at: Instant,
}

thread_local! {
    static RESUMED: Cell<Option<Resumed>> = const { Cell::new(None) };
}

pub fn install_signal_handlers() -> Result<()> {
    super::stacks::register();
    crate::console_insn::install()?;
    pengvin_linux::fault::register(Order::Title, &[EXCEPTION_ACCESS_VIOLATION], page_arrived)
        .map_err(anyhow::Error::msg)
}

enum Page {
    Free,
    Coming,
    There,
}

fn page(address: usize, write: bool) -> Page {
    let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: only asks about the address.
    let known = unsafe {
        winapi::VirtualQuery(address as *const c_void, &mut info, size_of::<winapi::MEMORY_BASIC_INFORMATION>())
    };
    let closed = winapi::PAGE_NOACCESS | winapi::PAGE_GUARD;
    let writable = winapi::PAGE_READWRITE | winapi::PAGE_WRITECOPY | winapi::PAGE_EXECUTE_READWRITE;
    match info.State {
        _ if known == 0 => Page::Free,
        winapi::MEM_FREE => Page::Free,
        winapi::MEM_COMMIT if info.Protect & closed == 0 && (!write || info.Protect & writable != 0) => Page::There,
        // Open, but not for this access: that is not a page still on its way.
        winapi::MEM_COMMIT if info.Protect & closed == 0 => Page::Free,
        _ => Page::Coming,
    }
}

/// PengVIn's `page_arrived` with Windows' calls: the title touches reserved memory another of its threads is just
/// opening. Waits a moment for the page and repeats the access.
unsafe fn page_arrived(_code: u32, record: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool {
    let [access, address, ..] = record.ExceptionInformation;
    if record.NumberParameters < 2
        || access == FETCH
        || !pengvin_linux::mem::SPACE.contains(&address)
        || crate::title_read::call_is_guarded()
    {
        return false;
    }
    let now = Instant::now();
    let since = RESUMED
        .get()
        .filter(|r| (r.rip, r.address) == (ctx.Rip, address) && now.duration_since(r.at) < SAME_ACCESS_WITHIN)
        .map_or(now, |r| r.since);
    while since.elapsed() < PAGE_ARRIVES_WITHIN {
        match page(address, access == WRITE) {
            Page::Free => return false,
            Page::There => {
                RESUMED.set(Some(Resumed { rip: ctx.Rip, address, since, at: Instant::now() }));
                return true;
            }
            Page::Coming => std::thread::sleep(PAGE_LOOKED_FOR_EVERY),
        }
    }
    false
}

pub(crate) fn signal_write(msg: &[u8]) {
    pengvin_linux::winapi::write_stderr_raw(msg);
}

pub(crate) unsafe extern "C" fn dispatch_fault(_record: usize, _context: usize) {}
