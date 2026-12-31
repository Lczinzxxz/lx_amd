//! The pattern of the water's foam and ripples. The title reads it without anisotropy, and at the low angle a shore is
//! seen from that smears it into smooth paint. Here the same reads are anisotropic.

const DRAWS_WATER: u32 = 0x7185_e451;
const BYTES: usize = 25_496;
const FILTERS: usize = 11;

const REGISTER: u32 = 0x007f_0000;
/// `s_bfm_b64 s[n:n+1], 2, 54` and `s_mov_b64 s[n+2:n+3], FILTER`: a sampler that wraps and blends mips, nothing more.
const S_BFM_B64_MIPS: u32 = 0x9280_b682;
const S_MOV_B64_LITERAL: u32 = 0xbe80_04ff;
const FILTER: u32 = 0x1850_0000;
const ANISOTROPIC: u32 = 0x00f0_0000;
const SIXTEEN_TO_ONE: u32 = 4 << 9;

const fn s_movk_i32(to: u32, value: u32) -> u32 {
    0xb000_0000 | to << 16 | value
}

/// `s_bfm_b32 to, 2, 22`: the half of `S_BFM_B64_MIPS` that is not zero.
const fn s_bfm_b32_mips(to: u32) -> u32 {
    0x9200_9682 | to << 16
}

fn s_branch(from: usize, to: usize) -> u32 {
    0xbf82_0000 | u32::from((to as i64 - from as i64 - 1) as i16 as u16)
}

/// The longer half of each sampler goes behind the program, which keeps every other instruction where it is.
pub(super) fn keep(id: u32, code: &[u8]) -> Option<Vec<u8>> {
    if id != DRAWS_WATER || code.len() != BYTES {
        return None;
    }
    let mut words: Vec<u32> = code.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
    let register = |word: u32| (word & REGISTER) >> 16;
    let filters: Vec<usize> = words
        .windows(3)
        .enumerate()
        .filter(|(_, w)| {
            w[0] & !REGISTER == S_BFM_B64_MIPS
                && w[1] & !REGISTER == S_MOV_B64_LITERAL
                && register(w[1]) == register(w[0]) + 2
                && w[2] == FILTER
        })
        .map(|(at, _)| at)
        .collect();
    if filters.len() != FILTERS {
        tracing::warn!(found = filters.len(), "water: the shader's own samplers were not found, its foam stays smooth");
        return None;
    }
    for at in filters {
        let sampler = register(words[at]);
        let behind = words.len();
        words[at] = s_branch(at, behind);
        words[at + 2] |= ANISOTROPIC;
        words.extend([s_movk_i32(sampler, SIXTEEN_TO_ONE), s_bfm_b32_mips(sampler + 1), s_branch(behind + 2, at + 1)]);
    }
    Some(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}
