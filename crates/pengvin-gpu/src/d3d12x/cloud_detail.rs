//! Clouds with finer shapes. The title cuts them out of three octaves of noise, but its third is faint, which
//! leaves the edges of a cloud as smooth as fog. Here that octave is stronger, and a finer one of the same noise follows
//! it. Both fade out with distance, where they would be smaller than a pixel and only blur the clouds.
use std::sync::atomic::{AtomicBool, Ordering};

use pengvin_shader::{gfx10, spirv::ShaderOptions};

static ON: AtomicBool = AtomicBool::new(false);

/// Takes effect in the programs compiled from here on.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(super) fn shader_key() -> [u8; 1] {
    [u8::from(ON.load(Ordering::Relaxed))]
}

/// The title's third octave again, and a finer one.
const OCTAVES: [Octave; 2] = [
    Octave {
        finer: 1.0,
        strength: 2.0,
        fades: 3_000.0,
        gone: 7_000.0,
    },
    Octave {
        finer: 2.7,
        strength: 2.5,
        fades: 2_000.0,
        gone: 5_000.0,
    },
];
/// The noise that leaves a cloud as it is. A bit above the middle, so the octaves eat into a cloud more than they add
/// to it, and the sky stays as covered as it was.
const LEVEL: f32 = 0.62;

struct Octave {
    /// How many times finer than the title's third one, and how strong next to it.
    finer: f32,
    strength: f32,
    /// How far away, in metres, it begins to fade and is gone. The title's own is gone at ten kilometres.
    fades: f32,
    gone: f32,
}

/// The vector registers it takes above the program's own: three for where the noise is read, which then hold what is read
/// there, and one for how much of it counts.
const TAKES: u16 = 4;

const LITERAL: u32 = 0xff;
const ZERO: u32 = 0x80;
const ONE: u32 = 242;
const S_NOP: u32 = 0xbf80_0000;
const S_WAITCNT_VMCNT: u32 = 0xbf8c_3f70;
const V_ADD_F32: u32 = 0x0600_0000;
const V_MUL_F32: u32 = 0x1000_0000;
const V_MIN_F32: u32 = 0x1e00_0000;
const V_MAX_F32: u32 = 0x2000_0000;
const V_FMA_F32: u32 = 0xd54b_0000;
const V_CMPX_LT_F32: u32 = 0xd411_007e;
const ABSOLUTE: u32 = 0x300;
/// The first operand is a vector register.
const VECTOR: u32 = 0x100;
const IMAGE_SAMPLE_LZ_3D_XY: u32 = 0xf09c_0310;
/// Coordinates or results of 16 bits.
const HALVES: u32 = 0xc000_0000;
const NSA: u32 = 2;

const fn v(register: u32) -> u32 {
    256 + register
}

/// `v_fma_f32 to, 2.0, to, -1.0`: spreads noise around zero.
const fn spread(to: u32) -> [u32; 2] {
    [V_FMA_F32 | to, 244 | v(to) << 9 | 243 << 18]
}

const fn v_mul_f32(to: u32, by: f32, from: u32) -> [u32; 2] {
    [V_MUL_F32 | to << 17 | from << 9 | LITERAL, by.to_bits()]
}

const fn v_add_f32(to: u32, what: f32, from: u32) -> [u32; 2] {
    [V_ADD_F32 | to << 17 | from << 9 | LITERAL, what.to_bits()]
}

/// `op to, what, to`
const fn onto(op: u32, to: u32, what: u32) -> u32 {
    op | to << 17 | to << 9 | what
}

fn s_branch(from: usize, to: usize) -> u32 {
    0xbf82_0000 | u32::from((to as i64 - from as i64 - 1) as i16 as u16)
}

/// Where a program has read all three octaves of a place.
struct Site {
    /// The first of the six `spread`, two an octave.
    spreads: usize,
    third: [u32; 2],
    /// The third octave's coordinates, and the texture and sampler it is read with.
    at: [u32; 3],
    from: u32,
    /// How far away the place is, from the test that leaves the third octave out.
    distance: u32,
}

fn sites(words: &[u32]) -> Vec<Site> {
    let spreads = |at: usize| {
        let pair = words.get(at..at + 2)?;
        let to = pair[0] & 0xff;
        (pair == spread(to)).then_some(to)
    };
    let mut sites = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let (start, mut noise) = (at, Vec::new());
        // A wait can stand between two of them.
        while let Some((to, next)) = spreads(at)
            .map(|to| (to, at + 2))
            .or_else(|| spreads(at + 1).map(|to| (to, at + 3)))
        {
            noise.push(to);
            at = next;
        }
        at = at.max(start + 1);
        let &[.., x, y] = noise.as_slice() else {
            continue;
        };
        if noise.len() != 6 || y != x + 1 {
            continue;
        }
        let start = if spreads(start).is_some() {
            start
        } else {
            start + 1
        };
        let before = start.saturating_sub(40)..start;
        let read = before.clone().find(|&k| {
            words[k] & !(3 * NSA) == IMAGE_SAMPLE_LZ_3D_XY
                && words[k + 1] >> 8 & 0xff == x
                && words[k + 1] & HALVES == 0
        });
        let near = before
            .into_iter()
            .find(|&k| words[k] & !ABSOLUTE == V_CMPX_LT_F32 && words[k + 1] & VECTOR != 0);
        let (Some(read), Some(near)) = (read, near) else {
            continue;
        };
        let first = words[read + 1] & 0xff;
        let coordinates = match words[read] / NSA & 3 {
            0 => [first, first + 1, first + 2],
            _ => [first, words[read + 2] & 0xff, words[read + 2] >> 8 & 0xff],
        };
        let distance = words[near + 1] & 0xff;
        // Some programs read the third octave over its own coordinates, and no longer have them here.
        if coordinates.iter().any(|at| [x, y, distance].contains(at)) || [x, y].contains(&distance)
        {
            continue;
        }
        sites.push(Site {
            spreads: start,
            third: [x, y],
            at: coordinates,
            from: words[read + 1] & 0xffff_0000,
            distance,
        });
    }
    sites
}

/// The first of the registers it takes. Both halves of a wide wave share the registers past the program's own count.
fn free(code: &[u8], options: &ShaderOptions) -> Option<u32> {
    let first = gfx10::highest_vector(&gfx10::decode(code).ok()?, options.wave64);
    let own = if options.wave64 && options.vgprs != 0 {
        options.vgprs
    } else {
        256
    };
    (first + TAKES <= own).then_some(u32::from(first))
}

/// What it adds goes behind the program, which keeps every other instruction where it is.
pub(super) fn add(code: &[u8], options: &ShaderOptions) -> Option<Vec<u8>> {
    if !ON.load(Ordering::Relaxed) {
        return None;
    }
    let mut words: Vec<u32> = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    let sites = sites(&words);
    if sites.is_empty() {
        return None;
    }
    let at = free(code, options)?;
    let share = at + 3;
    for site in sites {
        let (from, behind) = (site.spreads, words.len());
        let first = [words[from], words[from + 1]];
        words[from] = s_branch(from, behind);
        words[from + 1] = S_NOP;
        words.push(S_WAITCNT_VMCNT);
        for Octave {
            finer,
            strength,
            fades,
            gone,
        } in OCTAVES
        {
            words.extend(v_mul_f32(share, -1.0 / (gone - fades), site.distance));
            words.extend(v_add_f32(share, gone / (gone - fades), share));
            words.extend([onto(V_MIN_F32, share, ONE), onto(V_MAX_F32, share, ZERO)]);
            for axis in 0..3 {
                words.extend(v_mul_f32(at + axis, finer, site.at[axis as usize]));
            }
            words.extend([
                IMAGE_SAMPLE_LZ_3D_XY,
                site.from | at << 8 | at,
                S_WAITCNT_VMCNT,
            ]);
            for (noise, to) in (at..).zip(site.third) {
                words.extend(v_add_f32(noise, -LEVEL, noise));
                words.extend(v_mul_f32(noise, strength, noise));
                words.extend([
                    onto(V_MUL_F32, noise, v(share)),
                    onto(V_ADD_F32, to, v(noise)),
                ]);
            }
        }
        words.extend(first);
        words.push(s_branch(words.len(), from + 1));
    }
    Some(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}
