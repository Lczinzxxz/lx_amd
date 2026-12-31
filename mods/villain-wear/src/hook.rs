//! PengVIn ABI v1.1 call-site and entry hooks for Villain Wear (`extern "win64"` thunks).

#![allow(dead_code)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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

pub type Before = unsafe extern "win64" fn(*mut Regs);
pub type After = unsafe extern "win64" fn(usize);
pub type AfterTagged = unsafe extern "win64" fn(usize, usize, u64);

static PAGES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
/// True while executing inside `NativeMod::register()` (pre-boot staging phase).
static IN_PREBOOT: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_preboot(active: bool) {
    IN_PREBOOT.store(active, Ordering::Release);
}

pub fn is_call_to(code: &[u8], site: usize, target: usize) -> bool {
    code.len() >= 5
        && code[0] == 0xE8
        && (site as i64 + 5 + i64::from(i32::from_le_bytes([code[1], code[2], code[3], code[4]]))) as usize == target
}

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

/// Decodes a foreign x86_64 detour at `entry` (`FF 25 00 00 00 00 <u64>`, 6-byte `FF 25 <disp32>`, 5-byte `E9 <rel32>`,
/// or 12-byte `48 B8 <u64> FF E0`). Rejects null/low targets and our own thunks.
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
    let g = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    g.iter().any(|&(lo, hi)| addr >= lo && addr < hi)
}

fn before_thunk(before: usize, replaced: &[u8], resume: usize, skippable: bool) -> Vec<u8> {
    thunk(before, replaced, resume, skippable, false)
}

fn thunk(before: usize, replaced: &[u8], resume: usize, skippable: bool, aligned: bool) -> Vec<u8> {
    let mut c = vec![0x9C, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53];
    c.extend([0x48, 0x81, 0xEC, 0x88, 0, 0, 0]); // sub rsp, 0x88
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x7F, 0x44 | (x << 3), 0x24, 0x20 + 0x10 * x]);
    }
    c.extend([0x48, 0x8D, 0x8C, 0x24, 0x88, 0, 0, 0]); // lea rcx, [rsp+0x88]
    if aligned {
        c.extend([0x48, 0x89, 0xE0]); // mov rax, rsp
        c.extend([0x48, 0x83, 0xE4, 0xF0]); // and rsp, -16
        c.extend([0x48, 0x83, 0xEC, 0x30]); // sub rsp, 0x30
        c.extend([0x48, 0x89, 0x44, 0x24, 0x28]); // mov [rsp+0x28], rax
    }
    c.extend([0x48, 0xB8]);
    c.extend((before as u64).to_le_bytes());
    c.extend([0xFF, 0xD0]); // call rax (win64 ABI)
    if aligned {
        c.extend([0x48, 0x8B, 0x64, 0x24, 0x28]); // mov rsp, [rsp+0x28]
    }
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x6F, 0x44 | (x << 3), 0x24, 0x20 + 0x10 * x]);
    }
    c.extend([0x48, 0x81, 0xC4, 0x88, 0, 0, 0]); // add rsp, 0x88
    c.extend([0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59, 0x58, 0x9D]);
    if skippable {
        // `before` sets `regs.rax = 0` to continue to the target, or non-zero to skip and return `rax`.
        c.extend([0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]); // test rax, rax; jz +1; ret
    }
    c.extend(replaced);
    c.extend([0xFF, 0x25, 0, 0, 0, 0]);
    c.extend((resume as u64).to_le_bytes());
    c
}

pub fn place(near_to: usize, code: &[u8]) -> Result<usize, String> {
    alloc_sealed(near_to, code)
}

fn alloc_sealed(_near_to: usize, code: &[u8]) -> Result<usize, String> {
    if code.len() > 4096 {
        return Err("hook thunk too large".to_owned());
    }
    let host = crate::host().ok_or_else(|| "host unavailable for alloc_near_stub".to_owned())?;
    let addr = unsafe { host.hooks().alloc_near_stub(code) }
        .ok_or_else(|| "hooks::alloc_near_stub failed".to_owned())?;
    PAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((addr, addr + code.len().max(4096)));
    Ok(addr)
}

fn rel32(from_end: usize, to: usize) -> Result<[u8; 4], String> {
    let rel = to as i64 - from_end as i64;
    i32::try_from(rel)
        .map(i32::to_le_bytes)
        .map_err(|_| "hook thunk out of rel32 reach".to_owned())
}

#[derive(Clone, Debug)]
pub struct Patch {
    pub at: usize,
    pub expected: Vec<u8>,
    pub new: Vec<u8>,
    pub what: &'static str,
}

pub fn redirect_call(
    site: usize,
    target: usize,
    before: Before,
    skippable: bool,
    what: &'static str,
) -> Result<Patch, String> {
    let mut found = [0u8; 5];
    if !crate::mem::bytes(site, &mut found) {
        return Err(format!("{what}: unreadable at {site:#x}"));
    }
    if !is_call_to(&found, site, target) {
        return Err(format!("{what}: bytes at {site:#x} are {found:02x?}, not call {target:#x}"));
    }
    let thunk = alloc_sealed(site, &before_thunk(before as usize, &[], target, skippable))?;
    let mut new = vec![0xE8];
    new.extend(rel32(site + 5, thunk)?);
    Ok(Patch { at: site, expected: found.to_vec(), new, what })
}

pub fn hook_entry(
    entry: usize,
    prologue: &[u8],
    before: Before,
    what: &'static str,
) -> Result<Patch, String> {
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
    let thunk = alloc_sealed(entry, &before_thunk(before as usize, prologue, entry + prologue.len(), false))?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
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

/// Like [`hook_entry`], but also chains in front of an existing 14-byte `jmp [rip+0]` (`ff 25 00 00 00 00 <u64>`,
/// e.g. VISE) or 5-byte `jmp rel32` (`e9 <i32>`) detour already placed at `entry`. Returns `(patch, chained)`.
pub fn hook_entry_chainable(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<(Patch, bool), String> {
    chainable(entry, prologue, before, what, false)
}

/// `test rax, rax; jz +3; xor eax, eax; ret`, in front of the replaced bytes: `before` leaves `regs.rax` 0 for the
/// call to go on, or sets it non-zero to refuse it, and the routine then returns 0 without running (nor a detour
/// chained behind).
const REFUSE: [u8; 8] = [0x48, 0x85, 0xC0, 0x74, 0x03, 0x31, 0xC0, 0xC3];

/// A thunk from `before_thunk` with [`REFUSE`] spliced in after the registers are restored (`replaced` bytes and the
/// 14-byte jump back follow).
fn with_refusal(mut code: Vec<u8>, replaced: usize) -> Vec<u8> {
    let at = code.len() - 14 - replaced;
    code.splice(at..at, REFUSE);
    code
}

/// `before_thunk(before, replaced, resume, false)`, with [`REFUSE`] spliced in after the registers are restored when `refuse`.
fn entry_thunk(before: Before, replaced: &[u8], resume: usize, refuse: bool) -> Vec<u8> {
    let code = before_thunk(before as usize, replaced, resume, false);
    if refuse {
        with_refusal(code, replaced.len())
    } else {
        code
    }
}

/// The thunk of [`hook_entry_chainable_refusing`]: `before`, then [`REFUSE`], then `replaced` and the jump to `resume`.
fn refusing_thunk(before: Before, replaced: &[u8], resume: usize) -> Vec<u8> {
    entry_thunk(before, replaced, resume, true)
}

/// [`hook_entry_chainable`] for a routine whose 0 return is its own refusal: `before` may refuse the call (see
/// [`REFUSE`]); it must set `regs.rax` to 0 whenever the call goes on.
pub fn hook_entry_chainable_refusing(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<(Patch, bool), String> {
    chainable(entry, prologue, before, what, true)
}

fn chainable(entry: usize, prologue: &[u8], before: Before, what: &'static str, refuse: bool) -> Result<(Patch, bool), String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue < 5 bytes"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found == prologue {
        let thunk = alloc_sealed(entry, &entry_thunk(before, prologue, entry + prologue.len(), refuse))?;
        let mut jump = vec![0xE9];
        jump.extend(rel32(entry + 5, thunk)?);
        jump.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: prologue.to_vec(), new: jump, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let thunk = alloc_sealed(entry, &entry_thunk(before, &[], det.target, refuse))?;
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
        let code = with_rbx_arg(before_thunk(before as usize, prologue, entry + prologue.len(), false))?;
        let thunk = alloc_sealed(entry, &code)?;
        let mut new = vec![0xE9];
        new.extend(rel32(entry + 5, thunk)?);
        new.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: found, new, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let code = with_rbx_arg(before_thunk(before as usize, &[], det.target, false))?;
        let thunk = alloc_sealed(entry, &code)?;
        return Ok((build_chain_patch(entry, &found, &det, thunk, what)?, true));
    }
    Err(format!("{what}: bytes at {entry:#x} differ"))
}

/// Like [`hook_entry_skippable`], also chaining in front of any supported foreign detour at `entry`.
pub fn hook_entry_skippable_chainable(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<(Patch, bool), String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue < 5 bytes"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found == prologue {
        let thunk = alloc_sealed(entry, &before_thunk(before as usize, prologue, entry + prologue.len(), true))?;
        let mut new = vec![0xE9];
        new.extend(rel32(entry + 5, thunk)?);
        new.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: found, new, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let thunk = alloc_sealed(entry, &before_thunk(before as usize, &[], det.target, true))?;
        return Ok((build_chain_patch(entry, &found, &det, thunk, what)?, true));
    }
    Err(format!("{what}: bytes at {entry:#x} differ"))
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
    let code = with_rbx_arg(before_thunk(before as usize, prologue, entry + prologue.len(), false))?;
    let thunk = alloc_sealed(entry, &code)?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

/// Entry hook whose `before` may answer for the function: `regs.rax = 0` runs it, non-zero returns `rax`.
pub fn hook_entry_skippable(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<Patch, String> {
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
    let thunk = alloc_sealed(entry, &before_thunk(before as usize, prologue, entry + prologue.len(), true))?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

/// Mid-function hook: aligns `rsp` to 16 bytes for the Win64 `before` call and restores it afterwards.
pub fn hook_mid(
    place: usize,
    bytes: &[u8],
    before: Before,
    what: &'static str,
) -> Result<Patch, String> {
    if bytes.len() < 5 {
        return Err(format!("{what}: bytes < 5 bytes"));
    }
    let mut found = vec![0u8; bytes.len()];
    if !crate::mem::bytes(place, &mut found) {
        return Err(format!("{what}: unreadable at {place:#x}"));
    }
    if found != bytes {
        return Err(format!("{what}: bytes at {place:#x} differ"));
    }
    let code = alloc_sealed(place, &thunk(before as usize, bytes, place + bytes.len(), false, true))?;
    let mut new = vec![0xE9];
    new.extend(rel32(place + 5, code)?);
    new.resize(bytes.len(), 0x90);
    Ok(Patch { at: place, expected: found, new, what })
}

pub fn after_stub(_page: usize, after: usize, replaced: &[u8], resume: usize) -> Vec<u8> {
    let mut head = Vec::with_capacity(128);
    head.extend([0x48, 0x83, 0xEC, 0x28]); // sub rsp, 0x28
    head.extend([0x48, 0x89, 0x4C, 0x24, 0x20]); // mov [rsp+0x20], rcx
    let call_pos = head.len();
    head.extend([0xE8, 0, 0, 0, 0]);
    head.extend([0x50]); // push rax
    head.extend([0x48, 0x83, 0xEC, 0x28]); // sub rsp, 0x28
    head.extend([0x48, 0x8B, 0x4C, 0x24, 0x50]); // mov rcx, [rsp+0x50] (saved original rcx)
    head.extend([0x48, 0xB8]);
    head.extend((after as u64).to_le_bytes());
    head.extend([0xFF, 0xD0]); // call after(orig_rcx)
    head.extend([0x48, 0x83, 0xC4, 0x28]); // add rsp, 0x28
    head.extend([0x58]); // pop rax
    head.extend([0x48, 0x83, 0xC4, 0x28]); // add rsp, 0x28
    head.extend([0xC3]); // ret
    let orig_pos = head.len();
    let rel = (orig_pos as i32) - ((call_pos + 5) as i32);
    head[call_pos + 1..call_pos + 5].copy_from_slice(&rel.to_le_bytes());
    head.extend(replaced);
    head.extend([0xFF, 0x25, 0, 0, 0, 0]);
    head.extend((resume as u64).to_le_bytes());
    head
}

pub fn hook_entry_after(
    entry: usize,
    prologue: &[u8],
    after: After,
    what: &'static str,
) -> Result<Patch, String> {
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
    let code = after_stub(0, after as usize, prologue, entry + prologue.len());
    let thunk = alloc_sealed(entry, &code)?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

/// Like [`hook_entry_after`], but also chains onto an existing 14-byte `jmp [rip+0]` (`ff 25 00 00 00 00 <u64>`,
/// e.g. Modmee / Kerosene) or 5-byte `jmp rel32` (`e9 <i32>`) detour already placed at `entry`. Returns `(patch, chained)`.
pub fn hook_entry_after_chainable(
    entry: usize,
    prologue: &[u8],
    after: After,
    what: &'static str,
) -> Result<(Patch, bool), String> {
    if prologue.len() < 5 {
        return Err(format!("{what}: prologue < 5 bytes"));
    }
    let mut found = vec![0u8; prologue.len()];
    if !crate::mem::bytes(entry, &mut found) {
        return Err(format!("{what}: unreadable at {entry:#x}"));
    }
    if found == prologue {
        let code = after_stub(0, after as usize, prologue, entry + prologue.len());
        let thunk = alloc_sealed(entry, &code)?;
        let mut new = vec![0xE9];
        new.extend(rel32(entry + 5, thunk)?);
        new.resize(prologue.len(), 0x90);
        return Ok((Patch { at: entry, expected: found, new, what }, false));
    }
    if let Some(det) = decode_foreign_detour(entry, &found, what)? {
        let code = after_stub(0, after as usize, &[], det.target);
        let thunk = alloc_sealed(entry, &code)?;
        return Ok((build_chain_patch(entry, &found, &det, thunk, what)?, true));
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
    let page = alloc_sealed(at, &l::page(tail, after as usize, at + l::PATCH))?;
    let mut new = vec![0xE9];
    new.extend(rel32(at + 5, page)?);
    new.resize(l::PATCH, 0x90);
    Ok(Patch { at, expected: found[..l::PATCH].to_vec(), new, what })
}

/// Joins PengVIn's detour chain at `entry` (host ABI 1.6), which other mods can share. `detour` calls `original`,
/// which is set before the detour goes live. Refused by older hosts and where another mod patched the entry itself.
pub fn join_chain(entry: usize, prologue: &[u8], detour: usize, original: &AtomicUsize) -> Result<u64, String> {
    let host = crate::host().ok_or_else(|| "host unavailable".to_owned())?;
    join_chain_on(&host.raw().detours, entry, prologue, detour, original)
}

fn join_chain_on(
    api: &pengvin_mod::detours::DetoursApi,
    entry: usize,
    prologue: &[u8],
    detour: usize,
    original: &AtomicUsize,
) -> Result<u64, String> {
    use pengvin_mod::detours::{DetourDesc, HOOK_OK};
    let desc = DetourDesc {
        size: size_of::<DetourDesc>() as u32,
        flags: 0,
        target: entry,
        expected: prologue.as_ptr(),
        expected_len: prologue.len(),
        detour,
        out_original: original.as_ptr(),
    };
    let mut handle = 0;
    // SAFETY: `desc` and its bytes live through the call; `original` is an aligned slot the host writes as an atomic.
    match unsafe { (api.install)(api.ctx, &desc, &mut handle) } {
        HOOK_OK => Ok(handle),
        status => Err(format!("detour chain refused at {entry:#x} (status {status})")),
    }
}

/// [`join_chain`] for a `before` observer/mutator hook (no refusal): runs `before`, then jumps through `original`.
pub fn join_chain_before(entry: usize, prologue: &[u8], before: Before, original: &'static AtomicUsize) -> Result<u64, String> {
    let mut code = before_thunk(before as usize, &[], 0, false);
    code.truncate(code.len() - 14);
    code.extend([0x48, 0xA1]); // mov rax, [original]
    code.extend((original.as_ptr() as u64).to_le_bytes());
    code.extend([0xFF, 0xE0]); // jmp rax
    let thunk = alloc_sealed(entry, &code)?;
    join_chain(entry, prologue, thunk, original)
}

/// [`join_chain`] for a routine whose 0 return is its own refusal: `before` as in [`hook_entry_chainable_refusing`],
/// then the rest of the chain through `original`.
pub fn join_chain_refusing(entry: usize, prologue: &[u8], before: Before, original: &'static AtomicUsize) -> Result<u64, String> {
    let thunk = alloc_sealed(entry, &chain_thunk(before, original))?;
    join_chain(entry, prologue, thunk, original)
}

/// [`refusing_thunk`] with a jump through `original` in place of the one to a fixed address (rax is spent already).
fn chain_thunk(before: Before, original: &'static AtomicUsize) -> Vec<u8> {
    let mut code = refusing_thunk(before, &[], 0);
    code.truncate(code.len() - 14);
    code.extend([0x48, 0xA1]); // mov rax, [original]
    code.extend((original.as_ptr() as u64).to_le_bytes());
    code.extend([0xFF, 0xE0]); // jmp rax
    code
}

/// Leaves the chain; `original` stays callable for threads still inside the detour.
pub fn leave_chain(handle: u64) -> bool {
    crate::host().is_some_and(|host| {
        let api = &host.raw().detours;
        // SAFETY: a handle from `join_chain`, on the same host table.
        unsafe { (api.remove)(api.ctx, handle) == pengvin_mod::detours::HOOK_OK }
    })
}

pub fn hook_entry_after_tagged(
    entry: usize,
    prologue: &[u8],
    after: AfterTagged,
    tag: u64,
    what: &'static str,
) -> Result<Patch, String> {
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
    let mut head = Vec::new();
    head.extend([0x48, 0x83, 0xEC, 0x28]); // sub rsp, 0x28
    head.extend([0x48, 0x89, 0x4C, 0x24, 0x20]); // mov [rsp+0x20], rcx
    let call_pos = head.len();
    head.extend([0xE8, 0, 0, 0, 0]); // call orig
    head.extend([0x50]); // push rax
    head.extend([0x48, 0x83, 0xEC, 0x28]); // sub rsp, 0x28
    head.extend([0x48, 0x8B, 0x4C, 0x24, 0x50]); // mov rcx, [rsp+0x50] (orig rcx)
    head.extend([0x48, 0x8B, 0x54, 0x24, 0x58]); // mov rdx, [rsp+0x58] (caller return address)
    head.extend([0x49, 0xB8]);
    head.extend(tag.to_le_bytes()); // mov r8, tag
    head.extend([0x48, 0xB8]);
    head.extend((after as usize as u64).to_le_bytes());
    head.extend([0xFF, 0xD0]); // call after(orig_rcx, rax, tag)
    head.extend([0x48, 0x83, 0xC4, 0x28]); // add rsp, 0x28
    head.extend([0x58]); // pop rax
    head.extend([0x48, 0x83, 0xC4, 0x28]); // add rsp, 0x28
    head.extend([0xC3]); // ret
    let orig_pos = head.len();
    let rel = (orig_pos as i32) - ((call_pos + 5) as i32);
    head[call_pos + 1..call_pos + 5].copy_from_slice(&rel.to_le_bytes());
    head.extend(prologue);
    head.extend([0xFF, 0x25, 0, 0, 0, 0]);
    head.extend(((entry + prologue.len()) as u64).to_le_bytes());
    let thunk = alloc_sealed(entry, &head)?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

/// Around a native handler `fn(ctx)`: `swap(ctx, tag)` before it, `restore(ctx, saved)` after it with what `swap`
/// returned. The handler runs from a copy of its whole-instruction `prologue`.
pub type Swap = unsafe extern "win64" fn(usize, u64) -> u64;
pub type Restore = unsafe extern "win64" fn(usize, u64);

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
    let thunk = alloc_sealed(entry, &code)?;
    let mut new = vec![0xE9];
    new.extend(rel32(entry + 5, thunk)?);
    new.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: found, new, what })
}

pub fn undo(p: &Patch) -> Patch {
    Patch { at: p.at, expected: p.new.clone(), new: p.expected.clone(), what: p.what }
}

#[derive(Debug, Clone)]
pub enum WriteOk {
    Wrote { suspended: usize },
}

#[derive(Debug, Clone)]
pub struct WriteFail {
    pub reason: String,
    pub wrote: usize,
    pub total: usize,
    pub modified: bool,
}

impl std::fmt::Display for WriteFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}/{})", self.reason, self.wrote, self.total)
    }
}

pub fn outcome_of(r: Result<WriteOk, WriteFail>) -> crate::install_state::Outcome {
    match r {
        Ok(_) => crate::install_state::Outcome::Clean,
        Err(f) if !f.modified => crate::install_state::Outcome::FailedBefore(f.reason),
        Err(f) => crate::install_state::Outcome::FailedModified(f.reason),
    }
}

pub fn write_live(patches: &[Patch]) -> Result<WriteOk, WriteFail> {
    let Some(host) = crate::host() else {
        return Err(WriteFail {
            reason: "host unavailable".to_owned(),
            wrote: 0,
            total: patches.len(),
            modified: false,
        });
    };
    let preboot = IN_PREBOOT.load(Ordering::Acquire);
    let revert = |wrote: usize| -> bool {
        if wrote == 0 {
            return false;
        }
        if preboot {
            return true;
        }
        let mut failed = false;
        for prev in patches[..wrote].iter().rev() {
            if !unsafe { host.memory_ext().patch_live(prev.at, Some(&prev.new), &prev.expected) } {
                failed = true;
            }
        }
        failed
    };
    for (i, p) in patches.iter().enumerate() {
        let mut cur = vec![0u8; p.expected.len()];
        if !crate::mem::bytes(p.at, &mut cur) || cur != p.expected {
            let modified = revert(i);
            return Err(WriteFail {
                reason: format!("{}: bytes mismatch at {:#x}", p.what, p.at),
                wrote: i,
                total: patches.len(),
                modified,
            });
        }
        let ok = if preboot {
            unsafe { host.hooks().stage_patch(p.at, &p.expected, &p.new) }
        } else {
            unsafe { host.memory_ext().patch_live(p.at, Some(&p.expected), &p.new) }
        };
        if !ok {
            let modified = revert(i);
            return Err(WriteFail {
                reason: format!(
                    "{}: {} failed at {:#x}",
                    p.what,
                    if preboot { "stage_patch" } else { "patch_live" },
                    p.at
                ),
                wrote: i,
                total: patches.len(),
                modified,
            });
        }
    }
    Ok(WriteOk::Wrote { suspended: 0 })
}

pub fn recover_stuck() -> usize {
    0
}

pub fn stuck_count() -> usize {
    0
}

// The Windows script host's pure decisions (load order, fault latch) run in this build too.
#[cfg(test)]
#[path = "../windows/src/vise_link_logic.rs"]
mod vise_link_logic;

#[cfg(test)]
mod thunk_tests {
    use super::*;

    #[test]
    fn foreign_detour_accepted_only_with_short_padding() {
        let want = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x4c, 0x89, 0xc3, 0x90];
        let mut live = want;
        live[..8].copy_from_slice(&[0xE9, 1, 2, 3, 4, 0xCC, 0xCC, 0xCC]);
        assert!(same_or_detoured(&live, &want), "Bandaid TTAS spinfix: jmp + int3 over bytes 5..8");
        assert!(!same_or_hooked(0x1000, &live, &want), "a jump outside our code is not our hook");
        live[8] = 0x00;
        assert!(!same_or_detoured(&live, &want), "bytes after the padding must still match");
        let mut long = want;
        long[..5].copy_from_slice(&[0xE9, 1, 2, 3, 4]);
        long[5..14].fill(0xCC);
        assert!(!same_or_detoured(&long, &want), "padding past 12 bytes is not a detour");
        assert!(same_or_detoured(&want, &want));
    }

    #[test]
    fn call_only_site_takes_any_foreign_entry_detour() {
        let want = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x4c, 0x89, 0xc3, 0x90];
        assert!(call_site_ok(&want, &want));
        let mut rel = want;
        rel[..5].copy_from_slice(&[0xE9, 1, 2, 3, 4]);
        assert!(call_site_ok(&rel, &want), "jmp rel32 at the entry, game bytes after it do not matter");
        let mut abs = [0x90u8; 16];
        abs[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        assert!(call_site_ok(&abs, &want), "jmp [rip+0] (VISE style)");
        let mut other = want;
        other[0] = 0x40;
        assert!(!call_site_ok(&other, &want), "different code is not a detour");
        assert!(!call_site_ok(&rel[..8], &want), "a short read is refused");
        let mut call = want;
        call[0] = 0xE8;
        assert!(!call_site_ok(&call, &want));
    }

    #[test]
    fn skippable_before_thunk_emits_test_jz_ret_before_resume() {
        let plain = before_thunk(0x1122_3344_5566_7788, &[], 0xAABB_CCDD_EEFF_0011, false);
        let skip = before_thunk(0x1122_3344_5566_7788, &[], 0xAABB_CCDD_EEFF_0011, true);
        assert_eq!(skip.len(), plain.len() + 6);
        let at = plain.len() - 14;
        assert_eq!(plain[at - 1], 0x9D); // popfq
        assert_eq!(&skip[at..at + 6], &[0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]);
        assert_eq!(&skip[at + 6..], &plain[at..]);
    }

    #[test]
    fn refusing_thunk_returns_zero_before_the_replaced_bytes() {
        let prologue = [0x41, 0x57, 0x41, 0x56, 0x90];
        let plain = before_thunk(0x1122_3344_5566_7788, &prologue, 0xAABB_CCDD_EEFF_0011, false);
        let refusing = with_refusal(plain.clone(), prologue.len());
        assert_eq!(refusing.len(), plain.len() + 8);
        let at = plain.len() - 14 - prologue.len();
        assert_eq!(plain[at - 1], 0x9D); // popfq: every register is the caller's again
        assert_eq!(&refusing[..at], &plain[..at]);
        assert_eq!(&refusing[at..at + 8], &[0x48, 0x85, 0xC0, 0x74, 0x03, 0x31, 0xC0, 0xC3]);
        assert_eq!(&refusing[at + 8..at + 8 + prologue.len()], &prologue);
        assert_eq!(&refusing[at + 8..], &plain[at..]);
    }

    static RAN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The dress hook's own callback body (`pswap::wears::outfit_entered` starts with it).
    unsafe extern "win64" fn guard(regs: *mut Regs) {
        crate::size_guard::refuse_title_dress(unsafe { &mut *regs });
    }

    /// The refusing entry thunk run for real in front of a routine that counts its runs and returns 1 (the title's dress
    /// routine's "queued"): it runs exactly once when the guard lets the dress go on, never when the guard refuses, and
    /// the caller then sees the routine's own refusal, 0. Foreign detours at the entry (`ff 25` 14-byte or `e9` 5-byte)
    /// are validated and chained in front of `prev` (with `replaced = &[]` and `resume = prev`), while invalid targets
    /// (< 0x1_0000 or our own code) and non-detour bytes are rejected before allocating a thunk.
    #[test]
    fn refusing_entry_runs_the_routine_once_or_not_at_all() {
        let _one = crate::size_guard::test_turn();
        // SAFETY: a fresh private page, written before it is made executable
        let page = unsafe {
            libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0)
        };
        assert_ne!(page, libc::MAP_FAILED);
        let entry = page as usize;
        // mov rax, &RAN (the 10-byte prologue); lock inc qword [rax]; mov eax, 1; ret
        let mut routine = vec![0x48, 0xB8];
        routine.extend((std::ptr::addr_of!(RAN) as u64).to_le_bytes());
        routine.extend([0xF0, 0x48, 0xFF, 0x00, 0xB8, 1, 0, 0, 0, 0xC3]);
        let prologue = routine[..10].to_vec();
        let thunk = refusing_thunk(guard, &prologue, entry + prologue.len());
        let mut jump = vec![0xE9];
        jump.extend(rel32(entry + 5, entry + 0x100).unwrap());
        jump.resize(prologue.len(), 0x90);
        // Second routine at entry + 0x300 (simulating a foreign detour target) and a chained refusing thunk at entry + 0x400.
        let foreign_target = entry + 0x300;
        let chained_thunk = entry_thunk(guard, &[], foreign_target, true);
        // The link of a host's detour chain at entry + 0x600, with the foreign routine as its original.
        static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
        ORIGINAL.store(foreign_target, Ordering::Release);
        let link_thunk = chain_thunk(guard, &ORIGINAL);
        // SAFETY: inside the page mapped above
        unsafe {
            std::ptr::copy_nonoverlapping(routine.as_ptr(), page as *mut u8, routine.len());
            std::ptr::copy_nonoverlapping(jump.as_ptr(), page as *mut u8, jump.len());
            std::ptr::copy_nonoverlapping(thunk.as_ptr(), (entry + 0x100) as *mut u8, thunk.len());
            std::ptr::copy_nonoverlapping(routine.as_ptr(), foreign_target as *mut u8, routine.len());
            std::ptr::copy_nonoverlapping(chained_thunk.as_ptr(), (entry + 0x400) as *mut u8, chained_thunk.len());
            std::ptr::copy_nonoverlapping(link_thunk.as_ptr(), (entry + 0x600) as *mut u8, link_thunk.len());
            assert_eq!(libc::mprotect(page, 4096, libc::PROT_READ | libc::PROT_EXEC), 0);
        }
        // SAFETY: the hooked routine just built: win64, the ped in rcx, the answer in al
        let dress = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> u64>(entry) };
        let chained_dress = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> u64>(entry + 0x400) };
        let linked_dress = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> u64>(entry + 0x600) };
        let runs = || RAN.load(std::sync::atomic::Ordering::SeqCst);
        let floor = cac_body_pure::CC_MIN_SIZE;
        // a ped not watched: the routine runs once
        let other = crate::body_shape::FakePed::new(0.6);
        let before = runs();
        assert_eq!(unsafe { dress(other.ptr()) } & 0xFF, 1);
        assert_eq!(runs(), before + 1);
        // the watched copy put back to the floor (read back): the routine runs once, after the floor
        let copy = crate::body_shape::FakePed::new(0.5);
        crate::size_guard::watch(copy.ptr());
        assert_eq!(unsafe { dress(copy.ptr()) } & 0xFF, 1);
        assert_eq!(runs(), before + 2);
        assert!(copy.sizes().iter().all(|s| (s - floor).abs() < 1e-5), "{:?}", copy.sizes());
        // a watched copy that cannot be put back: refused, the routine does not run
        crate::size_guard::watch(0x2_0000);
        assert_eq!(unsafe { dress(0x2_0000) } & 0xFF, 0);
        assert_eq!(runs(), before + 2);
        // chained refusing thunk: refuses before reaching the foreign detour, lets allowed calls through to it
        assert_eq!(unsafe { chained_dress(0x2_0000) } & 0xFF, 0);
        // so does a link of a host's chain
        assert_eq!(unsafe { linked_dress(0x2_0000) } & 0xFF, 0);
        assert_eq!(runs(), before + 2);
        crate::size_guard::forget(0x2_0000);
        assert_eq!(unsafe { chained_dress(other.ptr()) } & 0xFF, 1);
        assert_eq!(runs(), before + 3);
        assert_eq!(unsafe { linked_dress(other.ptr()) } & 0xFF, 1);
        assert_eq!(runs(), before + 4);
        // foreign detour validation in `chainable`:
        let long_prologue = [0x90u8; 14];
        // 14-byte jmp [rip+0] with null target (< 0x1_0000): rejected before stub allocation
        let mut detoured_null = [0u8; 14];
        detoured_null[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        let err = hook_entry_chainable_refusing(detoured_null.as_ptr() as usize, &long_prologue, guard, "test").unwrap_err();
        assert!(err.contains("invalid or ours"), "unexpected error: {err}");
        // 14-byte jmp [rip+0] with valid foreign target: passes detour parsing and reaches stub allocation
        let mut detoured_abs = [0u8; 14];
        detoured_abs[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        detoured_abs[6..14].copy_from_slice(&(foreign_target as u64).to_le_bytes());
        let err = hook_entry_chainable_refusing(detoured_abs.as_ptr() as usize, &long_prologue, guard, "test").unwrap_err();
        assert!(err.contains("host unavailable"), "expected chaining to reach alloc_sealed, got: {err}");
        // 5-byte jmp rel32 with valid foreign target: passes detour parsing and reaches stub allocation
        let mut detoured_rel = [0x90u8; 14];
        detoured_rel[0] = 0xE9;
        detoured_rel[1..5].copy_from_slice(&0x100i32.to_le_bytes());
        let err = hook_entry_chainable(detoured_rel.as_ptr() as usize, &long_prologue, guard, "test").unwrap_err();
        assert!(err.contains("host unavailable"), "expected rel32 chaining to reach alloc_sealed, got: {err}");
        // non-detour mismatching bytes: rejected before stub allocation
        let mismatch = [0xCCu8; 14];
        let err = hook_entry_chainable(mismatch.as_ptr() as usize, &long_prologue, guard, "test").unwrap_err();
        assert!(err.contains("or jmp detour"), "unexpected error: {err}");
        // SAFETY: the page mapped above, no longer used
        unsafe { libc::munmap(page, 4096) };
    }

    #[test]
    fn rbx_arg_lands_right_after_the_lea() {
        let plain = before_thunk(0x1122_3344_5566_7788, &[0x90; 5], 0xAABB_CCDD_EEFF_0011, false);
        let with = with_rbx_arg(plain.clone()).unwrap();
        assert_eq!(with.len(), plain.len() + 3);
        let at = plain.windows(8).position(|w| w == [0x48, 0x8D, 0x8C, 0x24, 0x88, 0, 0, 0]).unwrap() + 8;
        assert_eq!(&with[at..at + 3], &[0x48, 0x89, 0xDA]);
        assert_eq!(&with[at + 3..], &plain[at..]);
        assert!(with_rbx_arg(vec![0x90; 20]).is_err());
    }

    #[test]
    fn aligned_thunk_emits_stack_alignment_around_call() {
        let unaligned = thunk(0x1122_3344, &[0x90; 5], 0x5566_7788, false, false);
        let aligned = thunk(0x1122_3344, &[0x90; 5], 0x5566_7788, false, true);
        // mov rax, rsp (3) + and rsp, -16 (4) + sub rsp, 0x30 (4) + mov [rsp+0x28], rax (5) + mov rsp, [rsp+0x28] (5) = 21 bytes
        assert_eq!(aligned.len(), unaligned.len() + 21);
        assert!(aligned.windows(4).any(|w| w == [0x48, 0x83, 0xE4, 0xF0]));
        assert!(aligned.windows(5).any(|w| w == [0x48, 0x8B, 0x64, 0x24, 0x28]));
    }

    #[test]
    fn after_chainable_runs_foreign_detour_then_after_and_validates_targets() {
        static SEEN_ARG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        unsafe extern "win64" fn after_cb(arg: usize) {
            SEEN_ARG.store(arg, std::sync::atomic::Ordering::SeqCst);
        }
        // SAFETY: private executable test page
        let page = unsafe {
            libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0)
        };
        assert_ne!(page, libc::MAP_FAILED);
        let base = page as usize;
        // Foreign detour target: mov rax, rcx; add rax, 7; ret
        let foreign = [0x48u8, 0x89, 0xC8, 0x48, 0x83, 0xC0, 0x07, 0xC3];
        let stub = after_stub(0, after_cb as *const () as usize, &[], base + 0x200);
        unsafe {
            std::ptr::copy_nonoverlapping(stub.as_ptr(), base as *mut u8, stub.len());
            std::ptr::copy_nonoverlapping(foreign.as_ptr(), (base + 0x200) as *mut u8, foreign.len());
            assert_eq!(libc::mprotect(page, 4096, libc::PROT_READ | libc::PROT_EXEC), 0);
        }
        SEEN_ARG.store(0, std::sync::atomic::Ordering::SeqCst);
        let f = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> usize>(base) };
        assert_eq!(unsafe { f(0x1234_5000) }, 0x1234_5007);
        assert_eq!(SEEN_ARG.load(std::sync::atomic::Ordering::SeqCst), 0x1234_5000);

        // the bytes checked below are on this thread's stack, which an older snapshot may not hold
        crate::mem::read_snapshot_now();
        let long_prologue = [0x90u8; 19];
        // Null ff 25 target rejected
        let mut null_abs = [0u8; 19];
        null_abs[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        let err = hook_entry_after_chainable(null_abs.as_ptr() as usize, &long_prologue, after_cb, "pose").unwrap_err();
        assert!(err.contains("invalid or ours"), "unexpected error: {err}");
        // Valid ff 25 target (Modmee/Kerosene style) passes detour parsing and reaches alloc_sealed
        let mut valid_abs = [0x90u8; 19];
        valid_abs[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        valid_abs[6..14].copy_from_slice(&((base + 0x200) as u64).to_le_bytes());
        let err = hook_entry_after_chainable(valid_abs.as_ptr() as usize, &long_prologue, after_cb, "pose").unwrap_err();
        assert!(err.contains("host unavailable"), "expected chaining to reach alloc_sealed, got: {err}");
        // Valid e9 target passes detour parsing and reaches alloc_sealed
        let mut valid_rel = [0x90u8; 19];
        valid_rel[0] = 0xE9;
        valid_rel[1..5].copy_from_slice(&0x100i32.to_le_bytes());
        let err = hook_entry_after_chainable(valid_rel.as_ptr() as usize, &long_prologue, after_cb, "pose").unwrap_err();
        assert!(err.contains("host unavailable"), "expected rel32 chaining to reach alloc_sealed, got: {err}");
        // Valid 6-byte FF 25 [rip+disp32] (MinHook/SafetyHook/VISF/ViceHook) passes detour parsing and reaches alloc_sealed
        #[repr(C)]
        struct RipDispSlot {
            code: [u8; 24],
            slot: u64,
        }
        let mut rip_disp = RipDispSlot { code: [0x90u8; 24], slot: (base + 0x200) as u64 };
        let disp = (24i32 - 6).to_le_bytes();
        rip_disp.code[..6].copy_from_slice(&[0xFF, 0x25, disp[0], disp[1], disp[2], disp[3]]);
        crate::mem::read_snapshot_now();
        let err = hook_entry_after_chainable(rip_disp.code.as_ptr() as usize, &long_prologue, after_cb, "pose").unwrap_err();
        assert!(err.contains("host unavailable"), "expected rip+disp32 chaining to reach alloc_sealed, got: {err}");
        // Valid 12-byte movabs rax; jmp rax passes detour parsing and reaches alloc_sealed
        let mut mov_jmp = [0x90u8; 19];
        mov_jmp[..2].copy_from_slice(&[0x48, 0xB8]);
        mov_jmp[2..10].copy_from_slice(&((base + 0x200) as u64).to_le_bytes());
        mov_jmp[10..12].copy_from_slice(&[0xFF, 0xE0]);
        let err = hook_entry_after_chainable(mov_jmp.as_ptr() as usize, &long_prologue, after_cb, "pose").unwrap_err();
        assert!(err.contains("host unavailable"), "expected movabs+jmp chaining to reach alloc_sealed, got: {err}");
        assert!(call_site_ok(&rip_disp.code[..19], &long_prologue));
        assert!(call_site_ok(&mov_jmp, &long_prologue));
        // Non-detour mismatch rejected
        let bad = [0xCCu8; 19];
        let err = hook_entry_after_chainable(bad.as_ptr() as usize, &long_prologue, after_cb, "pose").unwrap_err();
        assert!(err.contains("or jmp detour"), "unexpected error: {err}");
        unsafe { libc::munmap(page, 4096) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pengvin_mod::detours::{DetourDesc, DetoursApi, HOOK_BYTES_DIFFER, HOOK_OK};

    const PROLOGUE: [u8; 5] = [0x41, 0x57, 0x41, 0x56, 0x53];

    #[test]
    fn a_chain_link_gives_its_original_and_a_refusal_leaves_the_entry_to_the_caller() {
        unsafe extern "C" fn install(_: usize, desc: *const DetourDesc, handle: *mut u64) -> u32 {
            let d = unsafe { desc.read() };
            let expected = unsafe { std::slice::from_raw_parts(d.expected, d.expected_len) };
            if (d.size, d.flags, d.target, d.detour) != (DetourDesc::SIZE_V1_6, 0, 0x1000, 0x2000) || expected != PROLOGUE {
                return HOOK_BYTES_DIFFER;
            }
            unsafe { (d.out_original.write(0x3000), handle.write(7)) };
            HOOK_OK
        }
        let old_host = DetoursApi::unsupported(0);
        let host = DetoursApi { install, ..old_host };
        let original = AtomicUsize::new(0);
        assert_eq!(join_chain_on(&host, 0x1000, &PROLOGUE, 0x2000, &original), Ok(7));
        assert_eq!(original.load(Ordering::Relaxed), 0x3000);
        assert!(join_chain_on(&host, 0x1000, &[0x90; 5], 0x2000, &original).unwrap_err().contains("status 2"));
        assert!(join_chain_on(&old_host, 0x1000, &PROLOGUE, 0x2000, &original).is_err());
    }
}
