//! Trees stay until their flat stand-ins are there, at every tree quality.
//!
//! The title gives way from a tree to its flat stand-in 1, 1, 1.5 and 2 times as far at tree quality low, medium, high and
//! ultra (`+0x5EB_7870` takes the factor from a table at `+0x620_34B8`, `+0xDC_5580` puts it into the distance that
//! `+0x4E6_7250` gives the stand-ins' batches). Nothing moves the end of the tree itself: at high and ultra it was gone
//! before the stand-in began, and trees vanished and came back as one drove. A console never goes above medium. Found by
//! Mandy, who holds the setting at medium; by way of KittenSX 0.0.12 (GPL-3.0-or-later): here only the factor is, so that high and ultra keep what else they give.
//! How far trees keep their shape is the tree distance's part, `tree_lod` in their tree.

use pengvin_loader::detour::patch;

const FACTORS: usize = 0x620_34B8;
const TITLE: [f32; 4] = [1.0, 1.0, 1.5, 2.0];
const OURS: [f32; 4] = [1.0; 4];

fn bytes(factors: [f32; 4]) -> [u8; 16] {
    let mut all = [0; 16];
    for (to, from) in all.chunks_exact_mut(4).zip(factors) {
        to.copy_from_slice(&from.to_le_bytes());
    }
    all
}

/// # Safety
/// The retail image of `size` bytes is mapped at `base` and no title thread runs yet.
pub unsafe fn install(base: usize, size: usize) {
    if std::env::var_os("PENGVIN_TREE_GAP").is_some_and(|v| v == "1") {
        tracing::info!("trees: the title's gap before the flat stand-ins is left as it is, for a test");
        return;
    }
    if FACTORS + 16 > size {
        return;
    }
    // SAFETY: inside the image, checked against the title's own numbers, before anything reads them.
    match unsafe { patch(base + FACTORS, &bytes(TITLE), &bytes(OURS)) } {
        Ok(()) => tracing::info!("trees: they stay until their flat stand-ins begin, at tree quality high and ultra too"),
        Err(why) => tracing::warn!(%why, "trees: the stand-ins' distance is another one here, left alone"),
    }
}
