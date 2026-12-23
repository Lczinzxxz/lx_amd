//! BCPack: lossless packing of BC1-BC7 block streams, as the console's
//! DirectStorage hardware unpacks them. Decode only; BC2 is left out (no
//! title data uses it).
//!
//! A packed stream has no header. It is 12 or 16 interleaved rANS *lanes*;
//! each lane is a run of fragments (header byte, length, payload) coded with
//! one of 128 static models, and a fixed schedule decides which lane takes
//! the next input byte. The lanes' symbols form one record per block: two
//! back references (to one of the last 256 blocks, or to a per-format
//! dictionary that stands in for blocks -1 to -255) and the residuals of the
//! endpoints and indices against them. The models, the index rank tables,
//! the BC7 control codes and the dictionaries are constants of the format,
//! kept in `bcpack-tables.bin` beside this file ([`Tables::builtin`]).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BCPack: {}", self.0)
    }
}

impl std::error::Error for Error {}

const MODELS: usize = 128;
const BUCKETS: usize = 9;
const HISTORY: usize = 256;
const DICTIONARY: usize = 255;
/// rANS: decode while the state is above this, read while below.
const LOW: u32 = 1 << 24;
/// Input bytes per schedule round.
const ROUND_BYTES: usize = 8;
const STUCK: Error = Error("the stream ends early or is corrupt");

#[cfg(target_arch = "x86_64")]
mod avx2;

/// The tables larp ships with (see [`Tables::parse`]).
const BUILTIN: &[u8] = include_bytes!("bcpack-tables.bin");

/// What decides this decoder's output: its source and its tables. The
/// storage module's store of decoded results is valid only for the decoder
/// that filled it, and is emptied when either changes.
pub const IDENTITY: [&[u8]; 3] = [
    include_bytes!("bcpack.rs"),
    include_bytes!("bcpack/avx2.rs"),
    BUILTIN,
];

/// Bytes of the table file (see [`Tables::parse`]).
pub const TABLES_SIZE: usize = MODELS * BUCKETS * 2
    + 256
    + 64
    + 256
    + 64
    + 64
    + 512 * 2
    + DICTIONARY * (6 + 16 + 8 + 32 + 2 + 16 + 4 + 32 + 25 + 33 + 50 + 66);

/// Endpoints and indices of BC1, BC3, BC4 and BC5: small unsigned values,
/// summed per element modulo the element's width.
#[derive(Clone, Copy, Default)]
struct Plain {
    ep: [u8; 8],
    ix: [u8; 32],
}

#[derive(Clone, Copy, Default)]
struct Bc6Ep {
    /// Endpoint 0 R G B, then endpoints 1-3, left-aligned and biased.
    e: [[u16; 3]; 4],
}

#[derive(Clone, Copy, Default)]
struct Bc6Ix {
    mode: u8,
    ix: [i16; 16],
}

#[derive(Clone, Copy, Default)]
struct Bc7Ep {
    ctrl: u16,
    /// Per subset: R0 R1 G0 G1 B0 B1 A0 A1, left-aligned.
    rows: [[u16; 8]; 3],
}

#[derive(Clone, Copy, Default)]
struct Bc7Ix {
    bits: [u8; 2],
    ix: [[i16; 16]; 2],
}

/// The format's constant tables.
pub struct Tables {
    freq: [[u32; BUCKETS]; MODELS],
    /// Each bucket's first slot; 65536 past the model's last, and one more
    /// 65536 at the end so a bucket always has a next start.
    start: [[u32; BUCKETS + 1]; MODELS],
    /// Per model, the bucket of the first slot of each 256-slot window: the
    /// search for a slot's bucket starts there and seldom moves on.
    bucket: Box<[[u8; 256]; MODELS]>,
    /// ceil(2^32 / freq): exact division for the offsets inside a bucket.
    recip: [[u64; BUCKETS]; MODELS],
    rank1: [u8; 256],
    rank3a: [u8; 64],
    rank3c: [u8; 256],
    rank4: [u8; 64],
    rank5: [u8; 64],
    ctrl7: [u16; 512],
    bc1: Vec<Plain>,
    bc3: Vec<Plain>,
    bc4: Vec<Plain>,
    bc5: Vec<Plain>,
    bc6: Vec<(Bc6Ep, Bc6Ix)>,
    bc7: Vec<(Bc7Ep, Bc7Ix)>,
    /// Per control code, how its blocks are laid out.
    bc7_pack: Vec<Bc7Pack>,
    /// Per mode, the same for BC6H.
    bc6_pack: Vec<Bc6Pack>,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (head, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(Error("table file ends early"))?;
        self.0 = rest;
        Ok(*head)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }
}

impl Tables {
    /// The tables larp ships with.
    pub fn builtin() -> Result<Tables, Error> {
        Tables::parse(BUILTIN)
    }

    /// Reads the table file: 128 x 9 u16 model frequencies (per bucket, the
    /// frequency of each of its symbols), the rank tables (BC1 256 B, BC3
    /// alpha 64 B and colour 256 B, BC4 64 B, BC5 64 B), 512 u16 BC7 control
    /// words, then 255 dictionary entries per format in format order: BC1
    /// 6 + 16 B, BC3 8 + 32 B, BC4 2 + 16 B, BC5 4 + 32 B, BC6H (u8 mode,
    /// 12 u16, u8 mode, 16 i16), BC7 (u16 control, 24 u16, 2 u8, 32 i16).
    /// Little-endian, no padding. Every model must tile 65536.
    pub fn parse(bytes: &[u8]) -> Result<Tables, Error> {
        Tables::parse_with(bytes, old_bc7_reading())
    }

    /// [`Tables::parse`], with the BC7 dictionary's indices read as before
    /// the fix when `old_bc7` is set (see [`old_bc7_reading`]).
    pub fn parse_with(bytes: &[u8], old_bc7: bool) -> Result<Tables, Error> {
        if bytes.len() != TABLES_SIZE {
            return Err(Error("table file has the wrong size"));
        }
        let mut r = Reader(bytes);
        let mut freq = [[0u32; BUCKETS]; MODELS];
        let mut start = [[0u32; BUCKETS + 1]; MODELS];
        let mut bucket = Box::new([[0u8; 256]; MODELS]);
        let mut recip = [[0u64; BUCKETS]; MODELS];
        for m in 0..MODELS {
            for f in &mut freq[m] {
                *f = u32::from(r.u16()?);
            }
            // Model 16 g + shape has g + 2 buckets; bucket b > 0 holds 2^(b-1) symbols.
            let used = m / 16 + 2;
            let mut at = 0u32;
            for b in 0..used {
                if freq[m][b] == 0 {
                    return Err(Error("a model has an empty bucket"));
                }
                start[m][b] = at;
                recip[m][b] = (1u64 << 32).div_ceil(u64::from(freq[m][b]));
                at += freq[m][b] << b.saturating_sub(1);
            }
            if at != 1 << 16 {
                return Err(Error("a model does not tile 65536"));
            }
            start[m][used..].fill(1 << 16);
            for (window, b) in bucket[m].iter_mut().enumerate() {
                let first = (window as u32) << 8;
                *b = start[m][1..].iter().filter(|&&s| s <= first).count() as u8;
            }
        }
        let rank1 = r.bytes()?;
        let rank3a = r.bytes()?;
        let rank3c = r.bytes()?;
        let rank4 = r.bytes()?;
        let rank5 = r.bytes()?;
        let mut ctrl7 = [0u16; 512];
        for c in &mut ctrl7 {
            *c = r.u16()?;
        }
        let mut plain = |ep: usize, ix: usize| -> Result<Vec<Plain>, Error> {
            (0..DICTIONARY)
                .map(|_| -> Result<Plain, Error> {
                    let mut p = Plain::default();
                    for v in &mut p.ep[..ep] {
                        *v = r.u8()?;
                    }
                    for v in &mut p.ix[..ix] {
                        *v = r.u8()?;
                    }
                    Ok(p)
                })
                .collect()
        };
        let bc1 = plain(6, 16)?;
        let bc3 = plain(8, 32)?;
        let bc4 = plain(2, 16)?;
        let bc5 = plain(4, 32)?;
        let bc6 = (0..DICTIONARY)
            .map(|_| -> Result<(Bc6Ep, Bc6Ix), Error> {
                // The endpoint entry's mode byte plays no part in decoding.
                let _ = r.u8()?;
                let mut ep = Bc6Ep::default();
                for v in ep.e.as_flattened_mut() {
                    *v = r.u16()?;
                }
                let mut ix = Bc6Ix {
                    mode: r.u8()?,
                    ..Default::default()
                };
                for v in &mut ix.ix {
                    *v = r.u16()? as i16;
                }
                Ok((ep, ix))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let bc7 = (0..DICTIONARY)
            .map(|_| -> Result<(Bc7Ep, Bc7Ix), Error> {
                let mut ep = Bc7Ep {
                    ctrl: r.u16()?,
                    ..Default::default()
                };
                for v in ep.rows.as_flattened_mut() {
                    *v = r.u16()?;
                }
                let mut ix = Bc7Ix {
                    bits: [r.u8()?, r.u8()?],
                    ..Default::default()
                };
                // The 32 index slots follow the widths. The first word holds
                // the widths again in all entries but the first, yet the
                // console's decoder (GDK BCPack.dll, compared byte for byte on
                // the title's streams) takes it as pixel 0's index: read the
                // old way, the stored indices land one pixel early and BC7
                // blocks built from the dictionary come out wrong. The last
                // word spills into set 1, which no entry uses (0 bits).
                if old_bc7 {
                    // The reading before the fix: skip the word, 31 indices.
                    let _ = r.u16()?;
                    for v in &mut ix.ix.as_flattened_mut()[..31] {
                        *v = r.u16()? as i16;
                    }
                } else {
                    for v in ix.ix.as_flattened_mut() {
                        *v = r.u16()? as i16;
                    }
                }
                Ok((ep, ix))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Tables {
            bc7_pack: ctrl7.iter().map(|&c| Bc7Pack::new(c)).collect(),
            bc6_pack: (0..BC6_CODE.len()).map(Bc6Pack::new).collect(),
            freq,
            start,
            bucket,
            recip,
            rank1,
            rank3a,
            rank3c,
            rank4,
            rank5,
            ctrl7,
            bc1,
            bc3,
            bc4,
            bc5,
            bc6,
            bc7,
        })
    }
}

/// `LARP_BCPACK_OLD_BC7=1`: read the BC7 dictionary's indices as before the
/// fix (skip the word after the widths, 31 indices), for an A/B. Off by
/// default: that reading differs from the console's decoder.
pub fn old_bc7_reading() -> bool {
    std::env::var_os("LARP_BCPACK_OLD_BC7").is_some_and(|v| v == "1")
}

/// Unpacks `src` (BC number `bc`, 1 and 3-7) into `dst`, whose length gives
/// the block count. The stream carries no size: bytes after the last one the
/// lanes need are ignored, a stream that runs out is an error.
pub fn decode(bc: u8, src: &[u8], dst: &mut [u8], tables: &Tables) -> Result<(), Error> {
    decode_with(bc, src, dst, tables, decoder())
}

/// [`decode`] with the selected lane scheduler and the existing block packers.
fn decode_with(
    bc: u8,
    src: &[u8],
    dst: &mut [u8],
    tables: &Tables,
    path: Decoder,
) -> Result<(), Error> {
    let block = match bc {
        1 | 4 => 8,
        3 | 5 | 6 | 7 => 16,
        _ => return Err(Error("unsupported BC format")),
    };
    if dst.is_empty() || !dst.len().is_multiple_of(block) {
        return Err(Error("destination is not a whole number of blocks"));
    }
    let blocks = dst.len() / block;
    let (widths, per) = lane_layout(bc);
    let stride = widths.len() * per;
    let record_len = blocks
        .checked_mul(stride)
        .filter(|&len| len <= isize::MAX as usize)
        .ok_or(Error("record buffer is too large"))?;
    let mut records = vec![0u8; record_len];
    lanes(tables, widths, per, blocks, src, &mut records, path)?;
    #[cfg(target_arch = "x86_64")]
    if path != Decoder::Scalar {
        // SAFETY: both SIMD paths require AVX2, SSE4.1 and SSSE3.
        return unsafe { x86::blocks(bc, &records, stride, dst, block, tables) };
    }
    let records = records.chunks_exact(stride);
    let out = dst.chunks_exact_mut(block);
    let t = tables;
    match bc {
        1 => plain(records, out, &t.bc1, &BC1, |s| bc1_residual(t, s), bc1_pack),
        3 => plain(records, out, &t.bc3, &BC3, |s| bc3_residual(t, s), bc3_pack),
        4 => plain(records, out, &t.bc4, &BC4, |s| bc4_residual(t, s), bc4_pack),
        5 => plain(records, out, &t.bc5, &BC5, |s| bc5_residual(t, s), bc5_pack),
        6 => bc6(records, out, &t.bc6),
        _ => bc7(records, out, t),
    }
}

fn lane_layout(bc: u8) -> (&'static [u8], usize) {
    match bc {
        1 => (&[7, 7, 4, 5, 4, 4, 5, 4, 7, 7, 7, 7], 1),
        3 => (&[3, 3, 7, 5, 5, 5, 5, 4, 5, 4, 7, 7], 2),
        4 => (&[7, 7, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5], 1),
        5 => (&[3, 3, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5], 2),
        6 => (&[3, 3, 7, 7, 7, 4, 4, 4, 5, 5, 5, 7, 7, 7, 7, 4], 2),
        _ => (&[3, 3, 7, 7, 7, 7, 7, 6, 6, 4, 5, 7, 7, 7, 7, 4], 2),
    }
}

// Lanes.

#[derive(Clone, Copy, Default)]
struct Lane {
    /// Symbol bits - 1 at the full alphabet.
    width: u8,
    /// 0 header, 1 length (low byte), 2 length high byte, 3 payload.
    phase: u8,
    long: bool,
    reset: bool,
    model: u8,
    need: bool,
    latch: Option<u8>,
    out: Option<u8>,
    stalled: bool,
    x: u32,
    left: u32,
}

impl Lane {
    /// One step: take the latched byte (header, length or payload) and
    /// decode at most one symbol.
    fn step(&mut self, t: &Tables) {
        if self.phase != 3 {
            let Some(b) = self.latch.take() else {
                return;
            };
            self.need = true;
            match self.phase {
                0 => {
                    // The top two bits shrink the alphabet; width >= 3.
                    let group = self.width - (b >> 6);
                    self.model = group * 16 + (b & 15);
                    self.reset = b & 0x10 != 0;
                    self.long = b & 0x20 != 0;
                    self.left = 0;
                    self.phase = 1;
                }
                1 if self.long => {
                    self.left = b.into();
                    self.phase = 2;
                }
                1 => {
                    self.left = u32::from(b) + 1;
                    self.phase = 3;
                }
                _ => {
                    self.left = (u32::from(b) << 8 | self.left) + 257;
                    self.phase = 3;
                }
            }
            return;
        }
        let mut x = self.x;
        if x < LOW
            && let Some(b) = self.latch.take()
        {
            self.left = self.left.wrapping_sub(1);
            x = x << 8 | u32::from(b);
        }
        self.need = self.left != 0 && self.latch.is_none();
        if x > LOW {
            let freq = &t.freq[usize::from(self.model)];
            let start = &t.start[usize::from(self.model)];
            let slot = x & 0xffff;
            // The bucket: starts are ascending, and 65536 past the model's last.
            let b = bucket_of(t, self.model, slot);
            // Bucket 0 holds symbol 0, which owns slots 1 .. f[0] - 1 (slot 0
            // is never used). Bucket b > 0 holds 2^(b-1) symbols of frequency
            // f[b] from start[b] on; offset and frequency are below 2^16, where
            // the reciprocal divides exactly.
            let (sym, f, rem) = if b == 0 {
                (0, freq[0] - 1, slot.wrapping_sub(1))
            } else {
                let offset = slot - start[b];
                let q = ((u64::from(offset) * t.recip[usize::from(self.model)][b]) >> 32) as u32;
                ((1u32 << (b - 1)) + q, freq[b], offset - q * freq[b])
            };
            self.x = (x >> 16).wrapping_mul(f).wrapping_add(rem);
            self.out = Some(sym as u8);
        } else if self.left != 0 {
            // At exactly 2^24 the lane neither reads nor decodes again; only a
            // lane that has delivered its symbols may end up there.
            self.x = x;
        } else {
            // The fragment ends; a byte read in this step does not reach the carried state.
            self.phase = 0;
            self.need = self.latch.is_none();
            if self.reset {
                self.x = 0;
            }
        }
    }
}

/// The bucket holding `slot` (below 65536): the last whose start is at or
/// below it. The window table gives the bucket of the window's first slot;
/// later buckets that start inside the window are stepped over.
#[inline]
fn bucket_of(t: &Tables, model: u8, slot: u32) -> usize {
    let start = &t.start[usize::from(model)];
    let mut b = usize::from(t.bucket[usize::from(model)][(slot >> 8) as usize]);
    while start[b + 1] <= slot {
        b += 1;
    }
    b
}

/// Decodes `per` symbols per block on every lane into `records` (one record
/// of `widths.len() * per` symbols per block), taking input from `fetch`
/// (given the lane that takes the byte) in the order of the schedule: each
/// round the lanes step in order and take at most 8 bytes between them.
///
/// One lane step at a time: the reference for the AVX2 schedule ([`lanes`]),
/// and what runs without it.
fn lanes_scalar(
    t: &Tables,
    widths: &[u8],
    per: usize,
    blocks: usize,
    mut fetch: impl FnMut(usize) -> Option<u8>,
    records: &mut [u8],
) -> Result<(), Error> {
    let mut lanes = [Lane::default(); 16];
    let lanes = &mut lanes[..widths.len()];
    for (lane, &width) in lanes.iter_mut().zip(widths) {
        lane.width = width;
        lane.need = true;
    }
    let stride = widths.len() * per;
    let full = (1u32 << widths.len()) - 1;
    let (mut pos, mut done, mut idle) = (0, 0u32, 0);
    // Where symbol `pos` of lane 0 goes; lane j's is `per * j` further on.
    let mut at = 0;
    let positions = blocks * per;
    while pos < positions {
        let final_position = pos + 1 == positions;
        let (mut taken, mut moved) = (0, false);
        for (j, lane) in lanes.iter_mut().enumerate() {
            let bit = 1 << j;
            let before = taken;
            if !lane.stalled {
                lane.step(t);
            }
            let delivered = done & bit != 0;
            let waiting = lane.out.is_some() && delivered;
            // On the last position, the remaining bytes belong to unfinished lanes.
            if lane.need && !waiting && !(final_position && delivered) && taken < ROUND_BYTES {
                if let Some(b) = fetch(j) {
                    lane.latch = Some(b);
                    taken += 1;
                }
            }
            lane.stalled = (lane.need && before >= ROUND_BYTES) || waiting;
            if !lane.stalled
                && let Some(sym) = lane.out.take()
            {
                records[at + j * per] = sym;
                done |= bit;
                moved = true;
            }
        }
        if done == full {
            pos += 1;
            at += if pos.is_multiple_of(per) {
                stride - per + 1
            } else {
                1
            };
            done = 0;
            moved = true;
        }
        // Nothing read and nothing delivered for a few rounds: no lane can go on.
        idle = if taken > 0 || moved { 0 } else { idle + 1 };
        if idle > 3 {
            return Err(STUCK);
        }
    }
    Ok(())
}

// AVX2.

/// Whether `LARP_BCPACK_SCALAR=1` forces the scalar path.
fn scalar_forced_from(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decoder {
    Scalar,
    #[cfg(target_arch = "x86_64")]
    Simd8,
    #[cfg(target_arch = "x86_64")]
    Simd16,
}

#[cfg(target_arch = "x86_64")]
fn simd_supported() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("sse4.1")
        && std::arch::is_x86_feature_detected!("ssse3")
}

fn decoder() -> Decoder {
    static PATH: std::sync::OnceLock<Decoder> = std::sync::OnceLock::new();
    *PATH.get_or_init(|| {
        if scalar_forced_from(std::env::var_os("LARP_BCPACK_SCALAR").as_deref()) {
            return Decoder::Scalar;
        }
        #[cfg(target_arch = "x86_64")]
        if simd_supported() {
            return if std::arch::is_x86_feature_detected!("popcnt") {
                Decoder::Simd16
            } else {
                Decoder::Simd8
            };
        }
        Decoder::Scalar
    })
}

fn lanes(
    t: &Tables,
    widths: &[u8],
    per: usize,
    blocks: usize,
    src: &[u8],
    records: &mut [u8],
    path: Decoder,
) -> Result<(), Error> {
    match path {
        Decoder::Scalar => {
            let mut next = src.iter().copied();
            lanes_scalar(t, widths, per, blocks, |_| next.next(), records)
        }
        #[cfg(target_arch = "x86_64")]
        Decoder::Simd8 => {
            // SAFETY: the dispatcher checked AVX2, SSE4.1 and SSSE3.
            unsafe { x86::lanes(t, widths, per, blocks, src, records) }
        }
        #[cfg(target_arch = "x86_64")]
        Decoder::Simd16 => {
            // SAFETY: the dispatcher also checked POPCNT.
            unsafe { avx2::lanes(t, widths, per, src, records) }
        }
    }
}

/// The lane schedule eight lanes at a time, and the block packing, on AVX2
/// (SSE4.1 and SSSE3 with it).
#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::*;
    use std::arch::x86_64::*;

    /// The vector operations the lane stepping needs, on four or eight lanes
    /// at a time. Each is one vector instruction; they need AVX2, SSE4.1 and
    /// SSSE3, which the functions that call them promise.
    trait Simd: Copy {
        /// Lanes per vector.
        const LANES: usize;
        /// `Self::LANES` words at `p`.
        unsafe fn load(p: *const u32) -> Self;
        /// Stores `Self::LANES` words at `p`.
        unsafe fn store(self, p: *mut u32);
        unsafe fn splat(v: u32) -> Self;
        unsafe fn and(self, b: Self) -> Self;
        /// `!self & b`.
        unsafe fn andnot(self, b: Self) -> Self;
        unsafe fn or(self, b: Self) -> Self;
        unsafe fn xor(self, b: Self) -> Self;
        unsafe fn add(self, b: Self) -> Self;
        unsafe fn sub(self, b: Self) -> Self;
        /// All-ones where `self > b`.
        unsafe fn cmpgt(self, b: Self) -> Self;
        unsafe fn cmpeq(self, b: Self) -> Self;
        unsafe fn min(self, b: Self) -> Self;
        /// The larger of the two, unsigned.
        unsafe fn maxu(self, b: Self) -> Self;
        /// `mask ? b : self`.
        unsafe fn blend(self, b: Self, mask: Self) -> Self;
        /// Bit `i` set where lane `i`'s top bit is.
        unsafe fn bits(self) -> u32;
        unsafe fn shl8(self) -> Self;
        unsafe fn shr16(self) -> Self;
        /// Each 64-bit lane's high half, in its low.
        unsafe fn hi32(self) -> Self;
        /// Every lane shifted left by its own count.
        unsafe fn shlv(self, counts: Self) -> Self;
        /// The even lanes' `self * b`, 64 bits, in the even lanes.
        unsafe fn mul_wide(self, b: Self) -> Self;
        unsafe fn mullo(self, b: Self) -> Self;
        /// The even lanes of `self`, the odd of `b`.
        unsafe fn interleave(self, b: Self) -> Self;
        /// Lanes one, two and four further on, zero filled.
        unsafe fn up1(self) -> Self;
        unsafe fn up2(self) -> Self;
        unsafe fn up4(self) -> Self;
        /// Eight bytes at `p`, in every lane's reach.
        unsafe fn bytes8(p: *const u8) -> Self;
        /// Per lane, the byte `index` of `bytes`, zero where `take` is clear.
        unsafe fn pick_bytes(bytes: Self, index: Self, take: Self) -> Self;
    }

    impl Simd for __m256i {
        const LANES: usize = 8;
        #[inline(always)]
        unsafe fn load(p: *const u32) -> Self {
            unsafe { _mm256_loadu_si256(p as *const _) }
        }
        #[inline(always)]
        unsafe fn store(self, p: *mut u32) {
            unsafe { _mm256_storeu_si256(p as *mut _, self) }
        }
        #[inline(always)]
        unsafe fn splat(v: u32) -> Self {
            unsafe { _mm256_set1_epi32(v as i32) }
        }
        #[inline(always)]
        unsafe fn and(self, b: Self) -> Self {
            unsafe { _mm256_and_si256(self, b) }
        }
        #[inline(always)]
        unsafe fn andnot(self, b: Self) -> Self {
            unsafe { _mm256_andnot_si256(self, b) }
        }
        #[inline(always)]
        unsafe fn or(self, b: Self) -> Self {
            unsafe { _mm256_or_si256(self, b) }
        }
        #[inline(always)]
        unsafe fn xor(self, b: Self) -> Self {
            unsafe { _mm256_xor_si256(self, b) }
        }
        #[inline(always)]
        unsafe fn add(self, b: Self) -> Self {
            unsafe { _mm256_add_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn sub(self, b: Self) -> Self {
            unsafe { _mm256_sub_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn cmpgt(self, b: Self) -> Self {
            unsafe { _mm256_cmpgt_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn cmpeq(self, b: Self) -> Self {
            unsafe { _mm256_cmpeq_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn min(self, b: Self) -> Self {
            unsafe { _mm256_min_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn maxu(self, b: Self) -> Self {
            unsafe { _mm256_max_epu32(self, b) }
        }
        #[inline(always)]
        unsafe fn blend(self, b: Self, mask: Self) -> Self {
            unsafe { _mm256_blendv_epi8(self, b, mask) }
        }
        #[inline(always)]
        unsafe fn bits(self) -> u32 {
            unsafe { _mm256_movemask_ps(std::mem::transmute::<Self, __m256>(self)) as u32 }
        }
        #[inline(always)]
        unsafe fn shl8(self) -> Self {
            unsafe { _mm256_slli_epi32(self, 8) }
        }
        #[inline(always)]
        unsafe fn shr16(self) -> Self {
            unsafe { _mm256_srli_epi32(self, 16) }
        }
        #[inline(always)]
        unsafe fn hi32(self) -> Self {
            unsafe { _mm256_srli_epi64(self, 32) }
        }
        #[inline(always)]
        unsafe fn shlv(self, counts: Self) -> Self {
            unsafe { _mm256_sllv_epi32(self, counts) }
        }
        #[inline(always)]
        unsafe fn mul_wide(self, b: Self) -> Self {
            unsafe { _mm256_mul_epu32(self, b) }
        }
        #[inline(always)]
        unsafe fn mullo(self, b: Self) -> Self {
            unsafe { _mm256_mullo_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn interleave(self, b: Self) -> Self {
            unsafe { _mm256_blend_epi32(self, b, 0b1010_1010) }
        }
        #[inline(always)]
        unsafe fn up1(self) -> Self {
            unsafe {
                _mm256_and_si256(
                    _mm256_permutevar8x32_epi32(self, _mm256_setr_epi32(0, 0, 1, 2, 3, 4, 5, 6)),
                    _mm256_setr_epi32(0, -1, -1, -1, -1, -1, -1, -1),
                )
            }
        }
        #[inline(always)]
        unsafe fn up2(self) -> Self {
            unsafe {
                _mm256_and_si256(
                    _mm256_permutevar8x32_epi32(self, _mm256_setr_epi32(0, 0, 0, 1, 2, 3, 4, 5)),
                    _mm256_setr_epi32(0, 0, -1, -1, -1, -1, -1, -1),
                )
            }
        }
        #[inline(always)]
        unsafe fn up4(self) -> Self {
            unsafe {
                _mm256_and_si256(
                    _mm256_permutevar8x32_epi32(self, _mm256_setr_epi32(0, 0, 0, 0, 0, 1, 2, 3)),
                    _mm256_setr_epi32(0, 0, 0, 0, -1, -1, -1, -1),
                )
            }
        }
        #[inline(always)]
        unsafe fn bytes8(p: *const u8) -> Self {
            unsafe { _mm256_broadcastsi128_si256(_mm_loadl_epi64(p as *const _)) }
        }
        #[inline(always)]
        unsafe fn pick_bytes(bytes: Self, index: Self, take: Self) -> Self {
            unsafe {
                let mask = _mm256_or_si256(
                    _mm256_or_si256(
                        _mm256_and_si256(index, _mm256_set1_epi32(0xff)),
                        _mm256_set1_epi32(0x8080_8000u32 as i32),
                    ),
                    _mm256_andnot_si256(take, _mm256_set1_epi32(0x80)),
                );
                _mm256_shuffle_epi8(bytes, mask)
            }
        }
    }

    impl Simd for __m128i {
        const LANES: usize = 4;
        #[inline(always)]
        unsafe fn load(p: *const u32) -> Self {
            unsafe { _mm_loadu_si128(p as *const _) }
        }
        #[inline(always)]
        unsafe fn store(self, p: *mut u32) {
            unsafe { _mm_storeu_si128(p as *mut _, self) }
        }
        #[inline(always)]
        unsafe fn splat(v: u32) -> Self {
            unsafe { _mm_set1_epi32(v as i32) }
        }
        #[inline(always)]
        unsafe fn and(self, b: Self) -> Self {
            unsafe { _mm_and_si128(self, b) }
        }
        #[inline(always)]
        unsafe fn andnot(self, b: Self) -> Self {
            unsafe { _mm_andnot_si128(self, b) }
        }
        #[inline(always)]
        unsafe fn or(self, b: Self) -> Self {
            unsafe { _mm_or_si128(self, b) }
        }
        #[inline(always)]
        unsafe fn xor(self, b: Self) -> Self {
            unsafe { _mm_xor_si128(self, b) }
        }
        #[inline(always)]
        unsafe fn add(self, b: Self) -> Self {
            unsafe { _mm_add_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn sub(self, b: Self) -> Self {
            unsafe { _mm_sub_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn cmpgt(self, b: Self) -> Self {
            unsafe { _mm_cmpgt_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn cmpeq(self, b: Self) -> Self {
            unsafe { _mm_cmpeq_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn min(self, b: Self) -> Self {
            unsafe { _mm_min_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn maxu(self, b: Self) -> Self {
            unsafe { _mm_max_epu32(self, b) }
        }
        #[inline(always)]
        unsafe fn blend(self, b: Self, mask: Self) -> Self {
            unsafe { _mm_blendv_epi8(self, b, mask) }
        }
        #[inline(always)]
        unsafe fn bits(self) -> u32 {
            unsafe { _mm_movemask_ps(std::mem::transmute::<Self, __m128>(self)) as u32 }
        }
        #[inline(always)]
        unsafe fn shl8(self) -> Self {
            unsafe { _mm_slli_epi32(self, 8) }
        }
        #[inline(always)]
        unsafe fn shr16(self) -> Self {
            unsafe { _mm_srli_epi32(self, 16) }
        }
        #[inline(always)]
        unsafe fn hi32(self) -> Self {
            unsafe { _mm_srli_epi64(self, 32) }
        }
        #[inline(always)]
        unsafe fn shlv(self, counts: Self) -> Self {
            unsafe { _mm_sllv_epi32(self, counts) }
        }
        #[inline(always)]
        unsafe fn mul_wide(self, b: Self) -> Self {
            unsafe { _mm_mul_epu32(self, b) }
        }
        #[inline(always)]
        unsafe fn mullo(self, b: Self) -> Self {
            unsafe { _mm_mullo_epi32(self, b) }
        }
        #[inline(always)]
        unsafe fn interleave(self, b: Self) -> Self {
            unsafe { _mm_blend_epi32(self, b, 0b1010) }
        }
        #[inline(always)]
        unsafe fn up1(self) -> Self {
            unsafe { _mm_bslli_si128(self, 4) }
        }
        #[inline(always)]
        unsafe fn up2(self) -> Self {
            unsafe { _mm_bslli_si128(self, 8) }
        }
        #[inline(always)]
        unsafe fn up4(self) -> Self {
            unsafe { _mm_setzero_si128() }
        }
        #[inline(always)]
        unsafe fn bytes8(p: *const u8) -> Self {
            unsafe { _mm_loadl_epi64(p as *const _) }
        }
        #[inline(always)]
        unsafe fn pick_bytes(bytes: Self, index: Self, take: Self) -> Self {
            unsafe {
                let mask = _mm_or_si128(
                    _mm_or_si128(
                        _mm_and_si128(index, _mm_set1_epi32(0xff)),
                        _mm_set1_epi32(0x8080_8000u32 as i32),
                    ),
                    _mm_andnot_si128(take, _mm_set1_epi32(0x80)),
                );
                _mm_shuffle_epi8(bytes, mask)
            }
        }
    }

    /// The lanes' state, one array per field; the flags are all-ones or zero.
    #[derive(Default)]
    #[repr(align(32))]
    struct State {
        x: [u32; 16],
        left: [u32; 16],
        phase: [u32; 16],
        latch: [u32; 16],
        model: [u32; 16],
        out: [u32; 16],
        reset: [u32; 16],
        has_latch: [u32; 16],
        need: [u32; 16],
        has_out: [u32; 16],
        stalled: [u32; 16],
        active: [u32; 16],
        long: [u32; 16],
    }

    /// Per lane, the buckets of its model: `start` biased for the signed
    /// compare against slots, `start << 16 | frequency` (the greatest
    /// eligible one is the slot's bucket), and the reciprocal's low half.
    #[derive(Default)]
    #[repr(align(32))]
    struct Models {
        start: [[u32; 16]; BUCKETS],
        packed: [[u32; 16]; BUCKETS],
        recip: [[u32; 16]; BUCKETS],
    }

    impl Models {
        /// Lane `g` decodes with `model` from now on.
        fn set(&mut self, t: &Tables, g: usize, model: u8) {
            let m = usize::from(model);
            for k in 0..BUCKETS {
                let (s, f) = (t.start[m][k], t.freq[m][k]);
                self.start[k][g] = s ^ 0x8000_0000;
                self.packed[k][g] = if s < 1 << 16 { s << 16 | f } else { 0 };
                self.recip[k][g] = t.recip[m][k] as u32;
            }
        }
    }

    /// What the rounds work on.
    struct Ctx<'a> {
        t: &'a Tables,
        widths: &'a [u8],
        per: usize,
        src: &'a [u8],
        records: &'a mut [u8],
        st: State,
        models: Models,
        /// The lanes whose symbol for the record's position is in.
        done: u32,
        /// The same, per lane, all-ones or zero.
        done_lanes: [u32; 16],
        at: usize,
        /// Bytes taken so far.
        next: usize,
        /// Bytes left to take.
        avail: u32,
    }

    /// [`super::lanes_scalar`]: the lanes eight at a time.
    ///
    /// # Safety
    /// AVX2, SSE4.1 and SSSE3 ([`super::simd_supported`]).
    pub unsafe fn lanes(
        t: &Tables,
        widths: &[u8],
        per: usize,
        blocks: usize,
        src: &[u8],
        records: &mut [u8],
    ) -> Result<(), Error> {
        let n = widths.len();
        let mut st = State::default();
        let mut models = Models::default();
        for g in 0..16 {
            models.set(t, g, 0);
            let on = g < n;
            st.active[g] = on as u32 * !0;
            st.need[g] = on as u32 * !0;
        }
        let mut cx = Ctx {
            t,
            widths,
            per,
            src,
            records,
            st,
            models,
            done: 0,
            done_lanes: [0; 16],
            at: 0,
            next: 0,
            avail: 0,
        };
        let stride = n * per;
        let full = (1u32 << n) - 1;
        let (mut pos, mut idle) = (0, 0);
        let positions = blocks * per;
        while pos < positions {
            let final_position = pos + 1 == positions;
            let (mut taken, mut moved) = (0, false);
            cx.avail = src.len().saturating_sub(cx.next).min(ROUND_BYTES) as u32;
            let mut carry = 0;
            let mut base = 0;
            while base < n {
                // SAFETY: the caller's AVX2, SSE4.1 and SSSE3.
                let got = unsafe {
                    if n - base >= 5 {
                        base += 8;
                        chunk::<__m256i>(&mut cx, base - 8, &mut carry, final_position)
                    } else {
                        base += 4;
                        chunk::<__m128i>(&mut cx, base - 4, &mut carry, final_position)
                    }
                };
                let (bytes, delivered) = got;
                taken += bytes;
                moved |= delivered;
            }
            if cx.done == full {
                pos += 1;
                cx.at += if pos.is_multiple_of(per) {
                    stride - per + 1
                } else {
                    1
                };
                cx.done = 0;
                cx.done_lanes = [0; 16];
                moved = true;
            }
            cx.next += taken as usize;
            // Nothing read and nothing delivered for a few rounds: no lane can go on.
            idle = if taken > 0 || moved { 0 } else { idle + 1 };
            if idle > 3 {
                return Err(STUCK);
            }
        }
        Ok(())
    }

    /// One round over a vector of lanes from `base`: their steps, the header
    /// lanes one by one, then the schedule. Gives the bytes taken and whether
    /// a symbol reached the record.
    #[inline]
    #[target_feature(enable = "avx2,sse4.1,ssse3")]
    unsafe fn chunk<V: Simd>(
        cx: &mut Ctx,
        base: usize,
        carry: &mut u32,
        final_position: bool,
    ) -> (u32, bool) {
        // SAFETY: the caller's AVX2, SSE4.1 and SSSE3.
        unsafe {
            let headers = step::<V>(cx, base);
            for i in 0..V::LANES {
                if headers >> i & 1 != 0 {
                    header(cx, base + i);
                }
            }
            schedule::<V>(cx, base, carry, final_position)
        }
    }

    /// One step of the vector's lanes in a payload phase: a lane below LOW
    /// takes its latched byte, one above LOW decodes a symbol, and one with
    /// no bytes left goes back to the header. The lanes in a header phase
    /// with a byte latched are left to [`header`]; gives their bits.
    #[inline]
    #[target_feature(enable = "avx2,sse4.1,ssse3")]
    unsafe fn step<V: Simd>(cx: &mut Ctx, base: usize) -> u32 {
        // SAFETY: the caller's AVX2, SSE4.1 and SSSE3; the arrays hold 16 lanes.
        unsafe {
            macro_rules! load {
                ($f:ident) => {
                    V::load(cx.st.$f.as_ptr().add(base))
                };
            }
            macro_rules! store {
                ($f:ident, $v:expr) => {
                    V::store($v, cx.st.$f.as_mut_ptr().add(base))
                };
            }
            let (ones, zero, one) = (V::splat(!0), V::splat(0), V::splat(1));
            let sign = V::splat(0x8000_0000);
            let active = load!(active);
            let run = V::andnot(load!(stalled), active);
            let phase = load!(phase);
            let payload = V::cmpeq(phase, V::splat(3));
            let stepping = V::and(run, payload);
            let latched = load!(has_latch);
            let headers = V::bits(V::and(V::andnot(payload, run), latched));
            let old = load!(x);
            // A lane below LOW takes its latched byte.
            let low = V::cmpgt(V::xor(V::splat(LOW), sign), V::xor(old, sign));
            let read = V::and(V::and(stepping, latched), low);
            let left = V::add(load!(left), read);
            let x = V::blend(old, V::or(old.shl8(), load!(latch)), read);
            let latched = V::andnot(read, latched);
            let need = V::blend(
                load!(need),
                V::and(V::cmpgt(left, zero), V::andnot(latched, ones)),
                stepping,
            );
            let above = V::cmpgt(V::xor(x, sign), V::xor(V::splat(LOW), sign));
            let decode = V::and(stepping, above);
            let end = V::and(
                V::and(stepping, V::andnot(above, ones)),
                V::cmpeq(left, zero),
            );
            // The slot's bucket: the greatest start not above it.
            let slot = V::and(x, V::splat(0xffff));
            let slotx = V::xor(slot, sign);
            let mut packed = V::load(cx.models.packed[0].as_ptr().add(base));
            let mut b = V::splat(BUCKETS as u32 - 1);
            for k in 1..BUCKETS {
                let past = V::cmpgt(V::load(cx.models.start[k].as_ptr().add(base)), slotx);
                packed = V::maxu(
                    packed,
                    V::andnot(past, V::load(cx.models.packed[k].as_ptr().add(base))),
                );
                b = V::add(b, past);
            }
            let f = V::and(packed, V::splat(0xffff));
            let zero_bucket = V::cmpeq(b, zero);
            let offset = V::sub(slot, packed.shr16());
            let recip = |k: usize| V::load(cx.models.recip[k].as_ptr().add(base));
            let has = |m: u32| V::cmpgt(V::and(b, V::splat(m)), zero);
            let r = V::blend(recip(0), recip(1), has(1));
            let r = V::blend(r, V::blend(recip(2), recip(3), has(1)), has(2));
            let r = V::blend(
                r,
                V::blend(
                    V::blend(recip(4), recip(5), has(1)),
                    V::blend(recip(6), recip(7), has(1)),
                    has(2),
                ),
                has(4),
            );
            let r = V::blend(r, recip(8), has(8));
            // Offset / frequency, exactly: a 32-bit reciprocal and a 64-bit product.
            let mut q = V::interleave(
                V::mul_wide(offset, r).hi32(),
                V::mul_wide(offset.hi32(), r.hi32()).hi32().up1(),
            );
            // A bucket of single-slot symbols divides by one.
            q = V::add(q, V::and(offset, V::cmpeq(f, one)));
            // Bucket 0: symbol 0 on f[0] - 1 slots from slot 1.
            let f = V::add(f, zero_bucket);
            q = V::andnot(zero_bucket, q);
            let rem = V::add(V::sub(offset, V::mullo(q, f)), zero_bucket);
            let sym = V::andnot(zero_bucket, V::add(q, V::shlv(one, V::sub(b, one))));
            let x = V::blend(x, V::add(V::mullo(x.shr16(), f), rem), decode);
            // The fragment ends: back to the header with the state from
            // before the byte, or none on a reset.
            let x = V::blend(x, V::blend(old, zero, load!(reset)), end);
            store!(x, x);
            store!(left, left);
            store!(has_latch, latched);
            store!(phase, V::blend(phase, zero, end));
            store!(need, V::blend(need, V::andnot(latched, ones), end));
            store!(has_out, V::blend(load!(has_out), decode, stepping));
            store!(out, V::blend(load!(out), sym, decode));
            headers
        }
    }

    /// One step of lane `g` in a header phase, as [`Lane::step`] takes it:
    /// the latched byte chooses the model or the length.
    fn header(cx: &mut Ctx, g: usize) {
        let s = &mut cx.st;
        let mut lane = Lane {
            width: cx.widths[g],
            phase: s.phase[g] as u8,
            long: s.long[g] != 0,
            reset: s.reset[g] != 0,
            model: s.model[g] as u8,
            need: s.need[g] != 0,
            latch: Some(s.latch[g] as u8),
            out: None,
            stalled: false,
            x: s.x[g],
            left: s.left[g],
        };
        lane.step(cx.t);
        s.phase[g] = u32::from(lane.phase);
        s.long[g] = lane.long as u32;
        s.reset[g] = lane.reset as u32 * !0;
        s.model[g] = u32::from(lane.model);
        s.need[g] = lane.need as u32 * !0;
        s.has_latch[g] = 0;
        s.x[g] = lane.x;
        s.left[g] = lane.left;
        cx.models.set(cx.t, g, lane.model);
    }

    /// The schedule for a vector of lanes from `base`, in lane order: a lane
    /// that needs a byte and is not waiting for its record position takes one
    /// while the round has bytes left under eight, a lane that needed one
    /// after the round's eight is stalled for the next round, and a lane
    /// that is not stalled delivers its symbol. `carry` is the lanes before's
    /// place in the round's byte order.
    #[inline]
    #[target_feature(enable = "avx2,sse4.1,ssse3")]
    unsafe fn schedule<V: Simd>(
        cx: &mut Ctx,
        base: usize,
        carry: &mut u32,
        final_position: bool,
    ) -> (u32, bool) {
        // SAFETY: the caller's AVX2, SSE4.1 and SSSE3; the arrays hold 16 lanes.
        unsafe {
            macro_rules! load {
                ($f:ident) => {
                    V::load(cx.st.$f.as_ptr().add(base))
                };
            }
            macro_rules! store {
                ($f:ident, $v:expr) => {
                    V::store($v, cx.st.$f.as_mut_ptr().add(base))
                };
            }
            let (ones, one) = (V::splat(!0), V::splat(1));
            let out = load!(has_out);
            let need = load!(need);
            let active = load!(active);
            // A symbol out for a position already filled waits.
            let done = V::load(cx.done_lanes.as_ptr().add(base));
            let waiting = V::and(out, done);
            let blocked = if final_position { done } else { waiting };
            let wants = V::and(V::andnot(blocked, need), active);
            // Each lane's place in the round's byte order.
            let mut order = V::and(wants, one);
            order = V::add(order, order.up1());
            order = V::add(order, order.up2());
            order = V::add(order, order.up4());
            let before = V::add(order.up1(), V::splat(*carry));
            let cap = V::splat(cx.avail);
            let take = V::and(wants, V::cmpgt(cap, before));
            let stalled = V::or(
                V::or(
                    waiting,
                    V::and(
                        need,
                        V::cmpgt(V::min(before, cap), V::splat(ROUND_BYTES as u32 - 1)),
                    ),
                ),
                V::andnot(active, ones),
            );
            let delivers = V::andnot(stalled, out);
            let taken = V::bits(take);
            if taken != 0 {
                // The bytes of the round, in order: the taking lanes' are consecutive.
                let tail = &cx.src[cx.next..];
                let bytes = if tail.len() >= ROUND_BYTES {
                    V::bytes8(tail.as_ptr())
                } else {
                    let mut rest = [0u8; ROUND_BYTES];
                    rest[..tail.len()].copy_from_slice(tail);
                    V::bytes8(rest.as_ptr())
                };
                store!(
                    latch,
                    V::blend(load!(latch), V::pick_bytes(bytes, before, take), take)
                );
                store!(has_latch, V::or(load!(has_latch), take));
            }
            store!(has_out, V::andnot(delivers, out));
            store!(stalled, stalled);
            V::store(V::or(done, delivers), cx.done_lanes.as_mut_ptr().add(base));
            let delivered = V::bits(delivers);
            for i in 0..V::LANES {
                if delivered >> i & 1 != 0 {
                    let g = base + i;
                    cx.records[cx.at + cx.per * g] = cx.st.out[g] as u8;
                }
            }
            cx.done |= delivered << base;
            *carry += V::bits(wants).count_ones();
            (taken.count_ones(), delivered != 0)
        }
    }

    // Block packing.

    /// A field of `width` bits (64: all of them) into the 128-bit block,
    /// from bit `at`.
    #[inline]
    fn put(lo: &mut u64, hi: &mut u64, value: u64, width: u8, at: u8) {
        if at >= 128 {
            return;
        }
        let value = if width == 64 {
            value
        } else {
            value & ((1u64 << width) - 1)
        };
        if at < 64 {
            *lo |= value << at;
            *hi |= (value >> (63 - at)) >> 1;
        } else {
            *hi |= value << (at - 64);
        }
    }

    /// The 2-bit BC1 codes of the 16 index values.
    const CODE1: [u8; 16] = [0, 2, 3, 1, 0, 2, 3, 1, 0, 2, 3, 1, 0, 2, 3, 1];
    /// The 3-bit BC4 codes of the 16 index values.
    const CODE3: [u8; 16] = [0, 2, 3, 4, 5, 6, 7, 1, 0, 2, 3, 4, 5, 6, 7, 1];
    /// Pairs of 2-, 3- and 4-bit codes summed by `pmaddubsw`.
    const PAIRS2: [u8; 16] = [1, 4, 1, 4, 1, 4, 1, 4, 1, 4, 1, 4, 1, 4, 1, 4];
    const PAIRS3: [u8; 16] = [1, 8, 1, 8, 1, 8, 1, 8, 1, 8, 1, 8, 1, 8, 1, 8];
    const PAIRS4: [u8; 16] = [1, 16, 1, 16, 1, 16, 1, 16, 1, 16, 1, 16, 1, 16, 1, 16];
    /// Pairs of those summed by `pmaddwd`: 8, 12 and 16 bits a lane.
    const QUADS2: [i16; 8] = [1, 16, 1, 16, 1, 16, 1, 16];
    const QUADS3: [i16; 8] = [1, 64, 1, 64, 1, 64, 1, 64];
    const QUADS4: [i16; 8] = [1, 256, 1, 256, 1, 256, 1, 256];

    /// Four 32-bit lanes of codes, each `S` bits wide, into one word.
    #[target_feature(enable = "sse4.1")]
    unsafe fn codes_word<const S: i32>(quads: __m128i) -> u64 {
        // Four 16-bit lanes: already the word, as the low halves of the 32-bit lanes.
        if S == 16 {
            let packed = _mm_shuffle_epi8(
                quads,
                _mm_setr_epi8(
                    0, 1, 4, 5, 8, 9, 12, 13, -128, -128, -128, -128, -128, -128, -128, -128,
                ),
            );
            return _mm_cvtsi128_si64(packed) as u64;
        }
        let m = 1i64 << S;
        let even = _mm_mul_epu32(quads, _mm_set_epi64x(m, 1));
        let odd = _mm_mul_epu32(_mm_srli_epi64(quads, 32), _mm_set_epi64x(m * m, m));
        let both = _mm_add_epi64(even, odd);
        let high = _mm_unpackhi_epi64(both, _mm_setzero_si128());
        _mm_cvtsi128_si64(_mm_add_epi64(both, _mm_slli_epi64(high, S))) as u64
    }

    /// Sixteen codes of 2, 3 or 4 bits (bytes below 2^bits), from bit 0.
    #[target_feature(enable = "sse4.1,ssse3")]
    unsafe fn pack_codes(bytes: __m128i, bits: u8) -> u64 {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let (pairs, quads) = match bits {
                2 => (PAIRS2.as_ptr(), QUADS2.as_ptr()),
                3 => (PAIRS3.as_ptr(), QUADS3.as_ptr()),
                _ => (PAIRS4.as_ptr(), QUADS4.as_ptr()),
            };
            let pairs = _mm_maddubs_epi16(bytes, _mm_loadu_si128(pairs as *const _));
            let quads = _mm_madd_epi16(pairs, _mm_loadu_si128(quads as *const _));
            match bits {
                2 => codes_word::<8>(quads),
                3 => codes_word::<12>(quads),
                _ => codes_word::<16>(quads),
            }
        }
    }

    /// The low bytes of sixteen words.
    #[target_feature(enable = "sse4.1")]
    unsafe fn low_bytes(words: *const i16) -> __m128i {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let low = _mm_set1_epi16(0xff);
            let (a, b) = (
                _mm_loadu_si128(words as *const _),
                _mm_loadu_si128(words.add(8) as *const _),
            );
            _mm_packus_epi16(_mm_and_si128(a, low), _mm_and_si128(b, low))
        }
    }

    /// Sixteen indices of `bits` bits as BC6H and BC7 write them: one bit
    /// less at pixel 0 and, from each anchor (`second`, `third`; 16 for
    /// none) on, one more.
    #[inline]
    fn anchored(packed: u64, bits: u8, second: u8, third: u8) -> u64 {
        // The anchors in pixel order.
        let (second, third) = if third < second {
            (third, second)
        } else {
            (second, third)
        };
        let low = (1u64 << (bits - 1)) - 1;
        let w = u32::from(bits);
        // Before the second anchor (everywhere without one): pixel 0 keeps
        // its low bits, the rest move one bit down.
        let below = if second < 16 {
            (1u64 << (w * u32::from(second))) - 1
        } else {
            !0
        };
        let mut r = (packed & below) >> 1 & !low | packed & low;
        if second < 16 {
            // The anchor loses its top bit where it stands; what follows
            // moves down one more, and again past the third anchor.
            let at = w * u32::from(second);
            r |= (packed >> at & low) << (at - 1);
            let after = at + w;
            let mask = if third < 16 {
                (1u64 << (w * u32::from(third) - after)) - 1
            } else {
                !0
            };
            if after < 64 {
                r |= (packed >> after & mask) << (after - 2);
            }
            if third < 16 {
                let at = w * u32::from(third);
                r |= (packed >> at & low) << (at - 2);
                if at + w < 64 {
                    r |= packed >> (at + w) << (at + w - 3);
                }
            }
        }
        r
    }

    /// [`bc4_alpha`]: the endpoints are kept 128 below their stored value.
    #[target_feature(enable = "sse4.1,ssse3")]
    unsafe fn pack_alpha(e0: u8, e1: u8, ix: *const u8, out: *mut u8) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let codes = _mm_shuffle_epi8(
                _mm_loadu_si128(CODE3.as_ptr() as *const _),
                _mm_loadu_si128(ix as *const _),
            );
            let value = u64::from(e0) | u64::from(e1) << 8 | pack_codes(codes, 3) << 16;
            (out as *mut u64).write_unaligned(value.to_le());
        }
    }

    /// [`bc1_color`].
    #[target_feature(enable = "ssse3")]
    unsafe fn pack_color(ep: &[u8], ix: *const u8, out: *mut u8) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let c0 = u16::from(ep[0]) << 11 | u16::from(ep[1]) << 5 | u16::from(ep[2]);
            let c1 = u16::from(ep[3]) << 11 | u16::from(ep[4]) << 5 | u16::from(ep[5]);
            let codes = _mm_shuffle_epi8(
                _mm_loadu_si128(CODE1.as_ptr() as *const _),
                _mm_loadu_si128(ix as *const _),
            );
            let value = u64::from(c0) | u64::from(c1) << 16 | pack_codes(codes, 2) << 32;
            (out as *mut u64).write_unaligned(value.to_le());
        }
    }

    /// [`pairs`] for eight symbols: two 3-bit residuals each from `rank`
    /// (64 entries), added to the reference's mod 8.
    #[target_feature(enable = "sse4.1,ssse3")]
    unsafe fn pairs(rank: &[u8; 64], s: *const u8, reference: *const u8, ix: *mut u8) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let syms = _mm_and_si128(_mm_loadl_epi64(s as *const _), _mm_set1_epi8(63));
            let lo = _mm_and_si128(syms, _mm_set1_epi8(15));
            let hi = _mm_and_si128(_mm_srli_epi16(syms, 4), _mm_set1_epi8(15));
            // Four tables of sixteen, by the symbol's top two bits.
            let table = |k: usize| _mm_loadu_si128(rank.as_ptr().add(16 * k) as *const _);
            let v = _mm_shuffle_epi8(table(0), lo);
            let v = _mm_blendv_epi8(
                v,
                _mm_shuffle_epi8(table(1), lo),
                _mm_cmpeq_epi8(hi, _mm_set1_epi8(1)),
            );
            let v = _mm_blendv_epi8(
                v,
                _mm_shuffle_epi8(table(2), lo),
                _mm_cmpeq_epi8(hi, _mm_set1_epi8(2)),
            );
            let v = _mm_blendv_epi8(
                v,
                _mm_shuffle_epi8(table(3), lo),
                _mm_cmpeq_epi8(hi, _mm_set1_epi8(3)),
            );
            let seven = _mm_set1_epi8(7);
            let pairs = _mm_unpacklo_epi8(
                _mm_and_si128(v, seven),
                _mm_and_si128(_mm_srli_epi16(v, 4), seven),
            );
            let sum = _mm_add_epi8(pairs, _mm_loadu_si128(reference as *const _));
            _mm_storeu_si128(ix as *mut _, _mm_and_si128(sum, seven));
        }
    }

    /// [`quads`] for four symbols: four 2-bit residuals each from `rank`
    /// (256 entries), added to the reference's mod 4.
    #[target_feature(enable = "sse4.1")]
    unsafe fn quads(rank: &[u8; 256], s: *const u8, reference: *const u8, ix: *mut u8) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let ranks = [
                rank[usize::from(*s)],
                rank[usize::from(*s.add(1))],
                rank[usize::from(*s.add(2))],
                rank[usize::from(*s.add(3))],
            ];
            let v = _mm_cvtsi32_si128(i32::from_le_bytes(ranks));
            let three = _mm_set1_epi8(3);
            let a = _mm_and_si128(v, three);
            let b = _mm_and_si128(_mm_srli_epi16(v, 2), three);
            let c = _mm_and_si128(_mm_srli_epi16(v, 4), three);
            let d = _mm_and_si128(_mm_srli_epi16(v, 6), three);
            let ab = _mm_unpacklo_epi8(a, b);
            let cd = _mm_unpacklo_epi8(c, d);
            // `_MM_SHUFFLE(3, 1, 2, 0)`: dwords 0, 2, 1, 3.
            let quads = _mm_shuffle_epi32(_mm_unpacklo_epi64(ab, cd), 0xd8);
            let sum = _mm_add_epi8(quads, _mm_loadu_si128(reference as *const _));
            _mm_storeu_si128(ix as *mut _, _mm_and_si128(sum, three));
        }
    }

    /// A zigzag residual added to its reference, mod 2^bits.
    #[inline]
    fn zz_add(v: u8, bits: u32, r: u8) -> u8 {
        let mask = ((1u16 << bits) - 1) as u8;
        zz(v, bits).wrapping_add(r) & mask
    }

    /// BC1's endpoint widths.
    const BC1_EP: [u32; 6] = [5, 6, 5, 5, 6, 5];
    /// BC3's endpoints: the symbol and the width of each.
    const BC3_EP: [(usize, u32); 8] = [
        (14, 5),
        (16, 6),
        (18, 5),
        (15, 5),
        (17, 6),
        (19, 5),
        (4, 8),
        (5, 8),
    ];

    /// [`plain`] for BC1, BC3, BC4 and BC5: the endpoints one by one, the
    /// indices eight symbols at a time and the codes packed by sums.
    unsafe fn plain<'a>(
        t: &Tables,
        bc: u8,
        records: impl Iterator<Item = &'a [u8]>,
        out: impl Iterator<Item = &'a mut [u8]>,
    ) -> Result<(), Error> {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let (dictionary, w): (&[Plain], &Widths) = match bc {
                1 => (&t.bc1, &BC1),
                3 => (&t.bc3, &BC3),
                4 => (&t.bc4, &BC4),
                _ => (&t.bc5, &BC5),
            };
            let mut history = vec![Plain::default(); HISTORY];
            let zero = Plain::default();
            for (i, (s, block)) in records.zip(out).enumerate() {
                let (ep_ref, ix_ref) = references(s, w.paired);
                let r = pick(i, ep_ref, &history, dictionary, &zero).ok_or(Error("endpoint reference past the dictionary"))?;
                let rx = pick(i, ix_ref, &history, dictionary, &zero).ok_or(Error("index reference past the dictionary"))?;
                let mut v = Plain::default();
                match bc {
                    1 => {
                        for k in 0..6 {
                            v.ep[k] = zz_add(s[2 + k], BC1_EP[k], r.ep[k]);
                        }
                        quads(
                            &t.rank1,
                            s.as_ptr().add(8),
                            rx.ix.as_ptr(),
                            v.ix.as_mut_ptr(),
                        );
                    }
                    3 => {
                        for (k, &(at, bits)) in BC3_EP.iter().enumerate() {
                            v.ep[k] = zz_add(s[at], bits, r.ep[k]);
                        }
                        pairs(
                            &t.rank3a,
                            s.as_ptr().add(6),
                            rx.ix.as_ptr(),
                            v.ix.as_mut_ptr(),
                        );
                        quads(
                            &t.rank3c,
                            s.as_ptr().add(20),
                            rx.ix.as_ptr().add(16),
                            v.ix.as_mut_ptr().add(16),
                        );
                    }
                    4 => {
                        v.ep[0] = zz_add(s[2], 8, r.ep[0]);
                        v.ep[1] = zz_add(s[3], 8, r.ep[1]);
                        pairs(
                            &t.rank4,
                            s.as_ptr().add(4),
                            rx.ix.as_ptr(),
                            v.ix.as_mut_ptr(),
                        );
                    }
                    _ => {
                        for k in 0..4 {
                            v.ep[k] = zz_add(s[4 + k], 8, r.ep[k]);
                        }
                        pairs(
                            &t.rank5,
                            s.as_ptr().add(8),
                            rx.ix.as_ptr(),
                            v.ix.as_mut_ptr(),
                        );
                        pairs(
                            &t.rank5,
                            s.as_ptr().add(16),
                            rx.ix.as_ptr().add(16),
                            v.ix.as_mut_ptr().add(16),
                        );
                    }
                }
                history[i % HISTORY] = v;
                let block = block.as_mut_ptr();
                match bc {
                    1 => pack_color(&v.ep, v.ix.as_ptr(), block),
                    3 => {
                        pack_alpha(v.ep[6] ^ 0x80, v.ep[7] ^ 0x80, v.ix.as_ptr(), block);
                        pack_color(&v.ep, v.ix.as_ptr().add(16), block.add(8));
                    }
                    4 => pack_alpha(v.ep[0] ^ 0x80, v.ep[1] ^ 0x80, v.ix.as_ptr(), block),
                    _ => {
                        pack_alpha(v.ep[0] ^ 0x80, v.ep[1] ^ 0x80, v.ix.as_ptr(), block);
                        pack_alpha(
                            v.ep[2] ^ 0x80,
                            v.ep[3] ^ 0x80,
                            v.ix.as_ptr().add(16),
                            block.add(8),
                        );
                    }
                }
            }
            Ok(())
        }
    }

    /// BC7's and BC6H's index residuals: the eight bytes at `s` give sixteen
    /// (the odd bits first for the first six bytes), added to the
    /// reference's at its own width and back to `bits` bits.
    #[target_feature(enable = "sse4.1,ssse3")]
    unsafe fn index_residuals(
        s: *const u8,
        bits: u8,
        reference: *const i16,
        ref_bits: u8,
        ix: *mut i16,
    ) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let x = _mm_loadl_epi64(s as *const _);
            // A byte's bits at even places, in its low four.
            let compact = |v: __m128i| {
                let v = _mm_and_si128(_mm_or_si128(v, _mm_srli_epi16(v, 1)), _mm_set1_epi8(0x33));
                _mm_and_si128(_mm_or_si128(v, _mm_srli_epi16(v, 2)), _mm_set1_epi8(0x0f))
            };
            let five = _mm_set1_epi8(0x55);
            let even = compact(_mm_and_si128(x, five));
            let odd = compact(_mm_and_si128(_mm_srli_epi16(x, 1), five));
            // The zigzag: (u >> 1) ^ -(u & 1).
            let zigzag = |u: __m128i| {
                let neg = _mm_sub_epi8(_mm_setzero_si128(), _mm_and_si128(u, _mm_set1_epi8(1)));
                _mm_xor_si128(
                    _mm_and_si128(_mm_srli_epi16(u, 1), _mm_set1_epi8(0x7f)),
                    neg,
                )
            };
            let (even, odd) = (zigzag(even), zigzag(odd));
            let lo = _mm_unpacklo_epi8(odd, even);
            let hi = _mm_unpacklo_epi8(_mm_srli_si128(odd, 4), _mm_srli_si128(even, 4));
            // The last two bytes lead with the even bits.
            let hi = _mm_shuffle_epi8(
                hi,
                _mm_setr_epi8(
                    0, 1, 2, 3, 5, 4, 7, 6, -128, -128, -128, -128, -128, -128, -128, -128,
                ),
            );
            let (mut a, mut b) = (_mm_cvtepi8_epi16(lo), _mm_cvtepi8_epi16(hi));
            let up = _mm_cvtsi32_si128(i32::from(16 - bits));
            a = _mm_sll_epi16(a, up);
            b = _mm_sll_epi16(b, up);
            if ref_bits != 0 {
                let up = _mm_cvtsi32_si128(i32::from(16 - ref_bits));
                a = _mm_add_epi16(a, _mm_sll_epi16(_mm_loadu_si128(reference as *const _), up));
                b = _mm_add_epi16(
                    b,
                    _mm_sll_epi16(_mm_loadu_si128(reference.add(8) as *const _), up),
                );
            }
            let down = _mm_cvtsi32_si128(i32::from(16 - bits));
            _mm_storeu_si128(ix as *mut _, _mm_sra_epi16(a, down));
            _mm_storeu_si128(ix.add(8) as *mut _, _mm_sra_epi16(b, down));
        }
    }

    /// A BC7 block: the fields of its control code's layout, then its index
    /// sets.
    #[target_feature(enable = "sse4.1,ssse3")]
    unsafe fn pack_bc7(ep: &Bc7Ep, ix: &Bc7Ix, layout: &Bc7Pack, out: &mut [u8]) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let rows = ep.rows.as_flattened();
            let (mut lo, mut hi) = (0u64, 0u64);
            for &(value, width, at) in &layout.header[..usize::from(layout.counts[0])] {
                put(&mut lo, &mut hi, u64::from(value), width, at);
            }
            for &(word, shift, at) in &layout.ends[..usize::from(layout.counts[1])] {
                put(
                    &mut lo,
                    &mut hi,
                    u64::from(rows[usize::from(word)] >> shift),
                    16 - shift,
                    at,
                );
            }
            for &(word, shift, at) in &layout.ps[..usize::from(layout.counts[2])] {
                put(
                    &mut lo,
                    &mut hi,
                    u64::from(rows[usize::from(word)] >> shift & 1),
                    1,
                    at,
                );
            }
            for &(set, bits, at, second, third) in &layout.sets[..usize::from(layout.counts[3])] {
                let codes = _mm_and_si128(
                    low_bytes(ix.ix[usize::from(set)].as_ptr()),
                    _mm_set1_epi8((1 << bits) - 1),
                );
                put(
                    &mut lo,
                    &mut hi,
                    anchored(pack_codes(codes, bits), bits, second, third),
                    64,
                    at,
                );
            }
            out.copy_from_slice(&(u128::from(lo) | u128::from(hi) << 64).to_le_bytes());
        }
    }

    /// A BC6H block: the mode's runs, then the indices.
    #[target_feature(enable = "sse4.1,ssse3")]
    unsafe fn pack_bc6(
        ep: &Bc6Ep,
        ix: &Bc6Ix,
        part: u8,
        two: bool,
        anchor: u8,
        layout: &Bc6Pack,
        out: &mut [u8],
    ) {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let e = ep.e.as_flattened();
            let (mut lo, mut hi) = (0u64, 0u64);
            let (code, width) = BC6_CODE[usize::from(ix.mode)];
            put(&mut lo, &mut hi, code, width as u8, 0);
            for &(word, shift, width, at) in &layout.runs[..usize::from(layout.n_runs)] {
                let value = if word == PARTITION {
                    u64::from(part)
                } else {
                    u64::from((e[usize::from(word)] ^ 0x8000) >> shift)
                };
                put(&mut lo, &mut hi, value, width, at);
            }
            // The indices ride half their range up; the anchor's, with
            // pixel 0's, one bit less.
            let bits = bc6_index_bits(ix.mode);
            let raise = _mm_set1_epi16(1 << (bits - 1));
            let low = _mm_set1_epi16(0xff);
            let (a, b) = (
                _mm_loadu_si128(ix.ix.as_ptr() as *const _),
                _mm_loadu_si128(ix.ix.as_ptr().add(8) as *const _),
            );
            let codes = _mm_packus_epi16(
                _mm_and_si128(_mm_add_epi16(a, raise), low),
                _mm_and_si128(_mm_add_epi16(b, raise), low),
            );
            let codes = _mm_and_si128(codes, _mm_set1_epi8((1 << bits) - 1));
            put(
                &mut lo,
                &mut hi,
                anchored(
                    pack_codes(codes, bits),
                    bits,
                    if two { anchor } else { 16 },
                    16,
                ),
                64,
                layout.indices_at,
            );
            out.copy_from_slice(&(u128::from(lo) | u128::from(hi) << 64).to_le_bytes());
        }
    }

    /// Two bytes' bits interleaved, the first's on the even bits.
    #[inline]
    fn wide(a: u8, b: u8) -> u16 {
        let mut x = u32::from(a) | u32::from(b) << 16;
        x = (x | x << 4) & 0x0f0f_0f0f;
        x = (x | x << 2) & 0x3333_3333;
        x = (x | x << 1) & 0x5555_5555;
        (x | x >> 15) as u16
    }

    /// [`bc7`] with the index residuals and the packing in vectors.
    unsafe fn bc7<'a>(
        t: &Tables,
        records: impl Iterator<Item = &'a [u8]>,
        out: impl Iterator<Item = &'a mut [u8]>,
    ) -> Result<(), Error> {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let mut history = vec![(Bc7Ep::default(), Bc7Ix::default()); HISTORY];
            let zero = (Bc7Ep::default(), Bc7Ix::default());
            for (i, (s, block)) in records.zip(out).enumerate() {
                let (ep_ref, ix_ref) = references(s, true);
                let code = usize::from(s[31] & 15) << 5 | usize::from(s[30] & 31);
                let ctrl = t.ctrl7[code];
                if ctrl == 0 {
                    return Err(Error("unused BC7 control code"));
                }
                let mode = usize::from(ctrl & 7);
                let subsets = usize::from((ctrl & 0xff) >> 6);
                let prec = bc7_precision(ctrl);
                let three = subsets == 3;
                let (or0, if3) = (
                    |v: u8| if three { 0 } else { v },
                    |v: u8| if three { v } else { 0 },
                );
                let stored = [
                    [s[4], s[5], s[6], s[7], s[8], s[9], or0(s[10]), or0(s[11])],
                    [
                        s[12],
                        s[13],
                        s[14],
                        s[15],
                        s[16],
                        s[17],
                        or0(s[18]),
                        or0(s[19]),
                    ],
                    [
                        s[20],
                        s[21],
                        if3(s[10]),
                        if3(s[11]),
                        if3(s[18]),
                        if3(s[19]),
                        0,
                        0,
                    ],
                ];
                let r = &pick(i, ep_ref, &history, &t.bc7, &zero).ok_or(Error("endpoint reference past the dictionary"))?.0;
                let mut ep = Bc7Ep {
                    ctrl,
                    ..Default::default()
                };
                // Rows the reference lacks build on its first row.
                let common = subsets.min(usize::from((r.ctrl & 0xff) >> 6));
                for c in 0..if prec[3] > 0 { 8 } else { 6 } {
                    let p = prec[c / 2];
                    if p == 0 {
                        continue;
                    }
                    let mask = 0xffffu16 << (16 - p);
                    for (row, st) in stored.iter().enumerate().take(subsets) {
                        let v = st[c];
                        let residual =
                            (u16::from(v >> 1) ^ (v & 1).wrapping_neg() as i8 as u16) << (16 - p);
                        let base = r.rows[if row < common { row } else { 0 }][c] & mask;
                        ep.rows[row][c] = base.wrapping_add(residual);
                    }
                }
                let rx = &pick(i, ix_ref, &history, &t.bc7, &zero).ok_or(Error("index reference past the dictionary"))?.1;
                let bits = BC7_INDEX[mode];
                let mut ix = Bc7Ix {
                    bits,
                    ..Default::default()
                };
                for (set, offsets) in [[22, 24, 26, 28], [12, 14, 16, 20]].into_iter().enumerate() {
                    if bits[set] == 0 {
                        continue;
                    }
                    let bytes = [
                        s[offsets[0]],
                        s[offsets[0] + 1],
                        s[offsets[1]],
                        s[offsets[1] + 1],
                        s[offsets[2]],
                        s[offsets[2] + 1],
                        s[offsets[3]],
                        s[offsets[3] + 1],
                    ];
                    index_residuals(
                        bytes.as_ptr(),
                        bits[set],
                        rx.ix[set].as_ptr(),
                        rx.bits[set],
                        ix.ix[set].as_mut_ptr(),
                    );
                }
                history[i % HISTORY] = (ep, ix);
                pack_bc7(&ep, &ix, &t.bc7_pack[code], block);
            }
            Ok(())
        }
    }

    /// [`bc6`] with the index residuals and the packing in vectors.
    unsafe fn bc6<'a>(
        t: &Tables,
        records: impl Iterator<Item = &'a [u8]>,
        out: impl Iterator<Item = &'a mut [u8]>,
    ) -> Result<(), Error> {
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            let dictionary = &t.bc6;
            let mut history = vec![(Bc6Ep::default(), Bc6Ix::default()); HISTORY];
            let zero = (
                Bc6Ep::default(),
                Bc6Ix {
                    mode: 11,
                    ..Default::default()
                },
            );
            let z = |v: u16| (v >> 1) ^ (v & 1).wrapping_neg();
            for (i, (s, block)) in records.zip(out).enumerate() {
                let (ep_ref, ix_ref) = references(s, true);
                let mode = s[30].wrapping_add(1);
                if !(1..=14).contains(&mode) {
                    return Err(Error("BC6H mode out of range"));
                }
                let two = mode < 11;
                let shift = BC6_BITS[usize::from(mode)].map(|b| 16 - u32::from(b));
                let e0 = [wide(s[4], s[5]), wide(s[6], s[7]), wide(s[8], s[9])].map(z);
                let e1 = [wide(s[10], s[11]), wide(s[12], s[13]), wide(s[14], s[15])].map(z);
                let (e2, e3) = if two {
                    (
                        [s[16], s[18], s[20]].map(|v| z(v.into())),
                        [s[17], s[19], s[21]].map(|v| z(v.into())),
                    )
                } else {
                    (e0, e1)
                };
                let r = &pick(i, ep_ref, &history, dictionary, &zero).ok_or(Error("endpoint reference past the dictionary"))?.0;
                let mut ep = Bc6Ep::default();
                // Endpoint 0 at the base precision, the others per channel; the
                // reference is cut by the mask after the sum.
                let mask = |sh: u32| 0xffffu16 << sh;
                for ((e, &r), res) in ep.e[0].iter_mut().zip(&r.e[0]).zip(e0) {
                    *e = r.wrapping_add(res << shift[0]) & mask(shift[0]);
                }
                for (k, res) in [e1, e2, e3]
                    .iter()
                    .enumerate()
                    .take(if two { 3 } else { 1 })
                {
                    for c in 0..3 {
                        ep.e[k + 1][c] =
                            r.e[k + 1][c].wrapping_add(res[c] << shift[1 + c]) & mask(shift[1 + c]);
                    }
                }
                if !two {
                    for c in 0..3 {
                        ep.e[2][c] = (ep.e[0][c] >> shift[0]) << shift[1];
                    }
                    ep.e[3] = ep.e[1];
                }
                let rx = &pick(i, ix_ref, &history, dictionary, &zero).ok_or(Error("index reference past the dictionary"))?.1;
                let bits = bc6_index_bits(mode);
                let mut ix = Bc6Ix {
                    mode,
                    ..Default::default()
                };
                index_residuals(
                    s[22..30].as_ptr(),
                    bits,
                    rx.ix.as_ptr(),
                    bc6_index_bits(rx.mode),
                    ix.ix.as_mut_ptr(),
                );
                history[i % HISTORY] = (ep, ix);
                let part = s[31] & 31;
                pack_bc6(
                    &ep,
                    &ix,
                    part,
                    two,
                    if two { ANCHOR2[usize::from(part)] } else { 0 },
                    &t.bc6_pack[usize::from(mode)],
                    block,
                );
            }
            Ok(())
        }
    }

    /// The blocks from the records as the scalar paths give them.
    ///
    /// # Safety
    /// AVX2, SSE4.1 and SSSE3.
    pub unsafe fn blocks(
        bc: u8,
        records: &[u8],
        stride: usize,
        dst: &mut [u8],
        block: usize,
        t: &Tables,
    ) -> Result<(), Error> {
        let (records, out) = (records.chunks_exact(stride), dst.chunks_exact_mut(block));
        // SAFETY: the caller's SSE4.1 and SSSE3.
        unsafe {
            match bc {
                1 | 3 | 4 | 5 => {
                    plain(t, bc, records, out)?;
                    Ok(())
                }
                6 => bc6(t, records, out),
                _ => bc7(t, records, out),
            }
        }
    }

    /// A BC7 block packed from its endpoints and indices is what the bit
    /// writer gives for every mode, with and without rotation.
    #[cfg(test)]
    #[test]
    fn bc7_blocks_match_the_bit_writer() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as i16
        };
        for &ctrl in &[
            0x0044u16, 0x0046, 0x0387, 0x0341, 0x0041, 0x0040, 0x00c5, 0x0145,
        ] {
            let layout = Bc7Pack::new(ctrl);
            for _ in 0..2000 {
                let mut ep = Bc7Ep {
                    ctrl,
                    ..Default::default()
                };
                for v in ep.rows.iter_mut().flatten() {
                    *v = (rnd() as u16) & 0x7fff;
                }
                let mut ix = Bc7Ix {
                    bits: BC7_INDEX[usize::from(ctrl & 7)],
                    ..Default::default()
                };
                for v in ix.ix.iter_mut().flatten() {
                    *v = rnd() & 7;
                }
                let (mut fast, mut slow) = ([0u8; 16], [0u8; 16]);
                // SAFETY: test.
                unsafe { pack_bc7(&ep, &ix, &layout, &mut fast) };
                bc7_pack(&ep, &ix, bc7_precision(ctrl), &mut slow);
                assert_eq!(fast, slow, "ctrl {ctrl:#06x}");
            }
        }
    }

    /// [`anchored`] is the bit writer's layout of sixteen indices, for every
    /// anchor shape the formats have.
    #[cfg(test)]
    #[test]
    fn anchored_indices_match_the_bit_writer() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as u8
        };
        for bits in [2u8, 3, 4] {
            // The formats' shapes: a third anchor only with 3-bit (BC7's one-subset... no: two- and three-bit) sets.
            let anchors: Vec<(u8, u8)> = if bits == 4 {
                (2..16).map(|a| (a, 16)).chain([(16, 16)]).collect()
            } else {
                (2..16)
                    .flat_map(|a| [(a, 16)])
                    .chain((3..16).flat_map(|b| (2..b).flat_map(move |a| [(a, b), (b, a)])))
                    .chain([(16, 16)])
                    .collect()
            };
            for &(second, third) in &anchors {
                for _ in 0..500 {
                    let values: [u16; 16] =
                        std::array::from_fn(|_| u16::from(rnd()) & ((1 << bits) - 1));
                    let mut w = Bits::default();
                    for (p, &v) in values.iter().enumerate() {
                        let n = u32::from(bits)
                            - u32::from(
                                p == 0 || p == usize::from(second) || p == usize::from(third),
                            );
                        w.put(u64::from(v), n);
                    }
                    let want = w.v as u64;
                    // SAFETY: test.
                    let got = unsafe {
                        let (a, b) = (
                            _mm_loadu_si128(values.as_ptr() as *const _),
                            _mm_loadu_si128(values.as_ptr().add(8) as *const _),
                        );
                        let codes =
                            _mm_and_si128(_mm_packus_epi16(a, b), _mm_set1_epi8((1 << bits) - 1));
                        anchored(pack_codes(codes, bits), bits, second, third)
                    };
                    assert_eq!(
                        got, want,
                        "bits {bits} second {second} third {third} values {values:?}"
                    );
                }
            }
        }
    }

    /// [`index_residuals`] is the scalar loop over the bytes, for every
    /// index width and reference width.
    #[cfg(test)]
    #[test]
    fn index_residuals_match_the_scalar_loop() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as u8
        };
        for bits in [2u8, 3, 4] {
            for ref_bits in [0u8, 2, 3, 4] {
                for _ in 0..2000 {
                    let s: [u8; 8] = std::array::from_fn(|_| rnd());
                    let reference: [i16; 16] = std::array::from_fn(|_| i16::from(rnd()) - 128);
                    let mut got = [0i16; 16];
                    // SAFETY: test.
                    unsafe {
                        index_residuals(
                            s.as_ptr(),
                            bits,
                            reference.as_ptr(),
                            ref_bits,
                            got.as_mut_ptr(),
                        )
                    };
                    let mut want = [0i16; 16];
                    for k in 0..8 {
                        for (h, v) in nibbles(s[k], k < 6).into_iter().enumerate() {
                            let p = 2 * k + h;
                            want[p] = add_index(v, bits, reference[p], ref_bits);
                        }
                    }
                    assert_eq!(
                        got, want,
                        "bits {bits} ref {ref_bits} s {s:02x?} ref {reference:?}"
                    );
                }
            }
        }
    }

    /// One step of sixteen lanes set to decode from `xs` with `model`: the
    /// symbols and states it gives.
    #[cfg(test)]
    pub fn decode_step(t: &Tables, model: u8, xs: &[u32; 16]) -> ([u32; 16], [u32; 16]) {
        let mut st = State::default();
        let mut models = Models::default();
        for g in 0..16 {
            st.active[g] = !0;
            st.phase[g] = 3;
            st.left[g] = 1;
            st.x[g] = xs[g];
            models.set(t, g, model);
        }
        let (src, mut records, widths) = ([0u8; 8], [0u8; 64], [7u8; 16]);
        let mut cx = Ctx {
            t,
            widths: &widths,
            per: 1,
            src: &src,
            records: &mut records,
            st,
            models,
            done: 0,
            done_lanes: [0; 16],
            at: 0,
            next: 0,
            avail: 0,
        };
        // SAFETY: the caller checked the legacy SIMD features.
        unsafe {
            step::<__m256i>(&mut cx, 0);
            step::<__m256i>(&mut cx, 8);
        }
        (cx.st.out, cx.st.x)
    }
}

// Blocks.

/// The record's endpoint and index references.
fn references(s: &[u8], paired: bool) -> (usize, usize) {
    let (d, ix) = if paired {
        (interleave(s[0], s[1]), interleave(s[2], s[3]))
    } else {
        (s[0], s[1])
    };
    let delta = (d >> 1) ^ (d & 1).wrapping_neg();
    (usize::from(ix.wrapping_add(delta)), usize::from(ix))
}

/// Two 4-bit symbols, the first on the even bits.
fn interleave(a: u8, b: u8) -> u8 {
    const SPREAD: [u8; 16] = [0, 1, 4, 5, 16, 17, 20, 21, 64, 65, 68, 69, 80, 81, 84, 85];
    let spread = |v: u8| SPREAD[usize::from(v & 15)];
    spread(a) | spread(b) << 1
}

/// Block `i`'s reference `r`: 0 none, else `r` blocks back, before the first
/// block into the dictionary. `None` when `r` reaches past the dictionary.
fn pick<'a, T>(
    i: usize,
    r: usize,
    history: &'a [T],
    dictionary: &'a [T],
    zero: &'a T,
) -> Option<&'a T> {
    match r {
        0 => Some(zero),
        r if r <= i => Some(&history[(i - r) % HISTORY]),
        r => dictionary.get(r - i - 1),
    }
}

/// Zigzag residual (0, -1, 1, -2, ...) modulo 2^bits.
fn zz(v: u8, bits: u32) -> u8 {
    let mask = ((1u32 << bits) - 1) as u8;
    ((v >> 1) ^ if v & 1 != 0 { mask } else { 0 }) & mask
}

/// Element widths of the plain formats' endpoints and indices.
struct Widths {
    ep: [u8; 8],
    ix: [u8; 32],
    paired: bool,
}

const fn widths(ep: [u8; 8], ix3: usize, ix2: usize, paired: bool) -> Widths {
    let mut ix = [0; 32];
    let mut k = 0;
    while k < ix3 + ix2 {
        ix[k] = if k < ix3 { 3 } else { 2 };
        k += 1;
    }
    Widths { ep, ix, paired }
}

const BC1: Widths = widths([5, 6, 5, 5, 6, 5, 0, 0], 0, 16, false);
const BC3: Widths = widths([5, 6, 5, 5, 6, 5, 8, 8], 16, 16, true);
const BC4: Widths = widths([8, 8, 0, 0, 0, 0, 0, 0], 16, 0, false);
const BC5: Widths = widths([8, 8, 8, 8, 0, 0, 0, 0], 32, 0, true);

fn plain<'a>(
    records: impl Iterator<Item = &'a [u8]>,
    out: impl Iterator<Item = &'a mut [u8]>,
    dictionary: &[Plain],
    w: &Widths,
    residual: impl Fn(&[u8]) -> Plain,
    pack: fn(&Plain, &mut [u8]),
) -> Result<(), Error> {
    // One bounded ring per decoding thread. pick() reads only earlier
    // records in this stream (back references are at most 255 blocks).
    thread_local! {
        static PLAIN_RING: std::cell::Cell<Vec<Plain>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut history = PLAIN_RING.take();
    if history.is_empty() {
        history.resize(HISTORY, Plain::default());
    }
    let zero = Plain::default();
    for (i, (s, block)) in records.zip(out).enumerate() {
        let (ep_ref, ix_ref) = references(s, w.paired);
        let ep_ref = &pick(i, ep_ref, &history, dictionary, &zero)
            .ok_or(Error("endpoint reference past the dictionary"))?
            .ep;
        let ix_ref = &pick(i, ix_ref, &history, dictionary, &zero)
            .ok_or(Error("index reference past the dictionary"))?
            .ix;
        let mut v = residual(s);
        for ((v, r), bits) in v.ep.iter_mut().zip(ep_ref).zip(w.ep) {
            *v = v.wrapping_add(*r) & ((1u16 << bits) - 1) as u8;
        }
        for ((v, r), bits) in v.ix.iter_mut().zip(ix_ref).zip(w.ix) {
            *v = v.wrapping_add(*r) & ((1u8 << bits) - 1);
        }
        history[i % HISTORY] = v;
        pack(&v, block);
    }
    PLAIN_RING.set(history);
    Ok(())
}

/// 2-bit index residuals: one symbol per 2x2 quad.
fn quads(rank: &[u8; 256], s: &[u8], ix: &mut [u8]) {
    for (q, &sym) in s.iter().enumerate() {
        let v = rank[usize::from(sym)];
        let base = (q >> 1) * 8 + (q & 1) * 2;
        for (k, p) in [0, 1, 4, 5].into_iter().enumerate() {
            ix[base + p] = v >> (2 * k) & 3;
        }
    }
}

/// 3-bit index residuals: one symbol per two pixels in raster order.
fn pairs(rank: &[u8; 64], s: &[u8], ix: &mut [u8]) {
    for (k, &sym) in s.iter().enumerate() {
        let v = rank[usize::from(sym & 63)];
        ix[2 * k] = v & 7;
        ix[2 * k + 1] = v >> 4 & 7;
    }
}

fn bc1_residual(t: &Tables, s: &[u8]) -> Plain {
    let mut v = Plain::default();
    for (k, bits) in [5, 6, 5, 5, 6, 5].into_iter().enumerate() {
        v.ep[k] = zz(s[2 + k], bits);
    }
    quads(&t.rank1, &s[8..12], &mut v.ix);
    v
}

fn bc3_residual(t: &Tables, s: &[u8]) -> Plain {
    // Colour lanes carry each channel's two endpoints together.
    let mut v = Plain {
        ep: [
            zz(s[14], 5),
            zz(s[16], 6),
            zz(s[18], 5),
            zz(s[15], 5),
            zz(s[17], 6),
            zz(s[19], 5),
            zz(s[4], 8),
            zz(s[5], 8),
        ],
        ..Default::default()
    };
    pairs(&t.rank3a, &s[6..14], &mut v.ix[..16]);
    quads(&t.rank3c, &s[20..24], &mut v.ix[16..]);
    v
}

fn bc4_residual(t: &Tables, s: &[u8]) -> Plain {
    let mut v = Plain::default();
    v.ep[..2].copy_from_slice(&[zz(s[2], 8), zz(s[3], 8)]);
    pairs(&t.rank4, &s[4..12], &mut v.ix[..16]);
    v
}

fn bc5_residual(t: &Tables, s: &[u8]) -> Plain {
    let mut v = Plain::default();
    for k in 0..4 {
        v.ep[k] = zz(s[4 + k], 8);
    }
    pairs(&t.rank5, &s[8..24], &mut v.ix);
    v
}

/// Indices along the endpoint line -> BC1 and BC4 codes.
const BC1_CODE: [u32; 4] = [0, 2, 3, 1];
const BC4_CODE: [u64; 8] = [0, 2, 3, 4, 5, 6, 7, 1];

fn bc1_color(ep: &[u8], ix: &[u8], out: &mut [u8]) {
    let c0 = u16::from(ep[0]) << 11 | u16::from(ep[1]) << 5 | u16::from(ep[2]);
    let c1 = u16::from(ep[3]) << 11 | u16::from(ep[4]) << 5 | u16::from(ep[5]);
    let bits = (0..16).fold(0, |acc, p| {
        acc | BC1_CODE[usize::from(ix[p] & 3)] << (2 * p)
    });
    out[..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    out[4..8].copy_from_slice(&bits.to_le_bytes());
}

/// BC4 half: endpoints are kept 128 below their stored value.
fn bc4_alpha(e0: u8, e1: u8, ix: &[u8], out: &mut [u8]) {
    let bits = (0..16).fold(0u64, |acc, p| {
        acc | BC4_CODE[usize::from(ix[p] & 7)] << (16 + 3 * p)
    });
    let v = u64::from(e0 ^ 0x80) | u64::from(e1 ^ 0x80) << 8 | bits;
    out[..8].copy_from_slice(&v.to_le_bytes());
}

fn bc1_pack(v: &Plain, out: &mut [u8]) {
    bc1_color(&v.ep, &v.ix, out);
}

fn bc3_pack(v: &Plain, out: &mut [u8]) {
    bc4_alpha(v.ep[6], v.ep[7], &v.ix[..16], &mut out[..8]);
    bc1_color(&v.ep, &v.ix[16..], &mut out[8..]);
}

fn bc4_pack(v: &Plain, out: &mut [u8]) {
    bc4_alpha(v.ep[0], v.ep[1], &v.ix, out);
}

fn bc5_pack(v: &Plain, out: &mut [u8]) {
    bc4_alpha(v.ep[0], v.ep[1], &v.ix[..16], &mut out[..8]);
    bc4_alpha(v.ep[2], v.ep[3], &v.ix[16..], &mut out[8..]);
}

/// A byte's even and odd bits as two zigzag-coded 4-bit residuals.
fn nibbles(b: u8, odd_first: bool) -> [i16; 2] {
    let half = |v: u8| (0..4).fold(0u8, |acc, k| acc | (v >> (2 * k) & 1) << k);
    let z = |u: u8| i16::from(u >> 1) ^ -i16::from(u & 1);
    let (even, odd) = (z(half(b)), z(half(b >> 1)));
    if odd_first { [odd, even] } else { [even, odd] }
}

/// Index residual plus reference, both left-aligned to 16 bits at their own
/// widths, back to `bits` bits (signed).
fn add_index(cur: i16, bits: u8, refv: i16, ref_bits: u8) -> i16 {
    let up = |v: i16, b: u8| {
        if b == 0 || b > 16 {
            0
        } else {
            (v as u16) << (16 - b)
        }
    };
    let sum = up(cur, bits).wrapping_add(up(refv, ref_bits)) as i16;
    if bits == 0 { 0 } else { sum >> (16 - bits) }
}

/// Little-endian bit writer for one 128-bit block.
#[derive(Default)]
struct Bits {
    v: u128,
    at: u32,
}

impl Bits {
    fn put(&mut self, value: u64, n: u32) {
        if n > 0 && self.at < 128 {
            self.v |= (u128::from(value) & ((1u128 << n) - 1)) << self.at;
        }
        self.at += n;
    }
}

// BC7.

/// Public BC7 anchor indices: second subset of two; second and third of three.
const ANCHOR2: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8,
    2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2,
    2, 15, 15, 15, 15, 15, 2, 2, 15,
];
const ANCHOR3A: [u8; 64] = [
    3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5,
    15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15, 3, 15, 5, 5, 5, 8, 5, 10, 5,
    10, 8, 13, 15, 12, 3, 3,
];
const ANCHOR3B: [u8; 64] = [
    15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6,
    10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6, 15, 8, 15, 3, 6, 6, 8, 15, 3, 15, 15, 15,
    15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
];

/// Endpoint bits of R G B A per mode (public), before p-bits and rotation.
const BC7_BITS: [[u8; 4]; 8] = [
    [4, 4, 4, 0],
    [6, 6, 6, 0],
    [5, 5, 5, 0],
    [7, 7, 7, 0],
    [5, 5, 5, 6],
    [7, 7, 7, 8],
    [7, 7, 7, 7],
    [5, 5, 5, 5],
];
/// Index bits of the primary and secondary sets per mode.
const BC7_INDEX: [[u8; 2]; 8] = [
    [3, 0],
    [3, 0],
    [2, 0],
    [2, 0],
    [3, 2],
    [2, 2],
    [4, 0],
    [2, 0],
];

fn pbits(mode: u16) -> bool {
    matches!(mode, 0 | 1 | 3 | 6 | 7)
}

/// BC7's channel rotation of a control code (modes 4 and 5).
fn rotation(ctrl: u16) -> usize {
    if matches!(ctrl & 7, 4 | 5) { usize::from(ctrl >> 3 & 3) } else { 0 }
}

/// Channel precisions: the p-bit is red's lowest bit; rotation swaps alpha
/// with the rotated channel.
fn bc7_precision(ctrl: u16) -> [u8; 4] {
    let (mode, rot) = (ctrl & 7, usize::from(ctrl >> 3 & 3));
    let mut p = BC7_BITS[usize::from(mode)];
    if rot != 0 {
        p.swap(3, rot - 1);
    } else if pbits(mode) {
        p[0] += 1;
    }
    p
}

fn bc7<'a>(
    records: impl Iterator<Item = &'a [u8]>,
    out: impl Iterator<Item = &'a mut [u8]>,
    t: &Tables,
) -> Result<(), Error> {
    // One bounded ring per decoding thread. pick() reads only earlier
    // records in this stream (back references are at most 255 blocks).
    thread_local! {
        static BC7_RING: std::cell::Cell<Vec<(Bc7Ep, Bc7Ix)>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut history = BC7_RING.take();
    if history.is_empty() {
        history.resize(HISTORY, (Bc7Ep::default(), Bc7Ix::default()));
    }
    let zero = (Bc7Ep::default(), Bc7Ix::default());
    for (i, (s, block)) in records.zip(out).enumerate() {
        let (ep_ref, ix_ref) = references(s, true);
        let ctrl = t.ctrl7[usize::from(s[31] & 15) << 5 | usize::from(s[30] & 31)];
        if ctrl == 0 {
            return Err(Error("unused BC7 control code"));
        }
        let mode = usize::from(ctrl & 7);
        let subsets = usize::from((ctrl & 0xff) >> 6);
        let prec = bc7_precision(ctrl);
        let three = subsets == 3;
        let or0 = |v: u8| if three { 0 } else { v };
        let if3 = |v: u8| if three { v } else { 0 };
        let stored = [
            [s[4], s[5], s[6], s[7], s[8], s[9], or0(s[10]), or0(s[11])],
            [
                s[12],
                s[13],
                s[14],
                s[15],
                s[16],
                s[17],
                or0(s[18]),
                or0(s[19]),
            ],
            [
                s[20],
                s[21],
                if3(s[10]),
                if3(s[11]),
                if3(s[18]),
                if3(s[19]),
                0,
                0,
            ],
        ];
        let r = &pick(i, ep_ref, &history, &t.bc7, &zero)
            .ok_or(Error("endpoint reference past the dictionary"))?
            .0;
        let mut ep = Bc7Ep {
            ctrl,
            ..Default::default()
        };
        // Rows the reference lacks build on its first row.
        let common = subsets.min(usize::from((r.ctrl & 0xff) >> 6));
        let columns = if prec[3] > 0 { 8 } else { 6 };
        for c in 0..columns {
            let p = prec[c / 2];
            if p == 0 {
                continue;
            }
            let mask = 0xffffu16 << (16 - p);
            for (row, st) in stored.iter().enumerate().take(subsets) {
                let v = st[c];
                let residual =
                    (u16::from(v >> 1) ^ (v & 1).wrapping_neg() as i8 as u16) << (16 - p);
                let base = r.rows[if row < common { row } else { 0 }][c] & mask;
                ep.rows[row][c] = base.wrapping_add(residual);
            }
        }
        let bits = BC7_INDEX[mode];
        let rx = &pick(i, ix_ref, &history, &t.bc7, &zero)
            .ok_or(Error("index reference past the dictionary"))?
            .1;
        let mut ix = Bc7Ix {
            bits,
            ..Default::default()
        };
        for (set, offsets) in [[22, 24, 26, 28], [12, 14, 16, 20]].into_iter().enumerate() {
            if bits[set] == 0 {
                continue;
            }
            for (k, o) in offsets.into_iter().enumerate() {
                for (b, &byte) in s[o..o + 2].iter().enumerate() {
                    let pair = nibbles(byte, k < 3);
                    for (h, &v) in pair.iter().enumerate() {
                        let p = 4 * k + 2 * b + h;
                        ix.ix[set][p] = add_index(v, bits[set], rx.ix[set][p], rx.bits[set]);
                    }
                }
            }
        }
        history[i % HISTORY] = (ep, ix);
        bc7_pack(&ep, &ix, prec, block);
    }
    BC7_RING.set(history);
    Ok(())
}

fn bc7_pack(ep: &Bc7Ep, ix: &Bc7Ix, prec: [u8; 4], out: &mut [u8]) {
    let ctrl = ep.ctrl;
    let mode = ctrl & 7;
    let subsets = usize::from((ctrl & 0xff) >> 6);
    let part = usize::from(ctrl >> 8 & 63);
    let rot = usize::from(ctrl >> 3 & 3);
    let mut w = Bits::default();
    w.put(1 << mode, u32::from(mode) + 1);
    match mode {
        0 => w.put(part as u64, 4),
        1 | 2 | 3 | 7 => w.put(part as u64, 6),
        4 => {
            w.put(rot as u64, 2);
            w.put(u64::from(ctrl >> 5 & 1), 1);
        }
        5 => w.put(rot as u64, 2),
        _ => {}
    }
    let ends = 2 * subsets;
    let field = |row: usize, col: usize, p: u8| u64::from(ep.rows[row][col] >> (16 - p));
    let mut order = [0, 1, 2, 3];
    if rot != 0 {
        order.swap(3, rot - 1);
    }
    for ch in order {
        let p = prec[ch];
        if p == 0 {
            continue;
        }
        let drop = u32::from(ch == 0 && pbits(mode));
        for e in 0..ends {
            w.put(field(e / 2, 2 * ch + e % 2, p) >> drop, u32::from(p) - drop);
        }
    }
    match mode {
        1 => (0..subsets).for_each(|row| w.put(field(row, 0, prec[0]) & 1, 1)),
        m if pbits(m) => (0..ends).for_each(|e| w.put(field(e / 2, e % 2, prec[0]) & 1, 1)),
        _ => {}
    }
    let anchors: &[u8] = match subsets {
        2 => &[0, ANCHOR2[part]],
        3 => &[0, ANCHOR3A[part], ANCHOR3B[part]],
        _ => &[0],
    };
    let mut indices = |set: usize| {
        let bits = ix.bits[set];
        for (p, &v) in ix.ix[set].iter().enumerate() {
            let n = u32::from(bits) - u32::from(anchors.contains(&(p as u8)));
            w.put(u64::from(v as u16), n);
        }
    };
    match mode {
        4 => {
            indices(1);
            indices(0);
        }
        5 => {
            indices(0);
            indices(1);
        }
        _ => indices(0),
    }
    out.copy_from_slice(&w.v.to_le_bytes());
}

/// How a BC7 control code lays a block out: the fields before the indices
/// as (source, right shift, position), the source a word of `Bc7Ep::rows`
/// (row * 8 + column) or, for the mode's own bits and what follows them,
/// the value itself; then the index sets: (set, bits, position, the anchor
/// of subset 2 and of subset 3, 16 for none).
#[derive(Clone, Copy)]
struct Bc7Pack {
    header: [(u16, u8, u8); 3],
    ends: [(u8, u8, u8); 24],
    ps: [(u8, u8, u8); 6],
    sets: [(u8, u8, u8, u8, u8); 2],
    /// How many of each.
    counts: [u8; 4],
}

impl Bc7Pack {
    fn new(ctrl: u16) -> Bc7Pack {
        let mode = usize::from(ctrl & 7);
        let (part, rot) = (usize::from(ctrl >> 8 & 63), rotation(ctrl));
        let (prec, subsets) = (bc7_precision(ctrl), usize::from((ctrl & 0xff) >> 6));
        let mut pack = Bc7Pack {
            header: [(0, 0, 0); 3],
            ends: [(0, 0, 0); 24],
            ps: [(0, 0, 0); 6],
            sets: [(0, 0, 0, 16, 16); 2],
            counts: [0; 4],
        };
        let mut at = 0u8;
        pack.header[0] = (1 << mode, (mode + 1) as u8, at);
        at += mode as u8 + 1;
        pack.counts[0] = match mode {
            0 => {
                pack.header[1] = (part as u16, 4, at);
                at += 4;
                2
            }
            1 | 2 | 3 | 7 => {
                pack.header[1] = (part as u16, 6, at);
                at += 6;
                2
            }
            4 => {
                pack.header[1] = (rot as u16, 2, at);
                at += 2;
                pack.header[2] = (ctrl >> 5 & 1, 1, at);
                at += 1;
                3
            }
            5 => {
                pack.header[1] = (rot as u16, 2, at);
                at += 2;
                2
            }
            _ => 1,
        };
        let mut order = [0, 1, 2, 3];
        if rot != 0 {
            order.swap(3, rot - 1);
        }
        for ch in order {
            let p = prec[ch];
            if p == 0 {
                continue;
            }
            let drop = u8::from(ch == 0 && pbits(mode as u16));
            for e in 0..2 * subsets {
                pack.ends[usize::from(pack.counts[1])] =
                    ((e / 2 * 8 + 2 * ch + e % 2) as u8, 16 - p + drop, at);
                pack.counts[1] += 1;
                at += p - drop;
            }
        }
        let word = |word: usize, at: u8| (word as u8, 16 - prec[0], at);
        match mode {
            1 => {
                for row in 0..subsets {
                    pack.ps[usize::from(pack.counts[2])] = word(row * 8, at);
                    pack.counts[2] += 1;
                    at += 1;
                }
            }
            m if pbits(m as u16) => {
                for e in 0..2 * subsets {
                    pack.ps[usize::from(pack.counts[2])] = word(e / 2 * 8 + e % 2, at);
                    pack.counts[2] += 1;
                    at += 1;
                }
            }
            _ => {}
        }
        let anchors: &[u8] = match subsets {
            2 => &[0, ANCHOR2[part]],
            3 => &[0, ANCHOR3A[part], ANCHOR3B[part]],
            _ => &[0],
        };
        let written: &[usize] = match mode {
            4 => &[1, 0],
            5 => &[0, 1],
            _ => &[0],
        };
        for &set in written {
            let bits = BC7_INDEX[mode][set];
            if bits == 0 {
                continue;
            }
            pack.sets[usize::from(pack.counts[3])] = (
                set as u8,
                bits,
                at,
                anchors.get(1).copied().unwrap_or(16),
                anchors.get(2).copied().unwrap_or(16),
            );
            pack.counts[3] += 1;
            at += 16 * bits - anchors.len() as u8;
        }
        pack
    }
}

// BC6H.

/// A BC6H layout run that writes the partition.
const PARTITION: u8 = 0xff;

/// How a BC6H mode lays a block out after its mode code: (a word of
/// `Bc6Ep::e` (endpoint * 3 + channel), or [`PARTITION`]; right shift;
/// width; position), and where the indices start.
#[derive(Clone, Copy)]
struct Bc6Pack {
    runs: [(u8, u8, u8, u8); 24],
    n_runs: u8,
    indices_at: u8,
}

impl Bc6Pack {
    fn new(mode: usize) -> Bc6Pack {
        let shift = BC6_BITS[mode].map(|b| 16 - u16::from(b));
        let mut pack = Bc6Pack {
            runs: [(0, 0, 0, 0); 24],
            n_runs: 0,
            indices_at: 0,
        };
        let mut at = BC6_CODE[mode].1 as u8;
        for run in BC6_LAYOUT[mode] {
            pack.runs[usize::from(pack.n_runs)] = if run.ch == 3 {
                at += 5;
                (PARTITION, 0, 5, at - 5)
            } else {
                let word = usize::from(run.ep) * 3 + usize::from(run.ch);
                let up = if run.ep == 0 {
                    shift[0]
                } else {
                    shift[1 + usize::from(run.ch)]
                };
                at += run.len;
                (
                    word as u8,
                    (up + u16::from(run.first)) as u8,
                    run.len,
                    at - run.len,
                )
            };
            pack.n_runs += 1;
        }
        pack.indices_at = at;
        pack
    }
}

/// Bits of endpoint 0, then of the other endpoints' R, G, B, per mode 1-14.
const BC6_BITS: [[u8; 4]; 15] = [
    [0; 4],
    [10, 5, 5, 5],
    [7, 6, 6, 6],
    [11, 5, 4, 4],
    [11, 4, 5, 4],
    [11, 4, 4, 5],
    [9, 5, 5, 5],
    [8, 6, 5, 5],
    [8, 5, 6, 5],
    [8, 5, 5, 6],
    [6, 6, 6, 6],
    [10, 10, 10, 10],
    [11, 9, 9, 9],
    [12, 8, 8, 8],
    [16, 4, 4, 4],
];
/// Mode code and its width, modes 1-14.
const BC6_CODE: [(u64, u32); 15] = [
    (0, 0),
    (0, 2),
    (1, 2),
    (2, 5),
    (6, 5),
    (10, 5),
    (14, 5),
    (18, 5),
    (22, 5),
    (26, 5),
    (30, 5),
    (3, 5),
    (7, 5),
    (11, 5),
    (15, 5),
];

/// A run of the public BC6H layout: `len` bits of channel `ch` (0-2; 3 is
/// the partition) of endpoint `ep`, from bit `first` up.
#[derive(Clone, Copy)]
struct Run {
    ch: u8,
    ep: u8,
    first: u8,
    len: u8,
}

const fn r(ch: u8, ep: u8, first: u8, len: u8) -> Run {
    Run { ch, ep, first, len }
}

const R: u8 = 0;
const G: u8 = 1;
const B: u8 = 2;
const D: Run = r(3, 0, 0, 5);

/// The header after the mode bits, per mode 1-14. Modes 13 and 14 write the
/// high base bits in ascending order (what the console's packer does).
#[rustfmt::skip]
const BC6_LAYOUT: [&[Run]; 15] = [
    &[],
    &[
        r(G, 2, 4, 1), r(B, 2, 4, 1), r(B, 3, 4, 1), r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10),
        r(R, 1, 0, 5), r(G, 3, 4, 1), r(G, 2, 0, 4), r(G, 1, 0, 5), r(B, 3, 0, 1), r(G, 3, 0, 4),
        r(B, 1, 0, 5), r(B, 3, 1, 1), r(B, 2, 0, 4), r(R, 2, 0, 5), r(B, 3, 2, 1), r(R, 3, 0, 5),
        r(B, 3, 3, 1), D,
    ],
    &[
        r(G, 2, 5, 1), r(G, 3, 4, 1), r(G, 3, 5, 1), r(R, 0, 0, 7), r(B, 3, 0, 1), r(B, 3, 1, 1),
        r(B, 2, 4, 1), r(G, 0, 0, 7), r(B, 2, 5, 1), r(B, 3, 2, 1), r(G, 2, 4, 1), r(B, 0, 0, 7),
        r(B, 3, 3, 1), r(B, 3, 5, 1), r(B, 3, 4, 1), r(R, 1, 0, 6), r(G, 2, 0, 4), r(G, 1, 0, 6),
        r(G, 3, 0, 4), r(B, 1, 0, 6), r(B, 2, 0, 4), r(R, 2, 0, 6), r(R, 3, 0, 6), D,
    ],
    &[
        r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 5), r(R, 0, 10, 1), r(G, 2, 0, 4),
        r(G, 1, 0, 4), r(G, 0, 10, 1), r(B, 3, 0, 1), r(G, 3, 0, 4), r(B, 1, 0, 4), r(B, 0, 10, 1),
        r(B, 3, 1, 1), r(B, 2, 0, 4), r(R, 2, 0, 5), r(B, 3, 2, 1), r(R, 3, 0, 5), r(B, 3, 3, 1), D,
    ],
    &[
        r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 4), r(R, 0, 10, 1), r(G, 3, 4, 1),
        r(G, 2, 0, 4), r(G, 1, 0, 5), r(G, 0, 10, 1), r(G, 3, 0, 4), r(B, 1, 0, 4), r(B, 0, 10, 1),
        r(B, 3, 1, 1), r(B, 2, 0, 4), r(R, 2, 0, 4), r(B, 3, 0, 1), r(B, 3, 2, 1), r(R, 3, 0, 4),
        r(G, 2, 4, 1), r(B, 3, 3, 1), D,
    ],
    &[
        r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 4), r(R, 0, 10, 1), r(B, 2, 4, 1),
        r(G, 2, 0, 4), r(G, 1, 0, 4), r(G, 0, 10, 1), r(B, 3, 0, 1), r(G, 3, 0, 4), r(B, 1, 0, 5),
        r(B, 0, 10, 1), r(B, 2, 0, 4), r(R, 2, 0, 4), r(B, 3, 1, 1), r(B, 3, 2, 1), r(R, 3, 0, 4),
        r(B, 3, 4, 1), r(B, 3, 3, 1), D,
    ],
    &[
        r(R, 0, 0, 9), r(B, 2, 4, 1), r(G, 0, 0, 9), r(G, 2, 4, 1), r(B, 0, 0, 9), r(B, 3, 4, 1),
        r(R, 1, 0, 5), r(G, 3, 4, 1), r(G, 2, 0, 4), r(G, 1, 0, 5), r(B, 3, 0, 1), r(G, 3, 0, 4),
        r(B, 1, 0, 5), r(B, 3, 1, 1), r(B, 2, 0, 4), r(R, 2, 0, 5), r(B, 3, 2, 1), r(R, 3, 0, 5),
        r(B, 3, 3, 1), D,
    ],
    &[
        r(R, 0, 0, 8), r(G, 3, 4, 1), r(B, 2, 4, 1), r(G, 0, 0, 8), r(B, 3, 2, 1), r(G, 2, 4, 1),
        r(B, 0, 0, 8), r(B, 3, 3, 1), r(B, 3, 4, 1), r(R, 1, 0, 6), r(G, 2, 0, 4), r(G, 1, 0, 5),
        r(B, 3, 0, 1), r(G, 3, 0, 4), r(B, 1, 0, 5), r(B, 3, 1, 1), r(B, 2, 0, 4), r(R, 2, 0, 6),
        r(R, 3, 0, 6), D,
    ],
    &[
        r(R, 0, 0, 8), r(B, 3, 0, 1), r(B, 2, 4, 1), r(G, 0, 0, 8), r(G, 2, 5, 1), r(G, 2, 4, 1),
        r(B, 0, 0, 8), r(G, 3, 5, 1), r(B, 3, 4, 1), r(R, 1, 0, 5), r(G, 3, 4, 1), r(G, 2, 0, 4),
        r(G, 1, 0, 6), r(G, 3, 0, 4), r(B, 1, 0, 5), r(B, 3, 1, 1), r(B, 2, 0, 4), r(R, 2, 0, 5),
        r(B, 3, 2, 1), r(R, 3, 0, 5), r(B, 3, 3, 1), D,
    ],
    &[
        r(R, 0, 0, 8), r(B, 3, 1, 1), r(B, 2, 4, 1), r(G, 0, 0, 8), r(B, 2, 5, 1), r(G, 2, 4, 1),
        r(B, 0, 0, 8), r(B, 3, 5, 1), r(B, 3, 4, 1), r(R, 1, 0, 5), r(G, 3, 4, 1), r(G, 2, 0, 4),
        r(G, 1, 0, 5), r(B, 3, 0, 1), r(G, 3, 0, 4), r(B, 1, 0, 6), r(B, 2, 0, 4), r(R, 2, 0, 5),
        r(B, 3, 2, 1), r(R, 3, 0, 5), r(B, 3, 3, 1), D,
    ],
    &[
        r(R, 0, 0, 6), r(G, 3, 4, 1), r(B, 3, 0, 1), r(B, 3, 1, 1), r(B, 2, 4, 1), r(G, 0, 0, 6),
        r(G, 2, 5, 1), r(B, 2, 5, 1), r(B, 3, 2, 1), r(G, 2, 4, 1), r(B, 0, 0, 6), r(G, 3, 5, 1),
        r(B, 3, 3, 1), r(B, 3, 5, 1), r(B, 3, 4, 1), r(R, 1, 0, 6), r(G, 2, 0, 4), r(G, 1, 0, 6),
        r(G, 3, 0, 4), r(B, 1, 0, 6), r(B, 2, 0, 4), r(R, 2, 0, 6), r(R, 3, 0, 6), D,
    ],
    &[r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 10), r(G, 1, 0, 10), r(B, 1, 0, 10)],
    &[
        r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 9), r(R, 0, 10, 1), r(G, 1, 0, 9),
        r(G, 0, 10, 1), r(B, 1, 0, 9), r(B, 0, 10, 1),
    ],
    &[
        r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 8), r(R, 0, 10, 2), r(G, 1, 0, 8),
        r(G, 0, 10, 2), r(B, 1, 0, 8), r(B, 0, 10, 2),
    ],
    &[
        r(R, 0, 0, 10), r(G, 0, 0, 10), r(B, 0, 0, 10), r(R, 1, 0, 4), r(R, 0, 10, 6), r(G, 1, 0, 4),
        r(G, 0, 10, 6), r(B, 1, 0, 4), r(B, 0, 10, 6),
    ],
];

fn bc6_index_bits(mode: u8) -> u8 {
    match mode {
        1..=10 => 3,
        11..=14 => 4,
        _ => 0,
    }
}

fn bc6<'a>(
    records: impl Iterator<Item = &'a [u8]>,
    out: impl Iterator<Item = &'a mut [u8]>,
    dictionary: &[(Bc6Ep, Bc6Ix)],
) -> Result<(), Error> {
    // One bounded ring per decoding thread. pick() reads only earlier
    // records in this stream (back references are at most 255 blocks).
    thread_local! {
        static BC6_RING: std::cell::Cell<Vec<(Bc6Ep, Bc6Ix)>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut history = BC6_RING.take();
    if history.is_empty() {
        history.resize(HISTORY, (Bc6Ep::default(), Bc6Ix::default()));
    }
    let zero = (
        Bc6Ep::default(),
        Bc6Ix {
            mode: 11,
            ..Default::default()
        },
    );
    let z = |v: u16| (v >> 1) ^ (v & 1).wrapping_neg();
    let wide = |a: u8, b: u8| {
        (0..8).fold(0u16, |acc, k| {
            acc | u16::from(a >> k & 1) << (2 * k) | u16::from(b >> k & 1) << (2 * k + 1)
        })
    };
    for (i, (s, block)) in records.zip(out).enumerate() {
        let (ep_ref, ix_ref) = references(s, true);
        let mode = s[30].wrapping_add(1);
        if !(1..=14).contains(&mode) {
            return Err(Error("BC6H mode out of range"));
        }
        let two = mode < 11;
        let shift = BC6_BITS[usize::from(mode)].map(|b| 16 - u32::from(b));
        let e0 = [wide(s[4], s[5]), wide(s[6], s[7]), wide(s[8], s[9])].map(z);
        let e1 = [wide(s[10], s[11]), wide(s[12], s[13]), wide(s[14], s[15])].map(z);
        let (e2, e3) = if two {
            (
                [s[16], s[18], s[20]].map(|v| z(v.into())),
                [s[17], s[19], s[21]].map(|v| z(v.into())),
            )
        } else {
            (e0, e1)
        };
        let r = &pick(i, ep_ref, &history, dictionary, &zero)
            .ok_or(Error("endpoint reference past the dictionary"))?
            .0;
        let mut ep = Bc6Ep::default();
        // Endpoint 0 at the base precision, the others per channel; the
        // reference is cut by the mask after the sum.
        let mask = |sh: u32| 0xffffu16 << sh;
        for ((e, &r), res) in ep.e[0].iter_mut().zip(&r.e[0]).zip(e0) {
            *e = r.wrapping_add(res << shift[0]) & mask(shift[0]);
        }
        for (k, res) in [e1, e2, e3]
            .iter()
            .enumerate()
            .take(if two { 3 } else { 1 })
        {
            for c in 0..3 {
                ep.e[k + 1][c] =
                    r.e[k + 1][c].wrapping_add(res[c] << shift[1 + c]) & mask(shift[1 + c]);
            }
        }
        if !two {
            for c in 0..3 {
                ep.e[2][c] = (ep.e[0][c] >> shift[0]) << shift[1];
            }
            ep.e[3] = ep.e[1];
        }
        let rx = &pick(i, ix_ref, &history, dictionary, &zero)
            .ok_or(Error("index reference past the dictionary"))?
            .1;
        let bits = bc6_index_bits(mode);
        let mut ix = Bc6Ix {
            mode,
            ..Default::default()
        };
        for k in 0..8 {
            for (h, v) in nibbles(s[22 + k], k < 6).into_iter().enumerate() {
                let p = 2 * k + h;
                ix.ix[p] = add_index(v, bits, rx.ix[p], bc6_index_bits(rx.mode));
            }
        }
        history[i % HISTORY] = (ep, ix);
        // Fields: the working value has its top bit flipped.
        let field = |k: usize, c: usize| {
            let sh = if k == 0 { shift[0] } else { shift[1 + c] };
            u64::from((ep.e[k][c] ^ 0x8000) >> sh)
        };
        let mut w = Bits::default();
        let (code, n) = BC6_CODE[usize::from(mode)];
        w.put(code, n);
        let part = s[31] & 31;
        for run in BC6_LAYOUT[usize::from(mode)] {
            if run.ch == 3 {
                w.put(part.into(), 5);
            } else {
                w.put(
                    field(run.ep.into(), run.ch.into()) >> run.first,
                    run.len.into(),
                );
            }
        }
        let anchor = if two { ANCHOR2[usize::from(part)] } else { 0 };
        for (p, &v) in ix.ix.iter().enumerate() {
            let short = p == 0 || p == usize::from(anchor);
            let v = (v as u16).wrapping_add(1 << (bits - 1));
            w.put(v.into(), u32::from(bits) - u32::from(short));
        }
        block.copy_from_slice(&w.v.to_le_bytes());
    }
    BC6_RING.set(history);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The BC7 dictionary as the console's decoder reads it: the word after
    /// the widths is pixel 0's index (the widths again in all entries but the
    /// first), so set 1 holds only the spilled 32nd word. The old reading
    /// (`LARP_BCPACK_OLD_BC7=1`) is the same words one pixel earlier.
    #[test]
    fn bc7_dictionary_indices_line_up() {
        let (new, old) = (
            Tables::parse_with(BUILTIN, false).unwrap(),
            Tables::parse_with(BUILTIN, true).unwrap(),
        );
        for (k, ((_, ix), (_, was))) in new.bc7.iter().zip(&old.bc7).enumerate() {
            assert!(ix.bits[1] != 0 || ix.ix[1][1..] == [0; 15], "entry {k}: {:?}", ix.ix);
            if k > 0 {
                let widths = i16::from(ix.bits[0]) | i16::from(ix.bits[1]) << 8;
                assert_eq!(ix.ix[0][0], widths, "entry {k}");
            }
            assert_eq!(ix.ix.as_flattened()[1..], was.ix.as_flattened()[..31], "entry {k}");
        }
    }

    /// Pins the reference contract for in-range references: `r == 0` is the
    /// zero block, `r <= i` is `history[(i - r) % HISTORY]`, and
    /// `r - i - 1 < 255` is `dictionary[r - i - 1]`. The out-of-range fix
    /// must not change any of these.
    #[test]
    fn pick_returns_same_reference_for_valid_refs() {
        let dictionary: Vec<usize> = (0..DICTIONARY).collect();
        let history: Vec<usize> = (0..HISTORY).collect();
        let zero = usize::MAX;
        for i in 0..HISTORY {
            assert_eq!(pick(i, 0, &history, &dictionary, &zero), Some(&zero));
            for r in 1..=i.min(HISTORY) {
                assert_eq!(
                    pick(i, r, &history, &dictionary, &zero),
                    Some(&history[(i - r) % HISTORY])
                );
            }
            for k in 0..DICTIONARY {
                let r = i + 1 + k;
                assert_eq!(
                    pick(i, r, &history, &dictionary, &zero),
                    Some(&dictionary[k])
                );
            }
        }
    }

    /// A reference past the 255-entry dictionary is corrupt: `pick` must
    /// return `None` (the decode loops turn it into `Err(Error)`) instead of
    /// indexing out of bounds and panicking.
    #[test]
    fn pick_rejects_reference_past_dictionary() {
        let dictionary: Vec<usize> = (0..DICTIONARY).collect();
        let history: Vec<usize> = (0..HISTORY).collect();
        let zero = usize::MAX;
        assert_eq!(pick(0, 300, &history, &dictionary, &zero), None);
        // The last in-range dictionary reference still resolves.
        assert_eq!(
            pick(0, DICTIONARY, &history, &dictionary, &zero),
            Some(&dictionary[DICTIONARY - 1])
        );
    }

    #[test]
    fn spread_preserves_all_symbol_pairs() {
        for a in 0..=u8::MAX {
            for b in 0..=u8::MAX {
                let spread = |v: u8| (0..4).fold(0, |acc, k| acc | (v >> k & 1) << (2 * k));
                assert_eq!(interleave(a, b), spread(a) | spread(b) << 1);
            }
        }
    }

    #[test]
    fn reader_past_end_is_error_not_panic() {
        let mut r = Reader(&[1, 2, 3]);
        assert_eq!(r.bytes::<2>().unwrap(), [1, 2]);
        // Only one byte left: reading two used to panic in split_at.
        assert!(r.bytes::<2>().is_err());
        // The failed read consumed nothing.
        assert_eq!(r.u8().unwrap(), 3);
        assert!(r.u8().is_err());
        assert!(r.u16().is_err());
    }

    /// Pins the size gate in `parse_with` that keeps every slice reaching
    /// the `Reader` exactly `TABLES_SIZE` long (this passed before the
    /// `Reader` became fallible too).
    #[test]
    fn parse_with_rejects_wrong_size() {
        assert!(Tables::parse_with(&BUILTIN[..BUILTIN.len() - 1], false).is_err());
        let mut oversized = BUILTIN.to_vec();
        oversized.push(0);
        assert!(Tables::parse_with(&oversized, false).is_err());
        assert!(Tables::parse_with(&[], true).is_err());
    }

    #[test]
    fn final_position_finished_lanes_do_not_steal_bytes() {
        let tables = Tables::parse_with(BUILTIN, false).unwrap();
        let widths = [7, 7, 4, 5, 4, 4, 5, 4, 7, 7, 7, 7];
        // Each fragment produces one zero symbol when its state reaches
        // 0x01000001. Lane 11 needs six more payload bytes than lane 0.
        let short = [0x10, 3, 1, 0, 0, 1];
        let slow = [0x10, 9, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1];
        let mut fragments: [&[u8]; 12] = [&short; 12];
        fragments[11] = &slow;
        let mut src = Vec::new();
        let mut records = [0xff; 12];
        // Interleave the lane-local fragments according to the round schedule.
        lanes_scalar(
            &tables,
            &widths,
            1,
            1,
            |lane| {
                let (&byte, rest) = fragments[lane].split_first()?;
                fragments[lane] = rest;
                src.push(byte);
                Some(byte)
            },
            &mut records,
        )
        .unwrap();
        assert!(fragments.iter().all(|fragment| fragment.is_empty()));
        assert_eq!(records, [0; 12]);

        let mut expected = [0; 8];
        bc1_pack(&bc1_residual(&tables, &[0; 12]), &mut expected);
        for path in test_decoders() {
            let mut out = [0xff; 8];
            decode_with(1, &src, &mut out, &tables, path).unwrap();
            assert_eq!(out, expected, "{path:?}");
            for len in 0..src.len() {
                assert_eq!(
                    decode_with(1, &src[..len], &mut out, &tables, path),
                    Err(STUCK),
                    "{path:?}, {len} bytes"
                );
            }
        }
    }

    fn test_decoders() -> Vec<Decoder> {
        let mut paths = Vec::with_capacity(3);
        paths.push(Decoder::Scalar);
        #[cfg(target_arch = "x86_64")]
        if simd_supported() {
            paths.push(Decoder::Simd8);
            if std::arch::is_x86_feature_detected!("popcnt") {
                paths.push(Decoder::Simd16);
            }
        }
        paths
    }

    // The inverse of one reset rANS fragment. The terminal state is at or
    // below LOW so a finished lane needs no padding bytes.
    fn encode_fragment(t: &Tables, width: u8, model: u8, symbols: &[u8], dst: &mut Vec<u8>) {
        let group = width - model / 16;
        let model = usize::from(model);
        let mut tail = Vec::new();
        let mut state = LOW;
        for (index, &symbol) in symbols.iter().rev().enumerate() {
            let bucket = (u8::BITS - symbol.leading_zeros()) as usize;
            let (start, freq) = if bucket == 0 {
                (1, t.freq[model][0] - 1)
            } else {
                let freq = t.freq[model][bucket];
                let within = u32::from(symbol) - (1 << (bucket - 1));
                (t.start[model][bucket] + within * freq, freq)
            };
            assert_ne!(freq, 0);
            if index == 0 {
                state = state.min((freq << 16) - 1);
            }
            while state >= freq << 16 {
                tail.push(state as u8);
                state >>= 8;
            }
            state = (state / freq << 16) | (start + state % freq);
        }
        let bytes = 4 + tail.len();
        let header = (group << 6) | 0x10 | (model as u8 & 15);
        if bytes <= 256 {
            dst.extend_from_slice(&[header, (bytes - 1) as u8]);
        } else {
            dst.push(header | 0x20);
            dst.extend_from_slice(&u16::try_from(bytes - 257).unwrap().to_le_bytes());
        }
        dst.extend_from_slice(&state.to_be_bytes());
        dst.extend(tail.into_iter().rev());
    }

    fn stream_fixture(t: &Tables, bc: u8, blocks: usize) -> (Vec<u8>, Vec<u8>, bool) {
        let (widths, per) = lane_layout(bc);
        let stride = per * widths.len();
        let positions = per * blocks;
        let ctrl7 = t.ctrl7.iter().position(|&ctrl| ctrl != 0).unwrap();
        let mut queues = Vec::new();
        let mut expected = vec![0; blocks * stride];
        let mut pattern = 0xca82_fe37_u32;
        let mut long = false;
        for (lane, &width) in widths.iter().enumerate() {
            let split = (5 + lane * 3).min(positions);
            let mut encoded = Vec::new();
            for (part, positions) in [0..split, split..positions].into_iter().enumerate() {
                if positions.is_empty() {
                    continue;
                }
                let reserved = lane < 2 || (bc >= 6 && lane == 15);
                let group = if reserved || part == 1 {
                    width
                } else {
                    width - (lane % 4) as u8
                };
                let model = group * 16 + ((lane * 7 + part * 3) % 16) as u8;
                let mask = ((1u16 << (group + 1)) - 1) as u8;
                let symbols: Vec<_> = positions
                    .map(|pos| {
                        pattern ^= pattern << 13;
                        pattern ^= pattern >> 17;
                        pattern ^= pattern << 5;
                        let symbol = match lane {
                            0 | 1 => 0, // Use the zero endpoint and index references.
                            15 if bc == 6 && pos.is_multiple_of(2) => 10,
                            15 if bc == 6 => 0,
                            15 if bc == 7 && pos.is_multiple_of(2) => (ctrl7 & 31) as u8,
                            15 if bc == 7 => (ctrl7 >> 5) as u8,
                            _ => pattern as u8 & mask,
                        };
                        expected[pos / per * stride + lane * per + pos % per] = symbol;
                        symbol
                    })
                    .collect();
                let start = encoded.len();
                encode_fragment(t, width, model, &symbols, &mut encoded);
                long |= encoded[start] & 0x20 != 0;
            }
            queues.push(encoded.into_iter());
        }
        let mut stream = Vec::new();
        let mut verified = vec![0; expected.len()];
        lanes_scalar(
            t,
            widths,
            per,
            blocks,
            |lane| {
                let byte = queues[lane].next()?;
                stream.push(byte);
                Some(byte)
            },
            &mut verified,
        )
        .unwrap();
        assert_eq!(verified, expected, "generated BC{bc}, {blocks} blocks");
        assert!(queues.iter().all(|lane| lane.len() == 0), "BC{bc}, {blocks} blocks");
        (stream, expected, long)
    }

    #[test]
    fn packed_lanes_match_on_every_layout_and_at_truncation() {
        let t = Tables::parse_with(BUILTIN, false).unwrap();
        let paths = test_decoders();
        for bc in [1, 3, 4, 5, 6, 7] {
            let (widths, per) = lane_layout(bc);
            let block = if matches!(bc, 1 | 4) { 8 } else { 16 };
            for blocks in [1, 17, 513] {
                let (stream, records, long) = stream_fixture(&t, bc, blocks);
                if blocks == 513 {
                    assert!(long, "BC{bc} fixture must use long fragments");
                }
                let mut expected = vec![0; blocks * block];
                decode_with(bc, &stream, &mut expected, &t, Decoder::Scalar).unwrap();

                let cuts: Vec<_> = if blocks == 1 {
                    (0..stream.len()).collect()
                } else {
                    vec![0, 1, 7, 8, stream.len() / 2, stream.len() - 1]
                };
                for &path in &paths {
                    let mut found = vec![0xff; records.len() + 2];
                    lanes(
                        &t,
                        widths,
                        per,
                        blocks,
                        &stream,
                        &mut found[1..=records.len()],
                        path,
                    )
                    .unwrap();
                    assert_eq!(
                        &found[1..=records.len()],
                        &records,
                        "BC{bc}, {blocks}, {path:?}"
                    );
                    assert_eq!([found[0], found[records.len() + 1]], [0xff; 2]);
                    let mut out = vec![0xff; expected.len()];
                    decode_with(bc, &stream, &mut out, &t, path).unwrap();
                    assert_eq!(out, expected, "BC{bc}, {blocks}, {path:?}");
                    for &len in &cuts {
                        assert_eq!(
                            decode_with(bc, &stream[..len], &mut out, &t, path),
                            Err(STUCK),
                            "BC{bc}, {blocks}, {path:?}, {len} bytes"
                        );
                    }
                }
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn wide_rans_matches_scalar_at_bucket_and_frequency_limits() {
        if !simd_supported() {
            return;
        }
        let t = Tables::parse_with(BUILTIN, false).unwrap();
        let check = |t: &Tables, model: u8| {
            let used = usize::from(model) / 16 + 2;
            for bucket in 0..used {
                let bounds = &t.start[usize::from(model)];
                let start = bounds[bucket];
                let end = bounds[bucket + 1] - 1;
                let slots = [
                    start.saturating_sub(1),
                    start,
                    (start + 1).min(end),
                    end,
                    end.saturating_sub(1),
                    (end + 1).min(u16::MAX.into()),
                    start + (end - start) / 2,
                    0,
                    u16::MAX.into(),
                    1,
                    start + (end - start) / 3,
                    (start + 17).min(end),
                    start + (end - start) / 5,
                    (start + 255).min(end),
                    start + (end - start) / 7,
                    (start + 511).min(end),
                ];
                let states = std::array::from_fn(|i| {
                    ([0x0101, 0x1234, 0xffff][i % 3] << 16) | slots[i]
                });
                // SAFETY: simd_supported checked AVX2 and the older SIMD requirements.
                let (wide, next) = unsafe { avx2::decode_step(t, model, &states) };
                let (prior, prior_next) = x86::decode_step(t, model, &states);
                for (i, &state) in states.iter().enumerate() {
                    let mut scalar = Lane {
                        phase: 3,
                        model,
                        x: state,
                        left: 1,
                        ..Lane::default()
                    };
                    scalar.step(t);
                    let expected = (u32::from(scalar.out.unwrap()), scalar.x);
                    assert_eq!((wide[i], next[i]), expected, "model {model}, {state:#x}");
                    assert_eq!((prior[i], prior_next[i]), expected, "model {model}, {state:#x}");
                }
            }
        };
        for model in 0..MODELS as u8 {
            check(&t, model);
        }
        // The parser permits model 0 to have one slot in either bucket.
        for freqs in [[1u16, u16::MAX], [u16::MAX, 1u16]] {
            let mut bytes = BUILTIN.to_vec();
            for (bucket, freq) in freqs.into_iter().enumerate() {
                bytes[bucket * 2..][..2].copy_from_slice(&freq.to_le_bytes());
            }
            check(&Tables::parse_with(&bytes, false).unwrap(), 0);
        }
    }

    #[test]
    fn preferred_decoder_respects_features_and_the_scalar_override() {
        let paths = test_decoders();
        let force = scalar_forced_from(std::env::var_os("LARP_BCPACK_SCALAR").as_deref());
        let expected = if force { Decoder::Scalar } else { *paths.last().unwrap() };
        assert_eq!(decoder(), expected);
    }

    #[test]
    fn bcpack_scalar_switch_parses_1_only() {
        use std::ffi::OsStr;
        assert!(!scalar_forced_from(None));
        assert!(!scalar_forced_from(Some(OsStr::new(""))));
        assert!(!scalar_forced_from(Some(OsStr::new("0"))));
        assert!(scalar_forced_from(Some(OsStr::new("1"))));
    }
}
