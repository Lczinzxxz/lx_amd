//! Tattoos combined in one place stay on together. The title resolves every look in two passes (one for the look, one
//! for the ped built from it) that walk its pieces from the last to the first and leave out a piece whose place an
//! earlier one has taken; the places a piece takes come from the routine hooked here. A look holds two tattoos of one
//! place only when they were combined in Villain Wear: the title's own parlors take the old one off before (other
//! callers of the same routine, left alone). So in those two passes a tattoo takes no place.

use crate::hook::{self, Patch, Regs};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use std::sync::Mutex;

/// `(ecx place, rdx set)`: adds what a piece of that place takes to the set. Its answer is not used by the two passes.
const RVA_TAKES: usize = 0x0277_8000;
const TAKES_PROLOGUE: [u8; 17] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xd6];
/// Where it returns to in the look pass and in the build pass, with the code there.
const PASSES: [(usize, [u8; 6]); 2] = [(0x0279_1dc0, [0x48, 0x83, 0xc4, 0x20, 0x85, 0xff]), (0x027a_779a, [0x45, 0x85, 0xe4, 0x74, 0x32, 0x41])];

static BASE: AtomicUsize = AtomicUsize::new(0);
static STACKED: AtomicU64 = AtomicU64::new(0);
static PATCH: Mutex<Option<Patch>> = Mutex::new(None);

fn takes_nothing(ret: usize, place: u32) -> bool {
    PASSES.iter().any(|p| p.0 == ret) && cac_core::tattoo_places::is_place(place)
}

unsafe extern "win64" fn takes_asked(regs: *mut Regs) {
    let regs = &mut *regs;
    let skip = takes_nothing((regs.ret as usize).wrapping_sub(BASE.load(Relaxed)), regs.rcx as u32);
    regs.rax = u64::from(skip);
    if skip {
        STACKED.fetch_add(1, Relaxed);
    }
}

/// Startup, on the title build this knows; elsewhere the title keeps one tattoo of a place.
pub fn place_early(game: usize) {
    if game == 0 || BASE.load(Acquire) != 0 {
        return;
    }
    let known = PASSES.iter().all(|&(at, bytes)| {
        let mut live = [0u8; 6];
        crate::mem::bytes(game + at, &mut live) && live == bytes
    });
    if !known {
        return crate::log("tattoo stack: not the title build this knows, one tattoo per place");
    }
    BASE.store(game, Release);
    let placed = hook::hook_entry_skippable(game + RVA_TAKES, &TAKES_PROLOGUE, takes_asked, "tattoo stack: places taken")
        .and_then(|p| hook::write_live(std::slice::from_ref(&p)).map(|_| p).map_err(|e| e.reason.to_string()));
    match placed {
        Ok(p) => {
            if let Ok(mut g) = PATCH.lock() {
                *g = Some(p);
            }
            crate::log("tattoo stack: ready, combined tattoos stay on together");
        }
        Err(e) => crate::log(&format!("tattoo stack: hook not placed ({e}), one tattoo per place")),
    }
}

pub fn unload() {
    if let Ok(mut g) = PATCH.try_lock() {
        if g.as_ref().is_some_and(|p| hook::write_live(&[hook::undo(p)]).is_ok()) {
            *g = None;
            crate::log(&format!("tattoo stack: out after {} tattoos resolved", STACKED.load(Relaxed)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tattoos_and_only_in_the_two_passes() {
        const CHEST: u32 = 0x16af_092e;
        const LEGS: u32 = 0x4492_5bfd;
        assert!(takes_nothing(PASSES[0].0, CHEST) && takes_nothing(PASSES[1].0, CHEST));
        assert!(!takes_nothing(PASSES[0].0, LEGS), "clothes and the body replace as before");
        assert!(!takes_nothing(0x0277_6dbb, CHEST), "the title's own parlor takes the old one off");
    }
}
