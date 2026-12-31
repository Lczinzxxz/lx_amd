//! PS_SSSResolve checks a mask of 16×16 tiles before sampling scattered light.
//! Multiplying UV by the rounded-up tile count spreads the partial tile over
//! the picture, leaving steps on skin at clothing edges. At 1080p, for example,
//! the mask needs 68 rows but the lookup must scale by 67.5.

use pengvin_shader::spirv::program_id;

// Byte offset, original word, replacement. The tiled and full-screen versions
// share these instructions. s20 and s21 hold the render width and height in pixels.
const WORDS: [(usize, u32, u32); 5] = [
    // Drop the two-load clause and reuse the tile-count load for v_mov_b32 v41, 1/16.
    (0x15c0, 0xbfa1_0001, 0xbf80_0000),
    (0x15cc, 0xf424_0388, 0x7e52_02ff),
    (0x15d0, 0xfa00_0014, (1.0f32 / 16.0).to_bits()),
    // Replace both integer conversions, computing the height before overwriting v41.
    (0x16f8, 0x7e52_0c0e, 0x1054_5215), // v_mul_f32 v42, s21, v41
    (0x16fc, 0x7e54_0c0f, 0x1052_5214), // v_mul_f32 v41, s20, v41
];

pub(super) fn apply(code: &mut [u8]) {
    if code.len() != 7128 || !matches!(program_id(code), 0xa622_c942 | 0x48e3_fb1d | 0xf536_0bb9) {
        return;
    }
    let words = code.as_chunks_mut::<4>().0;
    if WORDS
        .iter()
        .all(|&(at, old, _)| words[at / 4] == old.to_le_bytes())
    {
        for (at, _, new) in WORDS {
            words[at / 4] = new.to_le_bytes();
        }
    }
}
