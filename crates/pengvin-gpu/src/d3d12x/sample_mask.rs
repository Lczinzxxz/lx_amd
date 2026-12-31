use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const ALL: u64 = u64::MAX;
pub(crate) const NONE: u64 = 0;

static CLEAN: AtomicBool = AtomicBool::new(false);

pub fn clean_detail_changes(on: bool) {
    CLEAN.store(on, Ordering::Relaxed);
}

/// The title goes from one level of detail to the next by drawing one on some pixels of every four and the other on the
/// rest, which upscalers show as dots. With clean detail changes a level is whole from half of the pixels on, and not
/// drawn before. At the half the nearer of the two shows.
pub(crate) fn detail_change(mask: u64, samples: u32) -> u64 {
    if mask == ALL || !CLEAN.load(Ordering::Relaxed) {
        return mask;
    }
    match hidden_pixels(mask, samples).count_ones() {
        1 | 2 => ALL,
        3 => NONE,
        _ => mask,
    }
}

pub(crate) fn hidden_pixels(mask: u64, samples: u32) -> u8 {
    let kept = if samples >= 16 { 0xffff } else { (1u64 << samples.max(1)) - 1 };
    (0..4).filter(|p| (mask >> (16 * p)) & kept == 0).fold(0, |h, p| h | (1 << p))
}

pub(crate) fn leaves_pixel_out(mask: u64) -> bool {
    (0..4).any(|p| (mask >> (16 * p)) & 0xffff == 0)
}
