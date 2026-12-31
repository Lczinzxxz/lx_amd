//! Each global illumination setting has its own spacing of the light probes, after Ultra too (`1.0.2.1`).
//!
//! For the second grid of probes the title takes the setting's own spacing, but no more than a limit in its globals, and
//! writes the outcome over the limit. That starts at 32 pixels, the spacing of every setting but Ultra, which has 8: one
//! choice of Ultra leaves 8 there, and High, Medium and Low cost what Ultra costs until the next start. The load of the
//! limit becomes the number 32 here.
//!
//! By way of Sauce (bc34270, larpcity #1621), found by CoinTosser, GPL-3.0-or-later.

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches, write};

/// The limit, as it is before the title runs.
const LIMIT: Site = Site { at: 0x6b4_dc88, what: "the limit of the light probes' spacing", bytes: &[32, 0, 0, 0] };
/// `mov r15d, [rip + ..]`.
const LOAD: Site =
    Site { at: 0x1ee_803f, what: "the load of that limit", bytes: &[0x44, 0x8b, 0x3d, 0x42, 0x5c, 0xc6, 0x04] };
/// `cmp r15d, esi; cmovae r15d, esi`, the setting's own spacing in `esi`.
const SMALLER: Site =
    Site { at: 0x1ee_805e, what: "where the smaller spacing is taken", bytes: &[0x41, 0x39, 0xf7, 0x44, 0x0f, 0x43, 0xfe] };
/// `mov r15d, 32; nop`: neither touches the flags.
const NUMBER: [u8; 7] = [0x41, 0xbf, 32, 0, 0, 0, 0x90];
const _: () = assert!(LOAD.at + 7 + 0x4c6_5c42 == LIMIT.at);

/// # Safety
/// The title's image is mapped at `base` with `size` bytes, and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) {
    // SAFETY: by contract.
    let result = unsafe {
        match [&LIMIT, &SMALLER].into_iter().map(|site| matches(base, size, site)).find(|found| *found != Patched::Done) {
            None => write(base, size, &LOAD, &NUMBER),
            Some(other) => other,
        }
    };
    if result != Patched::Done {
        tracing::warn!(?result, "light probes: the spacing after Ultra is left as it is");
    }
}
