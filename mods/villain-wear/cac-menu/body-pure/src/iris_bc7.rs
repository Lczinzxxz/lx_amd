//! Native BC7 iris endpoint recolouring and `.ttpf` (RDS5 / ETPF 634) texture pool reader/writer.
//!
//! Adapted from Modmee Character Editor v0.37.1 (`iris_any.hpp`, GPL-3.0-or-later,
//! <https://github.com/Modmee/modmee-character-editor>).
//! Xbox 2D BC tile layout adapted from SparkIV TtpfPool / RageLib (GPL-3.0-or-later).
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.
//!
//! Reads a stock 512x512 BC7 sRGB 8-mip eye map from `ttdb_peds_*.ttpf`, rewrites ONLY the colour
//! endpoints of 4x4 BC7 blocks inside the iris ring (`PUPIL = 33.0` .. `LIMBUS = 106.0`), keeping
//! pixel indices, partitions, p-bits, and corneal alpha intact, and writes a private `.ttpf` pool
//! file under a fresh key so the stock game file is never modified.

pub const SIDE: usize = 512;
pub const MIPS: usize = 8;
pub const RECIPE: u32 = 2;

/// Mask bounds in mip-0 pixels. Keeps pupil, sclera, and corneal alpha intact.
pub const CENTRE: f32 = 255.5;
pub const PUPIL: f32 = 33.0;
pub const LIMBUS: f32 = 106.0;
pub const IN_RAMP: f32 = 8.0;
pub const OUT_RAMP: f32 = 8.0;
pub const ALPHA_MIN: f32 = 0.03;
pub const ALPHA_RAMP: f32 = 0.10;

/// Validated stock 512x512 BC7 sRGB eye map ETPF record signature.
pub const REC_A: u32 = 0x507f_c1ff;
pub const REC_B: u32 = 0x0220_031b;
pub const REC_META: u32 = 1154;
pub const REC_D: u32 = 0x0150_00f5;

pub const PAGE: usize = 4096;
pub const CHUNK_PAGES: [usize; 4] = [2, 4, 16, 64];
/// 86 * 4096 = 352,256 bytes: tail tile (mips 4..7), then mip 3, 2, 1, 0.
pub const DATA_SIZE: usize = 86 * PAGE;

/// Ten validated stock 1.0.2.1 diffuse eye map texture keys.
pub const LUCIA_MAP: u64 = 0x4294_53b7_a2eb_9980;
pub const JASON_MAP: u64 = 0x242b_967b_64e4_e425;
pub const STOCK_MAPS: [u64; 10] = [
    LUCIA_MAP,
    JASON_MAP,
    0x047a_0ccd_9ec5_3d59,
    0x307e_edd0_f168_7fbc,
    0x39e2_3c8d_94a8_e2a1,
    0x794f_6d1c_8c26_9f94,
    0x84a8_90b1_c490_6038,
    0x8bd4_4f83_1a9c_0af5,
    0xbee1_8885_7a5f_bf11,
    0xf484_0ef4_2714_d070,
];

// ----------------------------------------------------------------------------------------------- colour & mask

#[inline]
pub fn srgb_decode(v: i32) -> f32 {
    let s = (v as f32) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn srgb_encode(v: f32) -> i32 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (255.0 * s).round() as i32
}

#[inline]
pub fn ramp(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[inline]
pub fn inner_weight(r: f32) -> f32 {
    if r > PUPIL {
        ramp((r - PUPIL) / IN_RAMP)
    } else {
        0.0
    }
}

#[inline]
pub fn outer_weight(r: f32) -> f32 {
    if r < LIMBUS {
        ramp((LIMBUS - r) / OUT_RAMP)
    } else {
        0.0
    }
}

#[inline]
pub fn radius_of(level: usize, x: usize, y: usize) -> f32 {
    let k = (1usize << level) as f32;
    let dx = (x as f32 + 0.5) * k - 0.5 - CENTRE;
    let dy = (y as f32 + 0.5) * k - 0.5 - CENTRE;
    dx.hypot(dy)
}

#[inline]
pub fn pixel_weight(level: usize, x: usize, y: usize) -> f32 {
    let r = radius_of(level, x, y);
    inner_weight(r) * outer_weight(r)
}

/// One weight for a 4x4 BC7 block. Outside edge uses minimum across the block at every mip so the
/// sclera is never tinted. Pupil edge uses minimum at mip 0 and 1, mean from mip 2 onward.
pub fn block_weight(level: usize, bx: usize, by: usize) -> f32 {
    let n = (SIDE >> level).max(1);
    let mut in_min: f32 = 1.0;
    let mut in_sum: f32 = 0.0;
    let mut out_min: f32 = 1.0;
    let mut cnt = 0usize;
    for y in (by * 4)..(by * 4 + 4) {
        for x in (bx * 4)..(bx * 4 + 4) {
            if x >= n || y >= n {
                continue;
            }
            let r = radius_of(level, x, y);
            let a = inner_weight(r);
            let b = outer_weight(r);
            in_min = in_min.min(a);
            in_sum += a;
            out_min = out_min.min(b);
            cnt += 1;
        }
    }
    if cnt == 0 {
        return 0.0;
    }
    let in_w = if level < 2 { in_min } else { in_sum / cnt as f32 };
    in_w * out_min
}

#[derive(Clone, Copy, Debug)]
pub struct Tint {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub pivot: f32,
}

pub fn tint_of(rgb: u32, pivot: f32) -> Tint {
    Tint {
        r: srgb_decode(((rgb >> 16) & 255) as i32),
        g: srgb_decode(((rgb >> 8) & 255) as i32),
        b: srgb_decode((rgb & 255) as i32),
        pivot: pivot.clamp(0.005, 0.9),
    }
}

/// Recolours one sRGB endpoint triplet preserving luminance detail around `t.pivot`.
#[inline]
pub fn shade(t: &Tint, w: f32, r: &mut i32, g: &mut i32, b: &mut i32) {
    if !(w > 0.0) {
        return;
    }
    let lr = srgb_decode(*r);
    let lg = srgb_decode(*g);
    let lb = srgb_decode(*b);
    let y = luma(lr, lg, lb);
    let f = (y - t.pivot) / if y < t.pivot { t.pivot } else { 1.0 - t.pivot };
    let mix = w.min(1.0);
    let ch = |c: f32, tc: f32| -> i32 {
        let textured = tc + if f < 0.0 { tc } else { 1.0 - tc } * f;
        srgb_encode(c + (textured - c) * mix)
    };
    *r = ch(lr, t.r);
    *g = ch(lg, t.g);
    *b = ch(lb, t.b);
}

// ----------------------------------------------------------------------------------------------- BC7 blocks

#[derive(Clone, Copy)]
struct Bc7Mode {
    subsets: usize,
    part_bits: usize,
    rot_bits: usize,
    sel_bits: usize,
    cb: usize,
    ab: usize,
    unique_p: bool,
    shared_p: bool,
    ib: usize,
    ib2: usize,
}

const BC7: [Bc7Mode; 8] = [
    Bc7Mode { subsets: 3, part_bits: 4, rot_bits: 0, sel_bits: 0, cb: 4, ab: 0, unique_p: true,  shared_p: false, ib: 3, ib2: 0 },
    Bc7Mode { subsets: 2, part_bits: 6, rot_bits: 0, sel_bits: 0, cb: 6, ab: 0, unique_p: false, shared_p: true,  ib: 3, ib2: 0 },
    Bc7Mode { subsets: 3, part_bits: 6, rot_bits: 0, sel_bits: 0, cb: 5, ab: 0, unique_p: false, shared_p: false, ib: 2, ib2: 0 },
    Bc7Mode { subsets: 2, part_bits: 6, rot_bits: 0, sel_bits: 0, cb: 7, ab: 0, unique_p: true,  shared_p: false, ib: 2, ib2: 0 },
    Bc7Mode { subsets: 1, part_bits: 0, rot_bits: 2, sel_bits: 1, cb: 5, ab: 6, unique_p: false, shared_p: false, ib: 2, ib2: 3 },
    Bc7Mode { subsets: 1, part_bits: 0, rot_bits: 2, sel_bits: 0, cb: 7, ab: 8, unique_p: false, shared_p: false, ib: 2, ib2: 2 },
    Bc7Mode { subsets: 1, part_bits: 0, rot_bits: 0, sel_bits: 0, cb: 7, ab: 7, unique_p: true,  shared_p: false, ib: 4, ib2: 0 },
    Bc7Mode { subsets: 2, part_bits: 6, rot_bits: 0, sel_bits: 0, cb: 5, ab: 5, unique_p: true,  shared_p: false, ib: 2, ib2: 0 },
];

#[inline]
pub fn bits_get(b: &[u8], pos: usize, n: usize) -> u32 {
    let mut v = 0u32;
    for i in 0..n {
        let bit = ((b[(pos + i) >> 3] >> ((pos + i) & 7)) & 1) as u32;
        v |= bit << i;
    }
    v
}

#[inline]
pub fn bits_set(b: &mut [u8], pos: usize, n: usize, v: u32) {
    for i in 0..n {
        let m = 1u8 << ((pos + i) & 7);
        if ((v >> i) & 1) != 0 {
            b[(pos + i) >> 3] |= m;
        } else {
            b[(pos + i) >> 3] &= !m;
        }
    }
}

#[inline]
pub fn bc7_mode(b: &[u8]) -> Option<usize> {
    (0..8).find(|&m| (b[0] >> m) & 1 != 0)
}

/// Expands a stored BC7 endpoint value to 8 bits (`p < 0` means no p-bit).
#[inline]
pub fn bc7_expand(mut v: u32, mut bits: usize, p: i32) -> i32 {
    if p >= 0 {
        v = (v << 1) | (p as u32);
        bits += 1;
    }
    v <<= 8 - bits;
    (v | (v >> bits)) as i32
}

/// Stored endpoint value whose 8-bit expansion is nearest to `want` (keeping p-bit fixed).
#[inline]
pub fn bc7_nearest(want: i32, bits: usize, p: i32) -> u32 {
    let mut best = 0u32;
    let mut err = 1i32 << 20;
    for q in 0..(1u32 << bits) {
        let e = (bc7_expand(q, bits, p) - want).abs();
        if e < err {
            err = e;
            best = q;
        }
    }
    best
}

#[derive(Clone, Copy, Debug)]
pub struct Bc7Ends {
    pub mode: usize,
    pub n: usize,
    pub rot: usize,
    pub c: [[i32; 4]; 6],
    pub p: [i32; 6],
    pub at: usize,
}

pub fn bc7_ends(b: &[u8]) -> Option<Bc7Ends> {
    let mode = bc7_mode(b)?;
    let m = BC7[mode];
    let n = m.subsets * 2;
    let mut pos = mode + 1 + m.part_bits;
    let rot = bits_get(b, pos, m.rot_bits) as usize;
    pos += m.rot_bits + m.sel_bits;
    let at = pos;
    let pb = pos + 3 * n * m.cb + n * m.ab;
    let mut p = [-1i32; 6];
    for i in 0..n {
        p[i] = if m.unique_p {
            bits_get(b, pb + i, 1) as i32
        } else if m.shared_p {
            bits_get(b, pb + i / 2, 1) as i32
        } else {
            -1
        };
    }
    let mut c = [[0i32; 4]; 6];
    for i in 0..n {
        for k in 0..3 {
            c[i][k] = bc7_expand(bits_get(b, pos + (k * n + i) * m.cb, m.cb), m.cb, p[i]);
        }
        c[i][3] = if m.ab != 0 {
            bc7_expand(bits_get(b, pos + 3 * n * m.cb + i * m.ab, m.ab), m.ab, p[i])
        } else {
            255
        };
        if rot != 0 {
            c[i].swap(3, rot - 1);
        }
    }
    Some(Bc7Ends { mode, n, rot, c, p, at })
}

/// Tints one 16-byte BC7 block's colour endpoints in place.
/// Returns `1` if changed, `0` if untouched, `-1` if invalid BC7 block.
pub fn tint_block(b: &mut [u8], t: &Tint, mut w: f32) -> i32 {
    let Some(e) = bc7_ends(b) else { return -1 };
    if !(w > 0.0) {
        return 0;
    }
    let m = BC7[e.mode];
    let mut amin = 255i32;
    for i in 0..e.n {
        amin = amin.min(e.c[i][3]);
    }
    w *= ramp(((amin as f32) / 255.0 - ALPHA_MIN) / ALPHA_RAMP);
    if !(w > 0.0) {
        return 0;
    }
    let mut before = [0u8; 16];
    before.copy_from_slice(&b[..16]);
    for i in 0..e.n {
        let mut c = e.c[i];
        let (mut r, mut g, mut bl) = (c[0], c[1], c[2]);
        shade(t, w, &mut r, &mut g, &mut bl);
        c[0] = r;
        c[1] = g;
        c[2] = bl;
        if e.rot != 0 {
            c.swap(3, e.rot - 1);
        }
        for k in 0..3 {
            if e.rot != 0 && k == e.rot - 1 {
                continue;
            }
            bits_set(b, e.at + (k * e.n + i) * m.cb, m.cb, bc7_nearest(c[k], m.cb, e.p[i]));
        }
        if e.rot != 0 {
            bits_set(b, e.at + 3 * e.n * m.cb + i * m.ab, m.ab, bc7_nearest(c[3], m.ab, e.p[i]));
        }
    }
    if b[..16] != before { 1 } else { 0 }
}

/// Decodes a single-subset BC7 block (modes 4, 5, 6) to 16 RGBA8 pixels (for tests/verification).
pub fn bc7_decode_single(b: &[u8]) -> Option<[[u8; 4]; 16]> {
    const W2: [i32; 4] = [0, 21, 43, 64];
    const W3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
    const W4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
    let mode = bc7_mode(b)?;
    if mode != 4 && mode != 5 && mode != 6 {
        return None;
    }
    let m = BC7[mode];
    let mut pos = mode + 1;
    let rot = bits_get(b, pos, m.rot_bits) as usize;
    pos += m.rot_bits;
    let sel = bits_get(b, pos, m.sel_bits) as usize;
    pos += m.sel_bits;
    let pb = pos + 6 * m.cb + 2 * m.ab;
    let p = if m.unique_p {
        [bits_get(b, pb, 1) as i32, bits_get(b, pb + 1, 1) as i32]
    } else {
        [-1, -1]
    };
    let mut e = [[0i32; 4]; 2];
    for i in 0..2 {
        for k in 0..3 {
            e[i][k] = bc7_expand(bits_get(b, pos + (k * 2 + i) * m.cb, m.cb), m.cb, p[i]);
        }
        e[i][3] = bc7_expand(bits_get(b, pos + 6 * m.cb + i * m.ab, m.ab), m.ab, p[i]);
    }
    let mut ip = pb + if m.unique_p { 2 } else { 0 };
    let mut i1 = [0usize; 16];
    let mut i2 = [0usize; 16];
    for k in 0..16 {
        let nb = m.ib - usize::from(k == 0);
        i1[k] = bits_get(b, ip, nb) as usize;
        ip += nb;
    }
    for k in 0..16 {
        if m.ib2 == 0 {
            i2[k] = i1[k];
        } else {
            let nb = m.ib2 - usize::from(k == 0);
            i2[k] = bits_get(b, ip, nb) as usize;
            ip += nb;
        }
    }
    let (ci, ai, cbits, abits) = if sel != 0 {
        (&i2, &i1, if m.ib2 != 0 { m.ib2 } else { m.ib }, m.ib)
    } else {
        (&i1, &i2, m.ib, if m.ib2 != 0 { m.ib2 } else { m.ib })
    };
    let weights = |bits: usize| -> &'static [i32] {
        match bits {
            2 => &W2,
            3 => &W3,
            _ => &W4,
        }
    };
    let mut out = [[0u8; 4]; 16];
    for k in 0..16 {
        let wc = weights(cbits)[ci[k]];
        let wa = weights(abits)[ai[k]];
        let mut px = [0i32; 4];
        for c in 0..3 {
            px[c] = ((64 - wc) * e[0][c] + wc * e[1][c] + 32) >> 6;
        }
        px[3] = ((64 - wa) * e[0][3] + wa * e[1][3] + 32) >> 6;
        if rot != 0 {
            px.swap(3, rot - 1);
        }
        for c in 0..4 {
            out[k][c] = px[c] as u8;
        }
    }
    Some(out)
}

// ----------------------------------------------------------------------------------------------- eye map layout

#[inline]
pub fn mip_blocks(level: usize) -> usize {
    ((SIDE >> level) / 4).max(1)
}

/// Byte offset of 4x4 BC7 block `(bx, by)` of mip `level` inside the 352,256-byte eye map.
pub fn block_offset(level: usize, bx: usize, by: usize) -> usize {
    const BASE: [usize; 4] = [90112, 24576, 8192, 4096];
    const TX: [usize; 4] = [8, 4, 0, 0];
    const TY: [usize; 4] = [0, 8, 12, 8];
    let (tile, base, x, y) = if level < 4 {
        let pitch = mip_blocks(level) / 16;
        ((by / 16) * pitch + bx / 16, BASE[level], bx, by)
    } else {
        (0, 0, bx + TX[level - 4], by + TY[level - 4])
    };
    let off = (tile * 256)
        | (y & 1)
        | (((y >> 1) & 1) << 1)
        | ((x & 1) << 2)
        | (((x >> 1) & 1) << 3)
        | (((y >> 2) & 1) << 4)
        | (((x >> 2) & 1) << 5)
        | (((y >> 3) & 1) << 6)
        | (((x >> 3) & 1) << 7);
    base + off * 16
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub changed: usize,
    pub kept: usize,
    pub bad: usize,
    pub modes: [usize; 8],
    pub pivot: f32,
}

/// Median luminance of endpoints for blocks wholly inside the iris ring at mip 0.
pub fn map_pivot(data: &[u8]) -> f32 {
    let mut ys = Vec::new();
    let n = mip_blocks(0);
    for by in 0..n {
        for bx in 0..n {
            if block_weight(0, bx, by) < 0.999 {
                continue;
            }
            let off = block_offset(0, bx, by);
            if let Some(e) = bc7_ends(&data[off..off + 16]) {
                for i in 0..e.n {
                    ys.push(luma(
                        srgb_decode(e.c[i][0]),
                        srgb_decode(e.c[i][1]),
                        srgb_decode(e.c[i][2]),
                    ));
                }
            }
        }
    }
    if ys.len() < 16 {
        return 0.08;
    }
    let mid = ys.len() / 2;
    ys.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    ys[mid]
}

/// Recolours all 8 mips of a 512x512 BC7 eye map in place.
pub fn recolour(data: &mut [u8], rgb: u32) -> Option<Stats> {
    if data.len() != DATA_SIZE {
        return None;
    }
    let mut st = Stats { pivot: map_pivot(data), ..Stats::default() };
    let t = tint_of(rgb, st.pivot);
    for level in 0..MIPS {
        let n = mip_blocks(level);
        for by in 0..n {
            for bx in 0..n {
                let off = block_offset(level, bx, by);
                let blk = &mut data[off..off + 16];
                if level == 0 {
                    if let Some(m) = bc7_mode(blk) {
                        st.modes[m] += 1;
                    }
                }
                let r = tint_block(blk, &t, block_weight(level, bx, by));
                if r > 0 {
                    st.changed += 1;
                } else if r == 0 {
                    st.kept += 1;
                } else {
                    st.bad += 1;
                }
            }
        }
    }
    Some(st)
}

// ----------------------------------------------------------------------------------------------- zlib (self-contained)

pub fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

pub fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + (data.len() / 65535 + 1) * 5 + 6);
    out.push(0x78);
    out.push(0x01);
    let mut at = 0;
    loop {
        let k = (data.len() - at).min(65535);
        out.push(u8::from(at + k == data.len()));
        out.extend_from_slice(&(k as u16).to_le_bytes());
        out.extend_from_slice(&(!(k as u16)).to_le_bytes());
        out.extend_from_slice(&data[at..at + k]);
        at += k;
        if at >= data.len() {
            break;
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Fixed-Huffman RFC 1951 deflate in a zlib wrapper; returns `None` if not smaller than `data`.
pub fn zlib_fixed(p: &[u8]) -> Option<Vec<u8>> {
    const LBASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEXT: [u32; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DBASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DEXT: [u32; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    let n = p.len();
    let mut o = Vec::with_capacity(n);
    o.push(0x78);
    o.push(0xDA);
    let mut bits = 0u64;
    let mut nb = 0u32;
    let put_bits = |o: &mut Vec<u8>, bits: &mut u64, nb: &mut u32, v: u32, k: u32| {
        *bits |= (v as u64) << *nb;
        *nb += k;
        while *nb >= 8 {
            o.push(*bits as u8);
            *bits >>= 8;
            *nb -= 8;
        }
    };
    let put_code = |o: &mut Vec<u8>, bits: &mut u64, nb: &mut u32, code: u32, k: u32| {
        let mut r = 0u32;
        for i in 0..k {
            r |= ((code >> i) & 1) << (k - 1 - i);
        }
        put_bits(o, bits, nb, r, k);
    };
    let lit = |o: &mut Vec<u8>, bits: &mut u64, nb: &mut u32, v: u32| {
        if v < 144 {
            put_code(o, bits, nb, 0x30 + v, 8);
        } else if v < 256 {
            put_code(o, bits, nb, 0x190 + (v - 144), 9);
        } else if v < 280 {
            put_code(o, bits, nb, v - 256, 7);
        } else {
            put_code(o, bits, nb, 0xC0 + (v - 280), 8);
        }
    };

    put_bits(&mut o, &mut bits, &mut nb, 1, 1); // BFINAL
    put_bits(&mut o, &mut bits, &mut nb, 1, 2); // BTYPE 01: fixed Huffman

    const WIN: usize = 32768;
    const HBITS: usize = 15;
    const CHAIN: usize = 96;
    let mut head = vec![-1i32; 1 << HBITS];
    let mut prev = vec![-1i32; WIN];
    let hash3 = |i: usize| -> usize {
        (((p[i] as usize) << 10) ^ ((p[i + 1] as usize) << 5) ^ (p[i + 2] as usize))
            & ((1 << HBITS) - 1)
    };
    let insert = |i: usize, head: &mut [i32], prev: &mut [i32]| {
        if i + 2 >= n {
            return;
        }
        let h = hash3(i);
        prev[i % WIN] = head[h];
        head[h] = i as i32;
    };

    let mut i = 0usize;
    while i < n {
        let mut best = 0usize;
        let mut dist = 0usize;
        if i + 2 < n {
            let mut c = head[hash3(i)];
            let maxlen = (n - i).min(258);
            let mut chain = 0usize;
            while c >= 0 && chain < CHAIN && i - (c as usize) <= WIN {
                let j = c as usize;
                if p[j + best] == p[i + best] {
                    let mut l = 0;
                    while l < maxlen && p[j + l] == p[i + l] {
                        l += 1;
                    }
                    if l > best {
                        best = l;
                        dist = i - j;
                        if l == maxlen {
                            break;
                        }
                    }
                }
                let nx = prev[j % WIN];
                if nx >= c {
                    break;
                }
                c = nx;
                chain += 1;
            }
        }
        if best >= 3 {
            let mut lc = 28;
            while LBASE[lc] > best {
                lc -= 1;
            }
            lit(&mut o, &mut bits, &mut nb, 257 + lc as u32);
            put_bits(&mut o, &mut bits, &mut nb, (best - LBASE[lc]) as u32, LEXT[lc]);
            let mut dc = 29;
            while DBASE[dc] > dist {
                dc -= 1;
            }
            put_code(&mut o, &mut bits, &mut nb, dc as u32, 5);
            put_bits(&mut o, &mut bits, &mut nb, (dist - DBASE[dc]) as u32, DEXT[dc]);
            for k in 0..best {
                insert(i + k, &mut head, &mut prev);
            }
            i += best;
        } else {
            lit(&mut o, &mut bits, &mut nb, p[i] as u32);
            insert(i, &mut head, &mut prev);
            i += 1;
        }
        if o.len() >= n {
            return None;
        }
    }
    lit(&mut o, &mut bits, &mut nb, 256);
    if nb != 0 {
        let rem = 8 - nb;
        put_bits(&mut o, &mut bits, &mut nb, 0, rem);
    }
    o.extend_from_slice(&adler32(p).to_be_bytes());
    if o.len() >= n { None } else { Some(o) }
}

struct BitIn<'a> {
    p: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
    bad: bool,
}

impl<'a> BitIn<'a> {
    /// Tops the bit buffer up to at least 25 bits while input is left.
    #[inline]
    fn fill(&mut self) {
        while self.cnt <= 24 && self.pos < self.p.len() {
            self.buf |= (self.p[self.pos] as u32) << self.cnt;
            self.pos += 1;
            self.cnt += 8;
        }
    }

    fn get(&mut self, need: u32) -> u32 {
        while self.cnt < need {
            if self.pos >= self.p.len() {
                self.bad = true;
                return 0;
            }
            self.buf |= (self.p[self.pos] as u32) << self.cnt;
            self.pos += 1;
            self.cnt += 8;
        }
        let v = self.buf & ((1u32 << need) - 1);
        self.buf >>= need;
        self.cnt -= need;
        v
    }
}

/// Bits looked up at once by `Huff::decode`; longer codes take the bit-by-bit walk.
const FAST_BITS: u32 = 10;

struct Huff {
    count: [u16; 16],
    symbol: [u16; 288],
    /// Indexed by the next `FAST_BITS` input bits: `symbol | length << 9` of the code they start, 0 = none that short.
    fast: [u16; 1 << FAST_BITS],
}

impl Huff {
    fn build(lens: &[u8]) -> Option<Self> {
        let mut h = Huff { count: [0; 16], symbol: [0; 288], fast: [0; 1 << FAST_BITS] };
        for &l in lens {
            h.count[l as usize] += 1;
        }
        let mut left = 1i32;
        for l in 1..16 {
            left <<= 1;
            left -= h.count[l] as i32;
            if left < 0 {
                return None;
            }
        }
        let mut offs = [0u16; 16];
        for l in 1..15 {
            offs[l + 1] = offs[l] + h.count[l];
        }
        for (i, &l) in lens.iter().enumerate() {
            if l != 0 {
                let idx = offs[l as usize] as usize;
                offs[l as usize] += 1;
                h.symbol[idx] = i as u16;
            }
        }
        // the short codes, by the bits as they come off the stream (a code's first bit is its most significant)
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for l in 1..16 {
            let before = if l > 1 { h.count[l - 1] as u32 } else { 0 };
            code = (code + before) << 1;
            next[l] = code;
        }
        for (i, &l) in lens.iter().enumerate() {
            let l = l as u32;
            if l == 0 || l > FAST_BITS {
                continue;
            }
            let c = next[l as usize];
            next[l as usize] += 1;
            let rev = c.reverse_bits() >> (32 - l);
            let mut k = rev as usize;
            while k < 1 << FAST_BITS {
                h.fast[k] = i as u16 | (l as u16) << 9;
                k += 1 << l;
            }
        }
        Some(h)
    }

    fn decode(&self, s: &mut BitIn<'_>) -> Option<usize> {
        // a code of up to FAST_BITS bits is one table lookup; the stream's end and longer codes take the walk below
        s.fill();
        let e = self.fast[(s.buf & ((1 << FAST_BITS) - 1)) as usize];
        if e != 0 {
            let l = (e >> 9) as u32;
            if l <= s.cnt {
                s.buf >>= l;
                s.cnt -= l;
                return Some((e & 511) as usize);
            }
        }
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for l in 1..16 {
            code |= s.get(1) as i32;
            if s.bad {
                return None;
            }
            let count = self.count[l] as i32;
            if code - count < first {
                return Some(self.symbol[(index + (code - first)) as usize] as usize);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn inflate_codes(s: &mut BitIn<'_>, out: &mut Vec<u8>, limit: usize, lc: &Huff, dc: &Huff) -> bool {
    const LB: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LE: [u32; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DB: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DE: [u32; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    loop {
        let Some(sym) = lc.decode(s) else { return false };
        if sym < 256 {
            if out.len() >= limit {
                return false;
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return true;
        } else {
            let sym = sym - 257;
            if sym >= 29 {
                return false;
            }
            let len = LB[sym] + s.get(LE[sym]) as usize;
            let Some(ds) = dc.decode(s) else { return false };
            if ds >= 30 {
                return false;
            }
            let dist = DB[ds] + s.get(DE[ds]) as usize;
            if s.bad || dist > out.len() || out.len() + len > limit {
                return false;
            }
            let from = out.len() - dist;
            if dist >= len {
                out.extend_from_within(from..from + len);
            } else {
                for _ in 0..len {
                    let b = out[out.len() - dist];
                    out.push(b);
                }
            }
        }
    }
}

/// Inflates a zlib stream expecting exactly `expected` bytes and a valid Adler-32 trailer.
pub fn zlib_inflate(p: &[u8], expected: usize) -> Option<Vec<u8>> {
    zlib_inflate_up_to(p, expected).filter(|out| out.len() == expected)
}

/// Inflates a zlib stream of at most `max` bytes with a valid Adler-32 trailer.
pub fn zlib_inflate_up_to(p: &[u8], expected: usize) -> Option<Vec<u8>> {
    if p.len() < 6 || (p[0] & 15) != 8 || (((p[0] as u16) << 8) | p[1] as u16) % 31 != 0 || (p[1] & 32) != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(expected.min(4 << 20));
    let mut s = BitIn { p: &p[2..p.len() - 4], pos: 0, buf: 0, cnt: 0, bad: false };
    loop {
        let last = s.get(1);
        let btype = s.get(2);
        if s.bad {
            return None;
        }
        match btype {
            0 => {
                s.buf = 0;
                s.cnt = 0;
                if s.pos + 4 > s.p.len() {
                    return None;
                }
                let len = u16::from_le_bytes([s.p[s.pos], s.p[s.pos + 1]]) as usize;
                let nlen = u16::from_le_bytes([s.p[s.pos + 2], s.p[s.pos + 3]]) as usize;
                s.pos += 4;
                if (len ^ nlen) != 0xffff || s.pos + len > s.p.len() || out.len() + len > expected {
                    return None;
                }
                out.extend_from_slice(&s.p[s.pos..s.pos + len]);
                s.pos += len;
            }
            1 => {
                let mut l = [0u8; 288];
                for i in 0..288 {
                    l[i] = if i < 144 { 8 } else if i < 256 { 9 } else if i < 280 { 7 } else { 8 };
                }
                let d = [5u8; 30];
                let lc = Huff::build(&l)?;
                let dc = Huff::build(&d)?;
                if !inflate_codes(&mut s, &mut out, expected, &lc, &dc) {
                    return None;
                }
            }
            2 => {
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let nl = s.get(5) as usize + 257;
                let nd = s.get(5) as usize + 1;
                let nc = s.get(4) as usize + 4;
                if s.bad || nl > 286 || nd > 30 {
                    return None;
                }
                let mut l = [0u8; 19];
                for i in 0..nc {
                    l[ORDER[i]] = s.get(3) as u8;
                }
                if s.bad {
                    return None;
                }
                let cl = Huff::build(&l)?;
                let mut ll = [0u8; 320];
                let mut i = 0usize;
                while i < nl + nd {
                    let sym = cl.decode(&mut s)?;
                    if sym < 16 {
                        ll[i] = sym as u8;
                        i += 1;
                    } else {
                        let (v, rep) = if sym == 16 {
                            if i == 0 {
                                return None;
                            }
                            (ll[i - 1], 3 + s.get(2) as usize)
                        } else if sym == 17 {
                            (0u8, 3 + s.get(3) as usize)
                        } else {
                            (0u8, 11 + s.get(7) as usize)
                        };
                        if s.bad || i + rep > nl + nd {
                            return None;
                        }
                        for _ in 0..rep {
                            ll[i] = v;
                            i += 1;
                        }
                    }
                }
                if ll[256] == 0 {
                    return None;
                }
                let lc = Huff::build(&ll[..nl])?;
                let dc = Huff::build(&ll[nl..nl + nd])?;
                if !inflate_codes(&mut s, &mut out, expected, &lc, &dc) {
                    return None;
                }
            }
            _ => return None,
        }
        if last != 0 {
            break;
        }
    }
    let t = &p[p.len() - 4..];
    let want_adler = u32::from_be_bytes([t[0], t[1], t[2], t[3]]);
    (want_adler == adler32(&out)).then_some(out)
}

// ----------------------------------------------------------------------------------------------- RDS5 / ETPF pool files

#[derive(Clone, Copy, Debug)]
struct Row {
    off: u64,
    start: u64,
    codec: u32,
    pad: u32,
}

#[inline]
fn row_of(u: u64) -> Row {
    Row {
        off: (u & 0x03ff_ffff) * 256,
        start: ((u >> 30) & 0x003f_ffff) * 4096,
        codec: ((u >> 26) & 15) as u32,
        pad: (u >> 52) as u32,
    }
}

#[inline]
fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

#[inline]
fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Checks if a `.ttpf` pool file's ETPF index contains `key`.
pub fn pool_has<F: FnMut(u64, &mut [u8]) -> bool>(mut rd: F, key: u64) -> bool {
    let mut h = [0u8; 16];
    if !rd(0, &mut h) || &h[..4] != b"RDS5" {
        return false;
    }
    let n = le_u32(&h[4..8]);
    if !(3..=1_000_002).contains(&n) {
        return false;
    }
    let ix = (16 + (n as u64) * 8 + 255) / 256 * 256;
    let mut eh = [0u8; 16];
    if !rd(ix, &mut eh) || &eh[..4] != b"ETPF" {
        return false;
    }
    let count = le_u32(&eh[8..12]);
    if count == 0 || count > 250_000 {
        return false;
    }
    let mut keys = vec![0u8; count as usize * 8];
    if !rd(ix + 16 + (count as u64) * 16, &mut keys) {
        return false;
    }
    for i in 0..count as usize {
        if le_u64(&keys[i * 8..i * 8 + 8]) == key {
            return true;
        }
    }
    false
}

/// Reads the 352,256-byte BC7 eye map `key` out of a `.ttpf` pool file (read-only).
pub fn load_eye<F: FnMut(u64, &mut [u8]) -> bool>(mut rd: F, key: u64) -> Result<Vec<u8>, String> {
    let mut h = [0u8; 16];
    if !rd(0, &mut h) || &h[..4] != b"RDS5" {
        return Err("not a pool file".into());
    }
    let n = le_u32(&h[4..8]);
    let v = le_u64(&h[8..16]);
    if (v >> 56) != 22 || !(3..=1_000_002).contains(&n) {
        return Err("pool header".into());
    }
    let mut tab = vec![0u8; n as usize * 8];
    if !rd(16, &mut tab) {
        return Err("pool table".into());
    }
    let ix = (16 + (n as u64) * 8 + 255) / 256 * 256;
    let mut eh = [0u8; 16];
    if !rd(ix, &mut eh) || &eh[..4] != b"ETPF" || le_u32(&eh[4..8]) != 634 {
        return Err("pool index".into());
    }
    let count = le_u32(&eh[8..12]);
    if count == 0 || count > 250_000 {
        return Err("pool index count".into());
    }
    let mut keys = vec![0u8; count as usize * 8];
    if !rd(ix + 16 + (count as u64) * 16, &mut keys) {
        return Err("pool keys".into());
    }
    let pos = (0..count as usize).find(|&i| le_u64(&keys[i * 8..i * 8 + 8]) == key);
    let Some(i) = pos else {
        return Err("key not in this pool".into());
    };
    let mut d = [0u8; 16];
    if !rd(ix + 16 + (i as u64) * 16, &mut d) {
        return Err("pool record".into());
    }
    let (a, b, c, dd) = (le_u32(&d[0..4]), le_u32(&d[4..8]), le_u32(&d[8..12]), le_u32(&d[12..16]));
    if a != REC_A || b != REC_B || (c >> 21) != REC_META || dd != REC_D {
        return Err(format!("not the eye map layout ({a:08x} {b:08x} {} {dd:08x})", c >> 21));
    }
    let base = ((c & 0x001f_ffff) as u64) * 4096;
    let (mut lo, mut hi) = (0usize, n as usize);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if row_of(le_u64(&tab[mid * 8..mid * 8 + 8])).start < base {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo + 4 >= n as usize {
        return Err("chunk rows".into());
    }
    let mut data = Vec::with_capacity(DATA_SIZE);
    let mut at = base;
    for k in 0..4 {
        let r = row_of(le_u64(&tab[(lo + k) * 8..(lo + k) * 8 + 8]));
        let nx = row_of(le_u64(&tab[(lo + k + 1) * 8..(lo + k + 1) * 8 + 8]));
        let want = (CHUNK_PAGES[k] * PAGE) as u64;
        if r.start != at || nx.start != at + want || nx.off <= r.off + r.pad as u64 || nx.off - r.off > (1 << 20) {
            return Err("chunk layout".into());
        }
        let mut part = vec![0u8; (nx.off - r.off - r.pad as u64) as usize];
        if !rd(r.off, &mut part) {
            return Err("chunk read".into());
        }
        if r.codec == 8 {
            let raw = zlib_inflate(&part, want as usize).ok_or_else(|| "chunk does not inflate".to_string())?;
            data.extend_from_slice(&raw);
        } else if r.codec == 0 && part.len() == want as usize {
            data.extend_from_slice(&part);
        } else {
            return Err(format!("chunk codec {}", r.codec));
        }
        at += want;
    }
    if data.len() != DATA_SIZE {
        return Err("size mismatch".into());
    }
    Ok(data)
}

/// Builds a standalone single-entry RDS5 / ETPF 634 `.ttpf` pool file for `data` under `key`.
pub fn build_pool(data: &[u8], key: u64) -> Option<Vec<u8>> {
    if data.len() != DATA_SIZE {
        return None;
    }
    let mut buf = vec![0u8; 256 + PAGE];
    {
        let head = &mut buf[256..];
        head[0..4].copy_from_slice(b"ETPF");
        head[4..8].copy_from_slice(&634u32.to_le_bytes());
        head[8..12].copy_from_slice(&1u32.to_le_bytes());
        head[12..16].copy_from_slice(&24u32.to_le_bytes());
        head[16..20].copy_from_slice(&REC_A.to_le_bytes());
        head[20..24].copy_from_slice(&REC_B.to_le_bytes());
        head[24..28].copy_from_slice(&((REC_META << 21) | 1).to_le_bytes());
        head[28..32].copy_from_slice(&REC_D.to_le_bytes());
        head[32..40].copy_from_slice(&key.to_le_bytes());
        let mut x = key ^ 0x6d6f_646d_6565_6972u64;
        for i in 0..32 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            head[40 + i] = (x >> 24) as u8;
        }
    }
    let mut page = 1u64;
    let mut at = 0usize;
    let mut pad = 0u64;
    let mut rows = [0u64; 6];
    rows[0] = 1;
    for k in 0..4 {
        let len = CHUNK_PAGES[k] * PAGE;
        let (codec, z) = match zlib_fixed(&data[at..at + len]) {
            Some(z) => (8u64, z),
            None => (0u64, data[at..at + len].to_vec()),
        };
        pad = ((256 - (z.len() % 256)) % 256) as u64;
        rows[k + 1] = ((buf.len() / 256) as u64) | (codec << 26) | (page << 30) | (pad << 52);
        buf.extend_from_slice(&z);
        buf.resize(buf.len() + pad as usize, 0);
        at += len;
        page += CHUNK_PAGES[k] as u64;
    }
    rows[5] = ((buf.len() / 256) as u64) | (rows[4] & (15u64 << 26)) | (page << 30) | (pad << 52);
    buf[0..4].copy_from_slice(b"RDS5");
    buf[4..8].copy_from_slice(&6u32.to_le_bytes());
    buf[8..16].copy_from_slice(&((22u64 << 56) | (page * PAGE as u64)).to_le_bytes());
    for (k, &r) in rows.iter().enumerate() {
        buf[16 + k * 8..24 + k * 8].copy_from_slice(&r.to_le_bytes());
    }
    Some(buf)
}

/// Generates a unique shard-0 pool key (low 2 bits 0, never 0) for `(who, rgb, salt)`.
pub fn make_key(who: u32, rgb: u32, salt: u32) -> u64 {
    let mut x = 0x9e37_79b9_7f4a_7c15u64
        ^ (((who as u64) << 32) | (rgb as u64))
        ^ ((salt as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9));
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    x &= !3u64;
    if x != 0 { x } else { 0x5657_4952_4953_0000 }
}

pub fn joaat_lower(s: &str) -> u32 {
    let mut h = 0u32;
    for b in s.bytes() {
        let c = if b.is_ascii_uppercase() { b + 32 } else { b };
        h = h.wrapping_add(c as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Stable cache identity key for a `(model, stock_map, rgb)` triple.
pub fn key_for_model(model: u64, stock_map: u64, rgb: [u8; 3]) -> u64 {
    let rgb24 = ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[2] as u32);
    let label = format!("vw_iris_{model:016x}_{stock_map:016x}_{rgb24:06x}");
    let who = joaat_lower(&label).max(1);
    let salt = RECIPE ^ ((stock_map ^ (stock_map >> 32)) as u32);
    make_key(who, rgb24, salt)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Constructs a valid BC7 mode 6 block with solid RGBA endpoints `(r0,g0,b0,a0)` and `(r1,g1,b1,a1)`.
    fn make_mode6_block(c0: [u8; 4], c1: [u8; 4]) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0] = 1 << 6; // mode 6: bit 6 set (bits 0..6 are mode bits, at = 7)
        let at = 7usize;
        // 2 endpoints, 7 bits each for R, G, B, A, then 2 unique p-bits
        for k in 0..4 {
            bits_set(&mut b, at + (k * 2) * 7, 7, (c0[k] >> 1) as u32);
            bits_set(&mut b, at + (k * 2 + 1) * 7, 7, (c1[k] >> 1) as u32);
        }
        let pb = at + 8 * 7; // 63
        bits_set(&mut b, pb, 1, (c0[0] & 1) as u32);
        bits_set(&mut b, pb + 1, 1, (c1[0] & 1) as u32);
        b
    }

    #[test]
    fn bc7_mode6_tint_preserves_alpha_and_indices() {
        let mut blk = make_mode6_block([110, 80, 50, 220], [160, 120, 80, 240]);
        let before_px = bc7_decode_single(&blk).unwrap();
        let before_indices = [blk[8], blk[9], blk[10], blk[11], blk[12], blk[13], blk[14], blk[15]];
        let t = tint_of(0x20B060, 0.15);
        assert_eq!(tint_block(&mut blk, &t, 1.0), 1);
        let after_px = bc7_decode_single(&blk).unwrap();
        // Alpha channel untouched, green channel boosted
        assert_eq!(before_px[0][3], after_px[0][3]);
        assert!(after_px[0][1] > after_px[0][0]);
        // Index bytes (bits 65..127 -> bytes 9..15) completely untouched
        assert_eq!(&blk[9..16], &before_indices[1..8]);
    }

    #[test]
    fn recolour_leaves_pupil_and_sclera_byte_identical() {
        let mut data = vec![0u8; DATA_SIZE];
        let brown = make_mode6_block([90, 60, 40, 255], [140, 96, 64, 255]);
        for level in 0..MIPS {
            let n = mip_blocks(level);
            for by in 0..n {
                for bx in 0..n {
                    let off = block_offset(level, bx, by);
                    data[off..off + 16].copy_from_slice(&brown);
                }
            }
        }
        let orig = data.clone();
        let st = recolour(&mut data, 0x2060E0).unwrap();
        assert_eq!(st.bad, 0);
        assert!(st.changed > 200, "expected >200 iris blocks changed, got {}", st.changed);
        // Centre (pupil) block (64, 64) at mip 0 must be byte-identical
        let pupil_off = block_offset(0, 64, 64);
        assert_eq!(&data[pupil_off..pupil_off + 16], &orig[pupil_off..pupil_off + 16]);
        // Corner (sclera) block (0, 0) at mip 0 must be byte-identical
        let sclera_off = block_offset(0, 0, 0);
        assert_eq!(&data[sclera_off..sclera_off + 16], &orig[sclera_off..sclera_off + 16]);
        // Mid-iris block (64 + 16, 64) (radius ~64 px, inside 33..106) must be tinted blue
        let iris_off = block_offset(0, 80, 64);
        assert_ne!(&data[iris_off..iris_off + 16], &orig[iris_off..iris_off + 16]);
        let px = bc7_decode_single(&data[iris_off..iris_off + 16]).unwrap();
        assert!(px[0][2] > px[0][0], "expected blue > red in iris, got {:?}", px[0]);
    }

    #[test]
    fn zlib_inflates_a_dynamic_huffman_stream() {
        // the shipped styles table: dynamic codes, long matches and short ones; the Adler-32 trailer checks every byte
        let z = include_bytes!("../../../data/villain-wear-styles.tsv.zlib");
        let raw = zlib_inflate_up_to(z, 16 << 20).expect("inflates");
        assert!(raw.len() > 2_000_000);
        assert!(raw.starts_with(b"# item\tvar"));
        // exact size: the real one inflates, one byte under or over does not
        assert_eq!(zlib_inflate(z, raw.len()).as_deref(), Some(&raw[..]));
        assert!(zlib_inflate(z, raw.len() - 1).is_none());
        assert!(zlib_inflate(z, raw.len() + 1).is_none());
        assert!(zlib_inflate_up_to(z, raw.len() - 1).is_none());
        // a stream cut short does not inflate
        assert!(zlib_inflate_up_to(&z[..z.len() / 2], 16 << 20).is_none());
    }

    #[test]
    fn zlib_and_pool_round_trip() {
        let mut data = vec![0u8; DATA_SIZE];
        let blk = make_mode6_block([100, 70, 40, 255], [150, 110, 70, 255]);
        for off in (0..DATA_SIZE).step_by(16) {
            data[off..off + 16].copy_from_slice(&blk);
        }
        let key = key_for_model(0x11223344, LUCIA_MAP, [0x20, 0xb0, 0x60]);
        assert_eq!(key & 3, 0);
        assert_ne!(key, 0);
        let pool = build_pool(&data, key).unwrap();
        let reader = |off: u64, dst: &mut [u8]| -> bool {
            let start = off as usize;
            let end = start + dst.len();
            if end > pool.len() {
                return false;
            }
            dst.copy_from_slice(&pool[start..end]);
            true
        };
        assert!(pool_has(reader, key));
        assert!(!pool_has(reader, key ^ 4));
        let back = load_eye(reader, key).unwrap();
        assert_eq!(back, data);
    }
}
