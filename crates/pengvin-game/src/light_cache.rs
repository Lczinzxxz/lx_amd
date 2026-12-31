//! The title clears its light cache after a change of its graphics settings during play.
//!
//! A change makes the cache's buffers and images again (+0x570_97c0), with whatever their memory
//! held before, and asks for a clear with a flag (+0x6b4_ded8). Each frame's preparation
//! (+0x22_cba0) sets that flag anew, only from whether a loading screen has just gone
//! (+0x6b4_ded9 holds whether the last frame had one), so the request is lost and the light keeps
//! colours that were never there. The cache now asks as if a loading screen had just gone.

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches, write};

const LOADING_GONE: Site = Site {
    at: 0x22_ccde,
    what: "the light cache's check for a loading screen that has just gone",
    bytes: &[0x38, 0x1d, 0xf5, 0x11, 0x92, 0x06], // cmp [+0x6b4_ded9], bl
};
const ASKS: Site = Site {
    at: 0x570_97d1,
    what: "the light cache's request for a clear",
    bytes: &[0xc6, 0x05, 0x00, 0x47, 0x44, 0x01, 0x01], // mov byte [+0x6b4_ded8], 1
};
const ASKS_AS_AFTER_LOADING: [u8; 7] = [0xc6, 0x05, 0x01, 0x47, 0x44, 0x01, 0x01]; // mov byte [+0x6b4_ded9], 1

/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its code yet.
pub unsafe fn apply(base: usize, size: usize) {
    // SAFETY: the caller's promise.
    let found = unsafe { matches(base, size, &LOADING_GONE) };
    let done = if found == Patched::Done {
        // SAFETY: the caller's promise; `write` compares the site's bytes first.
        unsafe { write(base, size, &ASKS, &ASKS_AS_AFTER_LOADING) }
    } else {
        found
    };
    if done != Patched::Done {
        tracing::warn!(
            ?done,
            "light cache: not cleared after a change of the graphics settings, the title's bytes there are not the ones expected"
        );
    }
}
