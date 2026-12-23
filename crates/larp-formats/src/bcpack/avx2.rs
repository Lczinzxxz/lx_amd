//! 16-lane AVX2 BCPack rANS schedule, adapted from Zeex64 (GPL-3.0-or-later).

use super::{BUCKETS, Error, LOW, Lane, ROUND_BYTES, STUCK, Tables};
use std::arch::x86_64::*;

const LANES: usize = 16;

#[derive(Clone, Copy)]
struct V(__m256i, __m256i);

macro_rules! each {
    ($f:expr, $($a:expr),*) => {
        V($f($($a.0),*), $f($($a.1),*))
    };
}

#[inline]
#[target_feature(enable = "avx2")]
fn load(a: &[u32; LANES]) -> V {
    // SAFETY: two unaligned vectors fit in the array.
    unsafe {
        V(
            _mm256_loadu_si256(a.as_ptr().cast()),
            _mm256_loadu_si256(a.as_ptr().add(8).cast()),
        )
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn store(a: &mut [u32; LANES], v: V) {
    // SAFETY: two unaligned vectors fit in the array.
    unsafe {
        _mm256_storeu_si256(a.as_mut_ptr().cast(), v.0);
        _mm256_storeu_si256(a.as_mut_ptr().add(8).cast(), v.1);
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn load16(a: &[u16; LANES]) -> __m256i {
    // SAFETY: one unaligned vector fits in the array.
    unsafe { _mm256_loadu_si256(a.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx2")]
fn splat(value: u32) -> V {
    let v = _mm256_set1_epi32(value as i32);
    V(v, v)
}

#[inline]
#[target_feature(enable = "avx2")]
fn mask(bits: u32) -> V {
    let low = _mm256_setr_epi32(1, 2, 4, 8, 16, 32, 64, 128);
    let high = _mm256_setr_epi32(256, 512, 1024, 2048, 4096, 8192, 16384, 32768);
    let v = _mm256_set1_epi32(bits as i32);
    V(
        _mm256_cmpeq_epi32(_mm256_and_si256(v, low), low),
        _mm256_cmpeq_epi32(_mm256_and_si256(v, high), high),
    )
}

#[inline]
#[target_feature(enable = "avx2")]
fn bits(v: V) -> u32 {
    let low = _mm256_movemask_ps(_mm256_castsi256_ps(v.0)) as u32;
    let high = _mm256_movemask_ps(_mm256_castsi256_ps(v.1)) as u32;
    low | high << 8
}

#[inline]
#[target_feature(enable = "avx2")]
fn select(a: V, b: V, m: V) -> V {
    each!(_mm256_blendv_epi8, a, b, m)
}

#[inline]
#[target_feature(enable = "avx2")]
fn narrow(v: V) -> __m256i {
    _mm256_permute4x64_epi64::<0b11_01_10_00>(_mm256_packus_epi32(v.0, v.1))
}

#[inline]
#[target_feature(enable = "avx2")]
fn widen(v: __m256i) -> V {
    V(
        _mm256_cvtepu16_epi32(_mm256_castsi256_si128(v)),
        _mm256_cvtepu16_epi32(_mm256_extracti128_si256::<1>(v)),
    )
}

/// Each set lane's rank among eight lanes, or 0x80 to zero an unset lane
/// when shuffling the fetched bytes into place.
static RANKS: [[u8; 8]; 256] = {
    let mut table = [[0x80; 8]; 256];
    let mut mask = 0;
    while mask < 256 {
        let (mut lane, mut rank) = (0, 0);
        while lane < 8 {
            if mask >> lane & 1 != 0 {
                table[mask][lane] = rank;
                rank += 1;
            }
            lane += 1;
        }
        mask += 1;
    }
    table
};

/// The first k set lanes of each byte mask, in schedule order.
static LOWEST: [[u8; 256]; ROUND_BYTES + 1] = {
    let mut table = [[0; 256]; ROUND_BYTES + 1];
    let mut mask = 0usize;
    while mask < 256 {
        let mut rest = mask;
        let mut k = 1;
        while k <= ROUND_BYTES {
            rest &= rest.saturating_sub(1);
            table[k][mask] = (mask ^ rest) as u8;
            k += 1;
        }
        mask += 1;
    }
    table
};

#[inline(always)]
fn lowest(lanes: u32, count: usize) -> u32 {
    let low = (lanes & 0xff) as usize;
    let low_count = low.count_ones() as usize;
    if low_count >= count {
        u32::from(LOWEST[count][low])
    } else {
        low as u32 | u32::from(LOWEST[count - low_count][(lanes >> 8) as usize]) << 8
    }
}

/// The current model per lane, transposed for sixteen parallel bucket searches.
struct Models {
    bounds: [[u16; LANES]; BUCKETS - 1],
    freq: [[u16; LANES]; BUCKETS],
    recip: [[u16; LANES]; BUCKETS],
}

impl Models {
    fn new() -> Self {
        Self {
            bounds: [[i16::MAX as u16; LANES]; BUCKETS - 1],
            freq: [[1; LANES]; BUCKETS],
            recip: [[0; LANES]; BUCKETS],
        }
    }

    fn set(&mut self, tables: &Tables, lane: usize, model: u8) {
        let model = usize::from(model);
        self.freq[0][lane] = (tables.freq[model][0] - 1) as u16;
        for bucket in 1..BUCKETS {
            let start = tables.start[model][bucket];
            // Bias the last slot before each bucket for a signed comparison.
            // For unused buckets start is 65536, so nothing compares above it.
            self.bounds[bucket - 1][lane] = (start - 1) as u16 ^ 0x8000;
            self.freq[bucket][lane] = tables.freq[model][bucket] as u16;
            // ceil(2^32 / f) - 1, shifted down, is floor(65535 / f).
            let recip = tables.recip[model][bucket];
            self.recip[bucket][lane] = (recip.saturating_sub(1) >> 16) as u16;
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn rans(models: &Models, x: V) -> (V, V) {
    let slot = each!(_mm256_and_si256, x, splat(0xffff));
    let slots = narrow(slot);
    let sign = _mm256_set1_epi16(i16::MIN);
    let zero = _mm256_setzero_si256();
    let one = _mm256_set1_epi16(1);
    let signed_slots = _mm256_xor_si256(slots, sign);
    let mut freq = load16(&models.freq[0]);
    let (mut bound, mut bucket, mut recip) = (sign, zero, zero);
    for (k, edge) in models.bounds.iter().enumerate() {
        let edge = load16(edge);
        let above = _mm256_cmpgt_epi16(signed_slots, edge);
        bound = _mm256_blendv_epi8(bound, edge, above);
        freq = _mm256_blendv_epi8(freq, load16(&models.freq[k + 1]), above);
        recip = _mm256_blendv_epi8(recip, load16(&models.recip[k + 1]), above);
        bucket = _mm256_sub_epi16(bucket, above);
    }
    let start = _mm256_add_epi16(_mm256_xor_si256(bound, sign), one);
    let offset = _mm256_sub_epi16(slots, start);
    // recip = floor(65535 / freq). With a 16-bit offset, the high half of
    // the product is at most one below the exact quotient. Correct it with
    // the unsigned remainder comparison. Bucket zero never divides.
    let estimate = _mm256_mulhi_epu16(offset, recip);
    let rem = _mm256_sub_epi16(offset, _mm256_mullo_epi16(estimate, freq));
    let below = _mm256_cmpgt_epi16(_mm256_xor_si256(freq, sign), _mm256_xor_si256(rem, sign));
    let correction = _mm256_andnot_si256(below, one);
    let quotient = widen(_mm256_andnot_si256(
        _mm256_cmpeq_epi16(bucket, zero),
        _mm256_add_epi16(estimate, correction),
    ));
    let bucket = widen(bucket);
    let freq = widen(freq);
    let base_symbol = each!(_mm256_srli_epi32::<1>, each!(_mm256_sllv_epi32, splat(1), bucket));
    let symbol = each!(_mm256_add_epi32, base_symbol, quotient);
    // Use 32-bit subtraction so a bucket-zero slot of 0 wraps as in Lane::step.
    let offset = each!(_mm256_sub_epi32, slot, widen(start));
    let remainder = each!(_mm256_sub_epi32, offset, each!(_mm256_mullo_epi32, quotient, freq));
    let next = each!(
        _mm256_add_epi32,
        each!(_mm256_mullo_epi32, each!(_mm256_srli_epi32::<16>, x), freq),
        remainder
    );
    (symbol, next)
}

#[inline]
#[target_feature(enable = "avx2,ssse3,popcnt")]
fn fetch_bytes(src: &[u8], fetch: u32) -> V {
    let word = if let Some(bytes) = src.first_chunk::<ROUND_BYTES>() {
        u64::from_le_bytes(*bytes)
    } else {
        let mut bytes = [0; ROUND_BYTES];
        bytes[..src.len()].copy_from_slice(src);
        u64::from_le_bytes(bytes)
    };
    let low = (fetch & 0xff) as usize;
    let ranks_low = u64::from_le_bytes(RANKS[low]);
    // Upper lanes follow all the fetched lower lanes, while 0x80 still zeros.
    let ranks_high = u64::from_le_bytes(RANKS[(fetch >> 8) as usize])
        + 0x0101_0101_0101_0101 * u64::from(low.count_ones());
    let spread = _mm_shuffle_epi8(
        _mm_cvtsi64_si128(word as i64),
        _mm_set_epi64x(ranks_high as i64, ranks_low as i64),
    );
    V(
        _mm256_cvtepu8_epi32(spread),
        _mm256_cvtepu8_epi32(_mm_srli_si128::<8>(spread)),
    )
}

#[inline]
#[target_feature(enable = "avx2,sse4.1")]
fn store_record_bytes(dst: &mut [u8], row: __m128i) {
    match dst.len() {
        16 => {
            // SAFETY: the destination fits one unaligned vector.
            unsafe { _mm_storeu_si128(dst.as_mut_ptr().cast(), row) };
        }
        8 | 12 => {
            // SAFETY: the destination has at least eight bytes.
            unsafe { _mm_storel_epi64(dst.as_mut_ptr().cast(), row) };
            if dst.len() == 12 {
                dst[8..].copy_from_slice(&_mm_extract_epi32::<2>(row).to_le_bytes());
            }
        }
        _ => unreachable!("BCPack record width"),
    }
}

/// Decodes the same rounds as the scalar scheduler.
///
/// # Safety
/// The processor must support AVX2, SSE4.1, SSSE3 and POPCNT.
#[target_feature(enable = "avx2,sse4.1,ssse3,popcnt")]
pub(super) unsafe fn lanes(
    tables: &Tables,
    widths: &[u8],
    per: usize,
    src: &[u8],
    records: &mut [u8],
) -> Result<(), Error> {
    assert!(matches!(widths.len(), 12 | 16) && matches!(per, 1 | 2));
    let stride = widths.len() * per;
    assert!(records.len().is_multiple_of(stride));
    let mut records = records.chunks_exact_mut(stride);
    let positions = records.len() * per;
    let live = (1u32 << widths.len()) - 1;

    let mut headers = [Lane::default(); LANES];
    for (header, &width) in headers.iter_mut().zip(widths) {
        header.width = width;
    }
    let mut models = Models::new();
    let zero = splat(0);
    let sign = splat(0x8000_0000);
    let low = splat(LOW ^ 0x8000_0000);
    let (mut x, mut left, mut latch, mut out, mut symbols) = (zero, zero, zero, zero, zero);
    let (mut latched, mut holding, mut stalled, mut payload, mut reset, mut done) = (0, 0, 0, 0, 0, 0);
    let mut need = live;
    let (mut next, mut idle, mut pos) = (0, 0, 0);
    let mut even = _mm_setzero_si128();
    while pos < positions {
        let active = !stalled & live;
        let stepping = active & payload;
        let mut taking_header = active & !payload & latched;
        if taking_header != 0 {
            let (mut bytes, mut lengths) = ([0; LANES], [0; LANES]);
            store(&mut bytes, latch);
            store(&mut lengths, left);
            need |= taking_header;
            latched &= !taking_header;
            while taking_header != 0 {
                let lane = taking_header.trailing_zeros() as usize;
                let bit = 1 << lane;
                let header = &mut headers[lane];
                let new_model = header.phase == 0;
                header.latch = Some(bytes[lane] as u8);
                header.step(tables);
                if new_model {
                    models.set(tables, lane, header.model);
                    reset = (reset & !bit) | (u32::from(header.reset) << lane);
                }
                lengths[lane] = header.left;
                if header.phase == 3 {
                    payload |= bit;
                }
                taking_header &= taking_header - 1;
            }
            left = load(&lengths);
        }

        let old = x;
        let below = each!(_mm256_cmpeq_epi32, each!(_mm256_srli_epi32::<24>, x), zero);
        let read = each!(_mm256_and_si256, below, mask(stepping & latched));
        let extended = each!(_mm256_or_si256, each!(_mm256_slli_epi32::<8>, x), latch);
        x = select(x, extended, read);
        left = each!(_mm256_add_epi32, left, read);
        latched &= !bits(read);

        let decoded_v = each!(
            _mm256_and_si256,
            mask(stepping),
            each!(_mm256_cmpgt_epi32, each!(_mm256_xor_si256, x, sign), low)
        );
        let decoded = bits(decoded_v);
        if decoded != 0 {
            let (symbol, state) = rans(&models, x);
            x = select(x, state, decoded_v);
            out = select(out, symbol, decoded_v);
            holding |= decoded;
        }
        let drained = bits(each!(_mm256_cmpeq_epi32, left, zero));
        need = (need & !stepping) | (stepping & !drained & !latched);
        let ended = stepping & !decoded & drained;
        if ended != 0 {
            payload &= !ended;
            need = (need & !ended) | (ended & !latched);
            // The final read is discarded at a fragment boundary; a reset
            // zeroes the carried state.
            x = select(x, each!(_mm256_andnot_si256, mask(reset), old), mask(ended));
            let mut ends = ended;
            while ends != 0 {
                headers[ends.trailing_zeros() as usize].phase = 0;
                ends &= ends - 1;
            }
        }

        let waiting = holding & done;
        let finished = if pos + 1 == positions { done } else { 0 };
        let available = &src[next..];
        let fetch = lowest(need & live & !waiting & !finished, available.len().min(ROUND_BYTES));
        let taken = fetch.count_ones();
        let late = if taken as usize == ROUND_BYTES {
            u32::MAX << (u32::BITS - fetch.leading_zeros())
        } else {
            0
        };
        stalled = (need & late) | waiting;
        if taken != 0 {
            latch = select(latch, fetch_bytes(available, fetch), mask(fetch));
            latched |= fetch;
            next += taken as usize;
        }

        let deliver = !stalled & holding & live;
        let mut moved = deliver != 0;
        if moved {
            symbols = select(symbols, out, mask(deliver));
            holding &= !deliver;
            done |= deliver;
        }
        if done == live {
            let packed = narrow(symbols);
            let row = _mm_packus_epi16(
                _mm256_castsi256_si128(packed),
                _mm256_extracti128_si256::<1>(packed),
            );
            if per == 1 {
                store_record_bytes(records.next().expect("one record per position"), row);
            } else if pos.is_multiple_of(2) {
                even = row;
            } else {
                let record = records.next().expect("one record per position pair");
                let (lower, upper) = record.split_at_mut(16);
                store_record_bytes(lower, _mm_unpacklo_epi8(even, row));
                store_record_bytes(upper, _mm_unpackhi_epi8(even, row));
            }
            done = 0;
            pos += 1;
            moved = true;
        }
        idle = if taken > 0 || moved { 0 } else { idle + 1 };
        if idle > 3 {
            return Err(STUCK);
        }
    }
    Ok(())
}

#[cfg(test)]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn decode_step(
    tables: &Tables,
    model: u8,
    states: &[u32; LANES],
) -> ([u32; LANES], [u32; LANES]) {
    let mut models = Models::new();
    for lane in 0..LANES {
        models.set(tables, lane, model);
    }
    let (symbols, next) = rans(&models, load(states));
    let (mut a, mut b) = ([0; LANES], [0; LANES]);
    store(&mut a, symbols);
    store(&mut b, next);
    (a, b)
}
