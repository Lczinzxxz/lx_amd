//! No autosave while a route runs.
//!
//! On a PC that falls behind, an autosave can fail. The title then shows "Couldn't autosave" over the whole screen
//! and waits for a button, which no route presses. Both functions the scripts ask for an autosave
//! already refuse while the title's own flag at +0x9df77c0 is set; now they always do.

use crate::frame_rate::Patched;
use crate::resolution::{Site, write};

/// Asks for an autosave whether or not the player's setting has them on.
const ASK: Site = Site {
    at: 0x4481c60,
    what: "a script asks for an autosave",
    bytes: &[0x80, 0x3d, 0x59, 0x5b, 0x97, 0x05, 0x00], // cmp byte [+0x9df77c0], 0
};
/// The same, only with the player's setting on.
const ASK_IF_ON: Site = Site {
    at: 0x44817f0,
    what: "a script asks for an autosave if the player has them on",
    bytes: &[0x48, 0x83, 0xec, 0x28, 0xe8, 0x37, 0x00, 0x00, 0x00], // sub rsp, 28h; call +0x4481830
};
/// xor eax, eax; ret
const NO: [u8; 3] = [0x31, 0xc0, 0xc3];

/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its code yet.
pub unsafe fn refuse(base: usize, size: usize) {
    for site in [&ASK, &ASK_IF_ON] {
        // SAFETY: the caller's promise; `write` compares the site's bytes first.
        let done = unsafe { write(base, size, site, &NO) };
        if done != Patched::Done {
            tracing::warn!(what = site.what, ?done, "autosave: left on for this route, the title's bytes there are not the ones expected");
        }
    }
}
