//! Hooks a routine at its one epilogue instead of its entry, so its first bytes stay the title's. Pure part, shared by
//! the Linux library and the Windows DLL (host-tested).
//!
//! Why: other mods hook the same routine at its entry and refuse when its first bytes are not the title's, or not
//! their own jump any more. Kerosene's Body Shape turned its face, fit and bounce sliders off for the session beside
//! Villain Wear (0.14.5-alpha: `bodyshape.cpp`, `installHook`). At the epilogue both run in either order.

/// A routine whose first argument is kept in rbx to its one epilogue (`add rsp, imm32`, then the pops, rbx first).
pub struct Tail {
    /// Where rbx takes the first argument (`mov rbx, rcx`), and the epilogue.
    pub keep_rva: usize,
    pub rva: usize,
    /// The epilogue to its `ret`; the first [`PATCH`] bytes (the `add rsp`) are replaced.
    pub bytes: &'static [u8],
    /// Unwind codes of the frame at the epilogue (`UNWIND_CODE` slots: the allocation, then the pops in order).
    pub unwind: &'static [u16],
}

/// `add rsp, imm32`: replaced by a jump of five bytes and two nops.
pub const PATCH: usize = 7;
/// `mov rbx, rcx`.
pub const KEEP: [u8; 3] = [0x48, 0x89, 0xCB];

/// Offsets in the page [`page`] builds: unwind data and function table entry.
pub const UNWIND: usize = 0x80;
pub const TABLE: usize = 0xA0;

/// The code the epilogue jumps to: `after(first argument)`, then the replaced `add rsp` and the pops. rax (the answer)
/// is kept in rsi, which the title is about to pop; the title's own frame has the callee's home space at its bottom.
/// Unwind data for that same frame follows at [`UNWIND`], its function table entry at [`TABLE`].
pub fn page(tail: &Tail, after: usize, resume: usize) -> Vec<u8> {
    let mut c = vec![0xC5, 0xF8, 0x77]; // vzeroupper
    c.extend([0x48, 0x89, 0xC6]); // mov rsi, rax
    c.extend([0x48, 0x89, 0xD9]); // mov rcx, rbx
    c.extend([0x48, 0xB8]);
    c.extend((after as u64).to_le_bytes()); // mov rax, after
    c.extend([0xFF, 0xD0]); // call rax
    c.extend([0x48, 0x89, 0xF0]); // mov rax, rsi
    // Unwind range stops before `add rsp, imm32` so an unwind sampled after it never double-adds the frame allocation.
    let end = c.len();
    c.extend(&tail.bytes[..PATCH]); // add rsp, imm32
    c.extend([0xFF, 0x25, 0, 0, 0, 0]); // jmp [rip]
    c.extend((resume as u64).to_le_bytes());
    c.resize(UNWIND, 0xCC);
    // UNWIND_INFO v1, no prolog of its own (every code always applies), no frame register
    c.extend([0x01, 0x00, tail.unwind.len() as u8, 0x00]);
    c.extend(tail.unwind.iter().flat_map(|w| w.to_le_bytes()));
    c.resize(TABLE, 0xCC);
    for rva in [0, end, UNWIND] {
        c.extend((rva as u32).to_le_bytes()); // BeginAddress, EndAddress, UnwindData
    }
    c
}

/// Whether `stub` (what a jump at the entry leads to) is the post-call stub of Modmee and Kerosene: it runs the title's
/// routine through its own copy of the first bytes, so the routine's epilogue still runs.
pub fn runs_the_routine(stub: &[u8]) -> bool {
    // push rbx; push rsi; sub rsp,28h; mov rbx,rcx; call [rip+x] or call x
    stub.starts_with(&[0x53, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCB]) && matches!(stub.get(9..11), Some([0xFF, 0x15] | [0xE8, _]))
}

/// Where a jump at a routine's entry leads: `jmp [rip+0]`, `jmp rel32`, or `movabs rax, imm64; jmp rax`.
pub fn jump_target(entry: usize, live: &[u8]) -> Option<usize> {
    jump_target_with(entry, live, |_| None)
}

/// Like [`jump_target`], also resolving 6-byte RIP-relative `jmp [rip+disp32]` (MinHook / SafetyHook / Detours)
/// via `read_u64`.
pub fn jump_target_with(entry: usize, live: &[u8], read_u64: impl FnOnce(usize) -> Option<u64>) -> Option<usize> {
    match live {
        [0xFF, 0x25, 0, 0, 0, 0, rest @ ..] => rest.get(..8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize),
        [0xFF, 0x25, a, b, c, d, ..] => {
            let disp = i32::from_le_bytes([*a, *b, *c, *d]);
            let slot = entry.wrapping_add(6).wrapping_add_signed(disp as isize);
            read_u64(slot).map(|v| v as usize)
        }
        [0xE9, a, b, c, d, ..] => Some(entry.wrapping_add(5).wrapping_add_signed(i32::from_le_bytes([*a, *b, *c, *d]) as isize)),
        [0x48, 0xB8, a, b, c, d, e, f, g, h, 0xFF, 0xE0, ..] => Some(u64::from_le_bytes([*a, *b, *c, *d, *e, *f, *g, *h]) as usize),
        _ => None,
    }
}

#[cfg(all(test, target_arch = "x86_64", unix))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// The pose routine's own frame: eight pushes, `sub rsp, 0x128`.
    const ENTRY: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x28, 0x01, 0, 0];
    const TAIL: Tail = Tail {
        keep_rva: ENTRY.len(),
        rva: ENTRY.len() + 7,
        bytes: &[0x48, 0x81, 0xC4, 0x28, 0x01, 0, 0, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC5, 0xF8, 0x77, 0xC3],
        unwind: &[0x0100, 0x0025, 0x3000],
    };

    static OURS: AtomicUsize = AtomicUsize::new(0);
    static THEIRS: AtomicUsize = AtomicUsize::new(0);
    static ALIGNED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "win64" fn ours(arg: usize) {
        #[repr(align(16))]
        struct A([u8; 16]);
        let a = std::hint::black_box(A([0; 16]));
        ALIGNED.store(usize::from(std::ptr::from_ref(&a.0) as usize % 16 == 0), SeqCst);
        OURS.store(arg, SeqCst);
    }
    unsafe extern "win64" fn theirs(arg: usize) {
        assert_eq!(OURS.load(SeqCst), arg, "ours ran first, inside the routine");
        THEIRS.store(arg, SeqCst);
    }

    #[test]
    fn a_hook_at_the_end_leaves_the_entry_to_a_kerosene_style_hook() {
        // SAFETY: a private page for test code.
        let map = unsafe { libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
        if map == libc::MAP_FAILED {
            return; // a system that allows no writable code
        }
        let base = map as usize;
        let put = |at: usize, b: &[u8]| unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), (base + at) as *mut u8, b.len()) };
        let mut routine = ENTRY.to_vec();
        routine.extend(KEEP);
        routine.extend([0x48, 0x8D, 0x41, 0x07]); // lea rax, [rcx+7]
        routine.extend(TAIL.bytes);
        put(0, &routine);
        let code = page(&TAIL, ours as *const () as usize, base + TAIL.rva + PATCH);
        assert!(code.len() <= 0x100);
        put(0x400, &code);
        let mut jump = vec![0xE9];
        jump.extend((0x400 - (TAIL.rva as i32 + 5)).to_le_bytes());
        jump.resize(PATCH, 0x90);
        put(TAIL.rva, &jump);
        // SAFETY: the code just written, one integer argument, the win64 ABI.
        let f = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> usize>(base) };
        assert_eq!(unsafe { f(0x1000) }, 0x1007, "the routine's answer is kept");
        assert_eq!((OURS.load(SeqCst), ALIGNED.load(SeqCst)), (0x1000, 1));
        let first: Vec<u8> = unsafe { std::slice::from_raw_parts(base as *const u8, ENTRY.len()) }.to_vec();
        assert_eq!(first, ENTRY, "Kerosene's own check still passes");

        // Kerosene's hook on top: its jump at the entry, its stub, its copy of the first bytes
        let mut stub = vec![0x53, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCB, 0xE8];
        stub.extend((0x700i32 - (0x600 + 14)).to_le_bytes());
        stub.extend([0x48, 0x89, 0xC6, 0x48, 0x89, 0xD9, 0x48, 0xB8]);
        stub.extend((theirs as *const () as u64).to_le_bytes());
        stub.extend([0xFF, 0xD0, 0x48, 0x89, 0xF0, 0x48, 0x83, 0xC4, 0x28, 0x5E, 0x5B, 0xC3]);
        put(0x600, &stub);
        let mut copy = ENTRY.to_vec();
        copy.extend([0xFF, 0x25, 0, 0, 0, 0]);
        copy.extend(((base + ENTRY.len()) as u64).to_le_bytes());
        put(0x700, &copy);
        let mut entry = vec![0xFF, 0x25, 0, 0, 0, 0];
        entry.extend(((base + 0x600) as u64).to_le_bytes());
        entry.resize(ENTRY.len(), 0x90);
        put(0, &entry);
        assert_eq!(unsafe { f(0x2000) }, 0x2007);
        assert_eq!((OURS.load(SeqCst), THEIRS.load(SeqCst)), (0x2000, 0x2000), "both run");
        assert_eq!(jump_target(base, &entry), Some(base + 0x600));
        assert!(runs_the_routine(&stub));
        unsafe { libc::munmap(map, 4096) };
    }

    #[test]
    fn only_a_stub_that_runs_the_routine_is_followed() {
        assert!(runs_the_routine(&[0x53, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCB, 0xFF, 0x15, 1, 2, 3, 4]));
        assert!(!runs_the_routine(&[0x53, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCB]));
        assert!(!runs_the_routine(&[0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x48]), "another mod's replacement");
        assert_eq!(jump_target(0x1000, &[0xE9, 0xFB, 0x0F, 0, 0]), Some(0x2000));
        assert_eq!(jump_target(0x1000, &[0x48, 0xB8, 0x78, 0x56, 0x34, 0x12, 0x01, 0, 0, 0, 0xFF, 0xE0]), Some(0x1_1234_5678));
        assert_eq!(jump_target_with(0x1000, &[0xFF, 0x25, 0x10, 0, 0, 0], |slot| (slot == 0x1016).then_some(0x7000_0000)), Some(0x7000_0000));
        assert_eq!(jump_target(0x1000, &ENTRY), None);
        assert_eq!(jump_target(0x1000, &[0xFF, 0x25, 0, 0, 0, 0, 1]), None, "cut short");
    }
}
