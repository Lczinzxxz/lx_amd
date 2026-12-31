//! Fault guard: calls a piece of code and, if it faults (access violation, illegal instruction,
//! integer divide by zero), returns `Err(Fault)` instead of taking the game down. Stable Rust has no
//! `__try`, so this is a setjmp/longjmp pair in assembly plus a vectored exception handler:
//!
//! - `cac_guard_enter` (with Windows x64 unwind info, `.seh_*`, so an exception walking the stack through it reads the right frame) saves the callee-saved registers (rbx, rbp, rdi, rsi, r12-r15, xmm6-15), rsp
//!   and the return address in a `JmpBuf`, then calls the code.
//! - The handler runs first for every exception in the process. It acts only when the faulting
//!   thread is inside `guarded` and the exception is one of the hardware faults above; it records
//!   the fault and redirects the thread to `cac_guard_land`, which restores the saved state and
//!   returns from `cac_guard_enter` as if the code had returned. Everything else is passed on.
//!
//! Limits (known, accepted): frames of the faulted code are abandoned without cleanup, so a lock
//! the game held at that moment stays held; a stack overflow is not caught. After a fault the caller
//! should stop calling the game (the engine's `Report::aborted` and the runtime's switch-off do that).
//!
//! The reviewer's list (findings/E-review-dll-foundation.md) is the reference for what was checked.
//!
//! STATUS: compiled, not yet executed anywhere. `self_test` is the first runtime experiment.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Threading::{TlsAlloc, TlsFree, TlsGetValue, TlsSetValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub code: u32,
    /// Where the fault happened (the instruction).
    pub address: usize,
    /// For an access violation, the address it touched; 0 otherwise.
    pub data: usize,
}

/// `Fault::code` of a Rust panic inside the guarded closure (not a hardware exception).
pub const PANIC: u32 = 0xE000_0001;

/// Saved state. Offsets are used by the assembly below: rbx 0x00, rbp 0x08, rdi 0x10, rsi 0x18,
/// r12 0x20, r13 0x28, r14 0x30, r15 0x38, rsp 0x40, return address 0x48, xmm6-15 from 0x50.
#[repr(C, align(16))]
struct JmpBuf {
    regs: [u64; 10],
    xmm: [[u64; 2]; 10],
    faulted: u32,
    code: u32,
    address: usize,
    data: usize,
}

impl JmpBuf {
    fn new() -> JmpBuf {
        JmpBuf { regs: [0; 10], xmm: [[0; 2]; 10], faulted: 0, code: 0, address: 0, data: 0 }
    }
}

// The assembly below addresses the buffer by these offsets: a change that moves a field fails the
// build instead of corrupting a restore.
const _: () = {
    use std::mem::{align_of, offset_of, size_of};
    assert!(offset_of!(JmpBuf, regs) == 0x00);
    assert!(offset_of!(JmpBuf, xmm) == 0x50);
    assert!(offset_of!(JmpBuf, faulted) == 0xF0);
    assert!(size_of::<[u64; 10]>() == 0x50 && size_of::<[[u64; 2]; 10]>() == 0xA0);
    assert!(align_of::<JmpBuf>() == 16 && size_of::<JmpBuf>() % 16 == 0);
};

/// The active guard of each thread lives in a TLS slot from `TlsAlloc`, not in a Rust `thread_local!`:
/// that would be implicit TLS (a `.tls` section), which a thread that existed before this DLL was
/// loaded, such as the game's frame thread, may not have a block for. `TlsAlloc` slots are valid on
/// every thread (reading one that was never set gives null).
const NO_SLOT: u32 = 0xFFFF_FFFF;
static SLOT: AtomicU32 = AtomicU32::new(NO_SLOT);

fn active() -> *mut JmpBuf {
    let slot = SLOT.load(Relaxed);
    if slot == NO_SLOT {
        return std::ptr::null_mut();
    }
    // SAFETY: a plain read of this thread's value of a slot we allocated.
    unsafe { TlsGetValue(slot) as *mut JmpBuf }
}

fn set_active(buf: *mut JmpBuf) -> *mut JmpBuf {
    let slot = SLOT.load(Relaxed);
    if slot == NO_SLOT {
        return std::ptr::null_mut();
    }
    let previous = active();
    // SAFETY: writes this thread's value of a slot we allocated.
    unsafe { TlsSetValue(slot, buf as *const c_void) };
    previous
}

core::arch::global_asm!(
    ".text",
    ".p2align 4",
    ".globl cac_guard_enter",
    ".def cac_guard_enter",
    ".scl 2",
    ".type 32",
    ".endef",
    ".seh_proc cac_guard_enter",
    "cac_guard_enter:",
    "mov [rcx + 0x00], rbx",
    "mov [rcx + 0x08], rbp",
    "mov [rcx + 0x10], rdi",
    "mov [rcx + 0x18], rsi",
    "mov [rcx + 0x20], r12",
    "mov [rcx + 0x28], r13",
    "mov [rcx + 0x30], r14",
    "mov [rcx + 0x38], r15",
    "lea rax, [rsp + 8]",
    "mov [rcx + 0x40], rax",
    "mov rax, [rsp]",
    "mov [rcx + 0x48], rax",
    "movaps [rcx + 0x50], xmm6",
    "movaps [rcx + 0x60], xmm7",
    "movaps [rcx + 0x70], xmm8",
    "movaps [rcx + 0x80], xmm9",
    "movaps [rcx + 0x90], xmm10",
    "movaps [rcx + 0xA0], xmm11",
    "movaps [rcx + 0xB0], xmm12",
    "movaps [rcx + 0xC0], xmm13",
    "movaps [rcx + 0xD0], xmm14",
    "movaps [rcx + 0xE0], xmm15",
    "sub rsp, 0x28",
    ".seh_stackalloc 0x28",
    ".seh_endprologue",
    "mov rcx, r8",
    "call rdx",
    "add rsp, 0x28",
    "ret",
    ".seh_endproc",
    ".p2align 4",
    ".globl cac_guard_land",
    "cac_guard_land:",
    "mov rbx, [rcx + 0x00]",
    "mov rbp, [rcx + 0x08]",
    "mov rdi, [rcx + 0x10]",
    "mov rsi, [rcx + 0x18]",
    "mov r12, [rcx + 0x20]",
    "mov r13, [rcx + 0x28]",
    "mov r14, [rcx + 0x30]",
    "mov r15, [rcx + 0x38]",
    "movaps xmm6, [rcx + 0x50]",
    "movaps xmm7, [rcx + 0x60]",
    "movaps xmm8, [rcx + 0x70]",
    "movaps xmm9, [rcx + 0x80]",
    "movaps xmm10, [rcx + 0x90]",
    "movaps xmm11, [rcx + 0xA0]",
    "movaps xmm12, [rcx + 0xB0]",
    "movaps xmm13, [rcx + 0xC0]",
    "movaps xmm14, [rcx + 0xD0]",
    "movaps xmm15, [rcx + 0xE0]",
    "mov rsp, [rcx + 0x40]",
    "mov r11, [rcx + 0x48]",
    "xor eax, eax",
    // The ABI wants the direction flag clear at every call and return; faulted code may have set it.
    "cld",
    "jmp r11",
);

unsafe extern "C" {
    /// rcx = buffer, rdx = function, r8 = its argument. Returns the function's value, or 0 after a fault.
    fn cac_guard_enter(buf: *mut JmpBuf, f: unsafe extern "C" fn(*mut c_void) -> u64, arg: *mut c_void) -> u64;
    fn cac_guard_land();
}

const AV: u32 = 0xC000_0005;
const ILLEGAL: u32 = 0xC000_001D;
const DIV0: u32 = 0xC000_0094;
const PRIVILEGED: u32 = 0xC000_0096;
const IN_PAGE_ERROR: u32 = 0xC000_0006;
const CONTINUE_EXECUTION: i32 = -1;
const CONTINUE_SEARCH: i32 = 0;

/// The calling thread's stack bounds from the TEB (gs:[0x10] limit, gs:[0x08] base).
fn stack_bounds() -> (u64, u64) {
    let (limit, base): (u64, u64);
    // SAFETY: reads two fields of the thread environment block through gs.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x10]", out(reg) limit, options(nostack, readonly, preserves_flags));
        std::arch::asm!("mov {}, gs:[0x08]", out(reg) base, options(nostack, readonly, preserves_flags));
    }
    (limit, base)
}

/// Runs first for every exception in the process, so it must claim only faults that belong to a
/// guard that is running right now on this thread. It claims one when ALL hold:
/// - it is a hardware fault the CPU raised (code is one of the five below, the record is
///   continuable, and `ExceptionAddress` is the instruction pointer in the context: a software
///   `RaiseException` with the same code does not qualify);
/// - this thread is inside `guarded` (its TLS slot holds a buffer that lies inside this thread's
///   stack, 16-aligned) and that buffer has not caught a fault yet;
/// - the faulting stack pointer is inside this thread's stack and below the guard's own frame, so
///   the fault happened in code the guard called.
/// Anything else goes on to the game's own handlers untouched, and `GetLastError` is left as found.
/// What it cannot know: a routine called inside a guard that takes a fault on purpose and handles
/// it with its own `__try` would be taken over (the VEH runs before frame handlers); none of the
/// routines planned for the adapter is known to do that. Also, a VEH the game registers later with
/// "first" set runs before this one; a hardware fault inside a guard would then reach it first.
unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    let saved = GetLastError();
    let verdict = claim(info);
    SetLastError(saved);
    verdict
}

unsafe fn claim(info: *mut EXCEPTION_POINTERS) -> i32 {
    let rec = &*(*info).ExceptionRecord;
    let code = rec.ExceptionCode as u32;
    if !matches!(code, AV | ILLEGAL | DIV0 | PRIVILEGED | IN_PAGE_ERROR) {
        return CONTINUE_SEARCH;
    }
    let ctx = &mut *(*info).ContextRecord;
    if rec.ExceptionFlags & 1 != 0 || rec.ExceptionAddress as u64 != ctx.Rip {
        return CONTINUE_SEARCH; // non-continuable, or raised by software rather than by the CPU
    }
    let (limit, base) = stack_bounds();
    let buf = active();
    // The slot may be stale (a guard abandoned some other way): check the pointer before using it.
    if buf.is_null() || (buf as u64) < limit || (buf as u64) + std::mem::size_of::<JmpBuf>() as u64 > base || (buf as usize) % 16 != 0 {
        return CONTINUE_SEARCH;
    }
    if (*buf).faulted != 0 {
        return CONTINUE_SEARCH;
    }
    if ctx.Rsp < limit || ctx.Rsp >= base || ctx.Rsp >= (*buf).regs[8] {
        return CONTINUE_SEARCH;
    }
    (*buf).faulted = 1;
    (*buf).code = code;
    (*buf).address = rec.ExceptionAddress as usize;
    // For an access violation, ExceptionInformation[1] is the address that was touched.
    (*buf).data = if code == AV && rec.NumberParameters >= 2 { rec.ExceptionInformation[1] } else { 0 };
    // The thread continues in `cac_guard_land` with rcx = the buffer; everything else is restored there.
    ctx.Rip = cac_guard_land as unsafe extern "C" fn() as usize as u64;
    ctx.Rcx = buf as u64;
    CONTINUE_EXECUTION
}

static INSTALL: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Allocates the TLS slot and registers the handler (first in the chain), once. False if the system
/// refused; `guarded` then runs its closure without protection.
pub fn install() -> bool {
    let mut done = INSTALL.lock().unwrap_or_else(|e| e.into_inner());
    *done.get_or_insert_with(|| {
        // SAFETY: allocates a slot, then registers a handler that only acts for threads inside `guarded`.
        unsafe {
            let slot = TlsAlloc();
            if slot == NO_SLOT {
                return false;
            }
            SLOT.store(slot, Relaxed);
            if AddVectoredExceptionHandler(1, Some(handler)).is_null() {
                SLOT.store(NO_SLOT, Relaxed);
                TlsFree(slot);
                return false;
            }
        }
        true
    })
}

struct Slot<F, R> {
    f: Option<F>,
    out: Option<R>,
    panicked: bool,
}

/// A panic must not unwind through the assembly frame (it has unwind info for the stack only, no
/// handler), so it is caught here and reported like a fault.
unsafe extern "C" fn trampoline<F: FnOnce() -> R, R>(p: *mut c_void) -> u64 {
    let slot = &mut *(p as *mut Slot<F, R>);
    let f = slot.f.take().expect("closure present");
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => slot.out = Some(v),
        Err(_) => slot.panicked = true,
    }
    0
}

/// Runs `f`; a hardware fault inside it (or in anything it calls on this thread) comes back as `Err`.
/// Requires `install()` to have succeeded (without it the closure runs unprotected and a fault is
/// not caught).
pub fn guarded<F: FnOnce() -> R, R>(f: F) -> Result<R, Fault> {
    if SLOT.load(Relaxed) == NO_SLOT {
        return Ok(f());
    }
    // The TLS calls set the thread's last-error value; the game may be about to read its own.
    // SAFETY: plain reads and writes of this thread's last-error value.
    let last_error = unsafe { GetLastError() };
    let mut slot = Slot { f: Some(f), out: None, panicked: false };
    let mut buf = JmpBuf::new();
    let buf_ptr: *mut JmpBuf = &mut buf;
    let previous = set_active(buf_ptr);
    // SAFETY: `buf` and `slot` outlive the call; the handler only writes `buf` and redirects here.
    unsafe {
        cac_guard_enter(buf_ptr, trampoline::<F, R>, &mut slot as *mut Slot<F, R> as *mut c_void);
    }
    set_active(previous);
    unsafe { SetLastError(last_error) };
    // SAFETY: plain reads of a buffer the handler may have written behind the compiler's back.
    let (faulted, code, address, data) = unsafe {
        (
            std::ptr::read_volatile(&(*buf_ptr).faulted),
            std::ptr::read_volatile(&(*buf_ptr).code),
            std::ptr::read_volatile(&(*buf_ptr).address),
            std::ptr::read_volatile(&(*buf_ptr).data),
        )
    };
    if faulted != 0 {
        // The closure and what it owned were abandoned mid-run: leaked on purpose, never dropped.
        std::mem::forget(slot);
        return Err(Fault { code, address, data });
    }
    if slot.panicked {
        return Err(Fault { code: PANIC, address: 0, data: 0 });
    }
    Ok(slot.out.take().expect("the closure ran to the end"))
}

/// The first runtime experiment: no game code involved. Checks, on the calling thread, that
/// (1) a normal call returns its value, (2) a call to address 0x10 comes back as an access
/// violation at 0x10 with the touched address recorded, (3) stack data survives the fault (the
/// callee-saved registers' restore is checked in the binary by check.py, not here), (4) a second
/// guarded call works after the fault, (5) a divide by zero and an illegal instruction are
/// recognised, (6) a panic comes back as an error, (7) nesting works. Returns a one-line report;
/// `Err` carries what went wrong.
pub fn self_test() -> Result<String, String> {
    if !install() {
        return Err("the exception handler could not be registered".into());
    }
    match guarded(|| 7u32) {
        Ok(7) => {}
        other => return Err(format!("normal call gave {other:?}")),
    }
    let bad = guarded(|| {
        // SAFETY: deliberately wrong: jumps to an unmapped address to provoke an access violation.
        let f: extern "C" fn() = unsafe { std::mem::transmute(0x10usize) };
        f();
    });
    match bad {
        Err(Fault { code: AV, address: 0x10, data: 0x10 }) => {}
        other => return Err(format!("call to 0x10 gave {other:?}")),
    }
    // Stack data live across a faulting guard must be unchanged.
    let keep = [1u64, 2, 3, 4, 5, 6, 7, 8];
    let _ = guarded(|| {
        let f: extern "C" fn() = unsafe { std::mem::transmute(0x10usize) };
        f();
    });
    if std::hint::black_box(keep) != [1, 2, 3, 4, 5, 6, 7, 8] {
        return Err("locals changed across a fault".into());
    }
    match guarded(|| 9u32) {
        Ok(9) => {}
        other => return Err(format!("call after a fault gave {other:?}")),
    }
    // Other hardware faults: divide by zero, illegal instruction.
    let div0 = guarded(|| unsafe {
        std::arch::asm!("xor edx, edx", "xor ecx, ecx", "mov eax, 1", "div ecx", out("eax") _, out("ecx") _, out("edx") _);
    });
    if !matches!(div0, Err(Fault { code: DIV0, .. })) {
        return Err(format!("divide by zero gave {div0:?}"));
    }
    let ud = guarded(|| unsafe { std::arch::asm!("ud2") });
    if !matches!(ud, Err(Fault { code: ILLEGAL, .. })) {
        return Err(format!("ud2 gave {ud:?}"));
    }
    // A panic inside the guard comes back as an error, not as an unwind through the assembly.
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let panicked = guarded(|| -> u32 { panic!("self-test panic") });
    std::panic::set_hook(quiet);
    if !matches!(panicked, Err(Fault { code: PANIC, .. })) {
        return Err(format!("panic inside a guard gave {panicked:?}"));
    }
    let nested = guarded(|| {
        let inner = guarded(|| {
            let f: extern "C" fn() = unsafe { std::mem::transmute(0x20usize) };
            f();
        });
        (inner.is_err(), guarded(|| 3u32).ok())
    });
    match nested {
        Ok((true, Some(3))) => {}
        other => return Err(format!("nested guards gave {other:?}")),
    }
    Ok("guard self-test passed: normal return, access violation at 0x10 caught, stack data kept, reuse, divide by zero and ud2 recognised, panic caught, nesting fine".into())
}
