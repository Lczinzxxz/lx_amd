//! From KittenSX 0.0.11 (GPL-3.0-or-later), which has it from Dominatorul (`cb9c7e78`).
//!
//! Recovery from two null objects of the title (retail build `1.0.2.1`), each a certain crash otherwise. Ported from
//! Larp (VODKA), which has the entity search's answer from the LinkoArts fork of larp and the interpreter's frame
//! layout from clancy-larp by ka1qux; all GPL-3.0-or-later. Larp answers the faults in its exception handler; here
//! the two reads are asked about before they fault, and anything unexpected goes on to the title's own fault.
//!
//! 1. **Handle release** (`+0x3de5030`). A clean-up function of script 0x6c653e50 does, for each of two handles,
//!    `d = this.data; if (!Equals(d.handle, 0)) { d.handle = 0; release(ref d.handle) }`. When it runs without its
//!    data, `d` is null. The script goes on where its own "handle is 0" branch goes. Why the data is missing is not
//!    known, and what the script needs later may be missing too.
//! 2. **Entity search** (`+0x4aad563`). The model lookup gave nothing and the search reads through it. It leaves by
//!    its own "no match" exit.

use std::cell::Cell;
use std::mem::offset_of;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use pengvin_loader::detour::call_stub;
use pengvin_loader::near::absolute_jump;

/// The interpreter's 32-bit load: `mov rcx, [r13]; mov rdx, [rcx-8]`, then `mov edx, [rdx]` (the fault); `jmp`. Only
/// the table of handlers leads here, to its start.
const LOAD: usize = 0x3de_5028;
const LOAD_CODE: [u8; 15] = [0x49, 0x8b, 0x4d, 0x00, 0x48, 0x8b, 0x51, 0xf8, 0x8b, 0x12, 0xe9, 0xab, 0x2d, 0x00, 0x00];
/// The bytes the stub stands in for.
const LOAD_TAKEN: usize = 8;
/// The interpreter's branch: goes on with the instruction at `rsi + rcx`.
const BRANCH: usize = 0x3de_7e32;
const BRANCH_CODE: [u8; 22] = [
    0x4c, 0x8d, 0x7c, 0x0e, 0x02, 0x48, 0x8d, 0x04, 0x0e, 0xc4, 0xc1, 0x7b, 0x10, 0x07, 0x48, 0x89, 0xc6, 0xe9, 0x03, 0xa8,
    0xff, 0xff,
];
/// The interpreter's table of handlers, in `r12`.
const TABLE: usize = 0x655_3900;

const RELEASE_PROGRAM: u32 = 0x6c65_3e50;
/// The encoded script block that releases a handle, once per handle; they differ in the local that holds `d` and in
/// the handle's field. And the address the load reads in each: the field's offset in a null object.
const RELEASE_BLOCKS: [[u8; 50]; 2] = [release_block(0x7b, 0xb1), release_block(0xe6, 0x4d)];
const HANDLE_AT: [usize; 2] = [0x2c, 0x30];
/// Where `rsi` is in the block at the load.
const LOAD_AT: usize = 11;

const fn release_block(local: u8, field: u8) -> [u8; 50] {
    [
        0x03, 0x8b, 0xd5, 0xa0, 0x87, local, 0x7d, 0x93, field, 0x6d, 0x7d, 0x81, 0xf7, 0xd2, 0xdd, 0x0b, 0x81, 0xf7, 0xd2,
        0xe2, 0x48, 0x7c, 0x94, 0xd7, 0x32, 0x58, 0xdc, 0x32, local, 0x7d, 0x93, field, 0xdd, 0x0b, 0x9e, 0x12, 0xdc, 0x32,
        local, 0x7d, 0x93, field, 0x1f, 0xcd, 0xa5, 0xd9, 0x5b, 0x22, 0xa4, 0xd0,
    ]
}

/// The entity search's loop: `mov rcx, [r14+8]` (the fault); `call +0x4db6280`.
const SEARCH: usize = 0x4aa_d563;
const SEARCH_CODE: [u8; 9] = [0x49, 0x8b, 0x4e, 0x08, 0xe8, 0x14, 0x8d, 0x30, 0x00];
const SEARCH_CALLS: usize = 0x4db_6280;
/// Its exit with "no match", up to and with the `ret`.
const NO_MATCH: usize = 0x4aa_d5e9;
const NO_MATCH_CODE: [u8; 21] = [
    0x31, 0xed, 0x89, 0xe8, 0x48, 0x83, 0xc4, 0x78, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f,
    0xc3,
];
/// From the return of a call at [`SEARCH`] to [`NO_MATCH`].
const TO_NO_MATCH: u32 = (NO_MATCH - SEARCH - 5) as u32;

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Handles of a missing object skipped, entity searches without a model answered.
static RELEASES: AtomicU64 = AtomicU64::new(0);
static SEARCHES: AtomicU64 = AtomicU64::new(0);

/// # Safety
/// The retail image of `size` bytes is mapped at `base` for the process and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) {
    let sites: [(usize, &[u8]); 4] =
        [(LOAD, &LOAD_CODE), (BRANCH, &BRANCH_CODE), (SEARCH, &SEARCH_CODE), (NO_MATCH, &NO_MATCH_CODE)];
    for (rva, code) in sites {
        // SAFETY: inside the mapped image, checked first.
        if rva + code.len() > size 
            || !pengvin_loader::title_code_matches(unsafe { std::slice::from_raw_parts((base + rva) as *const u8, code.len()) }, code) {
            tracing::warn!("script guard: off, title+{rva:#x} is not the expected code");
            return;
        }
    }
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; whole instructions that nothing jumps into, and the stubs do what they did.
    let done = unsafe {
        call_stub(base + LOAD, &LOAD_CODE[..LOAD_TAKEN], &load_stub(missing as *const () as usize))
            .and_then(|()| call_stub(base + SEARCH, &SEARCH_CODE, &search_stub(base + SEARCH_CALLS)))
    };
    match done {
        Ok(()) => tracing::info!("script guard: a script's missing data and an entity without a model are stepped over"),
        Err(error) => tracing::warn!(%error, "script guard: not fully in place"),
    }
}

/// The load's two reads, and for an address under 64 KiB, which is never mapped, on to `missing`.
fn load_stub(missing: usize) -> Vec<u8> {
    let mut code = LOAD_CODE[..LOAD_TAKEN].to_vec();
    code.extend([0x48, 0x81, 0xfa, 0x00, 0x00, 0x01, 0x00]); // cmp rdx, 0x10000
    code.extend([0x72, 0x01, 0xc3]); // jb missing; ret
    code.extend(absolute_jump(missing));
    code
}

/// The search's read and call; with no model to read, its "no match" exit unless `no_model` says otherwise.
fn search_stub(callee: usize) -> Vec<u8> {
    let mut code = vec![0x4d, 0x85, 0xf6, 0x74, 18]; // test r14, r14; jz cold
    code.extend([0x49, 0x8b, 0x4e, 0x08]); // mov rcx, [r14+8]
    code.extend(absolute_jump(callee));
    code.extend([0x48, 0x8b, 0x4c, 0x24, 0x68]); // cold: mov rcx, [rsp+68h], the entity
    code.extend([0x48, 0x83, 0xec, 0x28, 0x48, 0xb8]); // sub rsp, 28h; mov rax, no_model
    code.extend((no_model as *const () as usize).to_le_bytes());
    code.extend([0xff, 0xd0, 0x48, 0x83, 0xc4, 0x28, 0x84, 0xc0]); // call rax; add rsp, 28h; test al, al
    code.extend([0x74, 0xd1]); // jz the read, which faults
    code.extend([0x48, 0x81, 0x04, 0x24]); // add qword [rsp], TO_NO_MATCH
    code.extend(TO_NO_MATCH.to_le_bytes());
    code.push(0xc3);
    code
}

extern "win64" fn no_model(entity: usize) -> bool {
    let on = gets_on(entity);
    if on {
        said(&SEARCHES, "an entity without a model is no match");
    }
    on
}

/// What [`missing`] saves, from its stack pointer up.
#[repr(C)]
struct Saved {
    rbp: usize,
    r13: usize,
    r12: usize,
    rsi: usize,
    volatile: [usize; 4],
    rdx: usize,
    rcx: usize,
    rax: usize,
    /// Where the stub returns to in the title, whose stack pointer is just above.
    back: usize,
}

/// Behind the load's stub, with the title's registers: asks [`step_over`], which may change `rcx` and where this
/// returns to. Whatever a win64 function may change is kept.
#[unsafe(naked)]
unsafe extern "win64" fn missing() {
    std::arch::naked_asm!(
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push rsi",
        "push r12",
        "push r13",
        "push rbp",
        "mov rbp, rsp",
        "mov rcx, rsp",
        "sub rsp, 0x80",
        "and rsp, -16",
        "movups [rsp + 0x20], xmm0",
        "movups [rsp + 0x30], xmm1",
        "movups [rsp + 0x40], xmm2",
        "movups [rsp + 0x50], xmm3",
        "movups [rsp + 0x60], xmm4",
        "movups [rsp + 0x70], xmm5",
        "call {step_over}",
        "movups xmm0, [rsp + 0x20]",
        "movups xmm1, [rsp + 0x30]",
        "movups xmm2, [rsp + 0x40]",
        "movups xmm3, [rsp + 0x50]",
        "movups xmm4, [rsp + 0x60]",
        "movups xmm5, [rsp + 0x70]",
        "mov rsp, rbp",
        "pop rbp",
        "pop r13",
        "pop r12",
        "pop rsi",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "ret",
        step_over = sym step_over,
    )
}

/// # Safety
/// Only from [`missing`].
unsafe extern "win64" fn step_over(saved: *mut Saved) {
    // SAFETY: the caller's.
    let saved = unsafe { &mut *saved };
    let rsp = &raw const *saved as usize + offset_of!(Saved, back) + 8;
    let base = BASE.load(Ordering::Acquire);
    let Some((handle, top)) = release(base, rsp, saved) else { return };
    if !gets_on(saved.rsi) {
        return;
    }
    // The one change to the title's memory: the script's stack without the load's address.
    // SAFETY: `release` found the script thread's stack pointer there, and this is that thread.
    unsafe { (saved.r13 as *mut usize).write(top) };
    saved.rcx = RELEASE_BLOCKS[handle].len() - LOAD_AT;
    saved.back = base + BRANCH;
    said(&RELEASES, "a script's handle of a missing object is skipped");
}

fn read<const N: usize>(at: usize) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    pengvin_loader::title_read::read(at as u64, &mut bytes).then_some(bytes)
}

fn word(at: usize) -> Option<usize> {
    read(at).map(usize::from_le_bytes)
}

/// Which handle the script was about to release, and the script's stack top without the load's address, the one
/// value the block has there. Everything is as the interpreter's frame and the instructions before leave it, or none.
fn release(base: usize, rsp: usize, saved: &Saved) -> Option<(usize, usize)> {
    let address = saved.rdx;
    let handle = HANDLE_AT.iter().position(|&at| at == address)?;
    let thread = word(rsp.checked_add(0x58)?)?;
    let stack = thread.checked_add(0x90)?;
    let top = word(stack)?;
    let slot = top.checked_sub(8)?;
    let block = saved.rsi.checked_sub(LOAD_AT)?;
    let program = word(rsp.checked_add(0x50)?)?;
    let sound = word(rsp.checked_add(0x70)?)? == stack
        && saved.r13 == stack
        && saved.rbp == thread
        && saved.r12 == base + TABLE
        && read::<1>(thread.checked_add(0x10)?)? == [1]
        && saved.rcx == top
        && word(slot)? == address
        && stack.is_multiple_of(8)
        && top.is_multiple_of(8)
        && read(program.checked_add(0x10)?)? == RELEASE_PROGRAM.to_le_bytes()
        && read(block)? == RELEASE_BLOCKS[handle]
        && read::<10>(block.checked_add(RELEASE_BLOCKS[handle].len())?).is_some();
    sound.then_some((handle, slot))
}

/// Logs each of the first eight of a kind, then each doubling.
fn said(count: &AtomicU64, what: &str) {
    let n = count.fetch_add(1, Ordering::Relaxed) + 1;
    if n <= 8 || n.is_power_of_two() {
        tracing::warn!(n, "script guard: {what}");
    }
}

/// More answers than this on one thread for one place within [`TIGHT`] is a loop that does not get on. A retry in
/// each frame stays far below.
const MOST: u32 = 64;
const TIGHT: Duration = Duration::from_millis(100);

/// A place (the script's instruction or the entity), since when, and how often.
#[derive(Clone, Copy)]
struct Repeat(usize, Option<Instant>, u32);

thread_local! {
    static REPEATS: Cell<[Repeat; 8]> = const { Cell::new([Repeat(0, None, 0); 8]) };
}

/// Counts an answer for `place` on this thread. `false` if it repeats without the title getting on.
fn gets_on(place: usize) -> bool {
    REPEATS
        .try_with(|repeats| {
            let mut all = repeats.get();
            let on = counted(&mut all, place, Instant::now());
            repeats.set(all);
            on
        })
        .unwrap_or(false)
}

fn counted(repeats: &mut [Repeat; 8], place: usize, now: Instant) -> bool {
    let recent = |r: &Repeat| r.1.is_some_and(|since| now.saturating_duration_since(since) < TIGHT);
    if let Some(repeat) = repeats.iter_mut().find(|r| r.0 == place && recent(r)) {
        repeat.2 += 1;
        return repeat.2 <= MOST;
    }
    // The oldest makes room; an unused one is older than any.
    if let Some(oldest) = repeats.iter_mut().min_by_key(|r| r.1) {
        *oldest = Repeat(place, Some(now), 1);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(code: &[u8]) -> usize {
        pengvin_linux::mem::code(code).unwrap().as_ptr() as usize
    }

    extern "win64" fn count_of(at: usize) -> usize {
        at + 1
    }

    #[test]
    fn a_search_without_a_model_takes_the_no_match_exit_and_another_makes_its_call() {
        assert_eq!(SEARCH + 9 + 0x30_8d14, SEARCH_CALLS);
        // push r14, rbx; sub rsp, 78h; mov r14, rcx; mov [rsp+60h], rdx; <site>; add rsp, 78h; pop rbx, r14; ret
        let mut code = vec![0x41, 0x56, 0x53, 0x48, 0x83, 0xec, 0x78, 0x49, 0x89, 0xce, 0x48, 0x89, 0x54, 0x24, 0x60];
        let site = code.len();
        code.extend(SEARCH_CODE);
        code.extend([0x48, 0x83, 0xc4, 0x78, 0x5b, 0x41, 0x5e, 0xc3]);
        code.resize(site + NO_MATCH - SEARCH, 0xcc);
        code.extend([0x31, 0xc0, 0x48, 0x83, 0xc4, 0x78, 0x5b, 0x41, 0x5e, 0xc3]); // xor eax, eax; the same exit
        let at = page(&code);
        // SAFETY: the page just made, which nothing runs yet.
        unsafe { call_stub(at + site, &SEARCH_CODE, &search_stub(count_of as *const () as usize)) }.unwrap();
        // SAFETY: the function assembled above.
        let search = unsafe { std::mem::transmute::<usize, extern "win64" fn(*const usize, usize) -> usize>(at) };
        let model = [0usize, 41];
        assert_eq!(search(model.as_ptr(), 7), 42);
        let before = SEARCHES.load(Ordering::Relaxed);
        assert_eq!(search(std::ptr::null(), 7), 0);
        assert_eq!(SEARCHES.load(Ordering::Relaxed), before + 1);
    }

    /// A script thread at the load, with the slots the interpreter's frame has.
    struct Script {
        code: Vec<u8>,
        program: Vec<usize>,
        thread: Vec<usize>,
        values: Vec<usize>,
        frame: Vec<usize>,
    }

    const FAKE_BASE: usize = 0x5000_0000;

    impl Script {
        fn new(handle: usize) -> Self {
            let mut code = RELEASE_BLOCKS[handle].to_vec();
            code.extend([0; 16]);
            let mut program = vec![0usize; 32];
            program[2] = RELEASE_PROGRAM as usize;
            let values = vec![5, HANDLE_AT[handle]];
            let mut thread = vec![0usize; 24];
            thread[2] = 1;
            thread[0x90 / 8] = values.as_ptr_range().end as usize;
            let mut frame = vec![0usize; 16];
            frame[0x50 / 8] = program.as_ptr() as usize;
            frame[0x58 / 8] = thread.as_ptr() as usize;
            frame[0x70 / 8] = thread.as_ptr() as usize + 0x90;
            Self { code, program, thread, values, frame }
        }

        fn saved(&self) -> Saved {
            Saved {
                rbp: self.thread.as_ptr() as usize,
                r13: self.thread.as_ptr() as usize + 0x90,
                r12: FAKE_BASE + TABLE,
                rsi: self.code.as_ptr() as usize + LOAD_AT,
                volatile: [0; 4],
                rdx: self.values[1],
                rcx: self.values.as_ptr_range().end as usize,
                rax: 0,
                back: 0,
            }
        }

        fn release(&self, saved: &Saved) -> Option<(usize, usize)> {
            release(FAKE_BASE, self.frame.as_ptr() as usize, saved)
        }
    }

    #[test]
    fn only_the_release_of_a_missing_objects_handle_is_stepped_over() {
        for handle in [0, 1] {
            let mut script = Script::new(handle);
            let saved = script.saved();
            assert_eq!(script.release(&saved), Some((handle, &raw const script.values[1] as usize)));
            assert_eq!(script.release(&Saved { rdx: 0x10, ..script.saved() }), None, "another field");
            assert_eq!(script.release(&Saved { rsi: 0x40, ..script.saved() }), None, "no block to read");
            assert_eq!(script.release(&Saved { r12: 0, ..script.saved() }), None, "not the interpreter");
            script.code[20] ^= 1;
            assert_eq!(script.release(&saved), None, "another block");
            script.code[20] ^= 1;
            script.program[2] = 1;
            assert_eq!(script.release(&saved), None, "another script");
        }
    }

    #[test]
    fn the_load_reads_as_before_and_keeps_every_register_for_an_address_that_is_not_the_scripts() {
        // push r13, rbx; sub rsp, 28h; mov r13, rcx; mov r8d, 5; <the two reads>; lea rax, [rdx+r8]; exit
        let mut code = vec![0x41, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x49, 0x89, 0xcd, 0x41, 0xb8, 5, 0, 0, 0];
        let site = code.len();
        code.extend(&LOAD_CODE[..LOAD_TAKEN]);
        code.extend([0x4a, 0x8d, 0x04, 0x02, 0x48, 0x83, 0xc4, 0x28, 0x5b, 0x41, 0x5d, 0xc3]);
        let at = page(&code);
        // SAFETY: the page just made, which nothing runs yet.
        unsafe { call_stub(at + site, &LOAD_CODE[..LOAD_TAKEN], &load_stub(missing as *const () as usize)) }.unwrap();
        // SAFETY: the function assembled above.
        let load = unsafe { std::mem::transmute::<usize, extern "win64" fn(*const usize) -> usize>(at) };
        for value in [0x1234_5678_9abc, 0x1_0000, 0xffff, 0x2c, 0] {
            let values = [value];
            let top = values.as_ptr_range().end as usize;
            assert_eq!(load(&top), value + 5, "{value:#x}");
        }
    }

    #[test]
    fn a_place_that_repeats_without_getting_on_is_given_up() {
        let mut repeats = [Repeat(0, None, 0); 8];
        let start = Instant::now();
        assert!((0..MOST).all(|_| counted(&mut repeats, 1, start)));
        assert!(!counted(&mut repeats, 1, start));
        assert!(counted(&mut repeats, 2, start) && counted(&mut repeats, 1, start + TIGHT));
    }
}
