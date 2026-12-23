//! The title's `clzero` zeroing loops, done by stores of ours on hosts
//! without `clzero` (`LARP_ZERO_LOOPS`, on unless `0` / `off`; C1 of the
//! 09/12 audit).
//!
//! Measured on an RX 7800 XT with an Intel processor, the first two minutes
//! in the world (10/12): at 1280x720 fps 38.3-38.4 without, 41.1-42.9 with,
//! P95 34.9-35.9 against 26.2-28.9 ms, P99 41.7-41.9 against 29.1-31.8 ms;
//! at 2560x1440 (the card's frame) the same fps, P99 42.8 against 36.9 ms
//! in one pair; debug layer clean, captures the same.
//!
//! The title zeroes memory with a loop of `clzero` (`clzero`, `add rax,
//! 40h`, `cmp rax, limit`, `jb` back): on a processor without the
//! instruction (every Intel one) each pass raises an illegal-instruction
//! exception that `crate::console_insn` does whole, one exception a loop.
//! A diagnostics run in the world had about 30,000 a second, a few
//! microseconds each on the title's threads.
//!
//! Here each such loop in the title's code is found before the title runs
//! (its bytes are told by `crate::console_insn`'s own decoder, so exactly
//! what the handler takes for the loop) and its first instruction becomes a
//! jump to a stub of ours that runs the same loop with eight 8-byte stores
//! a line, then jumps to the instruction after the `jb`:
//!
//! ```text
//! L: push rcx; mov rcx, rax; and rcx, -64
//!    mov qword [rcx + 8k], 0      ; k = 0..7: the line rax is in
//!    pop rcx
//!    add rax, 40h; cmp rax, limit; jb L
//!    jmp [rip]                    ; the address after the title's jb
//! ```
//!
//! The title sees what the loop leaves: the lines zeroed, RAX past them,
//! the flags of the last `cmp` (the `and` before it sets none that last);
//! RCX is put back before the `cmp`, so a loop whose limit is RCX compares
//! the same. The push writes below the stack pointer, which the Windows
//! x64 convention leaves to whoever runs. The stores are ordinary writes
//! where `clzero`'s are weakly ordered: stronger, never weaker.
//!
//! The jump takes the loop's first 5 bytes, inside its `clzero` and `add`
//! (7 bytes at least); the rest of the `add` becomes `nop`s. The `jb` still
//! jumps to the loop's start, now the jump. Code that entered the loop at
//! the `add` would break, and none does: the `jb` enters it at the
//! `clzero`, and a loop entered at its test enters at the `cmp`, after the
//! bytes changed. Where the processor has `clzero` nothing is changed, and
//! a loop not found here is still done by the handler.

use anyhow::{Result, bail};
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `clzero` with a 64-bit address (`0F 01 FC`).
const CLZERO: [u8; 3] = [0x0F, 0x01, 0xFC];
/// The bytes decoded from a `clzero`: the loop's four instructions at their
/// longest.
const WINDOW: usize = 64;
/// The room a stub takes in the block of stubs.
const STUB: usize = 96;
/// The most loops patched (a block of stubs of 1.5 MiB at most).
const MOST: usize = 16 << 10;

/// Whether loops are to be patched: `LARP_ZERO_LOOPS` not `0` / `off`,
/// and the processor without `clzero` (CPUID 8000_0008h EBX bit 0).
pub fn wanted() -> bool {
    let asked = std::env::var("LARP_ZERO_LOOPS")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .is_none_or(|v| v != "0" && v != "off");
    asked && !has_clzero()
}

/// Whether the host processor has `clzero`.
fn has_clzero() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        // The leaf is asked only where the extended range reaches it.
        let max = std::arch::x86_64::__cpuid(0x8000_0000).eax;
        max >= 0x8000_0008 && std::arch::x86_64::__cpuid(0x8000_0008).ebx & 1 != 0
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// A loop found: where it starts, its limit register's number, the address
/// after its `jb`, and the bytes the jump replaces (its `clzero` and `add`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    at: usize,
    limit: usize,
    end: usize,
    replaced: Vec<u8>,
}

/// The loops in `code`, which starts at address `start`.
fn find(code: &[u8], start: usize) -> Vec<Found> {
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(k) = code.get(i..).and_then(|rest| rest.windows(3).position(|w| w == CLZERO)) {
        let at = i + k;
        i = at + 1;
        // An address-size prefix makes it the 32-bit form, not the loop's.
        if at > 0 && code[at - 1] == 0x67 {
            continue;
        }
        let bytes = &code[at..(at + WINDOW).min(code.len())];
        let Some((limit, end)) = crate::console_insn::zero_loop_at(bytes, (start + at) as u64) else {
            continue;
        };
        // The `clzero` and the `add` after it: the add's length from the
        // decoder (the loop is whole in `bytes`).
        let mut decoder = iced_x86::Decoder::with_ip(64, &bytes[3..], (start + at + 3) as u64, iced_x86::DecoderOptions::NONE);
        let add = decoder.decode();
        let len = 3 + add.len();
        if len < 5 {
            continue;
        }
        found.push(Found { at: start + at, limit, end: end as usize, replaced: code[at..at + len].to_vec() });
        i = at + len;
    }
    found
}

/// The stub of the loop `f` (see the module).
fn stub(limit: usize, end: usize) -> Vec<u8> {
    let mut c = vec![0x51, 0x48, 0x89, 0xC1, 0x48, 0x83, 0xE1, 0xC0]; // push rcx; mov rcx, rax; and rcx, -64
    c.extend([0x48, 0xC7, 0x01, 0, 0, 0, 0]); // mov qword [rcx], 0
    for k in 1..8u8 {
        c.extend([0x48, 0xC7, 0x41, 8 * k, 0, 0, 0, 0]); // mov qword [rcx + 8k], 0
    }
    c.push(0x59); // pop rcx
    c.extend([0x48, 0x83, 0xC0, 0x40]); // add rax, 40h
    // cmp rax, limit (39 /r: rax - limit)
    let rex = 0x48 | if limit >= 8 { 0x04 } else { 0 };
    c.extend([rex, 0x39, 0xC0 | ((limit as u8 & 7) << 3)]);
    let back = -(c.len() as i64 + 2);
    c.extend([0x72, back as i8 as u8]); // jb L
    c.extend([0xFF, 0x25, 0, 0, 0, 0]); // jmp [rip]
    c.extend((end as u64).to_le_bytes());
    debug_assert!(c.len() <= STUB);
    c
}

/// Patches the zeroing loops in `ranges` (address, bytes) of the image at
/// `base` of `size` bytes: each a jump to a stub of ours. Returns the loops
/// patched and those found but left to the handler.
///
/// # Safety
/// The ranges are mapped title code that no thread runs yet.
pub unsafe fn patch(base: usize, size: usize, ranges: &[(usize, usize)]) -> Result<(usize, usize)> {
    let mut found = Vec::new();
    for &(at, len) in ranges {
        // SAFETY: the caller's mapped code.
        let code = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        found.extend(find(code, at));
    }
    if found.is_empty() {
        return Ok((0, 0));
    }
    let left = found.len().saturating_sub(MOST);
    found.truncate(MOST);
    let block_len = (found.len() * STUB).next_multiple_of(4096);
    let block = crate::tls::near_block(base, size, block_len)? as usize;
    for (n, f) in found.iter().enumerate() {
        let code = stub(f.limit, f.end);
        // SAFETY: our fresh writable block, `STUB` bytes a loop.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (block + n * STUB) as *mut u8, code.len()) };
    }
    let mut old = 0;
    // SAFETY: our block.
    if unsafe { VirtualProtect(block as _, block_len, PAGE_EXECUTE_READ, &mut old) } == 0 {
        bail!("VirtualProtect(zero loop stubs) failed: {}", std::io::Error::last_os_error());
    }
    // SAFETY: our block, now code.
    unsafe { FlushInstructionCache(GetCurrentProcess(), block as _, block_len) };
    let mut patched = 0;
    let mut refused = left;
    for (n, f) in found.iter().enumerate() {
        let stub = block + n * STUB;
        let Ok(rel) = i32::try_from(stub as i64 - (f.at as i64 + 5)) else {
            refused += 1;
            continue;
        };
        let mut new = vec![0xE9];
        new.extend(rel.to_le_bytes());
        new.resize(f.replaced.len(), 0x90);
        // SAFETY: the caller's code, checked to be the loop's bytes.
        match unsafe { crate::callhook::patch_bytes(base, size, f.at, &f.replaced, &new) } {
            Ok(()) => patched += 1,
            Err(e) => {
                tracing::debug!("zero loop at {:#x} not patched: {e}", f.at);
                refused += 1;
            }
        }
    }
    Ok((patched, refused))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mov rax, rcx; L: clzero; add rax, 40h; cmp rax, <limit>; jb L;
    /// ret`, the limit's `cmp` given; and where its `clzero` is.
    fn looped(cmp: [u8; 3]) -> (Vec<u8>, usize) {
        let mut c = vec![0x48, 0x89, 0xC8];
        let at = c.len();
        c.extend(CLZERO);
        c.extend([0x48, 0x83, 0xC0, 0x40]);
        c.extend(cmp);
        let back = at as i64 - (c.len() as i64 + 2);
        c.extend([0x72, back as i8 as u8, 0xC3]);
        (c, at)
    }

    #[test]
    fn the_loop_is_found_with_its_limit_and_end() {
        let (code, at) = looped([0x48, 0x39, 0xD0]); // cmp rax, rdx
        let found = find(&code, 0x1000);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].at, 0x1000 + at);
        assert_eq!(found[0].limit, 2);
        assert_eq!(found[0].end, 0x1000 + code.len() - 1);
        assert_eq!(found[0].replaced, [0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40]);
        // The 32-bit form is not the loop.
        let mut prefixed = code.clone();
        prefixed.insert(at, 0x67);
        assert!(find(&prefixed, 0x1000).is_empty());
        // Nor a clzero with something else after it.
        let mut other = code.clone();
        other[at + 6] = 0x20;
        assert!(find(&other, 0x1000).is_empty());
    }

    /// Runs the loop with limit `cmp` patched to a stub over a buffer of
    /// ones, from `from` bytes to `to` bytes past its first 64-byte line:
    /// the buffer, that line's address, and RAX.
    fn run(cmp: [u8; 3], limit_is_rcx: bool, from: usize, to: usize) -> (Vec<u8>, usize, u64) {
        let (mut code, _) = looped(cmp);
        if limit_is_rcx {
            // The start in rdx, the limit in rcx: `mov rax, rdx`.
            code[..3].copy_from_slice(&[0x48, 0x89, 0xD0]);
        }
        let page = crate::tls::near(looped as *const () as usize, 0).unwrap() as usize;
        // SAFETY: our fresh page.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len()) };
        let mut old = 0;
        // SAFETY: our page.
        unsafe { VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut old) };
        // SAFETY: our page, not running.
        let (patched, refused) = unsafe { patch(page, 4096, &[(page, code.len())]) }.unwrap();
        assert_eq!((patched, refused), (1, 0));
        let mut buffer = vec![1u8; 64 * 9];
        let line = (buffer.as_mut_ptr() as usize).next_multiple_of(64);
        let (a, b) = (line + from, line + to);
        // SAFETY: our page, a Win64 routine of two arguments that returns RAX.
        let f: extern "C" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(page) };
        let rax = if limit_is_rcx { f(b, a) } else { f(a, b) };
        (buffer, line, rax)
    }

    /// The 64-byte lines of `buffer` holding a zero.
    fn zeroed(buffer: &[u8]) -> std::collections::BTreeSet<usize> {
        let start = buffer.as_ptr() as usize;
        (0..buffer.len()).filter(|&i| buffer[i] == 0).map(|i| (start + i) & !63).collect()
    }

    #[test]
    fn a_patched_loop_zeroes_the_lines_and_leaves_rax_past_them() {
        // Three passes from 8 bytes into the second line: each zeroes the
        // whole line its address is in.
        let (buffer, line, rax) = run([0x48, 0x39, 0xD0], false, 64 + 8, 64 * 4);
        let expected: std::collections::BTreeSet<usize> = (1..4).map(|k| line + 64 * k).collect();
        assert_eq!(zeroed(&buffer), expected);
        let zeros = buffer.iter().filter(|&&b| b == 0).count();
        assert_eq!(zeros, 64 * 3, "whole lines zeroed, nothing else");
        assert_eq!(rax, (line + 64 * 4 + 8) as u64);
    }

    #[test]
    fn a_loop_whose_limit_is_rcx_compares_the_same() {
        // cmp rax, rcx: 48 39 C8; two passes.
        let (buffer, line, rax) = run([0x48, 0x39, 0xC8], true, 0, 64 * 2);
        assert_eq!(zeroed(&buffer), [line, line + 64].into_iter().collect());
        assert_eq!(rax, (line + 128) as u64);
    }

    #[test]
    fn a_loop_runs_once_when_it_starts_at_its_limit() {
        // As the console's: the `clzero` runs before the first test.
        let (buffer, line, rax) = run([0x48, 0x39, 0xD0], false, 64 * 2, 64 * 2);
        assert_eq!(zeroed(&buffer), [line + 128].into_iter().collect());
        assert_eq!(rax, (line + 192) as u64);
    }

    #[test]
    fn the_stub_jumps_back_within_a_byte_and_fits_its_room() {
        for limit in 0..16 {
            let s = stub(limit, 0x1234_5678_9abc);
            assert!(s.len() <= STUB);
            let jb = s.len() - 2 - 6 - 8;
            assert_eq!(s[jb], 0x72);
            assert_eq!(jb as i64 + 2 + i64::from(s[jb + 1] as i8), 0);
        }
    }
}
