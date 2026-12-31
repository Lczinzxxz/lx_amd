//! How strongly a controller shakes, whatever makes it: the player's one setting for all of it.

use std::sync::atomic::{AtomicU32, Ordering};

static STRENGTH: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// 0.0 (nothing shakes) to 1.0.
pub fn strength() -> f32 {
    f32::from_bits(STRENGTH.load(Ordering::Relaxed))
}

pub fn set_strength(strength: f32) {
    STRENGTH.store(strength.to_bits(), Ordering::Relaxed);
}
