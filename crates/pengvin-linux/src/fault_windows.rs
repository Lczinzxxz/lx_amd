//! Windows Vectored Exception Handler (VEH) fault router matching Linux `fault.rs`.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use pengvin_probe::Mutex;

use crate::winapi::{
    self, CONTEXT, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_BREAKPOINT, EXCEPTION_CONTINUE_EXECUTION,
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_FLT_DENORMAL_OPERAND, EXCEPTION_FLT_DIVIDE_BY_ZERO,
    EXCEPTION_FLT_INEXACT_RESULT, EXCEPTION_FLT_INVALID_OPERATION, EXCEPTION_FLT_OVERFLOW,
    EXCEPTION_FLT_STACK_CHECK, EXCEPTION_FLT_UNDERFLOW, EXCEPTION_GUARD_PAGE, EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_POINTERS, EXCEPTION_RECORD, EXCEPTION_SINGLE_STEP,
};

pub const SIGNALS: [u32; 5] = [
    EXCEPTION_ACCESS_VIOLATION,
    EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_SINGLE_STEP,
    EXCEPTION_BREAKPOINT,
    EXCEPTION_FLT_INVALID_OPERATION,
];

pub fn collect_signal() -> i32 {
    0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Order {
    Guarded = 0,
    Dirty = 1,
    Instructions = 2,
    Watches = 3,
    ModGuard = 4,
    EmptyReads = 5,
    Title = 6,
    Crash = 7,
}

const PLACES: usize = 8;

/// Runs inside a Windows Vectored Exception Handler: must be lock-free and allocation-free.
pub type Consumer =
    unsafe fn(code: u32, record: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool;

static CONSUMERS: [AtomicUsize; PLACES] = [const { AtomicUsize::new(0) }; PLACES];
static ASKED: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];
static REGISTERING: Mutex<()> = Mutex::new(());
static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();

fn code_bit(code: u32) -> u64 {
    match code {
        EXCEPTION_ACCESS_VIOLATION => 1 << 0,
        EXCEPTION_ILLEGAL_INSTRUCTION => 1 << 1,
        EXCEPTION_SINGLE_STEP => 1 << 2,
        EXCEPTION_BREAKPOINT => 1 << 3,
        EXCEPTION_FLT_DENORMAL_OPERAND
        | EXCEPTION_FLT_DIVIDE_BY_ZERO
        | EXCEPTION_FLT_INEXACT_RESULT
        | EXCEPTION_FLT_INVALID_OPERATION
        | EXCEPTION_FLT_OVERFLOW
        | EXCEPTION_FLT_STACK_CHECK
        | EXCEPTION_FLT_UNDERFLOW
        | EXCEPTION_INT_DIVIDE_BY_ZERO => 1 << 4,
        EXCEPTION_GUARD_PAGE | EXCEPTION_IN_PAGE_ERROR => 1 << 6,
        _ => 1 << 5,
    }
}

fn bits(codes: &[u32]) -> u64 {
    codes.iter().fold(0, |m, &c| m | code_bit(c))
}

pub fn register(place: Order, codes: &[u32], consumer: Consumer) -> Result<(), String> {
    install()?;
    let _held = REGISTERING.lock().unwrap_or_else(|e| e.into_inner());
    let slot = &CONSUMERS[place as usize];
    let held = slot.load(Ordering::Acquire);
    if held != 0 {
        let same = held == consumer as usize
            && ASKED[place as usize].load(Ordering::Acquire) == bits(codes);
        return if same {
            Ok(())
        } else {
            Err(format!("the fault router's place {place:?} is taken"))
        };
    }
    ASKED[place as usize].store(bits(codes), Ordering::Release);
    slot.store(consumer as usize, Ordering::Release);
    Ok(())
}

pub fn install() -> Result<(), String> {
    INSTALLED.get_or_init(install_once).clone()
}

fn install_once() -> Result<(), String> {
    register_guarded_regions();
    // SAFETY: registers our process-wide first-chance VEH handler.
    let handle = unsafe { winapi::AddVectoredExceptionHandler(1, Some(on_exception)) };
    if handle.is_null() {
        return Err(format!(
            "installing the Windows VEH fault router: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

thread_local! {
    static RUNNING: Cell<usize> = const { Cell::new(0) };
    static OWN: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    static TOOK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    static TRAPS: Cell<u64> = const { Cell::new(0) };
}

unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: Windows provides valid EXCEPTION_RECORD and CONTEXT pointers.
    unsafe {
        let ep = &*info;
        if ep.ExceptionRecord.is_null() || ep.ContextRecord.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let record = &*ep.ExceptionRecord;
        let ctx = &mut *ep.ContextRecord;
        let code = record.ExceptionCode;

        if code == EXCEPTION_ACCESS_VIOLATION
            && record.ExceptionInformation[0] <= 1
            && crate::mem::large::any()
            && crate::mem::large::met_a_gap(record.ExceptionInformation[1] as usize, record.ExceptionInformation[0] == 1)
        {
            return EXCEPTION_CONTINUE_EXECUTION;
        }

        let running = RUNNING.with(Cell::get);
        if running != 0 {
            if running == Order::Instructions as usize + 1
                && code == EXCEPTION_ACCESS_VIOLATION
                && offer_at(Order::Dirty as usize, code, record, ctx)
            {
                return EXCEPTION_CONTINUE_EXECUTION;
            }
            if offer_at(Order::Guarded as usize, code, record, ctx) {
                return EXCEPTION_CONTINUE_EXECUTION;
            }
            return EXCEPTION_CONTINUE_SEARCH;
        }
        if offer(code, record, ctx) {
            EXCEPTION_CONTINUE_EXECUTION
        } else {
            EXCEPTION_CONTINUE_SEARCH
        }
    }
}

unsafe fn offer_at(
    place: usize,
    code: u32,
    record: &EXCEPTION_RECORD,
    ctx: &mut CONTEXT,
) -> bool {
    let at = CONSUMERS[place].load(Ordering::Acquire);
    if at == 0 || (ASKED[place].load(Ordering::Acquire) & code_bit(code)) == 0 {
        return false;
    }
    // SAFETY: only `register` and `register_guarded_regions` write `Consumer` pointers here.
    let consumer: Consumer = unsafe { std::mem::transmute::<usize, Consumer>(at) };
    let outer = RUNNING.with(|r| r.replace(place + 1));
    // SAFETY: caller's VEH contract.
    let took = unsafe { consumer(code, record, ctx) };
    RUNNING.with(|r| r.set(outer));
    took
}

unsafe fn offer(code: u32, record: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool {
    // SAFETY: caller's VEH contract.
    (0..PLACES).any(|place| unsafe { offer_at(place, code, record, ctx) })
}

pub const ALTERNATE_STACK: usize = 64 * 1024;

/// Ensures the current thread has a stack overflow guarantee on Windows (no sigaltstack needed).
pub fn alternate_stack() -> Result<(), String> {
    let mut size: u32 = 32 * 1024;
    // SAFETY: valid out-pointer.
    unsafe { winapi::SetThreadStackGuarantee(&mut size) };
    Ok(())
}

/// `STATUS_IN_PAGE_ERROR`: a page of a file that could not be read in.
const EXCEPTION_IN_PAGE_ERROR: u32 = 0xC000_0006;

/// Windows takes the guard off a page at its first touch. Where a guarded copy met the end of another thread's stack, that
/// thread needs it to let the stack grow.
fn put_guard_back(at: usize) {
    let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
    let mut old = 0;
    // SAFETY: a query, and a change of protection of the one page whose guard our read took.
    unsafe {
        if winapi::VirtualQuery(at as *const _, &mut info, size_of::<winapi::MEMORY_BASIC_INFORMATION>()) != 0
            && info.State == winapi::MEM_COMMIT
            && info.Protect & (winapi::PAGE_GUARD | winapi::PAGE_NOACCESS) == 0
        {
            winapi::VirtualProtect((at & !0xfff) as *mut _, 0x1000, info.Protect | winapi::PAGE_GUARD, &mut old);
        }
    }
}

const REGIONS: usize = 128;
static REGION_TABLE: [[AtomicUsize; 4]; REGIONS] =
    [const { [const { AtomicUsize::new(0) }; 4] }; REGIONS];

#[derive(Clone, Copy)]
struct Region {
    start: usize,
    end: usize,
    exit: usize,
    caught: usize,
}

pub fn guard_thread(region: [usize; 3]) -> Result<[usize; 3], String> {
    install()?;
    Ok(OWN.replace(region))
}

pub fn took() -> [usize; 3] {
    TOOK.replace([0; 3])
}

pub fn traps() -> u64 {
    TRAPS.replace(0)
}

pub fn guard(start: usize, end: usize, exit: usize) -> Result<(), String> {
    guard_region(start, end, exit, 0)
}

/// As `guard`, counting in `caught` each fault it turns into the exit.
pub fn guard_counted(start: usize, end: usize, exit: usize, caught: &'static AtomicU32) -> Result<(), String> {
    guard_region(start, end, exit, caught.as_ptr() as usize)
}

fn guard_region(start: usize, end: usize, exit: usize, caught: usize) -> Result<(), String> {
    install()?;
    let _held = REGISTERING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(region) = regions().find(|r| r.start == start) {
        return if region.end == end && region.exit == exit {
            Ok(())
        } else {
            Err(format!(
                "guarded region {start:#x} is held with another end or exit"
            ))
        };
    }
    let Some(slot) = REGION_TABLE
        .iter()
        .find(|slot| slot[0].load(Ordering::Acquire) == 0)
    else {
        return Err(format!(
            "the fault router holds at most {REGIONS} guarded regions"
        ));
    };
    slot[1].store(end, Ordering::Release);
    slot[2].store(exit, Ordering::Release);
    slot[3].store(caught, Ordering::Release);
    slot[0].store(start, Ordering::Release);
    Ok(())
}

fn regions() -> impl Iterator<Item = Region> {
    REGION_TABLE.iter().filter_map(|slot| {
        let start = slot[0].load(Ordering::Acquire);
        (start != 0).then(|| Region {
            start,
            end: slot[1].load(Ordering::Acquire),
            exit: slot[2].load(Ordering::Acquire),
            caught: slot[3].load(Ordering::Acquire),
        })
    })
}

unsafe fn guarded(code: u32, record: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool {
    if code == EXCEPTION_BREAKPOINT {
        let at = ctx.Rip as usize;
        let [start, end, _] = OWN.get();
        let ours = start != 0 && (start..end).contains(&at);
        if ours {
            TRAPS.set(TRAPS.get() + 1);
            ctx.Rip = ctx.Rip.wrapping_add(1);
        }
        return ours;
    }
    if !matches!(code, EXCEPTION_ACCESS_VIOLATION | EXCEPTION_GUARD_PAGE | EXCEPTION_IN_PAGE_ERROR) {
        return false;
    }
    let at = ctx.Rip as usize;
    let is_write = record.NumberParameters >= 1 && record.ExceptionInformation[0] == 1;
    let fault_addr = if record.NumberParameters >= 2 {
        record.ExceptionInformation[1]
    } else {
        0
    };
    let [start, end, exit] = OWN.get();
    let ours = start != 0 && (start..end).contains(&at) || regions().any(|r| (r.start..r.end).contains(&at));
    if code == EXCEPTION_GUARD_PAGE && ours {
        put_guard_back(fault_addr);
    }
    if start != 0 && (start..end).contains(&at) {
        let err = if is_write { 2 } else { 0 };
        TOOK.set([at, fault_addr, err]);
        ctx.Rip = exit as u64;
        return true;
    }
    match regions().find(|r| (r.start..r.end).contains(&at)) {
        Some(region) => {
            let writes = [
                pengvin_linux_guarded_write as *const () as usize..pengvin_linux_guarded_write_exit as *const () as usize,
                pengvin_linux_guarded_swap as *const () as usize..pengvin_linux_guarded_swap_exit as *const () as usize,
            ];
            if is_write
                && writes.iter().any(|write| write.contains(&at))
                // SAFETY: forwarded VEH arguments.
                && unsafe { offer_at(Order::Dirty as usize, code, record, ctx) }
            {
                return true;
            }
            if region.caught != 0 {
                // SAFETY: only `guard_counted` sets it, to a static counter.
                unsafe { &*(region.caught as *const AtomicU32) }.fetch_add(1, Ordering::Relaxed);
            }
            ctx.Rip = region.exit as u64;
            true
        }
        None => false,
    }
}

// Win64 ABI guarded memory primitives (rcx, rdx, r8, r9).
core::arch::global_asm!(
    ".text",
    ".globl pengvin_linux_guarded_copy",
    // rcx: to, rdx: from, r8: 16-byte blocks. Returns 1, or 0 after fault.
    "pengvin_linux_guarded_copy:",
    "mfence",
    "test r8, r8",
    "jz 3f",
    "2:",
    "movntdqa xmm0, xmmword ptr [rdx]",
    "movdqu xmmword ptr [rcx], xmm0",
    "add rdx, 16",
    "add rcx, 16",
    "dec r8",
    "jnz 2b",
    "3:",
    "mov eax, 1",
    "ret",
    ".globl pengvin_linux_guarded_copy_exit",
    "pengvin_linux_guarded_copy_exit:",
    "xor eax, eax",
    "ret",

    ".globl pengvin_linux_guarded_slots32",
    // rcx: to, rdx: from, r8: the slots' offsets (ascending, the first is where `from` stands), r9: how many.
    // Returns 1, or 0 after fault.
    "pengvin_linux_guarded_slots32:",
    "mfence",
    "mov r10d, dword ptr [r8]",
    "2:",
    "mov eax, dword ptr [r8]",
    "sub eax, r10d",
    "movntdqa xmm0, xmmword ptr [rdx + rax]",
    "movntdqa xmm1, xmmword ptr [rdx + rax + 16]",
    "movdqu xmmword ptr [rcx + rax], xmm0",
    "movdqu xmmword ptr [rcx + rax + 16], xmm1",
    "add r8, 4",
    "dec r9",
    "jnz 2b",
    "mov eax, 1",
    "ret",
    // Stands before the exit above's, so one guarded range covers both.
    ".globl pengvin_linux_guarded_rows32",
    // rcx: to, rdx: the rows' addresses, r8: how many. Returns 1, or 0 after fault.
    "pengvin_linux_guarded_rows32:",
    "mfence",
    "2:",
    "mov rax, qword ptr [rdx]",
    "movntdqa xmm0, xmmword ptr [rax]",
    "movntdqa xmm1, xmmword ptr [rax + 16]",
    "movdqu xmmword ptr [rcx], xmm0",
    "movdqu xmmword ptr [rcx + 16], xmm1",
    "add rdx, 8",
    "add rcx, 32",
    "dec r8",
    "jnz 2b",
    "mov eax, 1",
    "ret",
    ".globl pengvin_linux_guarded_slots32_exit",
    "pengvin_linux_guarded_slots32_exit:",
    "xor eax, eax",
    "ret",

    ".globl pengvin_linux_guarded_write",
    // rcx: dst (64B aligned), rdx: line count. Returns lines written.
    "pengvin_linux_guarded_write:",
    "xor rax, rax",
    "test rdx, rdx",
    "jz 5f",
    "pxor xmm0, xmm0",
    "4:",
    "movdqu xmmword ptr [rcx], xmm0",
    "movdqu xmmword ptr [rcx + 16], xmm0",
    "movdqu xmmword ptr [rcx + 32], xmm0",
    "movdqu xmmword ptr [rcx + 48], xmm0",
    "add rcx, 64",
    "inc rax",
    "cmp rax, rdx",
    "jb 4b",
    "5:",
    "ret",
    ".globl pengvin_linux_guarded_write_exit",
    "pengvin_linux_guarded_write_exit:",
    "ret",

    ".globl pengvin_linux_guarded_write_bytes",
    // rcx: dst, rdx: src, r8: len. Returns 1, or 0 on fault.
    "pengvin_linux_guarded_write_bytes:",
    // A word the card or another thread may read goes in one piece.
    "cmp r8, 4",
    "jne 9f",
    "test cl, 3",
    "jnz 9f",
    "mov eax, dword ptr [rdx]",
    "mov dword ptr [rcx], eax",
    "jmp 7f",
    "9:",
    "test r8, r8",
    "jz 7f",
    "6:",
    "mov al, byte ptr [rdx]",
    "mov byte ptr [rcx], al",
    "inc rdx",
    "inc rcx",
    "dec r8",
    "jnz 6b",
    "7:",
    "mov eax, 1",
    "ret",
    ".globl pengvin_linux_guarded_write_bytes_exit",
    "pengvin_linux_guarded_write_bytes_exit:",
    "xor eax, eax",
    "ret",

    ".globl pengvin_linux_guarded_swap",
    // rcx: dst (16B aligned), rdx: the 32 bytes expected (the first 16 compared), r8: the new 32. Returns 1 when
    // swapped, 2 when others stood there, 0 on fault.
    "pengvin_linux_guarded_swap:",
    "push rbx",
    "mov r9, rcx",
    "mov rax, qword ptr [rdx]",
    "mov rdx, qword ptr [rdx + 8]",
    "mov rbx, qword ptr [r8]",
    "mov rcx, qword ptr [r8 + 8]",
    "movdqu xmm0, xmmword ptr [r8 + 16]",
    "lock cmpxchg16b xmmword ptr [r9]",
    "jne 8f",
    "movdqa xmmword ptr [r9 + 16], xmm0",
    "mov eax, 1",
    "pop rbx",
    "ret",
    "8:",
    "mov eax, 2",
    "pop rbx",
    "ret",
    ".globl pengvin_linux_guarded_swap_exit",
    "pengvin_linux_guarded_swap_exit:",
    "xor eax, eax",
    "pop rbx",
    "ret",
);

unsafe extern "C" {
    fn pengvin_linux_guarded_copy(to: *mut u8, from: *const u8, blocks16: usize) -> u32;
    fn pengvin_linux_guarded_copy_exit();
    fn pengvin_linux_guarded_slots32(to: *mut u8, from: *const u8, offsets: *const u32, count: usize) -> u32;
    fn pengvin_linux_guarded_rows32(to: *mut u8, from: *const u64, count: usize) -> u32;
    fn pengvin_linux_guarded_slots32_exit();
    fn pengvin_linux_guarded_write(dst: *mut u8, lines: usize) -> usize;
    fn pengvin_linux_guarded_write_exit();
    fn pengvin_linux_guarded_write_bytes(dst: *mut u8, src: *const u8, len: usize) -> u32;
    fn pengvin_linux_guarded_write_bytes_exit();
    fn pengvin_linux_guarded_swap(at: *mut u8, old: *const u8, new: *const u8) -> u32;
    fn pengvin_linux_guarded_swap_exit();
}

fn register_guarded_regions() {
    let entries: [(usize, usize, usize); 5] = [
        (
            pengvin_linux_guarded_slots32 as *const () as usize,
            pengvin_linux_guarded_slots32_exit as *const () as usize,
            pengvin_linux_guarded_slots32_exit as *const () as usize,
        ),
        (
            pengvin_linux_guarded_swap as *const () as usize,
            pengvin_linux_guarded_swap_exit as *const () as usize,
            pengvin_linux_guarded_swap_exit as *const () as usize,
        ),
        (
            pengvin_linux_guarded_copy as *const () as usize,
            pengvin_linux_guarded_copy_exit as *const () as usize,
            pengvin_linux_guarded_copy_exit as *const () as usize,
        ),
        (
            pengvin_linux_guarded_write as *const () as usize,
            pengvin_linux_guarded_write_exit as *const () as usize,
            pengvin_linux_guarded_write_exit as *const () as usize,
        ),
        (
            pengvin_linux_guarded_write_bytes as *const () as usize,
            pengvin_linux_guarded_write_bytes_exit as *const () as usize,
            pengvin_linux_guarded_write_bytes_exit as *const () as usize,
        ),
    ];
    for (i, (start, end, exit)) in entries.into_iter().enumerate() {
        REGION_TABLE[i][1].store(end, Ordering::Release);
        REGION_TABLE[i][2].store(exit, Ordering::Release);
        REGION_TABLE[i][0].store(start, Ordering::Release);
    }
    ASKED[Order::Guarded as usize].store(
        code_bit(EXCEPTION_ACCESS_VIOLATION) | code_bit(EXCEPTION_GUARD_PAGE) | code_bit(EXCEPTION_BREAKPOINT),
        Ordering::Release,
    );
    CONSUMERS[Order::Guarded as usize].store(guarded as *const () as usize, Ordering::Release);
}

const CHUNK: usize = 256;

/// Test switch: 1 reads whole spans of slots, 2 writes words byte by byte.
fn test_undo() -> u32 {
    static UNDO: std::sync::LazyLock<u32> =
        std::sync::LazyLock::new(|| std::env::var("PENGVIN_TEST_UNDO").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    *UNDO
}

fn sparse_slots32(offsets: &[u32], len: usize) -> bool {
    let [first, .., last] = offsets else {
        return false;
    };
    offsets.len() < len / 32
        && last.checked_sub(*first).map(|n| n as usize + 32) == Some(len)
        && offsets.windows(2).all(|w| {
            let step = w[1].saturating_sub(w[0]);
            step > 0 && step as usize <= crate::mem::PAGE && step.is_multiple_of(32)
        })
}

pub fn read(at: usize, out: &mut [u8]) -> bool {
    read_slots32(at, &[], out)
}

#[inline]
pub(crate) fn read_slots32(at: usize, offsets: &[u32], out: &mut [u8]) -> bool {
    if install().is_err() {
        return false;
    }
    let Some(end) = at.checked_add(out.len()) else {
        return false;
    };
    if (at & 15) == 0 && (out.len() & 15) == 0 {
        // SAFETY: guarded asm copy handles access violations cleanly.
        return unsafe {
            if test_undo() & 1 == 0 && sparse_slots32(offsets, out.len()) {
                pengvin_linux_guarded_slots32(out.as_mut_ptr(), at as *const u8, offsets.as_ptr(), offsets.len())
            } else {
                pengvin_linux_guarded_copy(out.as_mut_ptr(), at as *const u8, out.len() / 16)
            }
        } != 0;
    }
    let (mut block, last) = (at & !15, end.next_multiple_of(16));
    let mut chunk = [0u8; CHUNK];
    while block < last {
        let n = (last - block).min(CHUNK);
        // SAFETY: guarded asm copy into stack buffer.
        if unsafe { pengvin_linux_guarded_copy(chunk.as_mut_ptr(), block as *const u8, n / 16) } == 0
        {
            return false;
        }
        let (a, b) = (block.max(at), (block + n).min(end));
        out[a - at..b - at].copy_from_slice(&chunk[a - block..b - block]);
        block += n;
    }
    true
}

/// Rows of 32 bytes from many places at once; false when one is not on a 16-byte line or cannot be read.
pub(crate) fn read_rows32(at: &[u64], out: &mut [[u8; 32]]) -> bool {
    if at.is_empty() {
        return true;
    }
    if at.len() > out.len() || at.iter().any(|&at| at & 15 != 0) || install().is_err() {
        return false;
    }
    // SAFETY: room for each row is checked; the guarded asm ends cleanly at an address that cannot be read.
    unsafe { pengvin_linux_guarded_rows32(out.as_mut_ptr().cast(), at.as_ptr(), at.len()) != 0 }
}

/// # Safety
/// The lines must belong to title memory that may be safely zeroed.
pub unsafe fn zero_lines(at: usize, lines: usize) -> usize {
    if lines == 0 || (at & 63) != 0 || install().is_err() {
        return 0;
    }
    let Some(bytes) = lines.checked_mul(64) else {
        return 0;
    };
    if at.checked_add(bytes).is_none() {
        return 0;
    }
    // SAFETY: guarded asm zeroes lines and forwards write-watch faults to Order::Dirty.
    unsafe { pengvin_linux_guarded_write(at as *mut u8, lines) }
}

/// # Safety
/// The destination bytes must belong to title memory.
pub unsafe fn write(at: usize, bytes: &[u8]) -> bool {
    if install().is_err() || at.checked_add(bytes.len()).is_none() {
        return false;
    }
    if test_undo() & 2 != 0 && bytes.len() == 4 {
        // SAFETY: as below, in two halves, which the asm writes byte by byte.
        return unsafe {
            pengvin_linux_guarded_write_bytes(at as *mut u8, bytes.as_ptr(), 2) != 0
                && pengvin_linux_guarded_write_bytes((at + 2) as *mut u8, bytes[2..].as_ptr(), 2) != 0
        };
    }
    // SAFETY: guarded asm copy handles faults safely.
    unsafe { pengvin_linux_guarded_write_bytes(at as *mut u8, bytes.as_ptr(), bytes.len()) != 0 }
}

/// # Safety
/// As [`write`]'s, for the 32 bytes at `at`.
pub(crate) unsafe fn swap(at: usize, old: &[u8; 32], new: &[u8; 32]) -> Option<bool> {
    if at & 15 != 0 || install().is_err() {
        return None;
    }
    // SAFETY: guarded asm; any fault leaves through its exit with 0.
    match unsafe { pengvin_linux_guarded_swap(at as *mut u8, old.as_ptr(), new.as_ptr()) } {
        0 => None,
        swapped => Some(swapped == 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read that meets the guard page of a stack fails like any other, and the guard stands again after it.
    #[test]
    fn a_guard_page_ends_a_guarded_read() {
        // SAFETY: two pages of our own; the second gets a guard as a stack's end has.
        unsafe {
            let at = winapi::VirtualAlloc(std::ptr::null_mut(), 0x2000, winapi::MEM_COMMIT | winapi::MEM_RESERVE, winapi::PAGE_READWRITE) as usize;
            assert_ne!(at, 0);
            let mut old = 0;
            assert_ne!(winapi::VirtualProtect((at + 0x1000) as *mut _, 0x1000, winapi::PAGE_READWRITE | winapi::PAGE_GUARD, &mut old), 0);
            for _ in 0..3 {
                let mut out = [0u8; 64];
                assert!(read(at + 0xfc0, &mut out));
                assert!(!read(at + 0xfe0, &mut out));
                assert!(!read(at + 0x1000, &mut out));
            }
            let mut info = winapi::MEMORY_BASIC_INFORMATION::default();
            assert_ne!(winapi::VirtualQuery((at + 0x1000) as *const _, &mut info, size_of::<winapi::MEMORY_BASIC_INFORMATION>()), 0);
            assert_eq!(info.Protect, winapi::PAGE_READWRITE | winapi::PAGE_GUARD);
        }
    }
}
