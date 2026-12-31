//! Rain that can be seen. The title draws a raindrop a pixel or two wide, and an upscaler loses most of them. Here a
//! drop is longer, and never thinner than what a pixel or two show at its distance.
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Takes effect in the programs compiled from here on.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(super) fn shader_key() -> [u8; 1] {
    [u8::from(ON.load(Ordering::Relaxed))]
}

const LONGER: f32 = 2.5;
const WIDER: f32 = 1.2;
/// The least width of a drop, in metres for every metre it is away.
const THINNEST: f32 = 0.0014;
/// How fast it falls at least, in metres a second. Slower ones, such as spray, stay as they are.
const FALLS: f32 = 3.0;

pub(super) const LITERAL: u32 = 0xff;
pub(super) const VECTOR: u32 = 0x100;
const VCC: u32 = 106;
const EXEC: u32 = 126;
const S_AND_SAVEEXEC_B64: u32 = 0xbe80_2400;
const V_CNDMASK_B32: u32 = 0x0200_0000;
pub(super) const V_MUL_F32: u32 = 0x1000_0000;
const V_MAX_F32: u32 = 0x2000_0000;

const fn s_mov_b64(to: u32, from: u32) -> u32 {
    0xbe80_0400 | to << 16 | from
}

const fn v_mul_f32(to: u32, by: f32) -> [u32; 2] {
    [V_MUL_F32 | to << 17 | to << 9 | LITERAL, by.to_bits()]
}

const fn v_rcp_f32(to: u32) -> u32 {
    0x7e00_5400 | to << 17 | VECTOR | to
}

const fn v_cmpx_gt_f32(than: f32, vector: u32) -> [u32; 2] {
    [0x7c28_0000 | vector << 9 | LITERAL, than.to_bits()]
}

/// `None` where it is too far to jump.
pub(super) fn s_branch(from: usize, to: usize) -> Option<u32> {
    let by = i16::try_from(to as i64 - from as i64 - 1).ok()?;
    Some(0xbf82_0000 | u32::from(by as u16))
}

/// The registers of a `v_mul_f32`: what it writes, and its two factors.
fn product(word: u32) -> Option<[u32; 3]> {
    (word & 0xfe00_0100 == V_MUL_F32 | VECTOR).then_some([word >> 17 & 0xff, word & 0xff, word >> 9 & 0xff])
}

/// Where a program has the size of a drop, and the registers that hold it.
struct Drop {
    /// The last instruction of the size, which gives the length.
    sized: usize,
    width: u32,
    length: u32,
    /// One over how far away the drop is.
    near: u32,
    /// How fast it rises.
    rises: u32,
}

/// The title scales both sides of a particle, stretches one by its speed, and then turns it along its way.
fn drop_in(words: &[u32]) -> Option<Drop> {
    words.windows(10).enumerate().find_map(|(at, step)| {
        let [towards, _, _] = [product(step[0])?, product(step[1])?, product(step[2])?];
        let near = towards[2];
        let [width, scale, _] = product(step[3])?;
        let [length, before, by] = product(step[8])?;
        let known = (0..3).all(|axis| product(step[axis as usize]) == Some([towards[0] + axis, towards[0] + axis, near]))
            && product(step[4])?[..2] == [scale, scale]
            && product(step[5])?[..2] == [width, width]
            && product(step[6])?[2] == scale
            && step[7] & 0xfffe_0000 == V_CNDMASK_B32 | scale << 17
            && [before, by] == [length, scale]
            && step[9] & 0xff80_ff00 == S_AND_SAVEEXEC_B64;
        // The speed, from its square.
        let square = |word: u32| product(word).filter(|[_, a, b]| a == b).map(|[_, of, _]| of);
        let rises = words[..at].windows(3).rev().find_map(|squares| {
            let [y, x, z] = [square(squares[0])?, square(squares[1])?, square(squares[2])?];
            (y == x + 1 && z == x + 2).then_some(z)
        });
        known.then_some(Drop { sized: at + 8, width, length, near, rises: rises? })
    })
}

/// What it adds goes behind the program, which keeps every other instruction where it is. The title writes VCC again
/// before it reads it.
pub(super) fn enlarge(code: &[u8]) -> Option<Vec<u8>> {
    if !ON.load(Ordering::Relaxed) {
        return None;
    }
    let mut words: Vec<u32> = code.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
    let Drop { sized, width, length, near, rises } = drop_in(&words)?;
    let last = words[sized];
    words[sized] = s_branch(sized, words.len())?;
    words.extend([last, s_mov_b64(VCC, EXEC)]);
    words.extend(v_cmpx_gt_f32(-FALLS, rises));
    words.extend(v_mul_f32(length, LONGER));
    words.extend(v_mul_f32(width, WIDER));
    // No register is free, so the one with the distance holds the least width for a moment.
    words.push(v_rcp_f32(near));
    words.extend(v_mul_f32(near, THINNEST));
    words.push(V_MAX_F32 | width << 17 | width << 9 | VECTOR | near);
    words.extend(v_mul_f32(near, 1.0 / THINNEST));
    words.extend([v_rcp_f32(near), s_mov_b64(EXEC, VCC)]);
    words.push(s_branch(words.len(), sized + 1)?);
    Some(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}
