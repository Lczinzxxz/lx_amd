//! Hair keeps its shadow when the sun's shadows are ray traced and the local lights' are not.
//!
//! With ray-traced sun shadows the title shades hair from a shadow map that holds only hair, in the screen tiles
//! around the boxes its hair draws register. A hair draw registers one only while RT local shadows are on. The title's
//! presets switch both on together, so with the sun's alone no tile counts as hair and the sun shines through it.

use crate::frame_rate::Patched;
use crate::resolution::{Site, write};

/// `cmp byte [g_CRtShadows_SecondaryPassEnabled],0; je; mov cl,[g_CRtShadows_Enabled]`: what decides whether the hair
/// draw registers its box.
const DECIDES: Site = Site {
    at: 0x3b_10a5,
    what: "the hair draw's check for RT local shadows",
    bytes: &[0x80, 0x3d, 0x34, 0x9a, 0x9c, 0x08, 0x00, 0x74, 0x1a, 0x8a, 0x0d, 0x75, 0x8b, 0x9a, 0x08],
};
/// `mov ecx,1<<28; mov eax,[rbp-0x10]; jmp +0x3b10cd`: the title's own value for on, and its way on from there.
const REGISTERS: [u8; 10] = [0xb9, 0x00, 0x00, 0x00, 0x10, 0x8b, 0x45, 0xf0, 0xeb, 0x1e];

/// # Safety
/// `base..base + size` is the title's mapped image and no thread runs its code yet.
pub unsafe fn apply(base: usize, size: usize) {
    // SAFETY: the caller's promise.
    match unsafe { write(base, size, &DECIDES, &REGISTERS) } {
        Patched::Done => tracing::info!("hair shadow with ray-traced sun: on"),
        other => tracing::warn!("hair shadow with ray-traced sun: NOT installed, {} at +{:#x}: {other:?}", DECIDES.what, DECIDES.at),
    }
}
