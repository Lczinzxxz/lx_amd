//! Vector kernels for the active DSP's interleaved spectra.

use std::arch::x86_64::*;

use super::{Complex, FFT_SIZE, HALF_BINS, Spectrum};

pub(super) const BINS_PER_VECTOR: usize = 4;

#[inline]
#[target_feature(enable = "avx2")]
fn complex_mul(x: __m256, h: __m256) -> __m256 {
    let real = _mm256_mul_ps(_mm256_moveldup_ps(x), h);
    let imag = _mm256_mul_ps(_mm256_movehdup_ps(x), _mm256_permute_ps::<0xB1>(h));
    // Use separate operations to keep the same rounding as the scalar DSP.
    _mm256_addsub_ps(real, imag)
}

#[target_feature(enable = "avx2")]
pub(super) fn fft_stage(buf: &mut [Complex; FFT_SIZE], twiddles: &[Complex]) {
    let half = twiddles.len();
    let (weights, _) = twiddles.as_chunks::<BINS_PER_VECTOR>();
    for block in buf.chunks_exact_mut(half * 2) {
        let (lo, hi) = block.split_at_mut(half);
        let (lo, _) = lo.as_chunks_mut::<BINS_PER_VECTOR>();
        let (hi, _) = hi.as_chunks_mut::<BINS_PER_VECTOR>();
        for ((lo, hi), w) in lo.iter_mut().zip(hi).zip(weights) {
            // SAFETY: each array contains four repr(C) pairs of f32s.
            unsafe {
                let lo = lo.as_mut_ptr().cast::<f32>();
                let hi = hi.as_mut_ptr().cast::<f32>();
                let u = _mm256_loadu_ps(lo);
                let t = complex_mul(_mm256_loadu_ps(hi), _mm256_loadu_ps(w.as_ptr().cast()));
                _mm256_storeu_ps(lo, _mm256_add_ps(u, t));
                _mm256_storeu_ps(hi, _mm256_sub_ps(u, t));
            }
        }
    }
}

#[target_feature(enable = "avx2")]
pub(super) fn sum_partitions<'a>(
    bins: &mut Spectrum,
    mut partitions: impl Iterator<Item = (&'a Spectrum, &'a Spectrum)>,
) {
    // Keep the sum in registers for two partitions while preserving their order.
    while let Some(first) = partitions.next() {
        if let Some(second) = partitions.next() {
            mac(bins, [first, second]);
        } else {
            mac(bins, [first]);
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn mac<const N: usize>(bins: &mut Spectrum, partitions: [(&Spectrum, &Spectrum); N]) {
    for bin in (0..HALF_BINS).step_by(BINS_PER_VECTOR) {
        // SAFETY: HALF_BINS is a multiple of four. Every load and store fits
        // four Complex values in its own spectrum, without alignment requirements.
        unsafe {
            let dst = bins.as_mut_ptr().add(bin).cast::<f32>();
            let mut sum = _mm256_loadu_ps(dst);
            for (x, h) in partitions {
                let x = _mm256_loadu_ps(x.as_ptr().add(bin).cast());
                let h = _mm256_loadu_ps(h.as_ptr().add(bin).cast());
                sum = _mm256_add_ps(sum, complex_mul(x, h));
            }
            _mm256_storeu_ps(dst, sum);
        }
    }
}
