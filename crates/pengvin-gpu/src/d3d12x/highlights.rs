//! Bright places that keep their detail. The title's last pass evens out the light of each zone of the picture around
//! middle grey, and keeps the detail within it. Here it does so more for the zones brighter than that, which leaves
//! sunlit sand and walls less white. Darker ones stay as they are.
use super::raindrops::{LITERAL, V_MUL_F32, VECTOR, s_branch};
use pengvin_shader::{
    gfx10::{self, Fields, Instruction, Operand},
    spirv::ShaderOptions,
};
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Takes effect in the programs compiled from here on.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(super) fn shader_key() -> [u8; 1] {
    [u8::from(ON.load(Ordering::Relaxed))]
}

/// How much of a brighter zone's distance to middle grey stays.
const STAYS: f32 = 0.6;
/// How far below white middle grey is, in stops, which only the last pass has: `-log2(0.18)`.
const MIDDLE_GREY: u32 = 0x401e_54e3;
const ZERO: u32 = 0x80;
const V_CNDMASK_B32: u32 = 0x0200_0000;
const V_ADD_F32: u32 = 0x0600_0000;
const V_FMAC_F32: u32 = 0x5600_0000;
const V_CMP_LT_F32: u32 = 0x7c02_0000;

/// Where a program picks how much of a zone's distance to middle grey stays, one amount for brighter zones and one for
/// darker ones, and the register that holds it. The next instruction multiplies it by the distance.
fn picks(list: &[Instruction], wave64: bool) -> Option<(usize, u32)> {
    let (grey, over) = list.iter().enumerate().find_map(|(at, i)| match i.words[..] {
        [add, MIDDLE_GREY] if add & 0xfe00_01ff == V_ADD_F32 | LITERAL => Some((at, add >> 17 & 0xff)),
        _ => None,
    })?;
    let holds = |op: &Operand| match *op {
        Operand::Vector { reg, dwords } => (u32::from(reg)..u32::from(reg) + u32::from(dwords)).contains(&over),
        _ => false,
    };
    let mut compared = false;
    for pair in list[grey + 1..].windows(2).take(12) {
        let Fields::Valu(valu) = pair[0].fields(wave64) else { return None };
        if pair[0].words[..] == [V_CMP_LT_F32 | over << 9 | ZERO] {
            compared = true;
            continue;
        }
        if let ([pick], [sum]) = (&pair[0].words[..], &pair[1].words[..]) {
            let (stays, light) = (pick >> 17 & 0xff, sum >> 17 & 0xff);
            if compared
                && pick & 0xffff_ff00 == V_CNDMASK_B32 | stays << 17 | stays << 9
                && *sum == V_FMAC_F32 | light << 17 | over << 9 | VECTOR | stays
                && ![over, light].contains(&stays)
                && pair[1].offset == pair[0].offset + 4
            {
                return Some((pair[0].offset / 4, stays));
            }
        }
        // The distance or the comparison is no longer the same.
        if valu.carry.is_some() || valu.dst.iter().any(|op| holds(op) || matches!(op, Operand::Scalar { .. })) {
            return None;
        }
    }
    None
}

/// What it adds goes behind the program, which keeps every other instruction where it is.
pub(super) fn soften(code: &[u8], options: &ShaderOptions) -> Option<Vec<u8>> {
    if !ON.load(Ordering::Relaxed) {
        return None;
    }
    let mut words: Vec<u32> = code.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
    if !words.contains(&MIDDLE_GREY) {
        return None;
    }
    let (at, stays) = picks(&gfx10::decode(code).ok()?, options.wave64)?;
    let [pick, sum] = [words[at], words[at + 1]];
    let scale = |by: f32| [V_MUL_F32 | stays << 17 | stays << 9 | LITERAL, by.to_bits()];
    words[at] = s_branch(at, words.len())?;
    // No register is free, so the title's own holds less for the sum, and then what it held before.
    words.extend(scale(STAYS));
    words.extend([pick, sum]);
    words.extend(scale(1.0 / STAYS));
    words.push(pick);
    words.push(s_branch(words.len(), at + 2)?);
    Some(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}
