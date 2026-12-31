//! (Test) Does the graphics driver run a shader whose finished card code was changed after it was compiled?
//! If it does, card code made elsewhere could be handed to it and its compiler skipped.
use std::path::Path;

use super::backend::{self, ShaderCode, ShaderObjectDesc, VkBackend};
use crate::vk::ffi::*;

/// What the program writes, plus its group number: once in its SPIR-V, once in the card code.
const WRITTEN: u32 = 0x5eed_1234;
const CHANGED: u32 = 0x5eed_4321;
const UNTOUCHED: u32 = 0xdead_0001;

/// `layout(push_constant) uniform Push { Out to; }; void main() { to.word = gl_WorkGroupID.x + 0x5eed1234u; }`
#[rustfmt::skip]
const PROGRAM: &[u32] = &[
    0x0723_0203, 0x0001_0600, 0x000d_000b, 0x0000_001c, 0x0000_0000, 0x0002_0011, 0x0000_0001, 0x0002_0011,
    0x0000_14e3, 0x0006_000b, 0x0000_0001, 0x4c53_4c47, 0x6474_732e, 0x3035_342e, 0x0000_0000, 0x0003_000e,
    0x0000_14e4, 0x0000_0001, 0x0007_000f, 0x0000_0005, 0x0000_0004, 0x6e69_616d, 0x0000_0000, 0x0000_000b,
    0x0000_0013, 0x0006_0010, 0x0000_0004, 0x0000_0011, 0x0000_0001, 0x0000_0001, 0x0000_0001, 0x0003_0047,
    0x0000_0007, 0x0000_0002, 0x0005_0048, 0x0000_0007, 0x0000_0000, 0x0000_0023, 0x0000_0000, 0x0003_0047,
    0x0000_0009, 0x0000_0002, 0x0005_0048, 0x0000_0009, 0x0000_0000, 0x0000_0023, 0x0000_0000, 0x0004_0047,
    0x0000_0013, 0x0000_000b, 0x0000_001a, 0x0002_0013, 0x0000_0002, 0x0003_0021, 0x0000_0003, 0x0000_0002,
    0x0003_0027, 0x0000_0006, 0x0000_14e5, 0x0003_001e, 0x0000_0007, 0x0000_0006, 0x0004_0015, 0x0000_0008,
    0x0000_0020, 0x0000_0000, 0x0003_001e, 0x0000_0009, 0x0000_0008, 0x0004_0020, 0x0000_0006, 0x0000_14e5,
    0x0000_0009, 0x0004_0020, 0x0000_000a, 0x0000_0009, 0x0000_0007, 0x0004_003b, 0x0000_000a, 0x0000_000b,
    0x0000_0009, 0x0004_0015, 0x0000_000c, 0x0000_0020, 0x0000_0001, 0x0004_002b, 0x0000_000c, 0x0000_000d,
    0x0000_0000, 0x0004_0020, 0x0000_000e, 0x0000_0009, 0x0000_0006, 0x0004_0017, 0x0000_0011, 0x0000_0008,
    0x0000_0003, 0x0004_0020, 0x0000_0012, 0x0000_0001, 0x0000_0011, 0x0004_003b, 0x0000_0012, 0x0000_0013,
    0x0000_0001, 0x0004_002b, 0x0000_0008, 0x0000_0014, 0x0000_0000, 0x0004_0020, 0x0000_0015, 0x0000_0001,
    0x0000_0008, 0x0004_002b, 0x0000_0008, 0x0000_0018, 0x5eed_1234, 0x0004_0020, 0x0000_001a, 0x0000_14e5,
    0x0000_0008, 0x0005_0036, 0x0000_0002, 0x0000_0004, 0x0000_0000, 0x0000_0003, 0x0002_00f8, 0x0000_0005,
    0x0005_0041, 0x0000_000e, 0x0000_000f, 0x0000_000b, 0x0000_000d, 0x0004_003d, 0x0000_0006, 0x0000_0010,
    0x0000_000f, 0x0005_0041, 0x0000_0015, 0x0000_0016, 0x0000_0013, 0x0000_0014, 0x0004_003d, 0x0000_0008,
    0x0000_0017, 0x0000_0016, 0x0005_0080, 0x0000_0008, 0x0000_0019, 0x0000_0017, 0x0000_0018, 0x0005_0041,
    0x0000_001a, 0x0000_001b, 0x0000_0010, 0x0000_000d, 0x0005_003e, 0x0000_001b, 0x0000_0019, 0x0000_0002,
    0x0000_0010, 0x0001_00fd, 0x0001_0038,
];

fn places(bytes: &[u8], word: u32) -> Vec<usize> {
    let word = word.to_le_bytes();
    (0..bytes.len().saturating_sub(3)).step_by(4).filter(|&at| bytes[at..at + 4] == word).collect()
}

/// The word the binary's program writes, or why the driver did not take it.
fn run(vk: &VkBackend, desc: &ShaderObjectDesc) -> Result<u32, String> {
    let shader = vk.create_shader_object(desc).map_err(|why| format!("refused: {why:?}"))?;
    let push = VkPushConstantRange { stageFlags: VK_SHADER_STAGE_ALL, offset: 0, size: backend::SHARED_PUSH_RANGE_BYTES };
    let ran = (|| {
        let host = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        let out = vk.ctx.create_buffer(256, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, host, true).map_err(|why| why.to_string())?;
        let word = out.mapped.cast::<u32>();
        // SAFETY: mapped and 256 bytes long.
        unsafe { word.write_volatile(UNTOUCHED) };
        let layout = vk.ctx.pipeline_layout(vk.descriptors.set_layouts(), &[push]).map_err(|why| why.to_string())?;
        vk.ctx
            .submit_one_shot(vk.ctx.graphics_queue(), |cmd| {
                vk.cmd_bind_shaders(cmd, &[VK_SHADER_STAGE_COMPUTE_BIT], &[shader]);
                let to = out.device_address;
                // SAFETY: the layout the shader was made with; the address outlives the wait below.
                unsafe {
                    (vk.fns.cmd_push_constants)(cmd, layout.raw, VK_SHADER_STAGE_ALL, 0, 8, (&raw const to).cast());
                    (vk.fns.cmd_dispatch)(cmd, 1, 1, 1);
                }
                vk.ctx.memory_barrier(cmd);
                Ok(())
            })
            .map_err(|why| why.to_string())?;
        // SAFETY: as above, and the card is done.
        Ok(unsafe { word.read_volatile() })
    })();
    vk.destroy_shader_object(shader);
    ran
}

/// AMD's Windows driver keeps MetroHash64 of everything behind it at 0x10 (found from a binary, 2026-12-23).
fn signed(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some((head, rest)) = bytes.split_at_mut_checked(0x18) {
        head[0x10..].copy_from_slice(&metro_hash_64(rest).to_le_bytes());
    }
    bytes
}

/// AMD's Windows driver compiles a binary's SPIR-V once more when it loads it, unless its own cache has the result, and
/// then runs the binary's card code all the same. This empties that SPIR-V: one block with nothing in it, the same length.
pub(super) fn hollow(binary: &[u8]) -> Option<Vec<u8>> {
    const NOP: u32 = 1 << 16;
    let word = |at: usize| Some(u32::from_le_bytes(*binary.get(at..)?.first_chunk()?));
    let (at, len) = (word(0x20)? as usize, word(0x28)? as usize);
    let mut words: Vec<u32> = binary.get(at..at.checked_add(len)?)?.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
    if words.first() != Some(&0x0723_0203) {
        return None;
    }
    let mut starts = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let size = (words[i] >> 16) as usize;
        if size == 0 || i + size > words.len() {
            return None;
        }
        starts.push((i, size, words[i] & 0xffff));
        i += size;
    }
    let entry = starts.iter().find(|s| s.2 == OP_ENTRY_POINT).map(|s| words[s.0 + 2])?;
    let first = starts.iter().find(|s| s.2 == OP_FUNCTION)?.0;
    let function = starts.iter().find(|s| s.2 == OP_FUNCTION && words[s.0 + 2] == entry)?.0;
    let label = words[starts.iter().find(|s| s.0 > function && s.2 == OP_LABEL)?.0 + 1];
    let mut made: std::collections::HashSet<u32> = [entry, label].into();
    for &(at, size, op) in starts.iter().take_while(|s| s.0 < first) {
        match op {
            OP_TYPE_FIRST..=OP_TYPE_LAST => _ = made.insert(words[at + 1]),
            // everything else declared before the functions that has a type has its id second
            1 | 41..=52 | 59 if size > 2 => _ = made.insert(words[at + 2]),
            OP_TYPE_ACCELERATION_STRUCTURE | OP_TYPE_RAY_QUERY => _ = made.insert(words[at + 1]),
            _ => {}
        }
    }
    for &(at, size, op) in starts.iter().take_while(|s| s.0 < first) {
        if matches!(op, OP_NAME | OP_DECORATE | OP_DECORATE_ID) && !made.contains(&words[at + 1]) {
            words[at..at + size].fill(NOP);
        }
    }
    let head: Vec<u32> = words[function..function + 5].iter().copied().chain([2 << 16 | OP_LABEL, label]).collect();
    let end = words.len();
    words[first..end].fill(NOP);
    words[first..first + head.len()].copy_from_slice(&head);
    words[end - 2..].copy_from_slice(&[1 << 16 | OP_RETURN, 1 << 16 | OP_FUNCTION_END]);
    let mut out = binary.to_vec();
    for (to, word) in out[at..].as_chunks_mut::<4>().0.iter_mut().zip(&words) {
        *to = word.to_le_bytes();
    }
    Some(signed(out))
}

const OP_NAME: u32 = 5;
const OP_ENTRY_POINT: u32 = 15;
const OP_TYPE_FIRST: u32 = 19;
const OP_TYPE_LAST: u32 = 39;
const OP_FUNCTION: u32 = 54;
const OP_FUNCTION_END: u32 = 56;
const OP_DECORATE: u32 = 71;
const OP_LABEL: u32 = 248;
const OP_RETURN: u32 = 253;
const OP_DECORATE_ID: u32 = 332;
const OP_TYPE_RAY_QUERY: u32 = 4472;
const OP_TYPE_ACCELERATION_STRUCTURE: u32 = 5341;

/// MetroHash64 (J. Andrew Rogers) with seed 0.
fn metro_hash_64(bytes: &[u8]) -> u64 {
    const K: [u64; 4] = [0xd6d0_18f5, 0xa2aa_033b, 0x6299_2fc1, 0x30bc_5b29];
    let word = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |sum, &byte| sum << 8 | u64::from(byte));
    let mul = u64::wrapping_mul;
    let start = mul(K[2], K[0]);
    let mut hash = start;
    let mut rest = bytes;
    if rest.len() >= 32 {
        let mut v = [start; 4];
        while let Some((block, after)) = rest.split_at_checked(32) {
            for i in 0..4 {
                v[i] = v[i].wrapping_add(mul(word(&block[i * 8..i * 8 + 8]), K[i])).rotate_right(29).wrapping_add(v[(i + 2) % 4]);
            }
            rest = after;
        }
        let mix = |a: u64, b: u64, k: usize, l: usize| mul(mul(a, K[k]).wrapping_add(b).rotate_right(37), K[l]);
        v[2] ^= mix(v[0].wrapping_add(v[3]), v[1], 0, 1);
        v[3] ^= mix(v[1].wrapping_add(v[2]), v[0], 1, 0);
        v[0] ^= mix(v[0].wrapping_add(v[2]), v[3], 0, 1);
        v[1] ^= mix(v[1].wrapping_add(v[3]), v[2], 1, 0);
        hash = hash.wrapping_add(v[0] ^ v[1]);
    }
    if let Some((block, after)) = rest.split_at_checked(16) {
        let one = |at: usize| mul(hash.wrapping_add(mul(word(&block[at..at + 8]), K[2])).rotate_right(29), K[3]);
        let (mut a, mut b) = (one(0), one(8));
        a ^= mul(a, K[0]).rotate_right(21).wrapping_add(b);
        b ^= mul(b, K[3]).rotate_right(21).wrapping_add(a);
        hash = hash.wrapping_add(b);
        rest = after;
    }
    for (len, turn) in [(8, 55), (4, 26), (2, 48), (1, 37)] {
        if let Some((block, after)) = rest.split_at_checked(len) {
            hash = hash.wrapping_add(mul(word(block), K[3]));
            hash ^= mul(hash.rotate_right(turn), K[1]);
            rest = after;
        }
    }
    hash ^= hash.rotate_right(28);
    hash = mul(hash, K[0]);
    hash ^ hash.rotate_right(29)
}

fn desc(code: ShaderCode<'_>) -> ShaderObjectDesc<'_> {
    ShaderObjectDesc { stage: VK_SHADER_STAGE_COMPUTE_BIT, next_stage: 0, flags: 0, required_subgroup_size: None, code, program: None }
}

/// Only constants are changed in the card code, never an instruction. Each try is said before it is made; the binaries are kept in `folder`.
pub fn check(folder: &Path) -> Result<(), String> {
    let vk = backend::get().ok_or("no graphics backend")?;
    std::fs::create_dir_all(folder).map_err(|why| why.to_string())?;
    let shader = vk.create_shader_object(&desc(ShaderCode::Spirv(PROGRAM))).map_err(|why| format!("{why:?}"))?;
    let binary = vk.shader_object_binary(shader);
    vk.destroy_shader_object(shader);
    let binary = binary?;
    let elf = binary.windows(4).position(|w| w == b"\x7fELF");
    let found = places(&binary, WRITTEN);
    eprintln!("binary of {} bytes, ELF at {elf:?}, the constant at {found:?}", binary.len());
    let _ = std::fs::write(folder.join("ready-code.bin"), &binary);
    let changed = |only: &dyn Fn(usize) -> bool| {
        let mut bytes = binary.clone();
        found.iter().filter(|&&at| only(at)).for_each(|&at| bytes[at..at + 4].copy_from_slice(&CHANGED.to_le_bytes()));
        bytes
    };
    let code = elf.unwrap_or(0);
    let mut other_sum = binary.clone();
    if let Some(byte) = other_sum.get_mut(0x10) {
        *byte ^= 1;
    }
    for (what, bytes) in [
        ("as it was made", binary.clone()),
        ("the card code changed", changed(&|at| at >= code)),
        ("the SPIR-V beside it changed", changed(&|at| at < code)),
        ("both changed", changed(&|_| true)),
        ("one bit of its checksum changed", other_sum),
        ("the card code changed, checksum made again", signed(changed(&|at| at >= code))),
        ("both changed, checksum made again", signed(changed(&|_| true))),
        ("the SPIR-V emptied", hollow(&binary).ok_or("no SPIR-V found to empty")?),
        ("the SPIR-V emptied, the card code changed", hollow(&changed(&|at| at >= code)).ok_or("no SPIR-V found to empty")?),
    ] {
        eprintln!("trying: {what}");
        match run(vk, &desc(ShaderCode::Binary(&bytes))) {
            Ok(WRITTEN) => eprintln!("  {what}: ran, wrote the first constant"),
            Ok(CHANGED) => eprintln!("  {what}: ran, WROTE THE CHANGED CONSTANT"),
            Ok(other) => eprintln!("  {what}: ran, wrote {other:#x}"),
            Err(why) => eprintln!("  {what}: {why}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The author's own test value.
    #[test]
    fn metro_hash_is_the_authors() {
        let key = b"012345678901234567890123456789012345678901234567890123456789012";
        assert_eq!(super::metro_hash_64(key).to_le_bytes(), [0x6b, 0x75, 0x3d, 0xae, 0x06, 0x70, 0x4b, 0xad]);
    }
}
