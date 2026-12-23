//! `LARP_TITLE_JOB_RING`: the title takes a place in its ring of job
//! dependencies (`+0x55AE4B0`, called by the put of every job node) by
//! moving the ring's cursor one on with `lock cmpxchg`, the next place
//! found as `(cursor + 1) % size` with a 32-bit `div` inside the exchange's
//! loop, twice in the function (its first try and its tries after a taken
//! place). A `div` costs tens of cycles on older processors, and the loop
//! is the ring's busiest. Here each `div` is code of ours: `cursor + 1`
//! below the size is itself, equal to it is 0, and anything else (a cursor
//! past the size, a size of 0) is the title's `div`. A size of 0 faults
//! there as in the title's code only because the cursor is read as 16 bits
//! (`movzx`): `cursor + 1` is never 0, so it is never below a size of 0;
//! with a cursor of 32 bits, 0xFFFFFFFF + 1 would wrap to 0 and give place 0
//! where the title's `div` faults. EDX
//! (the place) and EAX (the quotient) as the `div` leaves them; the flags,
//! which the `div` leaves undefined, are written again by the exchange that
//! follows before anything reads them.
//!
//! Off by default; `LARP_TITLE_JOB_RING=1` places it. The division is replaced by a call to the
//! stub (the title has no data below its stack pointer), which returns where the division ended.

pub(super) const SWITCH: &str = "LARP_TITLE_JOB_RING";

/// The two divisions: where, the bytes (`xor edx, edx; lea eax, [x+1]; div
/// esi`) and the register `x` holds the cursor in (its number in ModRM).
pub(super) const SITES: [(usize, &[u8], u8); 2] = [
    (0x55A_E4C9, &[0x31, 0xD2, 0x41, 0x8D, 0x40, 0x01, 0xF7, 0xF6], 8), // x = r8d
    (0x55A_E562, &[0x31, 0xD2, 0x8D, 0x41, 0x01, 0xF7, 0xF6], 1),       // x = ecx
];
/// What follows each: `mov eax, x` (EAX written before it is read) and the
/// exchange.
const AFTER: [(usize, &[u8]); 2] = [(0x55A_E4D1, &[0x44, 0x89, 0xC0, 0x66, 0xF0, 0x0F, 0xB1]), (0x55A_E569, &[0x89, 0xC8, 0x66, 0xF0, 0x0F, 0xB1])];

/// `lea edx, [x+1]`.
fn lea_next(x: u8) -> Vec<u8> {
    let modrm = 0x50 | (x & 7);
    if x >= 8 { vec![0x41, 0x8D, modrm, 0x01] } else { vec![0x8D, modrm, 0x01] }
}

/// The code called in place of the division for the cursor in `x`:
/// ```text
///       lea edx, [x+1]
///       xor eax, eax        ; the quotient below the size
///       cmp edx, esi
///       jb out
///       jne divide
///       inc eax             ; equal: quotient 1, place 0
///       xor edx, edx
///       jmp out
/// divide:
///       mov eax, edx
///       xor edx, edx
///       div esi
/// out:  ret
/// ```
pub(super) fn body(x: u8) -> Vec<u8> {
    let mut c = lea_next(x);
    c.extend([0x31, 0xC0, 0x39, 0xF2]); // xor eax, eax; cmp edx, esi
    let jb = c.len();
    c.extend([0x72, 0x00, 0x75, 0x00]); // jb out; jne divide
    c.extend([0xFF, 0xC0, 0x31, 0xD2, 0xEB, 0x00]); // inc eax; xor edx, edx; jmp out
    let jmp = c.len() - 2;
    let divide = c.len();
    c.extend([0x89, 0xD0, 0x31, 0xD2, 0xF7, 0xF6]); // mov eax, edx; xor edx, edx; div esi
    let out = c.len();
    c.push(0xC3); // ret
    c[jb + 1] = (out - (jb + 2)) as u8;
    c[jb + 3] = (divide - (jb + 4)) as u8;
    c[jmp + 1] = (out - (jmp + 2)) as u8;
    c
}

/// Places both, or neither.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    for (rva, bytes) in SITES.iter().map(|&(r, b, _)| (r, b)).chain(AFTER) {
        // SAFETY: inside the mapped image, by contract.
        if !unsafe { super::holds(base, rva, bytes) } {
            return Err(format!("title+{rva:#x} is not the code read"));
        }
    }
    let mut placed = Vec::new();
    for &(rva, old, x) in &SITES {
        // SAFETY: whole instructions compared above, entered only at their first (the loops go
        // back to the read of the cursor before them); no title code runs.
        match unsafe { larp_loader::call_stub(base + rva, old, &body(x)) } {
            Ok(()) => placed.push((rva, old)),
            Err(e) => {
                for (rva, old) in placed {
                    let mut now = vec![0u8; old.len()];
                    // SAFETY: the call just written over `old`, given back.
                    unsafe {
                        std::ptr::copy_nonoverlapping((base + rva) as *const u8, now.as_mut_ptr(), old.len());
                        let _ = larp_loader::patch(base + rva, &now, old);
                    }
                }
                return Err(format!("title+{rva:#x}: {e}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::run::{Ctx, Prepared};
    use super::*;
    use iced_x86::Register;

    fn cursor_register(x: u8) -> Register {
        if x == 8 { Register::R8 } else { Register::RCX }
    }

    #[test]
    fn the_stub_divides_as_the_title_s_div() {
        for &(_, old, x) in &SITES {
            let title = Prepared::new(old);
            // As it runs: the body without its `ret`, falling through to the store.
            let ours = Prepared::new(&body(x)[..body(x).len() - 1]);
            for size in [1u32, 2, 3, 7, 0x400, 0x1000, 0xFFFF, 0x1_0000, 0x7FFF_FFFF, 0xFFFF_FFFF] {
                for cursor in [0u32, 1, 2, size.wrapping_sub(2), size.wrapping_sub(1), size, size.wrapping_add(1), 0x1234, 0xFFFF, 0x1_0000, 0xFFFF_FFFE] {
                    let mut a = Ctx::filled(u64::from(cursor) << 7);
                    a.set(Register::RSI, u64::from(size) | 0xDEAD_0000_0000_0000);
                    a.set(cursor_register(x), u64::from(cursor) | 0xBEEF_0000_0000_0000);
                    let mut b = a.clone();
                    title.run(&mut a);
                    ours.run(&mut b);
                    assert_eq!(a.regs, b.regs, "x {x} size {size:#x} cursor {cursor:#x}");
                }
            }
        }
    }

    #[test]
    fn the_body_is_whole_instructions_and_ends_in_one_ret() {
        for &(_, _, x) in &SITES {
            let code = body(x);
            assert!(code.len() <= 32, "{}", code.len());
            let all: Vec<iced_x86::Instruction> = iced_x86::Decoder::with_ip(64, &code, 0x1000, 0).into_iter().collect();
            assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), code.len());
            assert_eq!(all.iter().filter(|i| i.mnemonic() == iced_x86::Mnemonic::Ret).count(), 1);
        }
    }
}
