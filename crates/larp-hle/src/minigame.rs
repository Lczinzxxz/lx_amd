//! Read-only right-stick minigame context for the supported story image.
//! Adapted from skuza-oss/vodka b4006e4e (GPL-3.0-or-later).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

use crate::namehash::joaat;

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const INPUT_UPDATE: usize = 0x0223_2ff0;
const INPUT_SIG: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x48];
const LOCK: usize = 0x0000_4b40;
const LOCK_SIG: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57];
const UNLOCK: usize = 0x04d9_dab0;
const UNLOCK_SIG: [u8; 6] = [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10];
const CONTROL_LOCK: usize = 0x0ab7_7b98;
const CONTROLS: usize = 0x0ab7_7bd4;
const SOURCES: usize = 0x0ab7_7e80;

const DRAG_ACTIONS: &[u32] = &[
    joaat("INPUT_LOCKPICK_RIGHT_LR"), joaat("INPUT_LOCKPICK_RIGHT_UD"),
    joaat("INPUT_LOCKPICK_SINGLE_STICK_LR"), joaat("INPUT_LOCKPICK_SINGLE_STICK_UD"),
    joaat("INPUT_HOTWIRE_RIGHT_LR"), joaat("INPUT_HOTWIRE_RIGHT_UD"),
    joaat("INPUT_MINIGAME_FISHING_RIGHT_AXIS_X"), joaat("INPUT_MINIGAME_FISHING_RIGHT_AXIS_Y"),
    joaat("INPUT_MINIGAME_ROTATE_RIGHT_STICK_X"), joaat("INPUT_MINIGAME_ROTATE_RIGHT_STICK_Y"),
    joaat("INPUT_MINIGAME_RIGHT_AXIS_X"), joaat("INPUT_MINIGAME_RIGHT_AXIS_Y"),
    joaat("INPUT_SAFE_DIAL_LR"), joaat("INPUT_SAFE_DIAL_UD"),
    0x8ca2_e22a, 0xbba2_a415, // Cargo-van lock puzzle.
];

static BASE: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn right_stick_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

fn readable_address(address: usize) -> bool {
    (0x1_0000..0x8000_0000_0000).contains(&address) && address & 3 == 0
}

/// The matching image is mapped and its input thread has not started.
pub fn install(hash: &str, base: usize) {
    if !hash.eq_ignore_ascii_case(BUILD) {
        return;
    }
    // SAFETY: the build fingerprint identifies the image; every call site
    // is also checked before registering the observer.
    let signatures = [(INPUT_UPDATE, INPUT_SIG), (LOCK, LOCK_SIG), (UNLOCK, UNLOCK_SIG)];
    if signatures.iter().any(|(rva, sig)| unsafe {
        std::slice::from_raw_parts((base + rva) as *const u8, sig.len()) != sig
    }) {
        tracing::warn!("LX minigame: input signatures do not match");
        return;
    }

    BASE.store(base, Ordering::Release);
    if let Err(error) = unsafe { callhook::hook_entry(base + INPUT_UPDATE, &INPUT_SIG, inspect_input) } {
        BASE.store(0, Ordering::Release);
        tracing::warn!(%error, "LX minigame: could not observe input");
    } else {
        tracing::info!("LX minigame: observing right-stick actions");
    }
}

unsafe extern "C" fn inspect_input(_: *mut Regs) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    // SAFETY: these game calls were signature-checked before registration.
    // Keep the game lock held only while reading the mapping snapshots.
    let hash = unsafe {
        let lock: extern "win64" fn(usize) = std::mem::transmute(base + LOCK);
        let unlock: extern "win64" fn(usize) = std::mem::transmute(base + UNLOCK);
        lock(base + CONTROL_LOCK);
        let hash = current_action(base);
        unlock(base + CONTROL_LOCK);
        hash
    };
    let active = hash.is_some();
    if ACTIVE.swap(active, Ordering::AcqRel) != active {
        tracing::info!(active, action = format_args!("{:#010x}", hash.unwrap_or(0)), "LX minigame: mouse context changed");
    }
}

// Called on the title's input-update thread, under the control system lock.
// Limits and pointer checks mirror the audited VODKA retail layout.
unsafe fn current_action(base: usize) -> Option<u32> {
    let controls = base + CONTROLS;
    let sources = base + SOURCES;
    let (control_count, control_ptr, group_count, group_ptr) = unsafe {
        ((controls as *const u32).read_unaligned() as usize,
         ((controls + 4) as *const usize).read_unaligned(),
         ((sources as *const u32).read_unaligned() & 0x0fff_ffff) as usize,
         ((sources + 8) as *const usize).read_unaligned())
    };
    if control_count == 0 || control_count > u16::MAX as usize || group_count == 0 || group_count >= 4096
        || !readable_address(control_ptr) || !readable_address(group_ptr)
    {
        return None;
    }

    for group in 0..group_count {
        let block = group_ptr + group * 0x790;
        for slot in 0..16 {
            if unsafe { ((block + slot) as *const u8).read() } >= 0x80 {
                continue;
            }
            let record = block + 0x10 + slot * 0x78;
            let axis = unsafe { (record as *const u32).read_unaligned() };
            if !matches!(axis, 0x3012 | 0x3013) {
                continue;
            }
            for (count_offset, pointer_offset) in [(0x0c, 0x10), (0x1c, 0x20)] {
                let count = unsafe { ((record + count_offset) as *const u32).read_unaligned() } as usize;
                let entries = unsafe { ((record + pointer_offset) as *const usize).read_unaligned() };
                if count == 0 || count > 256 || !readable_address(entries) {
                    continue;
                }
                for index in 0..count {
                    let mapping = unsafe { ((entries + index * 8) as *const usize).read_unaligned() };
                    if !readable_address(mapping) || unsafe { ((mapping + 0x41) as *const u8).read() } != 1 {
                        continue;
                    }
                    let id = unsafe { ((mapping + 0x18) as *const u16).read_unaligned() } as usize;
                    if id >= control_count {
                        continue;
                    }
                    let entry = control_ptr + id * 0x160;
                    let enabled = unsafe { ((entry + 0x158) as *const u8).read() } & 2 != 0;
                    if !enabled {
                        continue;
                    }
                    let hash = unsafe { ((entry + 0x128) as *const u32).read_unaligned() };
                    if DRAG_ACTIONS.contains(&hash) {
                        return Some(hash);
                    }
                }
            }
        }
    }
    None
}
