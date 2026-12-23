//! For the tests: a piece of code (the title's or ours) run between a load
//! and a store of every general register and of the flags, so that two
//! pieces can be compared by what they leave.

use iced_x86::Register;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};

/// The registers (RAX..R15 by number; RSP's place is not used) and the
/// flags, before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ctx {
    pub regs: [u64; 16],
    pub flags: u64,
}

fn number(r: Register) -> usize {
    let n = r.full_register() as usize - Register::RAX as usize;
    assert!(n < 16 && n != 4, "{r:?}");
    n
}

impl Ctx {
    /// Each register a value of its own made from `seed`, the flags clear.
    pub fn filled(seed: u64) -> Self {
        let mut regs = [0u64; 16];
        for (n, r) in regs.iter_mut().enumerate() {
            *r = seed.wrapping_add((n as u64 + 1).wrapping_mul(0x0101_0101_0001_0003));
        }
        regs[4] = 0;
        Ctx { regs, flags: 0x202 }
    }

    pub fn set(&mut self, r: Register, value: u64) {
        self.regs[number(r)] = value;
    }

    pub fn get(&self, r: Register) -> u64 {
        self.regs[number(r)]
    }
}

/// The registers loaded and stored, by number: all but RCX (the block's
/// address, done last) and RSP.
const SAVED: [u8; 14] = [0, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// `mov r64, [rcx + 8r]` (`op` 0x8B) or `mov [rcx + 8r], r64` (`op` 0x89).
fn at_rcx(op: u8, r: u8) -> [u8; 4] {
    [0x48 | if r >= 8 { 4 } else { 0 }, op, 0x40 | ((r & 7) << 3) | 1, r * 8]
}

fn prologue() -> Vec<u8> {
    // push rbx, rbp, rdi, rsi, r12..r15; push rcx (the block)
    let mut c = vec![0x53, 0x55, 0x57, 0x56, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x51];
    for r in SAVED {
        c.extend(at_rcx(0x8B, r));
    }
    c.extend([0xFF, 0x71, 0x20, 0x9D]); // push qword [rcx+20h]; popfq (the flags in RSP's place)
    c.extend([0x48, 0x8B, 0x49, 0x08]); // mov rcx, [rcx+8]
    c
}

fn epilogue() -> Vec<u8> {
    let mut c = vec![0x51, 0x48, 0x8B, 0x4C, 0x24, 0x08]; // push rcx; mov rcx, [rsp+8]
    c.extend([0x9C, 0x8F, 0x41, 0x20]); // pushfq; pop qword [rcx+20h]
    for r in SAVED {
        c.extend(at_rcx(0x89, r));
    }
    c.extend([0x58, 0x48, 0x89, 0x41, 0x08, 0x59]); // pop rax; mov [rcx+8], rax; pop rcx
    c.extend([0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x5E, 0x5F, 0x5D, 0x5B, 0xC3]);
    c
}

/// A piece of code placed between the load and the store, in a block of its own.
pub struct Prepared {
    block: usize,
}

const BLOCK: usize = 0x1000;

impl Prepared {
    pub fn new(code: &[u8]) -> Self {
        // SAFETY: a new block, released on drop.
        let block = unsafe { VirtualAlloc(std::ptr::null(), BLOCK, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(block, 0);
        let mut all = prologue();
        all.extend(code);
        all.extend(epilogue());
        assert!(all.len() <= BLOCK);
        // SAFETY: inside the block.
        unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), block as *mut u8, all.len()) };
        Prepared { block }
    }


    pub fn run(&self, ctx: &mut Ctx) {
        let mut raw = ctx.regs;
        raw[4] = ctx.flags;
        // SAFETY: the block holds whole code that keeps the callee-saved
        // registers and the stack and returns.
        let f: extern "win64" fn(*mut u64) = unsafe { std::mem::transmute(self.block) };
        f(raw.as_mut_ptr());
        ctx.flags = raw[4];
        raw[4] = 0;
        ctx.regs = raw;
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // SAFETY: the block made in `made`.
        unsafe { VirtualFree(self.block as *mut _, 0, MEM_RELEASE) };
    }
}

/// Runs `code` once over `ctx`.
pub fn run(code: &[u8], ctx: &mut Ctx) {
    Prepared::new(code).run(ctx);
}

#[test]
fn the_harness_keeps_what_it_is_given() {
    let mut ctx = Ctx::filled(7);
    ctx.flags = 0x202 | 0x8D5;
    let before = ctx.clone();
    run(&[0x90], &mut ctx);
    assert_eq!(ctx, before);
    // add rax, rdx; xor ecx, ecx
    let mut after = before.clone();
    run(&[0x48, 0x01, 0xD0, 0x31, 0xC9], &mut after);
    assert_eq!(after.get(Register::RAX), before.get(Register::RAX).wrapping_add(before.get(Register::RDX)));
    assert_eq!(after.get(Register::RCX), 0);
    assert_eq!(after.flags & 0x40, 0x40, "xor's zero");
}
