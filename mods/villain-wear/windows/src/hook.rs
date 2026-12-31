//! Copy of the Vicky mod's `hook.rs` (same author, GPL-3.0-or-later). DIVERGED: `write_live` and
//! `other_threads` here fail closed (any thread that cannot be listed, opened, suspended or read
//! stops the write; nothing allocates or logs while threads are suspended; threads are resumed by a
//! drop guard); the Vicky mod's copy still writes in those cases. A thread created after the
//! snapshot is not seen (a window of milliseconds; a new thread starts at its own entry point).
//!
//! Small hooks in the game's code, ported from Darner's `darner_loader::callhook` (GPL-3.0-or-later,
//! by TrustNo1 and Darner's contributors): a `call rel32` redirected to a thunk, or a function
//! entry turned into a jump to one. The thunk saves every volatile register, the flags and
//! xmm0-5, calls a routine of ours with a pointer to the saved general registers ([`Regs`]),
//! restores everything, runs the bytes it replaced and jumps on to the original code.
//!
//! The difference from Darner: Darner writes the game's code before any game thread runs; a
//! DLL comes in while the game runs. So every write here is made with all other threads of the
//! process suspended and none of them inside the bytes being changed ([`write_live`]).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_CONTROL_AMD64, FlushInstructionCache, GetThreadContext,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_FREE, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread,
    SuspendThread, GetExitCodeThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

/// `GetExitCodeThread` answer for a thread that is still running.
const STILL_ACTIVE: u32 = 259;

/// The general registers as the thunk saved them, lowest address first; `ret` is the return
/// address on the stack.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Regs {
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub flags: u64,
    pub ret: u64,
}

/// Called before the hooked code, with the saved registers.
pub type Before = unsafe extern "win64" fn(*mut Regs);

/// Whether `code` (5 bytes at address `site`) is `call target`.
pub fn is_call_to(code: &[u8], site: usize, target: usize) -> bool {
    code.len() >= 5
        && code[0] == 0xE8
        && (site as i64 + 5 + i64::from(i32::from_le_bytes([code[1], code[2], code[3], code[4]]))) as usize == target
}

/// The thunk: saves, calls `before`, restores, runs `replaced`, jumps to `resume`.
fn before_thunk(before: usize, replaced: &[u8], resume: usize) -> Vec<u8> {
    let mut c = vec![0x9C, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53];
    c.extend([0x48, 0x81, 0xEC, 0x88, 0, 0, 0]); // sub rsp, 0x88
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x7F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]); // movdqu [rsp+..], xmmN
    }
    c.extend([0x48, 0x8D, 0x8C, 0x24, 0x88, 0, 0, 0]); // lea rcx, [rsp+0x88]: the saved registers
    c.extend([0x48, 0xB8]);
    c.extend((before as u64).to_le_bytes()); // mov rax, before
    c.extend([0xFF, 0xD0]); // call rax
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x6F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]); // movdqu xmmN, [rsp+..]
    }
    c.extend([0x48, 0x81, 0xC4, 0x88, 0, 0, 0]); // add rsp, 0x88
    c.extend([0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59, 0x58, 0x9D]);
    c.extend(replaced);
    c.extend([0xFF, 0x25, 0, 0, 0, 0]); // jmp [rip]
    c.extend((resume as u64).to_le_bytes());
    c
}

/// A fresh 64 KiB allocation within rel32 reach of `near_to`, read-write.
fn alloc_near(near_to: usize) -> Result<*mut u8, String> {
    const GRANULE: usize = 0x1_0000;
    const REACH: usize = 0x7000_0000;
    let low = near_to.saturating_sub(REACH).max(0x1_0000);
    let high = near_to.saturating_add(REACH);
    // Downward from the target first, then upward.
    for upward in [false, true] {
        let mut at = (near_to & !(GRANULE - 1)).wrapping_sub(if upward { 0 } else { GRANULE });
        loop {
            if (!upward && at < low) || (upward && at > high) {
                break;
            }
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: a query of our own address space.
            if unsafe { VirtualQuery(at as *const c_void, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
                break;
            }
            if info.State == MEM_FREE {
                let start = (info.BaseAddress as usize + GRANULE - 1) & !(GRANULE - 1);
                let end = info.BaseAddress as usize + info.RegionSize;
                if end >= GRANULE {
                    let try_at = if upward { start } else { (end - GRANULE) & !(GRANULE - 1) };
                    if try_at >= start && try_at <= end - GRANULE {
                        // SAFETY: an allocation at a free address of our process.
                        let p = unsafe { VirtualAlloc(try_at as *const c_void, GRANULE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                        if !p.is_null() {
                            return Ok(p.cast());
                        }
                    }
                }
            }
            at = if upward {
                info.BaseAddress as usize + info.RegionSize
            } else {
                let start = if info.State == MEM_FREE || info.AllocationBase.is_null() {
                    info.BaseAddress as usize
                } else {
                    info.AllocationBase as usize
                };
                if start < low + GRANULE {
                    break;
                }
                (start - GRANULE) & !(GRANULE - 1)
            };
        }
    }
    Err(format!("no free memory within reach of {near_to:#x}"))
}

/// Pages of our own thunks (start, length): a hook that finds its target inside one of them is already in place.
static OUR_CODE: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// Whether `addr` is inside one of our thunks.
/// Whether `live` (bytes read at `at`) is `want`, or `want` with its prologue replaced by one of our entry hooks:
/// `jmp rel32` into our own code, `nop` padding, then `want`'s remaining bytes unchanged.
pub fn same_or_hooked(at: usize, live: &[u8], want: &[u8]) -> bool {
    detour_pad(live, want).is_some_and(|_| live == want || is_our_code(jmp_target(at, live)))
}

/// Whether `live` is `want`, or `want` behind any `jmp rel32` detour (ours or another loader's).
/// Only for routines we call and never patch ourselves: a detour there still runs the routine.
/// Bandaid's larp-recomp and LARP_TTAS_SPINFIX detour the scene lock routines this way.
pub fn same_or_detoured(live: &[u8], want: &[u8]) -> bool {
    detour_pad(live, want).is_some_and(|pad| pad <= 12)
}

/// Whether `live` is `want`, or the routine's entry starts with another loader's detour (`jmp rel32`, `jmp [rip+0]`,
/// 6-byte `jmp [rip+disp32]`, or 12-byte `movabs rax; jmp rax`). Only for routines we CALL and never patch: a detour
/// at the entry still runs the routine (Bandaid, VISE, ViceHook, VISF, MinHook, SafetyHook, ExtendedShops).
pub fn call_site_ok(live: &[u8], want: &[u8]) -> bool {
    if live == want {
        return true;
    }
    if live.len() != want.len() || live.len() < 5 {
        return false;
    }
    live[0] == 0xE9
        || (live.len() >= 14 && live[..6] == [0xFF, 0x25, 0, 0, 0, 0])
        || (live.len() >= 6 && live[0] == 0xFF && live[1] == 0x25 && live[2..6] != [0, 0, 0, 0])
        || (live.len() >= 12 && live[0] == 0x48 && live[1] == 0xB8 && live[10] == 0xFF && live[11] == 0xE0)
}

#[derive(Clone, Copy)]
enum ForeignDetourKind {
    AbsRip0,
    RipRelIndirect,
    Rel32,
    MovRaxJmp,
}

struct ForeignDetour {
    kind: ForeignDetourKind,
    target: usize,
    patch_len: usize,
}

fn decode_foreign_detour(entry: usize, found: &[u8], what: &'static str) -> Result<Option<ForeignDetour>, String> {
    if found.len() >= 14 && found[..6] == [0xFF, 0x25, 0x00, 0x00, 0x00, 0x00] {
        let prev = u64::from_le_bytes(found[6..14].try_into().unwrap()) as usize;
        if prev < 0x1_0000 || is_our_code(prev) {
            return Err(format!("{what}: existing jmp [rip] target {prev:#x} at {entry:#x} is invalid or ours"));
        }
        return Ok(Some(ForeignDetour { kind: ForeignDetourKind::AbsRip0, target: prev, patch_len: 14 }));
    }
    if found.len() >= 6 && found[0] == 0xFF && found[1] == 0x25 && found[2..6] != [0, 0, 0, 0] {
        let disp = i32::from_le_bytes([found[2], found[3], found[4], found[5]]);
        let slot = entry.wrapping_add(6).wrapping_add_signed(disp as isize);
        let prev = crate::mem::u64(slot).unwrap_or(0) as usize;
        if prev < 0x1_0000 || is_our_code(prev) {
            return Err(format!("{what}: existing jmp [rip+disp32] target {prev:#x} via {slot:#x} at {entry:#x} is invalid or ours"));
        }
        return Ok(Some(ForeignDetour { kind: ForeignDetourKind::RipRelIndirect, target: prev, patch_len: 6 }));
    }
    if found.len() >= 5 && found[0] == 0xE9 {
        let rel = i32::from_le_bytes([found[1], found[2], found[3], found[4]]);
        let prev = (entry as i64 + 5 + i64::from(rel)) as usize;
        if prev < 0x1_0000 || is_our_code(prev) {
            return Err(format!("{what}: existing jmp rel32 target {prev:#x} at {entry:#x} is invalid or ours"));
        }
        return Ok(Some(ForeignDetour { kind: ForeignDetourKind::Rel32, target: prev, patch_len: 5 }));
    }
    if found.len() >= 12 && found[0] == 0x48 && found[1] == 0xB8 && found[10] == 0xFF && found[11] == 0xE0 {
        let prev = u64::from_le_bytes(found[2..10].try_into().unwrap()) as usize;
        if prev < 0x1_0000 || is_our_code(prev) {
            return Err(format!("{what}: existing movabs+jmp target {prev:#x} at {entry:#x} is invalid or ours"));
        }
        return Ok(Some(ForeignDetour { kind: ForeignDetourKind::MovRaxJmp, target: prev, patch_len: 12 }));
    }
    Ok(None)
}

fn build_chain_patch(entry: usize, found: &[u8], det: &ForeignDetour, thunk: usize, what: &'static str) -> Result<Patch, String> {
    let new = match det.kind {
        ForeignDetourKind::AbsRip0 => {
            let mut b = vec![0xFF, 0x25, 0x00, 0x00, 0x00, 0x00];
            b.extend((thunk as u64).to_le_bytes());
            b
        }
        ForeignDetourKind::RipRelIndirect => {
            let mut b = vec![0xE9];
            b.extend(rel32(entry + 5, thunk)?);
            b.push(0x90);
            b
        }
        ForeignDetourKind::Rel32 => {
            let mut b = vec![0xE9];
            b.extend(rel32(entry + 5, thunk)?);
            b
        }
        ForeignDetourKind::MovRaxJmp => {
            let mut b = vec![0x48, 0xB8];
            b.extend((thunk as u64).to_le_bytes());
            b.extend([0xFF, 0xE0]);
            b
        }
    };
    Ok(Patch { at: entry, expected: found[..det.patch_len].to_vec(), new, what })
}

/// `Some(0)` when `live == want`; `Some(pad)` when `live` is `jmp rel32`, then `nop`/`int3` padding
/// then `want[pad..]` unchanged; `None` otherwise.
fn detour_pad(live: &[u8], want: &[u8]) -> Option<usize> {
    if live == want {
        return Some(0);
    }
    if live.len() != want.len() || live.len() < 5 || live[0] != 0xE9 {
        return None;
    }
    let pad = 5 + live[5..].iter().take_while(|&&b| b == 0x90 || b == 0xCC).count();
    (live[pad..] == want[pad..]).then_some(pad)
}

fn jmp_target(at: usize, live: &[u8]) -> usize {
    (at as i64 + 5 + i64::from(i32::from_le_bytes([live[1], live[2], live[3], live[4]]))) as usize
}

pub fn is_our_code(addr: usize) -> bool {
    OUR_CODE.lock().is_ok_and(|v| v.iter().any(|&(s, l)| addr >= s && addr < s + l))
}

/// Our code on a fresh page near `near_to`, made executable.
pub(crate) fn place(near_to: usize, code: &[u8]) -> Result<usize, String> {
    if code.len() > 4096 {
        return Err(format!("thunk too large ({} bytes > 4096)", code.len()));
    }
    let page = alloc_near(near_to)?;
    // SAFETY: a fresh writable allocation of ours, 64 KiB; `code.len() <= 4096`.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len()) };
    let mut old = 0;
    // SAFETY: our page.
    if unsafe { VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut old) } == 0 {
        unsafe { VirtualFree(page as _, 0, MEM_RELEASE) };
        return Err("VirtualProtect(thunk) failed".into());
    }
    unsafe { FlushInstructionCache(GetCurrentProcess(), page as _, code.len()) };
    if let Ok(mut v) = OUR_CODE.lock() {
        v.push((page as usize, 4096));
    }
    Ok(page as usize)
}

fn rel32(from_end: usize, to: usize) -> Result<[u8; 4], String> {
    i32::try_from(to as i64 - from_end as i64).map(i32::to_le_bytes).map_err(|_| "thunk out of rel32 reach".to_string())
}

/// A change to the game's code: `new` over `expected` at `at`.
pub struct Patch {
    pub at: usize,
    pub expected: Vec<u8>,
    pub new: Vec<u8>,
    pub what: &'static str,
}

/// The patch that redirects the `call target` at `site` to a thunk running `before`. With
/// `skippable`, `before` may leave the call out: it sets `Regs::rax` to 0 for the call to be made,
/// or to the value the caller is to see in its place.
pub fn redirect_call(site: usize, target: usize, before: Before, skippable: bool, what: &'static str) -> Result<Patch, String> {
    if is_our_code(target) {
        return Err(format!("{what}: the call at {site:#x} already goes to one of our own thunks; not hooked a second time"));
    }
    let mut found = [0u8; 5];
    if !crate::mem::bytes(site, &mut found) || !is_call_to(&found, site, target) {
        return Err(format!("{what}: bytes at {site:#x} are {found:02x?}, not a call to {target:#x}"));
    }
    let mut code = before_thunk(before as usize, &[], target);
    if skippable {
        let at = code.len() - 14;
        code.splice(at..at, [0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]); // test rax, rax; jz +1; ret
    }
    let thunk = place(site, &code)?;
    let mut call = vec![0xE8];
    call.extend(rel32(site + 5, thunk)?);
    Ok(Patch { at: site, expected: found.to_vec(), new: call, what })
}

/// The patch that turns the entry `entry`, whose first bytes must be `prologue` (whole,
/// position-independent instructions, at least 5 bytes), into a jump to a thunk running `before`.
pub fn hook_entry(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<Patch, String> {
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) || found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?}"));
    }
    let thunk = place(entry, &before_thunk(before as usize, prologue, entry + prologue.len()))?;
    let mut jump = vec![0xE9];
    jump.extend(rel32(entry + 5, thunk)?);
    jump.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: prologue.to_vec(), new: jump, what })
}

/// Entry hook whose `before` also gets `rbx` (the caller's, untouched by the thunk) as its second argument; it may
/// change the saved argument registers. Added for hair collision (port of Modmee 0.41.1 hairhit.inc's stub).
pub type BeforeRbx = unsafe extern "win64" fn(*mut Regs, u64);

/// `mov rdx, rbx` right after the thunk's `lea rcx, [rsp+0x88]` (the 2nd argument of the call).
fn with_rbx_arg(mut code: Vec<u8>) -> Result<Vec<u8>, String> {
    const LEA: [u8; 8] = [0x48, 0x8D, 0x8C, 0x24, 0x88, 0, 0, 0];
    let at = code.windows(8).position(|w| w == LEA).ok_or("thunk layout changed")? + 8;
    code.splice(at..at, [0x48, 0x89, 0xDA]);
    Ok(code)
}

pub fn hook_entry_rbx(entry: usize, prologue: &[u8], before: BeforeRbx, what: &'static str) -> Result<Patch, String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue < 5 bytes"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} differ"));
    }
    let code = with_rbx_arg(before_thunk(before as usize, prologue, entry + prologue.len()))?;
    let thunk = place(entry, &code)?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

/// Like [`hook_entry`], but `before` may answer for the function: `Regs::rax` 0 runs it, non-zero returns `rax`.
pub fn hook_entry_skippable(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<Patch, String> {
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) || found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?}"));
    }
    let mut code = before_thunk(before as usize, prologue, entry + prologue.len());
    let at = code.len() - 14 - prologue.len();
    code.splice(at..at, [0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]); // test rax, rax; jz +1; ret
    let thunk = place(entry, &code)?;
    let mut jump = vec![0xE9];
    jump.extend(rel32(entry + 5, thunk)?);
    jump.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: prologue.to_vec(), new: jump, what })
}

/// Like [`hook_entry`], but also chains in front of an existing 14-byte `jmp [rip+0]` (`ff 25 00 00 00 00 <u64>`,
/// e.g. VISE) or 5-byte `jmp rel32` (`e9 <i32>`) detour already placed at `entry`. Returns `(patch, chained)`.
pub fn hook_entry_chainable(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<(Patch, bool), String> {
    chainable(entry, prologue, before, what, false)
}

/// `test rax, rax; jz +3; xor eax, eax; ret`, in front of the replaced bytes: `before` leaves `regs.rax` 0 for the
/// call to go on, or sets it non-zero to refuse it, and the routine then returns 0 without running (nor a detour
/// chained behind).
const REFUSE: [u8; 8] = [0x48, 0x85, 0xC0, 0x74, 0x03, 0x31, 0xC0, 0xC3];

/// [`hook_entry_chainable`] for a routine whose 0 return is its own refusal: `before` may refuse the call (see
/// [`REFUSE`]); it must set `regs.rax` to 0 whenever the call goes on.
pub fn hook_entry_chainable_refusing(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<(Patch, bool), String> {
    chainable(entry, prologue, before, what, true)
}

/// `before_thunk(before, replaced, resume)`, with [`REFUSE`] spliced in after the registers are restored when `refuse`.
fn entry_thunk(before: Before, replaced: &[u8], resume: usize, refuse: bool) -> Vec<u8> {
    let mut code = before_thunk(before as usize, replaced, resume);
    if refuse {
        let at = code.len() - 14 - replaced.len();
        code.splice(at..at, REFUSE);
    }
    code
}

fn chainable(entry: usize, prologue: &[u8], before: Before, what: &'static str, refuse: bool) -> Result<(Patch, bool), String> {
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found == prologue {
        let thunk = place(entry, &entry_thunk(before, prologue, entry + prologue.len(), refuse))?;
        let mut jump = vec![0xE9];
        jump.extend(rel32(entry + 5, thunk)?);
        jump.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: prologue.to_vec(), new: jump, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let thunk = place(entry, &entry_thunk(before, &[], det.target, refuse))?;
        return Ok((build_chain_patch(entry, &found, &det, thunk, what)?, true));
    }
    Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?} (or jmp detour)"))
}

/// Like [`hook_entry_rbx`], also chaining in front of any supported foreign detour at `entry`.
pub fn hook_entry_rbx_chainable(entry: usize, prologue: &[u8], before: BeforeRbx, what: &'static str) -> Result<(Patch, bool), String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue < 5 bytes"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found == prologue {
        let code = with_rbx_arg(before_thunk(before as usize, prologue, entry + prologue.len()))?;
        let thunk = place(entry, &code)?;
        let mut new = vec![0xE9];
        new.extend(rel32(entry + 5, thunk)?);
        new.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: found, new, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let code = with_rbx_arg(before_thunk(before as usize, &[], det.target))?;
        let thunk = place(entry, &code)?;
        return Ok((build_chain_patch(entry, &found, &det, thunk, what)?, true));
    }
    Err(format!("{what}: bytes at {entry:#x} differ"))
}

/// Like [`hook_entry_skippable`], also chaining in front of any supported foreign detour at `entry`.
pub fn hook_entry_skippable_chainable(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<(Patch, bool), String> {
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found == prologue {
        let mut code = before_thunk(before as usize, prologue, entry + prologue.len());
        let at = code.len() - 14 - prologue.len();
        code.splice(at..at, [0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]);
        let thunk = place(entry, &code)?;
        let mut jump = vec![0xE9];
        jump.extend(rel32(entry + 5, thunk)?);
        jump.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: prologue.to_vec(), new: jump, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let mut code = before_thunk(before as usize, &[], det.target);
        let at = code.len() - 14;
        code.splice(at..at, [0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]);
        let thunk = place(entry, &code)?;
        return Ok((build_chain_patch(entry, &found, &det, thunk, what)?, true));
    }
    Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?} (or jmp detour)"))
}

/// Like [`before_thunk`] for mid-function sites where `rsp` may be either 0 or 8 mod 16: dynamically aligns `rsp`
/// to 16 bytes before calling `before`, preserving `rbp` and pointing `rcx` at the saved `Regs`.
fn mid_thunk(before: usize, replaced: &[u8], resume: usize) -> Vec<u8> {
    let mut c = vec![0x9C, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53];
    c.extend([0x55, 0x48, 0x89, 0xE5]); // push rbp; mov rbp, rsp
    c.extend([0x48, 0x83, 0xE4, 0xF0]); // and rsp, -16
    c.extend([0x48, 0x81, 0xEC, 0x80, 0, 0, 0]); // sub rsp, 0x80 (0x20 shadow + 6*0x10 xmm)
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x7F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]); // movdqu [rsp+..], xmmN
    }
    c.extend([0x48, 0x8D, 0x4D, 0x08]); // lea rcx, [rbp+8]: the saved Regs
    c.extend([0x48, 0xB8]);
    c.extend((before as u64).to_le_bytes()); // mov rax, before
    c.extend([0xFF, 0xD0]); // call rax
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x6F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]); // movdqu xmmN, [rsp+..]
    }
    c.extend([0x48, 0x89, 0xEC, 0x5D]); // mov rsp, rbp; pop rbp
    c.extend([0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59, 0x58, 0x9D]);
    c.extend(replaced);
    c.extend([0xFF, 0x25, 0, 0, 0, 0]); // jmp [rip]
    c.extend((resume as u64).to_le_bytes());
    c
}

pub fn hook_mid(at: usize, bytes: &[u8], before: Before, what: &'static str) -> Result<Patch, String> {
    let mut found = vec![0u8; bytes.len()];
    if !crate::mem::bytes(at, &mut found) || found != bytes {
        return Err(format!("{what}: bytes at {at:#x} are {found:02x?}, expected {bytes:02x?}"));
    }
    let thunk = place(at, &mid_thunk(before as usize, bytes, at + bytes.len()))?;
    let mut jump = vec![0xE9];
    jump.extend(rel32(at + 5, thunk)?);
    jump.resize(bytes.len(), 0x90);
    Ok(Patch { at, expected: bytes.to_vec(), new: jump, what })
}

/// Called AFTER the hooked routine returned, with its first argument (rcx at entry).
pub type After = unsafe extern "win64" fn(usize);

/// Offsets inside the post-call stub page: the unwind info and its function table entry.
const AFTER_UNWIND: usize = 0x80;
const AFTER_RF: usize = 0x90;

/// The post-call stub. Ported from Modmee posehook.inc `st_hook_build` (KLVS, Z-ROX), GPL-3.0-or-later: the stub
/// keeps rcx, runs the routine (its own first bytes, then on into it), keeps its rax, calls `after(rcx)` and returns
/// the routine's rax. Its unwind data (push rbx; push rsi; sub rsp, 0x28) follows at `AFTER_UNWIND`, the function
/// table entry at `AFTER_RF` (offsets from the page).
pub fn after_stub(page: usize, after: usize, replaced: &[u8], resume: usize) -> Vec<u8> {
    after_stub_with(page, after, &[], replaced, resume)
}

/// [`after_stub`] with `extra` (position-independent, touching only rdx/r8/r9) run between `mov rcx, rbx` and the
/// call of `after`; empty `extra` gives exactly [`after_stub`]'s bytes. The frame is the same, so is the unwind data.
fn after_stub_with(page: usize, after: usize, extra: &[u8], replaced: &[u8], resume: usize) -> Vec<u8> {
    let mut c = vec![0x53, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCB]; // push rbx; push rsi; sub rsp,28h; mov rbx,rcx
    let call_at = c.len();
    c.extend([0xE8, 0, 0, 0, 0]); // call tramp (patched below)
    c.extend([0x48, 0x89, 0xC6]); // mov rsi, rax
    c.extend([0x48, 0x89, 0xD9]); // mov rcx, rbx
    c.extend(extra);
    c.extend([0x48, 0xB8]);
    c.extend((after as u64).to_le_bytes()); // mov rax, after
    c.extend([0xFF, 0xD0]); // call rax
    c.extend([0x48, 0x89, 0xF0, 0x48, 0x83, 0xC4, 0x28, 0x5E, 0x5B, 0xC3]); // mov rax,rsi; add rsp,28h; pop rsi; pop rbx; ret
    let stub_end = c.len();
    let tramp = c.len();
    let rel = (tramp as i32 - (call_at as i32 + 5)).to_le_bytes();
    c[call_at + 1..call_at + 5].copy_from_slice(&rel);
    c.extend(replaced);
    c.extend([0xFF, 0x25, 0, 0, 0, 0]); // jmp [rip]
    c.extend((resume as u64).to_le_bytes());
    assert!(c.len() <= AFTER_UNWIND, "post-call stub too long");
    c.resize(AFTER_UNWIND, 0xCC);
    // UNWIND_INFO v1: prolog 6 bytes, 3 codes: at 6 alloc small 0x28, at 2 push rsi, at 1 push rbx (Modmee's bytes)
    c.extend([0x01, 0x06, 0x03, 0x00, 0x06, 0x42, 0x02, 0x60, 0x01, 0x30, 0x00, 0x00]);
    c.resize(AFTER_RF, 0xCC);
    c.extend(0u32.to_le_bytes()); // BeginAddress (stub at the page start)
    c.extend((stub_end as u32).to_le_bytes()); // EndAddress
    c.extend((AFTER_UNWIND as u32).to_le_bytes()); // UnwindData
    let _ = page;
    c
}

/// The patch that turns `entry` (first bytes `prologue`: whole, position-independent instructions, at least 5 bytes)
/// into a jump to a post-call stub running `after(rcx)` once the routine returned (Modmee's pose-hook pattern).
/// The stub's unwind data is registered, so an exception can walk through it.
pub fn hook_entry_after(entry: usize, prologue: &[u8], after: After, what: &'static str) -> Result<Patch, String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue shorter than a jump"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) || found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?}"));
    }
    // the stub is position-independent but for `after` and `resume` (absolute), so it is built for any page
    let code = after_stub(0, after as usize, prologue, entry + prologue.len());
    let page = place(entry, &code)?;
    let rf = (page + AFTER_RF) as *const windows_sys::Win32::System::Diagnostics::Debug::IMAGE_RUNTIME_FUNCTION_ENTRY;
    // SAFETY: a function table entry inside our own executable page, RVAs relative to the page.
    let registered = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlAddFunctionTable(rf, 1, page as u64) };
    if !registered {
        crate::probe_live::emit_ext("hook_unwind_not_registered", &[("what", what.to_string())]);
    }
    let mut jump = vec![0xE9];
    jump.extend(rel32(entry + 5, page)?);
    jump.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: prologue.to_vec(), new: jump, what })
}

/// Like [`hook_entry_after`], but also chains onto an existing 14-byte `jmp [rip+0]` (`ff 25 00 00 00 00 <u64>`,
/// e.g. Modmee / Kerosene) or 5-byte `jmp rel32` (`e9 <i32>`) detour already placed at `entry`. Returns `(patch, chained)`.
pub fn hook_entry_after_chainable(entry: usize, prologue: &[u8], after: After, what: &'static str) -> Result<(Patch, bool), String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue shorter than a jump"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    let place_after = |replaced: &[u8], resume: usize| -> Result<usize, String> {
        let code = after_stub(0, after as usize, replaced, resume);
        let page = place(entry, &code)?;
        let rf = (page + AFTER_RF) as *const windows_sys::Win32::System::Diagnostics::Debug::IMAGE_RUNTIME_FUNCTION_ENTRY;
        // SAFETY: a function table entry inside our own executable page, RVAs relative to the page.
        let registered = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlAddFunctionTable(rf, 1, page as u64) };
        if !registered {
            crate::probe_live::emit_ext("hook_unwind_not_registered", &[("what", what.to_string())]);
        }
        Ok(page)
    };
    if found == prologue {
        let page = place_after(prologue, entry + prologue.len())?;
        let mut jump = vec![0xE9];
        jump.extend(rel32(entry + 5, page)?);
        jump.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: prologue.to_vec(), new: jump, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let page = place_after(&[], det.target)?;
        return Ok((build_chain_patch(entry, &found, &det, page, what)?, true));
    }
    Err(format!(
        "{what}: bytes at {entry:#x} are {:02x?}, expected {:02x?} (or jmp detour)",
        &found[..found.len().min(16)],
        &prologue[..prologue.len().min(16)]
    ))
}

/// Like [`hook_entry_after`], at the routine's epilogue (`tail_hook_logic`): its first bytes stay the title's.
pub fn hook_tail(base: usize, tail: &crate::tail_hook_logic::Tail, after: After, what: &'static str) -> Result<Patch, String> {
    use crate::tail_hook_logic as l;
    let at = base + tail.rva;
    let (mut keep, mut found) = ([0u8; l::KEEP.len()], vec![0u8; tail.bytes.len()]);
    if !crate::mem::bytes(base + tail.keep_rva, &mut keep) || keep != l::KEEP || !crate::mem::bytes(at, &mut found) || found != tail.bytes {
        return Err(format!("{what}: the end of the routine at {at:#x} is {found:02x?}, not the title's"));
    }
    let page = place(at, &l::page(tail, after as usize, at + l::PATCH))?;
    let rf = (page + l::TABLE) as *const windows_sys::Win32::System::Diagnostics::Debug::IMAGE_RUNTIME_FUNCTION_ENTRY;
    // SAFETY: a function table entry inside our own executable page, RVAs relative to the page.
    if !unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlAddFunctionTable(rf, 1, page as u64) } {
        crate::probe_live::emit_ext("hook_unwind_not_registered", &[("what", what.to_string())]);
    }
    let mut new = vec![0xE9];
    new.extend(rel32(at + 5, page)?);
    new.resize(l::PATCH, 0x90);
    Ok(Patch { at, expected: found[..l::PATCH].to_vec(), new, what })
}

/// No loader on Windows offers a shared detour chain: the caller hooks the entry itself.
pub fn join_chain(_entry: usize, _prologue: &[u8], _detour: usize, _original: &std::sync::atomic::AtomicUsize) -> Result<u64, String> {
    Err("no detour chain on Windows".to_owned())
}

pub fn join_chain_before(_entry: usize, _prologue: &[u8], _before: Before, _original: &'static std::sync::atomic::AtomicUsize) -> Result<u64, String> {
    Err("no detour chain on Windows".to_owned())
}

pub fn join_chain_refusing(_entry: usize, _prologue: &[u8], _before: Before, _original: &'static std::sync::atomic::AtomicUsize) -> Result<u64, String> {
    Err("no detour chain on Windows".to_owned())
}

pub fn leave_chain(_handle: u64) -> bool {
    false
}

/// Called AFTER the hooked routine returned, with its first argument (rcx at entry), the address its caller returns
/// to, and the tag given to [`hook_entry_after_tagged`] (which hooked routine this is).
pub type AfterTagged = unsafe extern "win64" fn(usize, usize, u64);

/// [`hook_entry_after`] for many routines sharing one `after`: the stub also passes the caller's return address (rdx,
/// read from the stub's frame: push rbx, push rsi, sub rsp 0x28 put it at [rsp+0x38]) and `tag` (r8). Same byte
/// check, same registered unwind data. Used by the native call tracer (native_trace.rs).
pub fn hook_entry_after_tagged(entry: usize, prologue: &[u8], after: AfterTagged, tag: u64, what: &'static str) -> Result<Patch, String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue shorter than a jump"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) || found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?}"));
    }
    let mut extra = vec![0x48, 0x8B, 0x54, 0x24, 0x38]; // mov rdx, [rsp+38h]: the caller's return address
    extra.extend([0x49, 0xB8]);
    extra.extend(tag.to_le_bytes()); // mov r8, tag
    let code = after_stub_with(0, after as usize, &extra, prologue, entry + prologue.len());
    let page = place(entry, &code)?;
    let rf = (page + AFTER_RF) as *const windows_sys::Win32::System::Diagnostics::Debug::IMAGE_RUNTIME_FUNCTION_ENTRY;
    // SAFETY: a function table entry inside our own executable page, RVAs relative to the page.
    let registered = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlAddFunctionTable(rf, 1, page as u64) };
    if !registered {
        crate::probe_live::emit_ext("hook_unwind_not_registered", &[("what", what.to_string())]);
    }
    let mut jump = vec![0xE9];
    jump.extend(rel32(entry + 5, page)?);
    jump.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: prologue.to_vec(), new: jump, what })
}

/// The patch that takes `p` back out (its own bytes expected, the original ones written). The thunk page stays
/// allocated: a thread still inside it returns through it normally.
/// Around a native handler `fn(ctx)`: `swap(ctx, tag)` before it, `restore(ctx, saved)` after it with what `swap`
/// returned. The handler runs from a copy of its whole-instruction `prologue`.
pub type Swap = unsafe extern "win64" fn(usize, u64) -> u64;
pub type Restore = unsafe extern "win64" fn(usize, u64);

/// Offsets inside the around-stub page: the unwind info and its function table entry (the stub is at most
/// 0x80 + 15 + 14 bytes, the same frame as the post-call stub: push rbx; push rsi; sub rsp, 0x28).
const AROUND_UNWIND: usize = 0xC0;
const AROUND_RF: usize = 0xD0;

pub fn around_stub(swap: usize, restore: usize, tag: u64, replaced: &[u8], resume: usize) -> Vec<u8> {
    let mut h = Vec::with_capacity(128);
    h.extend([0x53, 0x56]); // push rbx; push rsi (entered with rsp 8 mod 16: still 8 mod 16)
    h.extend([0x48, 0x83, 0xEC, 0x28]); // sub rsp, 0x28 (shadow space; rsp 16-aligned for the calls)
    h.extend([0x48, 0x89, 0xCB]); // mov rbx, rcx (ctx)
    h.extend([0x48, 0xBA]);
    h.extend(tag.to_le_bytes()); // mov rdx, tag
    h.extend([0x48, 0xB8]);
    h.extend((swap as u64).to_le_bytes());
    h.extend([0xFF, 0xD0]); // call swap(ctx, tag)
    h.extend([0x48, 0x89, 0xC6]); // mov rsi, rax (saved)
    h.extend([0x48, 0x89, 0xD9]); // mov rcx, rbx
    let call_pos = h.len();
    h.extend([0xE8, 0, 0, 0, 0]); // call the handler
    h.extend([0x48, 0x89, 0xD9]); // mov rcx, rbx
    h.extend([0x48, 0x89, 0xF2]); // mov rdx, rsi
    h.extend([0x48, 0x89, 0xC3]); // mov rbx, rax (its return value)
    h.extend([0x48, 0xB8]);
    h.extend((restore as u64).to_le_bytes());
    h.extend([0xFF, 0xD0]); // call restore(ctx, saved)
    h.extend([0x48, 0x89, 0xD8]); // mov rax, rbx
    h.extend([0x48, 0x83, 0xC4, 0x28]); // add rsp, 0x28
    h.extend([0x5E, 0x5B, 0xC3]); // pop rsi; pop rbx; ret
    let orig_pos = h.len();
    let rel = (orig_pos as i32) - ((call_pos + 5) as i32);
    h[call_pos + 1..call_pos + 5].copy_from_slice(&rel.to_le_bytes());
    h.extend(replaced);
    h.extend([0xFF, 0x25, 0, 0, 0, 0]);
    h.extend((resume as u64).to_le_bytes());
    assert!(h.len() <= AROUND_UNWIND, "around stub too long");
    h.resize(AROUND_UNWIND, 0xCC);
    // UNWIND_INFO v1 as the post-call stub's (Modmee's bytes): prolog 6 bytes, push rbx, push rsi, alloc 0x28
    h.extend([0x01, 0x06, 0x03, 0x00, 0x06, 0x42, 0x02, 0x60, 0x01, 0x30, 0x00, 0x00]);
    h.resize(AROUND_RF, 0xCC);
    h.extend(0u32.to_le_bytes()); // BeginAddress (stub at the page start)
    h.extend((orig_pos as u32).to_le_bytes()); // EndAddress: the part that has the frame; the copied prologue has none
    h.extend((AROUND_UNWIND as u32).to_le_bytes());
    h
}

pub fn hook_entry_around(entry: usize, prologue: &[u8], swap: Swap, restore: Restore, tag: u64, what: &'static str) -> Result<Patch, String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue < 5 bytes"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} differ"));
    }
    let code = around_stub(swap as usize, restore as usize, tag, prologue, entry + prologue.len());
    let thunk = place(entry, &code)?;
    // An exception inside the handler, swap or restore walks the stack through this stub: it needs unwind data.
    let rf = (thunk + AROUND_RF) as *const windows_sys::Win32::System::Diagnostics::Debug::IMAGE_RUNTIME_FUNCTION_ENTRY;
    // SAFETY: a function table entry inside our own executable page, RVAs relative to the page.
    if !unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlAddFunctionTable(rf, 1, thunk as u64) } {
        crate::probe_live::emit_ext("hook_unwind_not_registered", &[("what", what.to_string())]);
    }
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

pub fn undo(p: &Patch) -> Patch {
    Patch { at: p.at, expected: p.new.clone(), new: p.expected.clone(), what: p.what }
}

#[repr(C, align(16))]
struct AlignedContext(CONTEXT);

/// Writes every patch with all other threads of the process suspended, and only when none of
/// them stands inside the bytes being changed (else they are let go and it is tried again).
/// Nothing is allocated while threads are suspended (one of them may hold the heap's lock).
/// How a successful write ended.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteOk {
    Clean,
    /// Written and working; this many threads could not be resumed (they are retried by `recover_stuck`).
    Degraded(usize),
}

/// A write that did not complete. `modified`: the game's code may be partly patched (a rollback failed).
#[derive(Debug, PartialEq, Eq)]
pub struct WriteFail {
    pub reason: String,
    pub modified: bool,
}

impl WriteFail {
    fn before(reason: String) -> WriteFail {
        WriteFail { reason, modified: false }
    }
}

impl std::fmt::Display for WriteFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.reason, if self.modified { " (modified)" } else { "" })
    }
}

/// The installer state machine's view of a write.
pub fn outcome_of(r: Result<WriteOk, WriteFail>) -> crate::install_state::Outcome {
    use crate::install_state::Outcome;
    match r {
        Ok(WriteOk::Clean) => Outcome::Clean,
        Ok(WriteOk::Degraded(n)) => Outcome::Degraded(n),
        Err(f) if f.modified => Outcome::FailedModified(f.reason),
        Err(f) => Outcome::FailedBefore(f.reason),
    }
}

/// One write at a time: two threads each suspending the other's would leave both stopped (the script host
/// writes from the start-up thread while the look swap installs from its own).
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn write_live(patches: &[Patch]) -> Result<WriteOk, WriteFail> {
    let _one_at_a_time = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Fails closed (cac_core::gate): the bytes are written only when EVERY other thread was listed,
    // opened, suspended and had its position read, and none stands inside them. Anything less is
    // retried, then refused.
    //
    // While threads are suspended one of them may hold the heap's lock (or the loader's), so between
    // the first SuspendThread and the last ResumeThread nothing here allocates, formats or logs:
    // every buffer is sized first, and an error is only a small enum turned into text afterwards.
    let spans: Vec<(usize, usize)> = patches.iter().map(|p| (p.at, p.new.len())).collect();
    let mut why = "";
    for attempt in 0..50 {
        let (threads, listed) = other_threads();
        let mut survey = cac_core::ThreadSurvey { listed, ..Default::default() };
        survey.rips.reserve_exact(threads.len());
        let mut held = Held { threads, suspended: Vec::with_capacity(0), failed: Vec::with_capacity(0), resume_failed: 0 };
        held.suspended.reserve_exact(held.threads.len());
        held.failed.reserve_exact(held.threads.len());
        let (verdict, outcome, rollback_failed) = {
            // `held` resumes every suspended thread when it goes out of scope, panic or not.
            for i in 0..held.threads.len() {
                let h = held.threads[i];
                // SAFETY: a handle of a thread of ours opened with the right to suspend it.
                if unsafe { SuspendThread(h) } != u32::MAX {
                    held.suspended.push(h);
                } else {
                    survey.suspend_failed += 1;
                }
            }
            for &h in &held.suspended {
                let mut ctx: AlignedContext = unsafe { std::mem::zeroed() };
                ctx.0.ContextFlags = CONTEXT_CONTROL_AMD64;
                // SAFETY: a suspended thread and a context of ours, aligned.
                if unsafe { GetThreadContext(h, &mut ctx.0) } != 0 {
                    survey.rips.push(ctx.0.Rip);
                } else {
                    survey.context_failed += 1;
                }
            }
            let verdict = cac_core::gate(&survey, &spans);
            let mut outcome: Result<(), (usize, WriteError)> = Ok(());
            let mut rollback_failed = false;
            if verdict == cac_core::Gate::Write {
                // All or nothing: every patch's bytes are verified before the first is written, and a write
                // that fails midway puts the earlier ones back (still with every other thread suspended).
                let verified = patches.iter().position(|p| {
                    // SAFETY: reading the game's mapped code range of this patch.
                    unsafe { std::slice::from_raw_parts(p.at as *const u8, p.expected.len()) != p.expected.as_slice() }
                });
                if let Some(i) = verified {
                    outcome = Err((i, WriteError::Changed));
                } else {
                    for (i, p) in patches.iter().enumerate() {
                        // SAFETY: the game's mapped code; all other threads are suspended.
                        if let Err(e) = unsafe { write_code(p) } {
                            outcome = Err((i, e));
                            for done in patches[..i].iter().rev() {
                                // SAFETY: as above; the bytes written a moment ago are put back (slices: no allocation).
                                if unsafe { write_bytes(done.at, &done.new, &done.expected) }.is_err() {
                                    rollback_failed = true;
                                }
                            }
                            break;
                        }
                    }
                }
            }
            (verdict, outcome, rollback_failed)
        };
        let resume_failed = held.release();
        match verdict {
            cac_core::Gate::Write => {
                return match outcome {
                    Ok(()) if resume_failed > 0 => Ok(WriteOk::Degraded(resume_failed)),
                    Ok(()) => Ok(WriteOk::Clean),
                    // Refused or failed midway: every earlier patch was put back (or the rollback failed).
                    Err((i, e)) => {
                        let what = match e {
                            WriteError::Changed => format!("{}: the bytes at {:#x} changed before they were written", patches[i].what, patches[i].at),
                            WriteError::Protect => format!("{}: VirtualProtect failed", patches[i].what),
                        };
                        let stuck = if resume_failed > 0 { format!("; {resume_failed} thread(s) could not be resumed (retried later)") } else { String::new() };
                        Err(WriteFail { reason: format!("{what}{stuck}"), modified: rollback_failed })
                    }
                };
            }
            cac_core::Gate::Retry(r) => why = r,
        }
        std::thread::sleep(std::time::Duration::from_millis(5 + attempt));
    }
    Err(WriteFail::before(format!("{why}, every one of 50 tries: nothing was written")))
}

/// Threads this code suspended; resumed and closed on drop, whatever happens in between.
struct Held {
    threads: Vec<HANDLE>,
    suspended: Vec<HANDLE>,
    /// Threads that would not resume (after retries): their handles are kept, never closed, and handed to
    /// `STUCK` so they are tried again later. Reserved before anything is suspended: no allocation here.
    failed: Vec<HANDLE>,
    resume_failed: usize,
}

/// Resume attempts per thread before it is given to `STUCK`.
const RESUME_TRIES: usize = 5;

impl Held {
    fn resume_all(&mut self) {
        for h in self.suspended.drain(..) {
            let mut resumed = false;
            for _ in 0..RESUME_TRIES {
                // SAFETY: a thread this value suspended.
                if unsafe { ResumeThread(h) } != u32::MAX {
                    resumed = true;
                    break;
                }
                std::thread::yield_now();
            }
            if !resumed {
                self.resume_failed += 1;
                if self.failed.len() < self.failed.capacity() {
                    self.failed.push(h);
                }
            }
        }
    }

    /// Resumes, hands threads that would not resume to `STUCK`, closes the rest, and says how many were stuck.
    fn release(mut self) -> usize {
        self.resume_all();
        self.resume_failed // the failed handles are handed to `STUCK` when `self` drops
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.resume_all();
        for &h in &self.failed {
            stuck_add(h);
        }
        for h in self.threads.drain(..) {
            if !self.failed.contains(&h) {
                // SAFETY: our handle.
                unsafe { CloseHandle(h) };
            }
        }
    }
}

/// Handles of threads that would not resume, as plain numbers in a fixed table (no allocation while the process is
/// half suspended). `recover_stuck` tries them again.
static STUCK: [std::sync::atomic::AtomicUsize; 64] = [const { std::sync::atomic::AtomicUsize::new(0) }; 64];

fn stuck_add(h: HANDLE) {
    use std::sync::atomic::Ordering::*;
    for slot in STUCK.iter() {
        if slot.compare_exchange(0, h as usize, AcqRel, Acquire).is_ok() {
            return;
        }
    }
}

/// Tries again to resume every thread that would not. Returns how many are still stuck. Call it from the worker
/// loop until it returns 0.
pub fn recover_stuck() -> usize {
    use std::sync::atomic::Ordering::*;
    let mut left = 0;
    for slot in STUCK.iter() {
        let h = slot.load(Acquire);
        if h == 0 {
            continue;
        }
        // A thread that has exited can never be resumed: its handle is closed and the slot freed.
        // SAFETY: a handle this module kept open (opened with the right to query it).
        let exited = {
            let mut code = 0u32;
            unsafe { GetExitCodeThread(h as HANDLE, &mut code) != 0 && code != STILL_ACTIVE }
        };
        // SAFETY: as above; the previous suspend count is only inspected.
        if !exited && unsafe { ResumeThread(h as HANDLE) } == u32::MAX {
            left += 1;
        } else {
            // SAFETY: as above; resumed, so it is closed and the slot freed.
            unsafe { CloseHandle(h as HANDLE) };
            slot.store(0, Release);
        }
    }
    left
}

/// Threads that are still stuck, without trying again.
pub fn stuck_count() -> usize {
    STUCK.iter().filter(|s| s.load(std::sync::atomic::Ordering::Acquire) != 0).count()
}

/// Why a patch was not written (no text: it is built after the threads run again).
enum WriteError {
    Changed,
    Protect,
}

/// Writes one patch if the bytes are still the expected ones. No allocation.
unsafe fn write_code(p: &Patch) -> Result<(), WriteError> {
    unsafe { write_bytes(p.at, &p.expected, &p.new) }
}

/// Writes `new` at `at` if the bytes there are `expected`. Takes slices so that undoing a patch needs no copy: no
/// allocation, which matters while the other threads are suspended.
unsafe fn write_bytes(at: usize, expected: &[u8], new: &[u8]) -> Result<(), WriteError> {
    let here = unsafe { std::slice::from_raw_parts(at as *const u8, expected.len()) };
    if here != expected {
        return Err(WriteError::Changed);
    }
    let mut old = 0;
    // SAFETY: the game's code range of this patch.
    if unsafe { VirtualProtect(at as _, new.len(), PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err(WriteError::Protect);
    }
    // SAFETY: writable now; every other thread is suspended and none is inside these bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(new.as_ptr(), at as *mut u8, new.len());
        VirtualProtect(at as _, new.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at as _, new.len());
    }
    Ok(())
}

/// Handles of every other thread of this process, opened to suspend and read them, and whether the
/// list can be trusted: the snapshot worked, it contained the calling thread (so it really lists this
/// process), every other thread could be opened, and it ended with "no more files", not an error.
fn other_threads() -> (Vec<HANDLE>, bool) {
    const ERROR_NO_MORE_FILES: u32 = 18;
    let mut out = Vec::with_capacity(512);
    let mut complete = true;
    // SAFETY: a snapshot of the system's threads, filtered to ours.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE {
            return (out, false);
        }
        let (pid, me) = (GetCurrentProcessId(), GetCurrentThreadId());
        let mut saw_me = false;
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        if Thread32First(snap, &mut e) != 0 {
            loop {
                if e.th32OwnerProcessID == pid {
                    if e.th32ThreadID == me {
                        saw_me = true;
                    } else {
                        let h = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, e.th32ThreadID);
                        if h.is_null() {
                            complete = false;
                        } else {
                            out.push(h);
                        }
                    }
                }
                if Thread32Next(snap, &mut e) == 0 {
                    if windows_sys::Win32::Foundation::GetLastError() != ERROR_NO_MORE_FILES {
                        complete = false;
                    }
                    break;
                }
            }
        } else {
            complete = false;
        }
        CloseHandle(snap);
        if !saw_me {
            complete = false;
        }
    }
    (out, complete)
}

#[cfg(test)]
mod refusing_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

    static RAN: AtomicU64 = AtomicU64::new(0);
    static DETOUR_RAN: AtomicU64 = AtomicU64::new(0);

    /// The dress hook's own callback body (`pswap::wears::outfit_entered` starts with it).
    unsafe extern "win64" fn guard(regs: *mut Regs) {
        crate::size_guard::refuse_title_dress(unsafe { &mut *regs });
    }

    /// `mov rax, &counter; lock inc qword [rax]`: 14 bytes, two whole instructions.
    fn count(counter: &AtomicU64) -> Vec<u8> {
        let mut c = vec![0x48, 0xB8];
        c.extend((counter as *const AtomicU64 as u64).to_le_bytes());
        c.extend([0xF0, 0x48, 0xFF, 0x00]);
        c
    }

    fn jmp_abs(to: usize) -> Vec<u8> {
        let mut c = vec![0xFF, 0x25, 0, 0, 0, 0];
        c.extend((to as u64).to_le_bytes());
        c
    }

    /// The refusing entry hook placed for real in front of a routine that counts its runs and returns 1 (the title's
    /// dress routine's "queued"), alone and chained in front of a detour already at the entry (VISE's `jmp [rip]`, a
    /// `jmp rel32` one) that counts its own runs and goes on to the routine through its trampoline: when the guard
    /// lets the dress go on, the detour and the routine each run exactly once; when it refuses, neither runs and the
    /// caller sees the routine's own refusal, 0.
    #[test]
    fn refusing_entry_runs_the_routine_and_a_detour_behind_it_once_or_not_at_all() {
        let _one = crate::size_guard::test_turn();
        // SAFETY: a fresh private page
        let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(page, 0);
        let put = |at: usize, code: &[u8]| unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
        let mut routine = count(&RAN);
        routine.extend([0xB8, 1, 0, 0, 0, 0xC3]); // mov eax, 1; ret
        let prologue = routine[..14].to_vec(); // as the dress routine's, long enough for VISE's 14-byte jump
        let (detour, tramp) = (page + 0x200, page + 0x300);
        let copy = crate::body_shape::FakePed::new(1.0);
        let floor = cac_body_pure::CC_MIN_SIZE;
        for chain in [None, Some("jmp [rip]"), Some("jmp rel32")] {
            put(page, &[0xCC; 0x400]);
            put(page, &routine);
            match chain {
                None => {}
                Some("jmp [rip]") => {
                    // VISE: 14 bytes over the entry, its trampoline runs them and goes on after them
                    put(detour, &[count(&DETOUR_RAN), jmp_abs(tramp)].concat());
                    put(tramp, &[prologue.clone(), jmp_abs(page + 14)].concat());
                    put(page, &jmp_abs(detour));
                }
                Some(_) => {
                    put(detour, &[count(&DETOUR_RAN), jmp_abs(tramp)].concat());
                    put(tramp, &[prologue.clone(), jmp_abs(page + 14)].concat());
                    put(page, &[&[0xE9][..], &rel32(page + 5, detour).unwrap()].concat());
                }
            }
            let (patch, chained) = hook_entry_chainable_refusing(page, &prologue, guard, "test").unwrap();
            assert_eq!(chained, chain.is_some(), "{chain:?}");
            put(patch.at, &patch.new);
            // SAFETY: the hooked routine just built: win64, the ped in rcx, the answer in al
            let dress = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> u64>(page) };
            let runs = || (RAN.load(SeqCst), DETOUR_RAN.load(SeqCst));
            // the watched copy put back to the floor (read back): the detour and the routine run once each
            copy.write(0.5);
            crate::size_guard::watch(copy.ptr());
            let (r, d) = runs();
            assert_eq!(unsafe { dress(copy.ptr()) } & 0xFF, 1, "{chain:?}");
            assert_eq!(runs(), (r + 1, d + u64::from(chained)), "{chain:?}");
            assert!(copy.sizes().iter().all(|s| (s - floor).abs() < 1e-5), "{chain:?} {:?}", copy.sizes());
            // a watched copy that cannot be put back: refused, neither runs
            crate::size_guard::watch(0x2_0000);
            assert_eq!(unsafe { dress(0x2_0000) } & 0xFF, 0, "{chain:?}");
            assert_eq!(runs(), (r + 1, d + u64::from(chained)), "{chain:?}");
            crate::size_guard::forget(0x2_0000);
        }
    }
}
