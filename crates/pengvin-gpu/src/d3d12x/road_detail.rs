//! Roads with Ray Reconstruction. DLSS wants every texture sharper than its picture is drawn, and NVIDIA's guide warns
//! that fine patterns can then show moire. With Ray Reconstruction the grooves of concrete roads do, as rings that come
//! with the camera's movement. So roads give up most of that sharpness, and everything else keeps it.
use std::sync::atomic::{AtomicBool, Ordering};

pengvin_core::switch!(SOFT_ROADS = "dev.gpu.soft_roads", NvidiaAndNvk, Live, "Reads the textures of roads softer with DLSS Ray Reconstruction, against rings on grooved concrete.");

/// `PS_TexturedDeferred`, which draws the roads, as the title ships it twice.
const PROGRAMS: [u32; 2] = [0xd9e0_0ccb, 0x5cb4_7090];

/// How many mip levels roads get softer, at most back to what they are without an upscaler.
const LEVELS: f32 = 1.5;
/// Of a level, for `ShaderOptions::softer`.
const STEPS: f32 = 8.0;

static RECONSTRUCTS: AtomicBool = AtomicBool::new(false);

/// Whether DLSS Ray Reconstruction makes the picture.
pub fn set(reconstructs: bool) {
    RECONSTRUCTS.store(reconstructs, Ordering::Relaxed);
}

pub(super) fn drawn_by(program: u32) -> bool {
    PROGRAMS.contains(&program)
}

/// In 256ths of a level, above zero where `imposters::mip_bias` is below.
pub(super) fn mip_bias() -> i16 {
    if !SOFT_ROADS.on() || !RECONSTRUCTS.load(Ordering::Relaxed) {
        return 0;
    }
    (-crate::frame::world_mip_bias().clamp(-LEVELS, 0.0) * STEPS).round() as i16 * (256 / STEPS as i16)
}

pub(super) fn softer(program: u32, mip_bias: i16) -> u8 {
    if drawn_by(program) { (mip_bias.max(0) / (256 / STEPS as i16)) as u8 } else { 0 }
}
