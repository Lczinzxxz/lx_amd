//! The coarse min/max levels of the sun's shadow map, by which the title sorts the screen's 16x16 tiles into lit, shadowed
//! and mixed.
//!
//! CS_MinMaxGenerateMipMaps samples with a point sampler at `i / size`, exactly between two texels. The console rounds the
//! coordinate before it picks one. A host that cuts it takes the texel before wherever the product falls short, which it
//! does at the Series S preset's sizes. Half a texel more is the middle of the same texel, for either host.
use pengvin_shader::native::NativeProgram;
use pengvin_shader::spirv::program_id;

const LEVELS: (u32, usize) = (0x0ee8_8d56, 1536);
/// From s_inst_prefetch to the conversion of v1, the texel's row, to a float.
const START: std::ops::Range<usize> = 0x24..0x98;

pub(super) fn apply(cs: &mut NativeProgram) {
    if cs.code.len() != LEVELS.1 || program_id(&cs.code) != LEVELS.0 {
        return;
    }
    let words = cs.code[START].as_chunks_mut::<4>().0;
    // s_inst_prefetch and s_clause are hints: v0 += 0.5 and v1 += 0.5 take their room.
    words.copy_within(1..3, 0);
    words.copy_within(4..29, 2);
    words[27] = 0x0600_00f0_u32.to_le_bytes();
    words[28] = 0x0602_02f0_u32.to_le_bytes();
}
