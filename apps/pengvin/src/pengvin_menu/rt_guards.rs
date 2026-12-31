//! Repairs to the title's own ray tracing at its Ultra settings, always on, from larp-more-better's `rtultra.rs`
//! (GPL-3.0-or-later; its tuning is not taken). The Ultra row of the title's quality table has ranges from 1 to 1,
//! which divide by zero; its reflections keep the switch for upscaled lighting while the lighting is at full size,
//! which leaves a dot grid on cars and metal; and its two sets of tile lists can name the same buffers, which are
//! then freed twice.

use super::hook::hook_inline_n;
use super::pointer::{Known, before};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

const RESET: Known = Known(0x01ee_a9e0, &[0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55]);
const DESTROY: Known = Known(0x0358_d170, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]);
/// The ranges of roughness and of its remapping: in the Ultra row, and as the reflections use them.
const ROUGHNESS: [usize; 5] = [0x06b4_dac0, 0x06b4_dad0, 0x06b4_df70, 0x06b4_df80, 0x06b4_df90];
const REMAP: [usize; 6] = [0x06b4_dae0, 0x06b4_daf0, 0x06b4_db00, 0x0876_e160, 0x0876_e170, 0x0876_e180];
const SAFE_ROUGHNESS: [f32; 4] = [1.0, 2.0, 1.0, 1.0];
const SAFE_REMAP: [f32; 4] = [0.0, 0.25, 0.0, 0.0];
const LIGHTING_QUALITY: usize = 0x06b4_def4;
const ULTRA: i32 = 3;
const UPSCALE: usize = 0x06b4_df58;
/// The first and the second set of the reflections' tile lists: three buffers, and three views of them.
const TILES: [(usize, usize); 2] = [(0x0876_e640, 0x0876_e680), (0x0876_e660, 0x0876_e6a0)];

static BASE: AtomicUsize = AtomicUsize::new(0);
static UPSCALE_OURS: AtomicBool = AtomicBool::new(false);
static TOLD: AtomicU32 = AtomicU32::new(0);

before!(hk_reset, ORIG_RESET, resets);
before!(hk_destroy, ORIG_DESTROY, destroys);

fn tell(text: &str) {
    if TOLD.fetch_add(1, Ordering::Relaxed) < 8 {
        super::log(text);
    }
}

/// Once a frame, and as the title sets its reflections up.
pub(super) fn frame() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let mut mended = 0;
    for (ranges, safe) in [(&ROUGHNESS[..], SAFE_ROUGHNESS), (&REMAP[..], SAFE_REMAP)] {
        for &range in ranges {
            let range = (base + range) as *mut [f32; 4];
            // SAFETY: the title's own writable numbers, in the build whose functions were compared at install.
            unsafe {
                let now = range.read_volatile();
                if (now[1] - now[0]).abs() < 1e-4 && now[0] > 0.5 {
                    range.write_volatile(safe);
                    mended += 1;
                }
            }
        }
    }
    if mended > 0 {
        tell(&format!("ray tracing guards: {mended} empty ranges of the Ultra reflections mended"));
    }
    // SAFETY: as above; one byte and one number, each of which the title reads whole.
    unsafe {
        let ultra = ((base + LIGHTING_QUALITY) as *const i32).read_volatile() == ULTRA;
        let upscale = (base + UPSCALE) as *mut u8;
        if ultra && upscale.read_volatile() == 1 {
            upscale.write_volatile(0);
            UPSCALE_OURS.store(true, Ordering::Relaxed);
            tell("ray tracing guards: the reflections follow the lighting at full size");
        } else if !ultra && UPSCALE_OURS.swap(false, Ordering::Relaxed) {
            upscale.write_volatile(1);
        }
    }
}

extern "win64" fn resets(_: usize, _: usize) {
    frame();
}

/// Before the title frees its reflections' lists: one that both sets name is freed once.
extern "win64" fn destroys(_: usize, _: usize) {
    let base = BASE.load(Ordering::Acquire);
    let mut cleared = 0;
    for (first, second) in TILES {
        for i in 0..3 {
            // SAFETY: as [`frame`], on the thread that is about to free them.
            unsafe {
                let first = (base + first + 8 * i) as *mut usize;
                let shared = first.read_volatile();
                if shared != 0 && shared == ((base + second + 8 * i) as *const usize).read_volatile() {
                    first.write_volatile(0);
                    cleared += 1;
                }
            }
        }
    }
    if cleared > 0 {
        tell(&format!("ray tracing guards: {cleared} tile lists would have been freed twice"));
    }
}

pub(super) fn install(base: usize, cave: &mut usize) {
    // SAFETY: a byte of the title's mapped image.
    if unsafe { ((base + UPSCALE) as *const u8).read_volatile() } != 1 || !RESET.there(base) || !DESTROY.there(base) {
        super::log("ray tracing guards: not the numbers expected, left out");
        return;
    }
    let mut entry = |name: &str, known: Known, hook: unsafe extern "win64" fn(), original: &AtomicUsize| {
        hook_inline_n(name, base + known.0, known.1, hook as usize, original, cave)
    };
    let hooked = entry("Reflections::Reset", RESET, hk_reset, &ORIG_RESET) && entry("Reflections::Destroy", DESTROY, hk_destroy, &ORIG_DESTROY);
    BASE.store(base, Ordering::Release);
    super::log(&format!("ray tracing guards: hooked {hooked}"));
}
