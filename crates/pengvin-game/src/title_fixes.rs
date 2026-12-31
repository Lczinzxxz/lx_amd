//! From KittenSX 0.0.11 (GPL-3.0-or-later), which has it from Dominatorul (`cb9c7e78`).
//!
//! Small fixes of the title's own code (retail build `1.0.2.1`), ported from Larp (VODKA, GPL-3.0-or-later). Each
//! compares the title's bytes before it writes, and leaves them alone if they differ.
//!
//! - **Child guard** (from larp-more-better v0.6.3). A composite entity passes its state on to each child with a
//!   virtual call (`+0xdab0f1`) and later asks each child what it is (`+0xdab162`). A child whose memory has been
//!   cleared has no vtable, and both read through null. Such a child is skipped: nothing is called on it or written.
//! - **Audio mix unlock** (SlyWater, larpcity/larp #211). The mixer takes its manager's lock, then leaves by an exit
//!   past the unlock when `[rdi+0x52c]` is 0. The jump goes to the exit that unlocks.
//! - **Free node test** (deebsy, larpcity/larp #709; vMohammad24). The merge of the vehicle range allocator asks
//!   whether a neighbour is a free node, and takes a stale -1 link for one. Every index from the list head on is
//!   refused, not the head alone. [`crate::vehicle_pool`] has the other half, the lock.
//!
//! Ultra's ranges of reflections are mended by [`crate::raw_reflections`].

use pengvin_loader::detour::{call_stub, patch};

const PASS_ON: usize = 0xda_b0ee;
/// `mov rax, [r15]; call [rax+0x28]`.
const PASS_ON_OLD: [u8; 6] = [0x49, 0x8b, 0x07, 0xff, 0x50, 0x28];
/// `mov rax, [r15]; test rax, rax; jz skip; jmp [rax+0x28]; skip: add qword [rsp], 0x2c; ret`: on to `+0xdab11f`.
const PASS_ON_STUB: [u8; 17] =
    [0x49, 0x8b, 0x07, 0x48, 0x85, 0xc0, 0x74, 0x03, 0xff, 0x60, 0x28, 0x48, 0x83, 0x04, 0x24, 0x2c, 0xc3];

const ASK: usize = 0xda_b157;
/// `mov edx, 0x1d458290`.
const ASK_OLD: [u8; 5] = [0xba, 0x90, 0x82, 0x45, 0x1d];
/// `cmp qword [rdi], 0; je skip; mov edx, 0x1d458290; ret; skip: add qword [rsp], 0x3a; ret`: on to `+0xdab196`.
const ASK_STUB: [u8; 18] =
    [0x48, 0x83, 0x3f, 0x00, 0x74, 0x06, 0xba, 0x90, 0x82, 0x45, 0x1d, 0xc3, 0x48, 0x83, 0x04, 0x24, 0x3a, 0xc3];

const MIX_EXIT: usize = 0x526_7747;
/// `je +0x5267cfb`, past the unlock, and `je +0x5267c7f`, which ends in it.
const MIX_EXIT_OLD: [u8; 6] = [0x0f, 0x84, 0xae, 0x05, 0, 0];
const MIX_EXIT_NEW: [u8; 6] = [0x0f, 0x84, 0x32, 0x05, 0, 0];

const FREE_NODE: usize = 0xad_52db;
/// `cmp [+0x908f030], cx; je`, and with `jbe`.
const FREE_NODE_OLD: [u8; 9] = [0x66, 0x39, 0x0d, 0x4e, 0x9d, 0x5b, 0x08, 0x74, 0x0a];
const FREE_NODE_NEW: [u8; 9] = [0x66, 0x39, 0x0d, 0x4e, 0x9d, 0x5b, 0x08, 0x76, 0x0a];

/// # Safety
/// The retail image of `size` bytes is mapped at `base` for the process and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) {
    if MIX_EXIT + MIX_EXIT_OLD.len() > size {
        tracing::warn!("title fixes: the image is too small");
        return;
    }
    // SAFETY: the caller's promise; each call compares the site's bytes first. Both stubs keep every register the
    // title still needs, and return behind the call or at the loop's own next step.
    let (pass_on, ask, mix, node) = unsafe {
        (
            call_stub(base + PASS_ON, &PASS_ON_OLD, &PASS_ON_STUB),
            call_stub(base + ASK, &ASK_OLD, &ASK_STUB),
            patch(base + MIX_EXIT, &MIX_EXIT_OLD, &MIX_EXIT_NEW),
            patch(base + FREE_NODE, &FREE_NODE_OLD, &FREE_NODE_NEW),
        )
    };
    for (what, done) in [
        ("a gone child is not told its state", pass_on),
        ("a gone child is not asked its type", ask),
        ("the audio mixer always unlocks", mix),
        ("the vehicle allocator refuses a stale link", node),
    ] {
        match done {
            Ok(()) => tracing::info!("title fixes: {what}"),
            Err(error) => tracing::warn!(%error, "title fixes: not in place: {what}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `code` with `child` in both registers the sites hold it in; its result is eax.
    fn run(code: &[u8], child: *const usize) -> u32 {
        // push rdi, r15; mov rdi, rcx; mov r15, rcx; sub rsp, 28h; <code>; add rsp, 28h; pop r15, rdi; ret
        let mut whole = vec![0x57, 0x41, 0x57, 0x48, 0x89, 0xcf, 0x49, 0x89, 0xcf, 0x48, 0x83, 0xec, 0x28];
        let at = whole.len();
        whole.extend(code);
        whole.extend([0x48, 0x83, 0xc4, 0x28, 0x41, 0x5f, 0x5f, 0xc3]);
        let page = pengvin_linux::mem::code(&whole).unwrap().as_ptr() as usize;
        let (old, stub): (&[u8], &[u8]) =
            if code[0] == 0xba { (&ASK_OLD, &ASK_STUB) } else { (&PASS_ON_OLD, &PASS_ON_STUB) };
        // SAFETY: the page just made, which nothing runs yet.
        unsafe { call_stub(page + at, old, stub) }.unwrap();
        // SAFETY: the function assembled above.
        unsafe { std::mem::transmute::<usize, extern "win64" fn(*const usize) -> u32>(page)(child) }
    }

    extern "win64" fn seven() -> u32 {
        7
    }

    /// `n` bytes that add 1 to eax and are otherwise nothing.
    fn step(n: usize) -> Vec<u8> {
        let mut code = vec![0xff, 0xc0];
        code.resize(n, 0x90);
        code
    }

    #[test]
    fn a_child_without_a_vtable_is_skipped_and_another_is_called() {
        let mut table = [0usize; 32];
        table[5] = seven as *const () as usize;
        let (alive, gone) = ([table.as_ptr() as usize], [0usize]);
        // The call, then up to the loop's test 0x2c past the stub's return, 0x2b past the call itself.
        let mut pass_on = PASS_ON_OLD.to_vec();
        pass_on.extend(step(0xda_b11f - PASS_ON - 6));
        assert_eq!(run(&pass_on, alive.as_ptr()), 8, "called, then the code behind the call");
        assert_eq!(run(&pass_on, gone.as_ptr()), 0, "straight to the loop's test, with the null in rax");
        // The question's number, then up to the next child.
        let mut ask = ASK_OLD.to_vec();
        ask.extend([0x89, 0xd0]); // mov eax, edx
        ask.extend(step(0xda_b196 - ASK - 7));
        assert_eq!(run(&ask, alive.as_ptr()), 0x1d45_8291);
        assert_ne!(run(&ask, gone.as_ptr()), 0x1d45_8291);
    }

    #[test]
    fn the_mixers_exit_goes_to_the_one_that_unlocks() {
        let to = |code: [u8; 6]| MIX_EXIT + 6 + i32::from_le_bytes(code[2..].try_into().unwrap()) as usize;
        assert_eq!(to(MIX_EXIT_OLD), 0x526_7cfb);
        assert_eq!(to(MIX_EXIT_NEW), 0x526_7c7f);
    }
}
