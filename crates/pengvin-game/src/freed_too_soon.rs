//! Three places where the title uses something it has just given up, retail build `1.0.2.1`.
//! Found and mended by CLANCY (`dead_ends.rs`, abcfd73c, GPL-3.0-or-later); the bytes are theirs.
//!
//! 1. **A shader still drawn with.** As a graphics option changes, the title frees one of its
//!    shaders (`+0x84D_CA20`) at once and makes another, while a frame put together before still
//!    draws with it on other threads (`0xC0000005` at `+0x538_7667`). The two calls that free it
//!    are passed over: some kilobytes stay for each such change.
//! 2. **An upload list run past its end.** A job takes finished queues off its list of at most 64,
//!    but asks a count shared by all threads whether to go on. Work added just as the last one is
//!    taken off has it go on with an empty list and move memory past the end of the stack, mostly
//!    after a teleport. It goes by its own list here; the new work is the next job's.
//! 3. **A request emptied while its lock was waited for.** It is read once more after the wait,
//!    at `28h` of nothing. It is passed over, as one that is empty from the start is.

use pengvin_loader::detour;

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

struct Mend {
    site: Site,
    /// Written over the first bytes of the site.
    new: &'static [u8],
}

const MENDS: [Mend; 3] = [
    Mend {
        site: Site {
            at: 0x328_F9A1,
            what: "a shader freed as a graphics option changes",
            bytes: &[
                0x48, 0x89, 0xF1, 0xE8, 0x87, 0x06, 0xD2, 0x01, 0xBA, 0x40, 0x00, 0x00, 0x00, 0x48,
                0x89, 0xF1, 0xE8, 0x7A, 0xC7, 0xB0, 0x01,
            ],
        },
        // jmp past both calls, to where the pointer is set to nothing
        new: &[0xEB, 0x13],
    },
    Mend {
        site: Site {
            at: 0x53F_EB7B,
            what: "the end of the list of uploads",
            bytes: &[0x8B, 0x46, 0x04, 0xFF, 0xC8, 0x89, 0x46, 0x04, 0xEB, 0xAF],
        },
        // dec dword [rsi+4]; mov eax, [rsi+4]; jnz on
        new: &[0xFF, 0x4E, 0x04, 0x8B, 0x46, 0x04, 0x75, 0xB1, 0x66, 0x90],
    },
    Mend {
        site: Site {
            at: 0x1EC_8C2F,
            what: "a request emptied before its lock was had",
            // mov rax, [rdi+10h]; mov r12, 0FFFFFFFF00000000h; cmp byte [rax+28h], 0; js next
            bytes: &[
                0x48, 0x8B, 0x47, 0x10, 0x49, 0xBC, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
                0x80, 0x78, 0x28, 0x00, 0x0F, 0x88, 0x0C, 0x01, 0x00, 0x00,
            ],
        },
        // mov rax, [rdi+10h]; imul r12, rbp, -1 (rbp is 100000000h on every way to here);
        // dec rax; js the jump; cmp byte [rax+29h], 0; the jump: js next; nop
        new: &[
            0x48, 0x8B, 0x47, 0x10, 0x4C, 0x6B, 0xE5, 0xFF, 0x48, 0xFF, 0xC8, 0x78, 0x04, 0x80,
            0x78, 0x29, 0x00, 0x0F, 0x88, 0x0D, 0x01, 0x00, 0x00, 0x90,
        ],
    },
];

/// Returns how many of the three are in place.
///
/// # Safety
/// The title's image is mapped at `base` for `size` bytes and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) -> usize {
    let mut placed = 0;
    for Mend { site, new } in &MENDS {
        // SAFETY: forwarded from the caller.
        if unsafe { matches(base, size, site) } != Patched::Done {
            tracing::warn!(what = site.what, at = %format_args!("+{:#x}", site.at), "freed too soon: title bytes were not recognized (another build?)");
            continue;
        }
        // SAFETY: the bytes were compared just now, `new` is no longer than they are, and no title code runs yet.
        match unsafe { detour::patch(base + site.at, &site.bytes[..new.len()], new) } {
            Ok(()) => placed += 1,
            Err(error) => tracing::warn!(what = site.what, ?error, "freed too soon: left as it is"),
        }
    }
    tracing::info!(placed, "freed too soon: places where the title used what it had given up");
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_mend_is_longer_than_what_was_compared() {
        assert!(MENDS.iter().all(|m| m.new.len() <= m.site.bytes.len()));
        // The two jumps land where the title's own did: 13h past the first, and at the same `next`.
        assert_eq!(2 + 0x13, MENDS[0].site.bytes.len());
        assert_eq!(0x18 + 0x10C, 0x17 + 0x10D);
    }
}
