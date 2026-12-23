//! The weather fix "Classic" of ZiZc3's VI-Patch for the PS5 build
//! (github.com/ZiZc3/VI-Patch), ported from CNF-Larp (`apps/larp/src/weather.rs`,
//! which found it again in the Xbox build): `LARP_WEATHER=varied` (or `classic`), off
//! without it (F1: Graphics > Weather).
//! Ported from Larp, GPL-3.0, commit bd9631f6f85b56dd69a0a4f77074162e67ec26cf;
//! see THIRD-PARTY.md for the original authors and source.
//!
//! The game's weather gets stuck (the same sunny weather day after day): the
//! active weather cycle never changes. The fix does not repair the cycle; the
//! weather stops following it and walks every weather type on the game clock
//! instead, so rain, storms and fog come back. Seasons and story chapters are
//! no longer followed.
//!
//! What the title does (game_scarlett_master.exe 1.0.2.1, image offsets). The
//! weather manager's globals: +0xab46528 the weather types (80 bytes each),
//! +0xab46530 their count (u16), +0xab46538 the cycle sets (24 bytes each, the
//! cycles at +8), +0xab46548 the state {set, cycle, entry}. A cycle (40 bytes)
//! has its entries at +8 (u32 type indices) and their count at +0x10 (u16).
//! - +0x15812e0 turns the game clock `t` into the state's entry, `t %
//!   entries`, and goes on to +0x15813a0, which blends the current entry's
//!   type with the previous one's (+0x2370f00).
//! - +0x5eab520, +0x2371ed0 and +0x2371f30 read the type of the state's entry.
//!
//! The fix, as VI-Patch's: with `n` the type count (at most 181, VI-Patch's
//! count), the entry becomes `t * 67 % n` and is the type itself; the previous
//! type is `(entry - 67) mod n`, the entry of `t - 1`. As in CNF-Larp, `n` is
//! read from the title rather than fixed. All six sites are compared before any
//! is written; another build of the title is left alone.


/// A same-length rewrite of whole instructions: where (image offset), what is
/// there, what goes there (hex).
pub struct Site {
    pub at: usize,
    pub old: &'static str,
    pub new: &'static str,
}

impl Site {
    /// The bytes it rewrites.
    pub const fn len(&self) -> usize {
        self.old.len() / 2
    }
}

pub const SITES: [Site; 6] = [
    // mov rdx,[sets] ; lea rcx,[rcx+rcx*2] ; mov r8d,[rdi+4] ; mov rcx,[rdx+rcx*8+8] ;
    // lea rdx,[r8+r8*4] ; movzx ecx,word [rcx+rdx*8+10h]   (then: xor edx,edx ; div ecx)
    // -> mov r8d,[rdi+4] ; imul eax,eax,67 ; movzx ecx,word [types count] ;
    //    cmp ecx,181 ; jbe +5 ; mov ecx,181 ; nop
    Site {
        at: 0x158_1320,
        old: "488b1511525c09488d0c49448b4704488b4cca084b8d14800fb74cd110",
        new: "448b47046bc0430fb70d02525c0981f9b50000007605b9b50000006690",
    },
    // mov rax,[rax+rdx*8+8] ; mov eax,[rax+r8*4]  ->  mov eax,r8d ; nop
    Site { at: 0x158_13dd, old: "488b44d008428b0480", new: "4489c0660f1f440000" },
    // The previous entry's type, whole: (entry - 1) % entries, looked up in the cycle ->
    // mov eax,[rcx+8] ; movzx ecx,word [types count] ; cmp ecx,181 ; jbe +5 ; mov ecx,181 ;
    // imul edx,ecx,67 ; add eax,edx ; sub eax,67 ; xor edx,edx ; div ecx ; mov eax,edx ;
    // lea rax,[rax+rax*4] ; shl rax,4 ; add rax,[types] ; ret
    Site {
        at: 0x237_0f00,
        old: "8b11488b052f567d08448b4104488d14524f8d0480488b54d0088b41084e8b4cc208420fb74cc210ffc831d2f7f1418b0491488d048048c1e004480305e7557d08c3",
        new: "8b41080fb70d26567d0881f9b50000007605b9b50000006bd14301d083e84331d2f7f189d0488d048048c1e004480305f4557d08c3cccccccccccccccccccccccccc",
    },
    // mov r8d,[entry] ; mov rax,[rax+rdx*8+8] ; mov eax,[rax+r8*4]  ->  mov eax,[entry] ; nop
    Site {
        at: 0x5ea_b53a,
        old: "448b050fb0c904488b44d008428b0480",
        new: "8b0510b0c904662e0f1f840000000000",
    },
    // mov rax,[rax+rdx*8+8] ; mov eax,[rax+rcx*4]  ->  mov eax,ecx ; nop
    Site { at: 0x237_1eec, old: "488b44d0088b0488", new: "89c8660f1f440000" },
    // mov rax,[rax+rdx*8+8] ; mov ecx,[rax+rcx*4]  ->  mov ecx,ecx ; nop
    Site { at: 0x237_1f50, old: "488b44d0088b0c88", new: "89c9660f1f440000" },
];

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex")).collect()
}

/// Parse the opt-in switch without touching the image.
pub fn parse(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "off" | "0" | "game" => Ok(false),
        "varied" | "classic" => Ok(true),
        other => Err(other.to_owned()),
    }
}

pub fn asked() -> Result<bool, String> {
    parse(&std::env::var("LARP_WEATHER").unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patched {
    Done,
    Differs,
    Failed,
    RollbackFailed,
}

// Verify every site before the first write. Restore previously written sites
// if any write fails. A failed rollback is fatal to the caller.
#[cfg(any(windows, test))]
fn apply_sites(
    mut matches: impl FnMut(usize, &[u8]) -> bool,
    mut patch: impl FnMut(usize, &[u8], &[u8]) -> bool,
) -> Patched {
    if !SITES.iter().all(|s| matches(s.at, &bytes(s.old))) {
        return Patched::Differs;
    }
    for (i, site) in SITES.iter().enumerate() {
        if !patch(site.at, &bytes(site.old), &bytes(site.new)) {
            let mut restored = true;
            for done in SITES[..i].iter().rev() {
                restored &= patch(done.at, &bytes(done.new), &bytes(done.old));
            }
            return if restored { Patched::Failed } else { Patched::RollbackFailed };
        }
    }
    Patched::Done
}

/// Apply the Larp weather rewrite to the mapped title before it runs.
///
/// # Safety
/// The image described by info is mapped at base, with readable executable
/// sections; no thread may execute or modify the image during this call.
#[cfg(windows)]
pub unsafe fn apply_classic(base: usize, info: &larp_pe::ImageInfo) -> Patched {
    let in_code = |at: usize, len: usize| {
        at.checked_add(len).is_some_and(|end| {
            end <= info.size_of_image as usize && info.sections.iter().any(|s| {
                let start = s.rva as usize;
                s.characteristics & 0x2000_0000 != 0
                    && at >= start
                    && start.checked_add(s.virtual_size.max(s.file_size) as usize)
                        .is_some_and(|limit| end <= limit)
            })
        })
    };
    apply_sites(
        |at, old| in_code(at, old.len()) && base.checked_add(at).is_some_and(|target| {
            // SAFETY: checked executable section and caller's mapped image.
            unsafe { std::slice::from_raw_parts(target as *const u8, old.len()) == old }
        }),
        |at, old, new| {
            // SAFETY: all six executable sites were checked before writing.
            unsafe { crate::detour::patch(base + at, old, new).is_ok() }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_rewrite_is_as_long_as_what_it_replaces() {
        for s in &SITES {
            assert_eq!(s.old.len(), s.new.len(), "title+{:#x}", s.at);
            assert_eq!(bytes(s.old).len(), s.len());
        }
    }

    #[test]
    fn the_rip_relative_operands_reach_the_weather_globals() {
        let rel = |site: usize, from: usize, next: usize| {
            let b = bytes(SITES[site].new);
            let d = i32::from_le_bytes(b[from..from + 4].try_into().unwrap());
            (SITES[site].at + next) as i64 + i64::from(d)
        };
        assert_eq!(rel(0, 10, 14), 0xab4_6530); // movzx ecx, word [count]
        assert_eq!(rel(2, 6, 10), 0xab4_6530);
        assert_eq!(rel(2, 0x30, 0x34), 0xab4_6528); // add rax, [types]
        assert_eq!(rel(3, 2, 6), 0xab4_6550); // mov eax, [entry]
    }

    #[test]
    fn the_previous_entry_is_the_last_tick_s() {
        for n in [5u32, 100, 181] {
            for t in 1..2000u32 {
                let entry = t * 67 % n;
                assert_eq!((entry + 67 * n - 67) % n, (t - 1) * 67 % n);
            }
        }
    }

    #[test]
    fn stock_default_and_explicit_opt_in() {
        for value in ["", "game", "off", "0"] {
            assert_eq!(parse(value), Ok(false));
        }
        for value in ["varied", "CLASSIC", " varied "] {
            assert_eq!(parse(value), Ok(true));
        }
        assert!(parse("random").is_err());
    }

    #[test]
    fn every_site_must_match_before_any_write() {
        use std::cell::Cell;
        for bad in SITES.iter().map(|s| s.at) {
            let writes = Cell::new(0);
            let result = apply_sites(|at, _| at != bad, |_, _, _| {
                writes.set(writes.get() + 1);
                true
            });
            assert_eq!(result, Patched::Differs);
            assert_eq!(writes.get(), 0);
        }
    }

    #[test]
    fn all_sites_apply_or_restore() {
        use std::{cell::RefCell, collections::BTreeMap};
        let original: BTreeMap<_, _> = SITES.iter().map(|s| (s.at, bytes(s.old))).collect();
        for fail in 0..=SITES.len() {
            let state = RefCell::new(original.clone());
            let mut writes = 0;
            let result = apply_sites(
                |at, old| state.borrow().get(&at).is_some_and(|b| b == old),
                |at, old, new| {
                    let mut state = state.borrow_mut();
                    assert_eq!(state[&at], old);
                    if writes == fail {
                        writes += 1;
                        return false;
                    }
                    writes += 1;
                    state.insert(at, new.to_vec());
                    true
                },
            );
            if fail < SITES.len() {
                assert_eq!(result, Patched::Failed);
                assert_eq!(*state.borrow(), original);
            } else {
                assert_eq!(result, Patched::Done);
                for s in &SITES {
                    assert_eq!(state.borrow()[&s.at], bytes(s.new));
                }
            }
        }
    }

    #[test]
    fn failed_rollback_is_reported() {
        let mut writes = 0;
        assert_eq!(apply_sites(|_, _| true, |_, _, _| {
            writes += 1;
            writes == 1
        }), Patched::RollbackFailed);
    }
}
