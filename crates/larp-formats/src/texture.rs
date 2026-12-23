//! Texture layouts of the console GPU (RDNA2, GFX10.3): a texture's size and
//! alignment, where each mip and array slice starts, the address of each
//! element, and copies between tiled memory and linear rows.
//!
//! Units: an element is a texel, or a 4x4 block of a block-compressed
//! format. Mips of one array slice (or one depth slab of a thick 3D texture)
//! are stored together, smallest first: the mip tail (the small mips sharing
//! one block) at offset 0, mip 0 last.
//!
//! The algorithm follows AMD's address library (addrlib), as shipped in Mesa
//! under `src/amd/addrlib`: block dimensions, mip placement and mip tails
//! from `gfx10addrlib.cpp` and `addrlib2.cpp`
//! (`ComputeSurfaceInfoMacroTiled`, `ComputeThinBlockDimension`,
//! `GetMipTailDim`, `GetMaxNumMipsInTail`, `HwlComputeSurfaceInfoLinear`,
//! `ComputeSurfaceAddrFromCoordMacroTiled`), and the 256-byte micro tile
//! patterns in `MICRO` from `gfx10SwizzlePattern.h` (the RB+ tables, as on
//! RDNA2). addrlib carries this notice:
//!
//! Copyright (C) 2007-2026 Advanced Micro Devices, Inc. All rights reserved.
//! SPDX-License-Identifier: MIT
//!
//! Permission is hereby granted, free of charge, to any person obtaining a
//! copy of this software and associated documentation files (the
//! "Software"), to deal in the Software without restriction, including
//! without limitation the rights to use, copy, modify, merge, publish,
//! distribute, sublicense, and/or sell copies of the Software, and to permit
//! persons to whom the Software is furnished to do so, subject to the
//! following conditions: the above copyright notice and this permission
//! notice shall be included in all copies or substantial portions of the
//! Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
//! EXPRESS OR IMPLIED.

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A swizzle mode, by its hardware number (addrlib's `ADDR_SW_*` order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Swizzle(pub u32);

impl Swizzle {
    pub const LINEAR: Swizzle = Swizzle(0);
    pub const SW_256B_S: Swizzle = Swizzle(1);
    pub const SW_256B_D: Swizzle = Swizzle(2);
    pub const SW_4KB_S: Swizzle = Swizzle(5);
    pub const SW_4KB_D: Swizzle = Swizzle(6);
    pub const SW_64KB_S: Swizzle = Swizzle(9);
    pub const SW_64KB_D: Swizzle = Swizzle(10);
    pub const SW_64KB_S_T: Swizzle = Swizzle(17);
    pub const SW_64KB_D_T: Swizzle = Swizzle(18);
    pub const SW_4KB_S_X: Swizzle = Swizzle(21);
    pub const SW_4KB_D_X: Swizzle = Swizzle(22);
    pub const SW_4KB_R_X: Swizzle = Swizzle(23);
    pub const SW_64KB_Z_X: Swizzle = Swizzle(24);
    pub const SW_64KB_S_X: Swizzle = Swizzle(25);
    pub const SW_64KB_D_X: Swizzle = Swizzle(26);
    pub const SW_64KB_R_X: Swizzle = Swizzle(27);

    /// log2 of the block size in bytes (0 for linear); `None` for modes
    /// GFX10 does not have.
    pub fn block_log2(self) -> Option<u32> {
        Some(match self.0 {
            0 => 0,
            1 | 2 => 8,
            5 | 6 | 21..=23 => 12,
            9 | 10 | 17 | 18 | 24..=27 => 16,
            _ => return None,
        })
    }

    fn standard(self) -> bool {
        matches!(self.0, 1 | 5 | 9 | 17 | 21 | 25)
    }

    fn display(self) -> bool {
        matches!(self.0, 2 | 6 | 10 | 18 | 22 | 26)
    }

    fn z_order(self) -> bool {
        self.0 == 24
    }

    /// Pipe and bank XOR modes (`_T`, `_X`): their addresses depend on the
    /// GPU's pipe configuration.
    pub fn xor(self) -> bool {
        self.0 >= 16
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Tex1d,
    Tex2d,
    Tex3d,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The description makes no texture (zero size, bad element size, a
    /// mode this dimension cannot use, too many mips).
    Invalid,
    /// A valid layout whose addressing is not implemented here.
    Unsupported,
    /// A buffer is smaller than the layout or the rows need.
    TooSmall,
}

/// One plane of a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Desc {
    pub dimension: Dimension,
    /// In texels.
    pub width: u32,
    pub height: u32,
    /// Depth of a 3D texture, else the array size.
    pub depth: u32,
    pub mips: u32,
    /// 1, 2, 4, 8 or 16.
    pub element_bytes: u32,
    /// Texels per element side: 1, or 4 for block compression.
    pub block: u32,
    pub samples: u32,
    pub swizzle: Swizzle,
}

/// Elements along one side of mip `mip`, as data and copies see it: texels
/// halve rounding down (to at least 1), then round up to whole elements.
fn dim(texels: u32, mip: u32, block: u32) -> u32 {
    (texels >> mip).max(1).div_ceil(block)
}

/// Elements along one side of mip `mip` for placement (padding, tail,
/// offsets): addrlib halves mip 0's elements rounding up, which can be one
/// more than [`dim`] for odd sizes.
fn padded_dim(texels: u32, mip: u32, block: u32) -> u32 {
    texels.max(1).div_ceil(block).div_ceil(1 << mip)
}

/// Where one mip lives inside a slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mip {
    /// Size in elements (depth 1 unless the texture is 3D).
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// Padded size in elements: whole blocks, or the tail's share of one.
    pub pitch: u32,
    pub rows: u32,
    pub depth_pitch: u32,
    /// Byte offset of its first block in the slice (0 in the tail).
    pub offset: u64,
    /// In the mip tail: byte offset inside the tail block and the element
    /// position the mip starts at.
    pub tail: Option<Tail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tail {
    pub offset: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub desc: Desc,
    /// Block dimensions in elements (linear: the pitch alignment, 1, 1).
    pub block: [u32; 3],
    /// 3D blocks span `block[2]` depth slices (GFX10 3D `S` and `D` modes).
    pub thick: bool,
    /// Array slices, depth slabs of `block[2]` slices (thick), or depth
    /// slices (thin and linear 3D).
    pub slices: u32,
    /// Bytes of one slice: its whole mip chain.
    pub slice_size: u64,
    pub size: u64,
    pub alignment: u64,
    /// The first mip in the tail; `mips.len()` without one.
    pub first_tail_mip: u32,
    pub mips: Vec<Mip>,
    /// Byte offsets inside a block of each element coordinate bit, per
    /// axis; empty for linear and unsupported modes.
    pattern: [Vec<u32>; 3],
}

/// Micro tile (256 bytes) patterns by log2 of the element size: for each
/// address bit, the element coordinate bit it takes (`x0`, `y1`, `z0`...),
/// `--` for the bits inside an element. Thin `S`, thin `D`, thick `S`
/// (also the `D` 3D modes). From addrlib's `GFX10_SW_256_S_RBPLUS`,
/// `GFX10_SW_256_D_RBPLUS` and `GFX10_SW_4K_S3_RBPLUS` patterns; the larger
/// blocks add bits Y, X (thin) or Y, X, Z (thick) in turn.
const MICRO: [[&[u8; 16]; 5]; 3] = [
    [
        b"x0x1x2x3y0y1y2y3",
        b"--x0x1x2y0y1y2x3",
        b"----x0x1y0y1y2x2",
        b"------x0y0y1x1x2",
        b"--------y0y1x0x1",
    ],
    [
        b"x0x1x2y1y0y2x3y3",
        b"--x0x1x2y0y1y2x3",
        b"----x0x1y0y1x2y2",
        b"------x0y0x1x2y1",
        b"--------x0y0x1y1",
    ],
    [
        b"x0x1z0y0z1y1x2z2",
        b"--x0z0y0z1y1x1z2",
        b"----x0y0z0y1x1z1",
        b"------x0z0y0x1z1",
        b"--------z0y0x0z1",
    ],
];

/// For each axis, the address bit each coordinate bit lands on.
fn pattern(kind: usize, element_log2: u32, block_log2: u32) -> [Vec<u32>; 3] {
    let mut axes: [Vec<u32>; 3] = Default::default();
    let micro = MICRO[kind][element_log2 as usize];
    for bit in 0..8u32 {
        let (axis, index) = (micro[2 * bit as usize], micro[2 * bit as usize + 1]);
        let axis = match axis {
            b'x' => 0,
            b'y' => 1,
            b'z' => 2,
            _ => continue,
        };
        let index = usize::from(index - b'0');
        let to = &mut axes[axis];
        if to.len() <= index {
            to.resize(index + 1, 0);
        }
        to[index] = bit;
    }
    let order: &[usize] = if kind == 2 { &[1, 0, 2] } else { &[1, 0] };
    for (bit, axis) in (8..block_log2).zip(order.iter().cycle()) {
        axes[*axis].push(bit);
    }
    axes
}

/// Byte offsets inside a block for coordinates 0..2^bits of one axis.
fn spread(bits: &[u32]) -> Vec<u32> {
    (0..1u32 << bits.len())
        .map(|c| {
            bits.iter()
                .enumerate()
                .map(|(i, &to)| ((c >> i) & 1) << to)
                .sum()
        })
        .collect()
}

const MAX_MIPS: u32 = 16;

/// D3D12_REQ_TEXTURE1D_U_DIMENSION / D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION.
/// Array and 3D limits are smaller. These bounds also keep layout arithmetic
/// within `u64` (and its `u32` steps), which unchecked title values could overflow.
const MAX_EXTENT: u32 = 1 << 14;
// D3D12_REQ_TEXTURE1D_ARRAY_AXIS_DIMENSION / D3D12_REQ_TEXTURE2D_ARRAY_AXIS_DIMENSION.
// D3D12_REQ_TEXTURE3D_U_V_OR_W_DIMENSION has the same 2048 limit.
const MAX_ARRAY_SIZE: u32 = 1 << 11;
const MAX_3D_EXTENT: u32 = 1 << 11;

/// 256-byte micro tile dimensions by log2 element size, 2D and 3D.
const BLOCK_256_2D: [[u32; 2]; 5] = [[16, 16], [16, 8], [8, 8], [8, 4], [4, 4]];
const BLOCK_256_3D: [[u32; 3]; 5] = [[8, 4, 8], [4, 4, 8], [4, 4, 4], [4, 2, 4], [2, 2, 4]];
const BLOCK_1K_3D: [[u32; 3]; 5] = [[16, 8, 8], [8, 8, 8], [8, 8, 4], [8, 4, 4], [4, 4, 4]];

impl Layout {
    pub fn new(desc: &Desc) -> Result<Layout, Error> {
        let d = *desc;
        let block_log2 = d.swizzle.block_log2().ok_or(Error::Invalid)?;
        let dimensions_valid = match d.dimension {
            Dimension::Tex1d => {
                (1..=MAX_EXTENT).contains(&d.width)
                    && d.height == 1
                    && (1..=MAX_ARRAY_SIZE).contains(&d.depth)
            }
            Dimension::Tex2d => {
                (1..=MAX_EXTENT).contains(&d.width)
                    && (1..=MAX_EXTENT).contains(&d.height)
                    && (1..=MAX_ARRAY_SIZE).contains(&d.depth)
            }
            Dimension::Tex3d => {
                (1..=MAX_3D_EXTENT).contains(&d.width)
                    && (1..=MAX_3D_EXTENT).contains(&d.height)
                    && (1..=MAX_3D_EXTENT).contains(&d.depth)
            }
        };
        let max_dimension = match d.dimension {
            Dimension::Tex1d => d.width,
            Dimension::Tex2d => d.width.max(d.height),
            Dimension::Tex3d => d.width.max(d.height).max(d.depth),
        };
        let max_mips = 32 - max_dimension.max(1).leading_zeros();
        let valid = dimensions_valid
            && (1..=MAX_MIPS).contains(&d.mips)
            && d.mips <= max_mips
            && d.element_bytes.is_power_of_two()
            && d.element_bytes <= 16
            && matches!(d.block, 1 | 4)
            && d.samples.is_power_of_two()
            && d.samples <= 8
            && (d.samples == 1
                || (d.block == 1
                    && d.dimension == Dimension::Tex2d
                    && d.mips == 1
                    && d.swizzle != Swizzle::LINEAR))
            && (d.dimension != Dimension::Tex3d
                || matches!(d.swizzle.0, 0 | 5 | 9 | 17 | 21 | 24..=27));
        if !valid {
            return Err(Error::Invalid);
        }
        if block_log2 == 0 {
            Ok(Layout::linear(d))
        } else {
            Ok(Layout::tiled(d, block_log2))
        }
    }

    /// `HwlComputeSurfaceInfoLinear`: rows aligned to 256 bytes, mips packed
    /// smallest first, a 3D texture's depth slices each hold the chain.
    fn linear(d: Desc) -> Layout {
        let bpe = u64::from(d.element_bytes);
        let align = 256 / d.element_bytes;
        let three_d = d.dimension == Dimension::Tex3d;
        let mut mips = vec![];
        let mut offset = 0;
        for i in (0..d.mips).rev() {
            let h = padded_dim(d.height, i, d.block);
            let pitch = padded_dim(d.width, i, d.block).next_multiple_of(align);
            mips.push(Mip {
                width: dim(d.width, i, d.block),
                height: dim(d.height, i, d.block),
                depth: if three_d { dim(d.depth, i, 1) } else { 1 },
                pitch,
                rows: h,
                depth_pitch: if three_d { d.depth } else { 1 },
                offset,
                tail: None,
            });
            offset += u64::from(pitch) * u64::from(h) * bpe;
        }
        mips.reverse();
        Layout {
            desc: d,
            block: [align, 1, 1],
            thick: false,
            slices: d.depth,
            slice_size: offset,
            size: offset * u64::from(d.depth),
            alignment: 256,
            first_tail_mip: d.mips,
            mips,
            pattern: Default::default(),
        }
    }

    fn tiled(d: Desc, block_log2: u32) -> Layout {
        let element_log2 = d.element_bytes.trailing_zeros();
        let bpe = u64::from(d.element_bytes);
        let block_bytes = 1u64 << block_log2;
        let thick = d.dimension == Dimension::Tex3d && (d.swizzle.standard() || d.swizzle.display());
        let block = if thick {
            // ComputeThickBlockDimension
            let amp = (block_log2 - 10) / 3;
            let rest = (block_log2 - 10) % 3;
            let b = BLOCK_1K_3D[element_log2 as usize];
            [b[0] << amp, b[1] << (amp + rest / 2), b[2] << (amp + u32::from(rest != 0))]
        } else {
            // ComputeThinBlockDimension
            let samples_log2 = d.samples.trailing_zeros();
            let elements_log2 = block_log2 - element_log2 - samples_log2;
            let wide = samples_log2 & 1 == 0 || block_log2 & 1 != 0;
            let w = (elements_log2 + u32::from(wide)) / 2;
            [1 << w, 1 << (elements_log2 - w), 1]
        };
        let slices = d.depth.next_multiple_of(block[2]);
        let three_d = d.dimension == Dimension::Tex3d;
        let depth_of = |i: u32| if three_d { dim(d.depth, i, 1) } else { 1 };
        // A thick mip occupies whole depth groups, also in the shared tail.
        // Its groups are separated by the stride of the entire chain (ABI-17,
        // from allan v44). Thin layouts store depth as slices.
        let depth_pitch = |i| if thick { depth_of(i).next_multiple_of(block[2]) } else { 1 };
        let (width, height) = (|i| dim(d.width, i, d.block), |i| dim(d.height, i, d.block));
        let padded = |i| (padded_dim(d.width, i, d.block), padded_dim(d.height, i, d.block));
        let mut mips = Vec::with_capacity(d.mips as usize);
        let mut first_tail_mip = d.mips;
        let mut slice_size = 0u64;
        if d.mips == 1 {
            mips.push(Mip {
                width: width(0),
                height: height(0),
                depth: depth_of(0),
                pitch: width(0).next_multiple_of(block[0]),
                rows: height(0).next_multiple_of(block[1]),
                depth_pitch: if three_d { slices } else { 1 },
                offset: 0,
                tail: None,
            });
            slice_size = u64::from(mips[0].pitch)
                * u64::from(mips[0].rows)
                * bpe
                * u64::from(d.samples);
        } else {
            // GetMipTailDim: the largest mip the tail takes.
            let mut tail_max = block;
            if thick {
                match block_log2 % 3 {
                    0 => tail_max[1] >>= 1,
                    1 => tail_max[0] >>= 1,
                    _ => tail_max[2] >>= 1,
                }
            } else {
                tail_max[0] >>= 1;
            }
            // GetMaxNumMipsInTail; 256-byte blocks have no tail
            // (`ComputeSurfaceInfoMicroTiled`).
            let effective = if thick {
                block_log2 - (block_log2 - 8) / 3
            } else {
                block_log2
            };
            let max_in_tail = match effective {
                8 => 0,
                9..=11 => 1 + (1 << (effective - 9)),
                _ => effective - 4,
            };
            // dsMipmapHtileFix: 8- and 16-bit depth enter the tail as 32-bit.
            let mut fixed = tail_max;
            if d.swizzle.z_order() && element_log2 <= 1 {
                let b = BLOCK_256_2D[element_log2 as usize];
                fixed[0] /= b[0] / BLOCK_256_2D[2][0];
                fixed[1] /= b[1] / BLOCK_256_2D[2][1];
            }
            let mut sizes = vec![];
            for i in 0..d.mips {
                let (w, h) = padded(i);
                if w <= fixed[0] && h <= fixed[1] && d.mips - i <= max_in_tail {
                    first_tail_mip = i;
                    slice_size += block_bytes / u64::from(block[2]);
                    break;
                }
                let pitch = w.next_multiple_of(block[0]);
                let rows = h.next_multiple_of(block[1]);
                let one = u64::from(pitch) * u64::from(rows) * bpe;
                slice_size += one;
                sizes.push(one * u64::from(block[2]));
                mips.push(Mip {
                    width: width(i),
                    height: height(i),
                    depth: depth_of(i),
                    pitch,
                    rows,
                    depth_pitch: depth_pitch(i),
                    offset: 0,
                    tail: None,
                });
            }
            // Standard mips from the smallest up, after the tail block.
            let mut offset = if first_tail_mip < d.mips {
                block_bytes
            } else {
                0
            };
            for i in (0..first_tail_mip as usize).rev() {
                mips[i].offset = offset;
                offset += sizes[i];
            }
            let micro = if thick {
                let b = BLOCK_256_3D[element_log2 as usize];
                [b[0], b[1]]
            } else {
                BLOCK_256_2D[element_log2 as usize]
            };
            let (mut pitch, mut rows) = (tail_max[0], tail_max[1]);
            for i in first_tail_mip..d.mips {
                let m = max_in_tail - 1 - (i - first_tail_mip);
                let offset = if m > 6 { 16 << m } else { m << 8 };
                // Address bits 8.. of the offset, odd ones x, even ones y.
                let bits = |from: u32| (0..6).map(|b| ((offset >> (from + 2 * b)) & 1) << b).sum();
                let (mut x, mut y): (u32, u32) = (bits(9), bits(8));
                if block_log2 & 1 != 0 {
                    std::mem::swap(&mut x, &mut y);
                    if element_log2 & 1 != 0 {
                        y = (y << 1) | (x & 1);
                        x >>= 1;
                    }
                }
                mips.push(Mip {
                    width: width(i),
                    height: height(i),
                    depth: depth_of(i),
                    pitch,
                    rows,
                    depth_pitch: depth_pitch(i),
                    offset: 0,
                    tail: Some(Tail {
                        offset,
                        x: x * micro[0],
                        y: y * micro[1],
                    }),
                });
                pitch = (pitch >> 1).max(micro[0]);
                rows = (rows >> 1).max(micro[1]);
            }
        }
        // Thick layouts store each depth slab's chain together.
        let slab = if thick { u64::from(block[2]) } else { 1 };
        let slice_size = slice_size * slab;
        let slices = slices / block[2];
        let addressable = !d.swizzle.xor() && d.samples == 1;
        let pattern = if addressable {
            let kind = if thick {
                2
            } else {
                usize::from(d.swizzle.display())
            };
            pattern(kind, element_log2, block_log2).map(|bits| spread(&bits))
        } else {
            Default::default()
        };
        Layout {
            desc: d,
            block,
            thick,
            slices,
            slice_size,
            size: slice_size * u64::from(slices),
            alignment: block_bytes,
            first_tail_mip,
            mips,
            pattern,
        }
    }

    /// Whether [`Layout::offset`] and the copies work for this layout:
    /// linear and the modes without pipe or bank XOR, single-sampled.
    ///
    /// shortcut: no addressing for the XOR modes (`_X`, `_T`) and MSAA;
    /// they need the GPU's pipe and bank configuration (Series X and S
    /// differ). Titles use them for render targets and depth, which the
    /// host renders; add them when a title copies into or out of one.
    pub fn addressable(&self) -> bool {
        self.desc.swizzle == Swizzle::LINEAR || !self.pattern[0].is_empty()
    }

    /// The slice and the depth inside it for `z` (an array slice or a 3D
    /// depth slice).
    fn split(&self, z: u32) -> (u32, u32) {
        if self.thick {
            (z / self.block[2], z % self.block[2])
        } else {
            (z, 0)
        }
    }

    /// Byte offset of element (`x`, `y`) of mip `mip` in array slice or
    /// depth slice `z`. Coordinates must lie inside the mip.
    pub fn offset(&self, mip: u32, x: u32, y: u32, z: u32) -> Result<u64, Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let depth = if self.desc.dimension == Dimension::Tex3d {
            m.depth
        } else {
            self.slices
        };
        let inside = x < m.width && y < m.height && z < depth;
        if !inside || !self.addressable() {
            return Err(if inside {
                Error::Unsupported
            } else {
                Error::Invalid
            });
        }
        let (slice, z) = self.split(z);
        let base = u64::from(slice) * self.slice_size + m.offset;
        if self.desc.swizzle == Swizzle::LINEAR {
            let row = u64::from(y) * u64::from(m.pitch) + u64::from(x);
            return Ok(base + row * u64::from(self.desc.element_bytes));
        }
        Ok(base + self.row(m, y, z) + self.column(m, x))
    }

    /// The part of an address that depends on the row (and depth in a
    /// thick block).
    fn row(&self, m: &Mip, y: u32, z: u32) -> u64 {
        let [bw, bh, _] = self.block;
        let log2 = self.alignment.trailing_zeros();
        // In the tail the pattern of the shifted position gives the mip's
        // offset inside the tail block.
        let y = y + m.tail.map_or(0, |t| t.y);
        let blocks = u64::from(y / bh) * u64::from(m.pitch / bw);
        (blocks << log2) + u64::from(self.pattern[1][(y % bh) as usize] | self.pattern[2][z as usize])
    }

    /// The part of an address that depends on the column.
    fn column(&self, m: &Mip, x: u32) -> u64 {
        let bw = self.block[0];
        let x = x + m.tail.map_or(0, |t| t.x);
        (u64::from(x / bw) << self.alignment.trailing_zeros())
            + u64::from(self.pattern[0][(x % bw) as usize])
    }

    /// Depth slices a subresource of mip `mip` covers: the mip's depth for
    /// 3D textures, else 1 (one array slice).
    pub fn subresource_depth(&self, mip: u32) -> u32 {
        self.mips.get(mip as usize).map_or(0, |m| m.depth)
    }

    /// The bytes from the texture's start that mip `first` and the smaller
    /// ones take: the smaller a mip, the nearer the start it lies, so a
    /// title that streams textures has memory for the smaller mips only and
    /// another texture right behind them. All of the layout where slices
    /// follow each other (each holds its whole chain).
    pub fn bytes_from(&self, first: u32) -> u64 {
        let whole = first == 0
            || self.slices != 1
            || self.thick
            || self.desc.dimension == Dimension::Tex3d
            || self.desc.samples != 1
            || first >= self.desc.mips;
        if whole {
            return self.size;
        }
        self.mips[first as usize..]
            .iter()
            .map(|m| match m.tail {
                Some(_) => self.alignment,
                None => m.offset + u64::from(m.pitch) * u64::from(m.rows) * u64::from(self.desc.element_bytes),
            })
            .max()
            .unwrap_or(self.size)
            .min(self.size)
    }

    /// Copies one subresource out of tiled memory (the whole texture,
    /// [`Layout::size`] bytes, or the [`Layout::bytes_from`] of the mip)
    /// into linear rows: mip `mip` of array slice
    /// `slice` (3D: every depth slice of the mip, `slice` 0). Rows are
    /// `row_pitch` bytes apart, depth slices `depth_pitch`.
    pub fn detile(
        &self,
        tiled: &[u8],
        mip: u32,
        slice: u32,
        linear: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk::<true>(tiled, linear, mip, slice, row_pitch, depth_pitch)
    }

    /// The reverse of [`Layout::detile`]: linear rows into tiled memory.
    pub fn tile(
        &self,
        tiled: &mut [u8],
        mip: u32,
        slice: u32,
        linear: &[u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk::<false>(linear, tiled, mip, slice, row_pitch, depth_pitch)
    }

    /// Copies contiguous runs in one direction between the two layouts.
    #[allow(clippy::too_many_arguments)]
    fn walk<const DETILE: bool>(
        &self,
        src: &[u8],
        dst: &mut [u8],
        mip: u32,
        slice: u32,
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let depth = m.depth;
        let first = if self.desc.dimension == Dimension::Tex3d {
            if slice != 0 {
                return Err(Error::Invalid);
            }
            0
        } else {
            slice
        };
        if first >= self.slices {
            return Err(Error::Invalid);
        }
        if !self.addressable() {
            return Err(Error::Unsupported);
        }
        let n = self.desc.element_bytes as usize;
        let bytes = m.width as usize * n;
        let slice_len = (m.height as usize - 1)
            .checked_mul(row_pitch)
            .and_then(|offset| offset.checked_add(bytes))
            .ok_or(Error::TooSmall)?;
        if row_pitch < bytes || (depth > 1 && depth_pitch < slice_len) {
            return Err(Error::TooSmall);
        }
        let need = (depth as usize - 1)
            .checked_mul(depth_pitch)
            .and_then(|offset| offset.checked_add(slice_len))
            .ok_or(Error::TooSmall)?;
        let (tiled_len, linear_len) = if DETILE {
            (src.len(), dst.len())
        } else {
            (dst.len(), src.len())
        };
        if tiled_len < self.bytes_from(mip) as usize || linear_len < need {
            return Err(Error::TooSmall);
        }
        #[cfg(target_arch = "x86_64")]
        if detile_avx2_enabled()
            // SAFETY: The opt-in also checks AVX2 support.
            && unsafe { self.try_walk_bcn_64kb::<DETILE>(src, dst, m, first, row_pitch) }.is_some()
        {
            return Ok(());
        }
        let linear = self.desc.swizzle == Swizzle::LINEAR;
        // The row and depth contribute one common base to every column, so
        // the same contiguous runs repeat on every row, including mip tails.
        let mut runs = Vec::new();
        if !linear {
            let mut first_linear = 0;
            let mut first_tiled = self.column(m, 0) as usize;
            for x in 1..m.width {
                let offset = self.column(m, x) as usize;
                let at = x as usize * n;
                if offset != first_tiled + (at - first_linear) {
                    runs.push((first_tiled, first_linear, at - first_linear));
                    first_tiled = offset;
                    first_linear = at;
                }
            }
            runs.push((first_tiled, first_linear, bytes - first_linear));
        }
        // A mip can end partway through the last run. Check the other runs
        // once so each row can copy them as fixed-size chunks.
        let (body, last) = runs.split_at(runs.len().saturating_sub(1));
        let chunk_size = body.first().map(|run| run.2).filter(|&size| {
            body.iter()
                .all(|&(offset, _, len)| len == size && offset.is_multiple_of(size))
        });
        for z in 0..depth {
            let (s, inner) = self.split(first + z);
            let base = u64::from(s) * self.slice_size + m.offset;
            if linear {
                for y in 0..m.height {
                    let linear_row = z as usize * depth_pitch + y as usize * row_pitch;
                    let tiled_row = base + u64::from(y) * u64::from(m.pitch) * n as u64;
                    copy_run::<DETILE>(src, dst, tiled_row as usize, linear_row, bytes);
                }
                continue;
            }
            let copy_rows = |dst: &mut [u8], rows: Range<u32>, linear_start| {
                let mut y = rows.start;
                if !body.is_empty() && matches!(chunk_size, Some(8 | 16 | 32)) {
                    while y + 4 <= rows.end {
                        let tiled_rows = [
                            (base + self.row(m, y, inner)) as usize,
                            (base + self.row(m, y + 1, inner)) as usize,
                            (base + self.row(m, y + 2, inner)) as usize,
                            (base + self.row(m, y + 3, inner)) as usize,
                        ];
                        let linear_base = linear_start + (y - rows.start) as usize * row_pitch;
                        let batched = match chunk_size {
                            Some(8) if tiled_rows.iter().all(|r| r.is_multiple_of(8)) => {
                                copy_runs_4::<8, DETILE>(src, dst, body, tiled_rows, linear_base, row_pitch);
                                true
                            }
                            Some(16) if tiled_rows.iter().all(|r| r.is_multiple_of(16)) => {
                                copy_runs_4::<16, DETILE>(src, dst, body, tiled_rows, linear_base, row_pitch);
                                true
                            }
                            Some(32) if tiled_rows.iter().all(|r| r.is_multiple_of(32)) => {
                                copy_runs_4::<32, DETILE>(src, dst, body, tiled_rows, linear_base, row_pitch);
                                true
                            }
                            _ => false,
                        };
                        if batched {
                            for (i, &tiled_row) in tiled_rows.iter().enumerate() {
                                copy_runs::<0, DETILE>(src, dst, last, tiled_row, linear_base + i * row_pitch);
                            }
                            y += 4;
                        } else {
                            break;
                        }
                    }
                }
                while y < rows.end {
                    let linear_row = linear_start + (y - rows.start) as usize * row_pitch;
                    let tiled_row = (base + self.row(m, y, inner)) as usize;
                    match chunk_size {
                        Some(8) if tiled_row.is_multiple_of(8) => {
                            copy_runs::<8, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(16) if tiled_row.is_multiple_of(16) => {
                            copy_runs::<16, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(32) if tiled_row.is_multiple_of(32) => {
                            copy_runs::<32, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        _ => copy_runs::<0, DETILE>(src, dst, body, tiled_row, linear_row),
                    }
                    copy_runs::<0, DETILE>(src, dst, last, tiled_row, linear_row);
                    y += 1;
                }
            };

            // Only large 2D mips outside the tail use helpers. Each band reuses
            // the same four-row copies as the serial path.
            if DETILE
                && self.desc.dimension == Dimension::Tex2d
                && depth == 1
                && m.tail.is_none()
                && m.height as usize >= PARALLEL_DETILE_MIN_BYTES.div_ceil(bytes)
            {
                let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
                let wanted = cpus.min(m.height.div_ceil(4) as usize).saturating_sub(1);
                if let Some(helpers) = DetileHelpers::take(&DETILE_HELPERS_IN_USE, wanted) {
                    if detile_in_bands(
                        &mut dst[..need],
                        m.height,
                        row_pitch,
                        helpers.count as u32 + 1,
                        |band, rows| copy_rows(band, rows, 0),
                    ) {
                        return Ok(());
                    }
                    // On thread creation failure, the scope joins the workers
                    // already spawned before the serial pass copies all rows.
                }
            }
            copy_rows(dst, 0..m.height, z as usize * depth_pitch);
        }
        Ok(())
    }

    // The narrow AVX2 frame stays out of the default four-row walk.
    #[cfg(target_arch = "x86_64")]
    #[inline(never)]
    #[target_feature(enable = "avx2")]
    unsafe fn try_walk_bcn_64kb<const DETILE: bool>(
        &self,
        src: &[u8],
        dst: &mut [u8],
        m: &Mip,
        slice: u32,
        row_pitch: usize,
    ) -> Option<()> {
        const TILE_BYTES: usize = 64 * 1024;
        const TILE_ROWS: usize = 64;

        if self.desc.dimension != Dimension::Tex2d
            || self.desc.block != 4
            || self.desc.samples != 1
            || self.alignment != TILE_BYTES as u64
            || self.thick
            || m.tail.is_some()
            || m.depth != 1
        {
            return None;
        }
        let (element_bytes, run_bytes) = match (self.desc.swizzle, self.desc.element_bytes) {
            (Swizzle::SW_64KB_S | Swizzle::SW_64KB_D, 8) => (8, 16),
            (Swizzle::SW_64KB_S, 16) => (16, 16),
            (Swizzle::SW_64KB_D, 16) => (16, 32),
            _ => return None,
        };
        let tile_width = TILE_BYTES / (TILE_ROWS * element_bytes);
        let [columns, rows, depth] = &self.pattern;
        if self.block != [tile_width as u32, TILE_ROWS as u32, 1]
            || columns.len() != tile_width
            || rows.len() != TILE_ROWS
            || depth.as_slice() != [0]
            || rows[1] as usize != run_bytes
        {
            return None;
        }

        // The last entry from spread() combines all address bits of its axis.
        let column_mask = columns[tile_width - 1] as usize;
        let row_mask = rows[TILE_ROWS - 1] as usize;
        if column_mask & row_mask != 0
            || (column_mask | row_mask) != TILE_BYTES - element_bytes
            || (run_bytes > element_bytes && columns[1] as usize != element_bytes)
        {
            return None;
        }

        let (width, height, pitch) = (m.width as usize, m.height as usize, m.pitch as usize);
        let row_bytes = width * element_bytes;
        if width == 0
            || height == 0
            || width > pitch
            || !pitch.is_multiple_of(tile_width)
            || row_pitch < row_bytes
        {
            return None;
        }
        let tiles_per_row = pitch / tile_width;
        let span = (height.div_ceil(TILE_ROWS) - 1)
            .checked_mul(tiles_per_row)?
            .checked_add(width.div_ceil(tile_width))?
            .checked_mul(TILE_BYTES)?;
        let tiled_start = u64::from(slice)
            .checked_mul(self.slice_size)?
            .checked_add(m.offset)? as usize;
        let tiled_range = tiled_start..tiled_start.checked_add(span)?;
        let linear_len = (height - 1).checked_mul(row_pitch)?.checked_add(row_bytes)?;
        let (src, dst) = if DETILE {
            (src.get(tiled_range)?, dst.get_mut(..linear_len)?)
        } else {
            (src.get(..linear_len)?, dst.get_mut(tiled_range)?)
        };

        // The private thin-tile pattern already has the column and row tables.
        // Its axes use disjoint bits. Within a run, the low column bits are
        // linear; y0 is the next bit, so an even row and its successor are
        // adjacent at each column run.
        for y in (0..height).step_by(2) {
            let tile_row = y / TILE_ROWS * tiles_per_row * TILE_BYTES;
            let row = rows[y % TILE_ROWS] as usize;
            let paired = y + 1 < height;
            for (tile_x, x) in (0..width).step_by(tile_width).enumerate() {
                let columns = &columns[..(width - x).min(tile_width)];
                let tiled = tile_row + tile_x * TILE_BYTES + row;
                let linear = y * row_pitch + x * element_bytes;
                let (from, to) = if DETILE { (tiled, linear) } else { (linear, tiled) };
                // SAFETY: The slices cover every visited tile and linear row.
                // The thin pattern keeps the runs within a tile, including the
                // adjacent row for even y (TILE_ROWS is even). The column
                // prefix and paired flag limit accesses at the right/bottom
                // edges. Source and destination are disjoint borrows, and the
                // caller checked AVX2.
                unsafe {
                    copy_bcn_tile_rows::<DETILE>(
                        src.as_ptr().add(from),
                        dst.as_mut_ptr().add(to),
                        columns,
                        element_bytes,
                        run_bytes,
                        row_pitch,
                        paired,
                    );
                }
            }
        }
        Some(())
    }
}

#[cfg(target_arch = "x86_64")]
fn parse_detile_avx2_switch(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        ["1", "true", "yes", "on"]
            .iter()
            .any(|setting| value.eq_ignore_ascii_case(setting))
    })
}

/// Enable 64 KiB BCn AVX2 copies with VICTORY_DETILE_AVX2=1. Default off.
#[cfg(target_arch = "x86_64")]
#[inline]
fn detile_avx2_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::arch::is_x86_feature_detected!("avx2")
            && parse_detile_avx2_switch(std::env::var("VICTORY_DETILE_AVX2").ok().as_deref())
    })
}

/// Copies the selected column prefix from one even tile row and, if present,
/// the following row. The caller bounds both buffers and supplies the starts
/// of the tiled/linear rows for the selected direction.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn copy_bcn_tile_rows<const DETILE: bool>(
    src: *const u8,
    dst: *mut u8,
    columns: &[u32],
    element_bytes: usize,
    run_bytes: usize,
    row_pitch: usize,
    paired: bool,
) {
    use std::arch::x86_64::*;

    let vector_elements = 32 / element_bytes;
    let packed = if paired {
        columns.len() / vector_elements * vector_elements
    } else {
        0
    };
    let run_elements = run_bytes / element_bytes;
    let transpose = run_bytes == 16;
    let mut linear = 0;
    // SAFETY: The caller guarantees disjoint buffers and bounds the tile and
    // active rows. Each loop iteration consumes exactly its column prefix.
    unsafe {
        for group in columns[..packed].chunks_exact(vector_elements) {
            let first = group[0] as usize;
            let second = if transpose {
                group[run_elements] as usize
            } else {
                first + 32
            };
            let next_row = linear + row_pitch;
            let (from0, from1, to0, to1) = if DETILE {
                (first, second, linear, next_row)
            } else {
                (linear, next_row, first, second)
            };
            let a = _mm256_loadu_si256(src.add(from0).cast());
            let b = _mm256_loadu_si256(src.add(from1).cast());
            let (a, b) = if transpose {
                (
                    _mm256_permute2x128_si256::<0x20>(a, b),
                    _mm256_permute2x128_si256::<0x31>(a, b),
                )
            } else {
                (a, b)
            };
            _mm256_storeu_si256(dst.add(to0).cast(), a);
            _mm256_storeu_si256(dst.add(to1).cast(), b);
            linear += 32;
        }

        for run in columns[packed..].chunks(run_elements) {
            let tiled = run[0] as usize;
            let len = run.len() * element_bytes;
            let (from, to, from_stride, to_stride) = if DETILE {
                (tiled, linear, run_bytes, row_pitch)
            } else {
                (linear, tiled, row_pitch, run_bytes)
            };
            std::ptr::copy_nonoverlapping(src.add(from), dst.add(to), len);
            if paired {
                std::ptr::copy_nonoverlapping(
                    src.add(from + from_stride),
                    dst.add(to + to_stride),
                    len,
                );
            }
            linear += len;
        }
    }
}

const PARALLEL_DETILE_MIN_BYTES: usize = 16 << 20;
const DETILE_HELPERS: usize = 3;
static DETILE_HELPERS_IN_USE: AtomicUsize = AtomicUsize::new(0);

/// Shared across simultaneous calls. The calling threads do part of the work.
struct DetileHelpers<'a> {
    busy: &'a AtomicUsize,
    count: usize,
}

impl<'a> DetileHelpers<'a> {
    fn take(busy: &'a AtomicUsize, wanted: usize) -> Option<Self> {
        let mut used = busy.load(Ordering::Relaxed);
        loop {
            let count = wanted.min(DETILE_HELPERS - used);
            if count == 0 {
                return None;
            }
            match busy.compare_exchange_weak(used, used + count, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Some(Self { busy, count }),
                Err(current) => used = current,
            }
        }
    }
}

impl Drop for DetileHelpers<'_> {
    fn drop(&mut self) {
        self.busy.fetch_sub(self.count, Ordering::Relaxed);
    }
}

/// The validated linear buffer supplies disjoint bands. Cut only between
/// four-row groups so the serial copy batches still start on the same rows.
fn detile_in_bands(
    dst: &mut [u8],
    height: u32,
    row_pitch: usize,
    workers: u32,
    copy: impl Fn(&mut [u8], Range<u32>) + Sync,
) -> bool {
    let groups = height.div_ceil(4);
    let copy = &copy;
    std::thread::scope(|scope| {
        let mut rest = dst;
        let mut first = 0;
        for worker in 1..workers {
            let end = (groups * worker / workers) * 4;
            let (band, tail) = rest.split_at_mut((end - first) as usize * row_pitch);
            let rows = first..end;
            if std::thread::Builder::new()
                .spawn_scoped(scope, move || copy(band, rows))
                .is_err()
            {
                return false;
            }
            rest = tail;
            first = end;
        }
        copy(rest, first..height);
        true
    })
}

fn copy_run<const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    tiled: usize,
    linear: usize,
    len: usize,
) {
    let (from, to) = if DETILE {
        (tiled, linear)
    } else {
        (linear, tiled)
    };
    dst[to..][..len].copy_from_slice(&src[from..][..len]);
}

/// A row of equal runs is contiguous in linear memory. Treat it as a
/// slice of arrays so only the tiled chunk needs a bounds check per copy.
/// Use the byte ranges for irregular runs and the last run of each row.
fn copy_runs<const N: usize, const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    runs: &[(usize, usize, usize)],
    tiled_row: usize,
    linear_row: usize,
) {
    if N == 0 {
        for &(tiled, linear, len) in runs {
            copy_run::<DETILE>(src, dst, tiled_row + tiled, linear_row + linear, len);
        }
    } else if DETILE {
        let tiled = src.as_chunks::<N>().0;
        let linear = dst[linear_row..][..runs.len() * N].as_chunks_mut::<N>().0;
        for (out, &(offset, ..)) in linear.iter_mut().zip(runs) {
            *out = tiled[(tiled_row + offset) / N];
        }
    } else {
        let tiled = dst.as_chunks_mut::<N>().0;
        let linear = src[linear_row..][..runs.len() * N].as_chunks::<N>().0;
        for (input, &(offset, ..)) in linear.iter().zip(runs) {
            tiled[(tiled_row + offset) / N] = *input;
        }
    }
}

/// Processes 4 rows per column run so neighboring rows inside the same
/// 256-byte micro-tile are transferred while hot in L1 cache.
fn copy_runs_4<const N: usize, const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    runs: &[(usize, usize, usize)],
    tiled_rows: [usize; 4],
    linear_base: usize,
    row_pitch: usize,
) {
    let row_bytes = runs.len() * N;
    let [t0, t1, t2, t3] = tiled_rows.map(|row| row / N);
    if DETILE {
        let tiled = src.as_chunks::<N>().0;
        let (r0, rest) = dst[linear_base..].split_at_mut(row_pitch);
        let (r1, rest) = rest.split_at_mut(row_pitch);
        let (r2, r3) = rest.split_at_mut(row_pitch);
        let o0 = r0[..row_bytes].as_chunks_mut::<N>().0;
        let o1 = r1[..row_bytes].as_chunks_mut::<N>().0;
        let o2 = r2[..row_bytes].as_chunks_mut::<N>().0;
        let o3 = r3[..row_bytes].as_chunks_mut::<N>().0;
        for (i, &(offset, ..)) in runs.iter().enumerate() {
            let col = offset / N;
            o0[i] = tiled[t0 + col];
            o1[i] = tiled[t1 + col];
            o2[i] = tiled[t2 + col];
            o3[i] = tiled[t3 + col];
        }
    } else {
        let tiled = dst.as_chunks_mut::<N>().0;
        let i0 = src[linear_base..][..row_bytes].as_chunks::<N>().0;
        let i1 = src[linear_base + row_pitch..][..row_bytes].as_chunks::<N>().0;
        let i2 = src[linear_base + 2 * row_pitch..][..row_bytes].as_chunks::<N>().0;
        let i3 = src[linear_base + 3 * row_pitch..][..row_bytes].as_chunks::<N>().0;
        for (i, &(offset, ..)) in runs.iter().enumerate() {
            let col = offset / N;
            tiled[t0 + col] = i0[i];
            tiled[t1 + col] = i1[i];
            tiled[t2 + col] = i2[i];
            tiled[t3 + col] = i3[i];
        }
    }
}

/// What a DXGI format stores per element: bytes, texels per element side
/// (4 for block compression), and whether its stencil is a second plane
/// (the GPU keeps depth and stencil apart).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub bytes: u32,
    pub block: u32,
    pub stencil: bool,
}

/// By DXGI format number. `None` for 96-bit, 1-bit, packed 4:2:2 and video
/// formats.
///
/// shortcut: those formats have no layout here; add them when a title uses
/// one.
pub fn format(dxgi: u32) -> Option<Format> {
    let (bytes, block, stencil) = match dxgi {
        1..=4 => (16, 1, false),
        9..=18 => (8, 1, false),
        19..=22 | 44..=47 => (4, 1, true),
        23..=43 | 67 | 87..=93 | 116 | 117 => (4, 1, false),
        48..=59 | 85 | 86 | 115 => (2, 1, false),
        118..=120 => (2, 1, true),
        60..=65 => (1, 1, false),
        70..=72 | 79..=81 => (8, 4, false),
        73..=78 | 82..=84 | 94..=99 => (16, 4, false),
        _ => return None,
    };
    Some(Format {
        bytes,
        block,
        stencil,
    })
}

/// A texture as the console allocates it: a D3D12-style description with
/// a swizzle mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureDesc {
    pub dimension: Dimension,
    /// In texels.
    pub width: u32,
    pub height: u32,
    /// Depth of a 3D texture, else the array size.
    pub depth_or_array: u32,
    /// 0: the full chain.
    pub mips: u32,
    /// DXGI format number.
    pub format: u32,
    pub samples: u32,
    pub swizzle: Swizzle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plane {
    /// From the start of the texture.
    pub offset: u64,
    pub stencil: bool,
    pub layout: Layout,
}

/// Every data plane of a texture (depth, then stencil), placed one after
/// the other.
///
/// shortcut: no compression metadata planes (HTILE, CMASK, FMASK, DCC);
/// the console adds them to render targets and depth buffers unless the
/// description denies them, so those are smaller here than on the console.
/// The host GPU renders them, so nothing reads that memory; add the planes
/// if a title sizes a pool from console sizes and runs out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub planes: Vec<Plane>,
    pub size: u64,
    pub alignment: u64,
}

impl Texture {
    pub fn new(desc: &TextureDesc) -> Result<Texture, Error> {
        let f = format(desc.format).ok_or(Error::Invalid)?;
        let depth3d = if desc.dimension == Dimension::Tex3d {
            desc.depth_or_array
        } else {
            1
        };
        let mips = match desc.mips {
            0 => 32 - desc.width.max(desc.height).max(depth3d).max(1).leading_zeros(),
            n => n,
        };
        let plane = |bytes| Desc {
            dimension: desc.dimension,
            width: desc.width,
            height: desc.height,
            depth: desc.depth_or_array,
            mips,
            element_bytes: bytes,
            block: f.block,
            samples: desc.samples.max(1),
            swizzle: desc.swizzle,
        };
        let mut planes = vec![Plane {
            offset: 0,
            stencil: false,
            layout: Layout::new(&plane(f.bytes))?,
        }];
        if f.stencil {
            let layout = Layout::new(&plane(1))?;
            let offset = planes[0].layout.size.next_multiple_of(layout.alignment);
            planes.push(Plane {
                offset,
                stencil: true,
                layout,
            });
        }
        let last = &planes[planes.len() - 1];
        let size = last.offset + last.layout.size;
        let alignment = planes.iter().map(|p| p.layout.alignment).max().unwrap_or(1);
        Ok(Texture {
            planes,
            size,
            alignment,
        })
    }
}

#[cfg(test)]
mod four_row_walk_tests {
    use super::*;

    #[test]
    fn parallel_detile_shares_helper_budget_and_splits_disjoint_bands() {
        let busy = AtomicUsize::new(0);
        let first = DetileHelpers::take(&busy, 2).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let second = DetileHelpers::take(&busy, 3).unwrap();
                assert_eq!(second.count, 1);
                assert!(DetileHelpers::take(&busy, 1).is_none());

                let caller = std::thread::current().id();
                let helpers_seen = AtomicUsize::new(0);
                let mut output = [0xA5; 13 * 7];
                assert!(detile_in_bands(
                    &mut output, 13, 7, 1 + second.count as u32, |band, rows| {
                        if std::thread::current().id() != caller {
                            helpers_seen.fetch_add(1, Ordering::Relaxed);
                        }
                        assert_eq!(band.len() / 7, rows.len());
                        for (row, bytes) in rows.zip(band.chunks_exact_mut(7)) {
                            bytes[..3].fill(row as u8);
                        }
                    },
                ));
                assert_eq!(helpers_seen.load(Ordering::Relaxed), 1);
                for (row, bytes) in output.chunks_exact(7).enumerate() {
                    assert_eq!(bytes[..3], [row as u8; 3]);
                    assert_eq!(bytes[3..], [0xA5; 4]);
                }
            });
        });
        assert_eq!(busy.load(Ordering::Relaxed), 2);
        drop(first);
        assert_eq!(busy.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn large_detiles_match_element_offsets_under_concurrent_load() {
        let (width, height) = (2053u32, 2051u32);
        let layout = Layout::new(&Desc {
            dimension: Dimension::Tex2d,
            width,
            height,
            depth: 2,
            mips: 1,
            element_bytes: 4,
            block: 1,
            samples: 1,
            swizzle: Swizzle::SW_64KB_D,
        })
        .unwrap();
        let row_bytes = width as usize * 4;
        assert!(row_bytes * height as usize >= PARALLEL_DETILE_MIN_BYTES);
        let row_pitch = row_bytes + 13;
        let need = (height as usize - 1) * row_pitch + row_bytes;
        let mut tiled = vec![0; layout.size as usize];
        let mut expected = vec![0xA5; need + 9];
        for y in 0..height {
            for x in 0..width {
                let sample = (y * width + x).wrapping_mul(0x9E37_79B1).to_le_bytes();
                let offset = layout.offset(0, x, y, 1).unwrap() as usize;
                tiled[offset..offset + 4].copy_from_slice(&sample);
                let at = 1 + y as usize * row_pitch + x as usize * 4;
                expected[at..at + 4].copy_from_slice(&sample);
            }
        }

        let start = std::sync::Barrier::new(3);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    let mut out = vec![0xA5; expected.len()];
                    start.wait();
                    layout.detile(&tiled, 0, 1, &mut out[1..], row_pitch, 0).unwrap();
                    assert!(out == expected, "detile changed a sample or padding");
                });
            }
        });
        let mut short = vec![0xA5; need - 1];
        assert_eq!(layout.detile(&tiled, 0, 1, &mut short, row_pitch, 0), Err(Error::TooSmall));
        assert!(short.iter().all(|&b| b == 0xA5));
    }

    #[test]
    fn four_row_tile_and_detile_match_element_offsets_exactly() {
        let cases = [
            // (dim, width, height, depth, elem_bytes, block, swizzle)
            (Dimension::Tex2d, 64, 64, 1, 4, 1, Swizzle::SW_64KB_D),
            (Dimension::Tex2d, 73, 19, 1, 4, 1, Swizzle::SW_64KB_D),
            (Dimension::Tex2d, 128, 37, 1, 16, 4, Swizzle::SW_64KB_S),
            (Dimension::Tex2d, 64, 21, 1, 8, 4, Swizzle::SW_4KB_S),
            (Dimension::Tex2d, 40, 15, 1, 1, 1, Swizzle::SW_4KB_D),
            (Dimension::Tex2d, 36, 17, 1, 4, 1, Swizzle::SW_256B_D),
            (Dimension::Tex3d, 32, 13, 3, 4, 1, Swizzle::SW_64KB_S),
        ];
        for (dimension, width, height, depth, element_bytes, block, swizzle) in cases {
            let layout = Layout::new(&Desc {
                dimension,
                width,
                height,
                depth,
                mips: 1,
                element_bytes,
                block,
                samples: 1,
                swizzle,
            })
            .unwrap();
            let m = &layout.mips[0];
            let n = element_bytes as usize;
            let row_pitch = (m.width as usize * n + 32).next_multiple_of(16);
            let depth_pitch = row_pitch * m.height as usize + 64;
            let linear_len = depth_pitch * m.depth as usize;
            let mut linear_in = vec![0u8; linear_len];
            for (idx, b) in linear_in.iter_mut().enumerate() {
                *b = ((idx * 37 + 11) & 0xFF) as u8;
            }
            let mut tiled = vec![0x5Au8; layout.size as usize];
            layout.tile(&mut tiled, 0, 0, &linear_in, row_pitch, depth_pitch).unwrap();

            // Verify every element in tiled memory matches Layout::offset.
            for z in 0..m.depth {
                for y in 0..m.height {
                    for x in 0..m.width {
                        let expected_off = layout.offset(0, x, y, z).unwrap() as usize;
                        let lin_off = z as usize * depth_pitch + y as usize * row_pitch + x as usize * n;
                        assert_eq!(
                            &tiled[expected_off..expected_off + n],
                            &linear_in[lin_off..lin_off + n],
                            "tile mismatch at ({x},{y},{z}) for {width}x{height}x{depth} swizzle={swizzle:?}"
                        );
                    }
                }
            }

            let mut linear_out = vec![0xA5u8; linear_len];
            layout.detile(&tiled, 0, 0, &mut linear_out, row_pitch, depth_pitch).unwrap();
            for z in 0..m.depth {
                for y in 0..m.height {
                    let row_start = z as usize * depth_pitch + y as usize * row_pitch;
                    let row_bytes = m.width as usize * n;
                    assert_eq!(
                        &linear_out[row_start..row_start + row_bytes],
                        &linear_in[row_start..row_start + row_bytes],
                        "detile mismatch at row ({y},{z}) for {width}x{height}x{depth} swizzle={swizzle:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn multisampling_requires_an_uncompressed_tiled_surface() {
    let desc = Desc {
        dimension: Dimension::Tex2d,
        width: 64,
        height: 32,
        depth: 1,
        mips: 1,
        samples: 4,
        swizzle: Swizzle::SW_64KB_R_X,
        element_bytes: 4,
        block: 1,
    };
    assert!(Layout::new(&desc).is_ok());
    assert_eq!(
        Layout::new(&Desc {
            swizzle: Swizzle::LINEAR,
            ..desc
        }),
        Err(Error::Invalid)
    );
    assert_eq!(
        Layout::new(&Desc {
            block: 4,
            element_bytes: 8,
            ..desc
        }),
        Err(Error::Invalid)
    );
}

#[cfg(all(test, target_arch = "x86_64"))]
mod bcn_walk_tests {
    use super::*;

    #[test]
    fn avx2_switch_is_opt_in() {
        assert!(!parse_detile_avx2_switch(None));
        for value in ["", "0", "false", "no", "off", "2"] {
            assert!(!parse_detile_avx2_switch(Some(value)));
        }
        for value in ["1", " true ", "YES", "On"] {
            assert!(parse_detile_avx2_switch(Some(value)));
        }
        assert_eq!(
            detile_avx2_enabled(),
            std::arch::is_x86_feature_detected!("avx2")
                && parse_detile_avx2_switch(std::env::var("VICTORY_DETILE_AVX2").ok().as_deref())
        );
    }

    #[test]
    fn bcn_tile_and_detile_match_offsets_and_keep_padding() {
        let avx2 = std::arch::is_x86_feature_detected!("avx2");
        let cases = [
            // Width, height, array size, total mips, mip, array slice, fast path.
            (1, 1, 1, 1, 0, 0, true),
            (1024, 512, 1, 1, 0, 0, true),
            (1027, 529, 2, 1, 0, 1, true),
            (1235, 1069, 1, 7, 1, 0, true),
            (517, 303, 1, 7, 6, 0, false),
        ];
        for swizzle in [Swizzle::SW_64KB_S, Swizzle::SW_64KB_D] {
            for element_bytes in [8, 16] {
                for (width, height, depth, mips, mip, slice, use_fast) in cases {
                    let layout = Layout::new(&Desc {
                        dimension: Dimension::Tex2d,
                        width,
                        height,
                        depth,
                        mips,
                        element_bytes,
                        block: 4,
                        samples: 1,
                        swizzle,
                    })
                    .unwrap();
                    let m = &layout.mips[mip as usize];
                    let n = element_bytes as usize;
                    let row_bytes = m.width as usize * n;
                    let row_pitch = if width == 1024 { row_bytes } else { row_bytes + 13 };
                    let linear_len = (m.height as usize - 1) * row_pitch + row_bytes;
                    let tiled_len = layout.bytes_from(mip) as usize;
                    let fill = |at: usize| ((at * 37) ^ (at >> 8) ^ (at >> 16)) as u8;
                    let linear: Vec<_> = (0..linear_len + 1).map(fill).collect();
                    let mut expected_tile = vec![0x5a; tiled_len + 1];
                    let mut expected_linear = vec![0xa5; linear_len + 1];

                    for y in 0..m.height {
                        for x in 0..m.width {
                            let tiled = 1 + layout.offset(mip, x, y, slice).unwrap() as usize;
                            let row = 1 + y as usize * row_pitch + x as usize * n;
                            expected_tile[tiled..tiled + n].copy_from_slice(&linear[row..row + n]);
                            expected_linear[row..row + n].copy_from_slice(&linear[row..row + n]);
                        }
                    }

                    let case = (swizzle, element_bytes, width, height, mip, slice);
                    let mut tiled = vec![0x5a; tiled_len + 1];
                    let mut detiled = vec![0xa5; linear_len + 1];
                    if avx2 {
                        // SAFETY: AVX2 was detected. Force the path irrespective of the switch.
                        let (tile, detile) = unsafe {
                            (
                                layout.try_walk_bcn_64kb::<false>(
                                    &linear[1..],
                                    &mut tiled[1..],
                                    m,
                                    slice,
                                    row_pitch,
                                ),
                                layout.try_walk_bcn_64kb::<true>(
                                    &expected_tile[1..],
                                    &mut detiled[1..],
                                    m,
                                    slice,
                                    row_pitch,
                                ),
                            )
                        };
                        assert_eq!(tile.is_some(), use_fast, "{case:?}");
                        assert_eq!(detile.is_some(), use_fast, "{case:?}");
                        if use_fast {
                            assert_eq!(tiled, expected_tile, "AVX2 tile {case:?}");
                            assert_eq!(detiled, expected_linear, "AVX2 detile {case:?}");
                            tiled.fill(0x5a);
                            detiled.fill(0xa5);
                        }
                    }

                    layout
                        .tile(&mut tiled[1..], mip, slice, &linear[1..], row_pitch, 0)
                        .unwrap();
                    assert_eq!(tiled, expected_tile, "tile {case:?}");
                    layout
                        .detile(&tiled[1..], mip, slice, &mut detiled[1..], row_pitch, 0)
                        .unwrap();
                    assert_eq!(detiled, expected_linear, "detile {case:?}");
                    assert_eq!(
                        layout.detile(&tiled[1..], mip, slice, &mut detiled[2..], row_pitch, 0),
                        Err(Error::TooSmall),
                        "{case:?}"
                    );
                }
            }
        }
    }
}
