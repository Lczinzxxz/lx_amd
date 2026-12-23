//! Bounded sample of the console sampler descriptions materialized by the host.

use std::ffi::OsStr;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use windows::Win32::Graphics::Direct3D12::D3D12_SAMPLER_DESC;

const SWITCH: &str = "LARP_MIP_AUDIT";
const LIMIT: u32 = 256;

fn enabled(value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1"))
}

pub(super) fn observe(guest_bias: u32, desc: &D3D12_SAMPLER_DESC) {
    static AUDIT: OnceLock<Option<Audit>> = OnceLock::new();
    let Some(audit) = AUDIT.get_or_init(|| {
        enabled(std::env::var_os(SWITCH).as_deref()).then(Audit::default)
    }) else {
        return;
    };
    if let Some(sample) = audit.record(guest_bias, desc) {
        let [comparison, min_max, invalid_lod, fixed_lod, point, filtered] = sample.filters;
        let [at_most_minus_one, below_zero, zero, above_zero, at_least_one, non_finite] = sample.bias;
        tracing::info!(
            materializations = sample.total,
            bias_bits_changed = sample.changed,
            comparison,
            min_max,
            invalid_lod,
            fixed_lod,
            point,
            filtered,
            at_most_minus_one,
            below_zero,
            zero,
            above_zero,
            at_least_one,
            non_finite,
            "LARP_MIP_AUDIT: console sampler materializations"
        );
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    total: u32,
    changed: u32,
    filters: [u32; 6],
    bias: [u32; 6],
}

#[derive(Default)]
struct Audit {
    sample: Mutex<Sample>,
    complete: AtomicBool,
}

impl Audit {
    fn record(&self, guest_bias: u32, desc: &D3D12_SAMPLER_DESC) -> Option<Sample> {
        if self.complete.load(Relaxed) {
            return None;
        }
        let mut sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        if sample.total == LIMIT {
            return None;
        }

        sample.total += 1;
        sample.changed += u32::from(guest_bias != desc.MipLODBias.to_bits());
        sample.filters[filter_class(desc) as usize] += 1;
        sample.bias[bias_bucket(desc.MipLODBias)] += 1;

        if sample.total == LIMIT {
            self.complete.store(true, Relaxed);
        }
        matches!(sample.total, 1 | 16 | 64 | LIMIT).then_some(*sample)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilterClass {
    Comparison,
    MinMax,
    InvalidLod,
    FixedLod,
    Point,
    Filtered,
}

fn filter_class(desc: &D3D12_SAMPLER_DESC) -> FilterClass {
    // D3D12 puts the reduction in bits 8:7 and the min/mag/aniso flags in 4, 2, 6.
    let filter = desc.Filter.0;
    match (filter >> 7) & 3 {
        1 => FilterClass::Comparison,
        2 | 3 => FilterClass::MinMax,
        _ if !desc.MinLOD.is_finite() || !desc.MaxLOD.is_finite() || desc.MinLOD > desc.MaxLOD => {
            FilterClass::InvalidLod
        }
        _ if desc.MinLOD == desc.MaxLOD => FilterClass::FixedLod,
        _ if filter & 0x54 == 0 => FilterClass::Point,
        _ => FilterClass::Filtered,
    }
}

fn bias_bucket(bias: f32) -> usize {
    match bias {
        b if !b.is_finite() => 5,
        b if b <= -1.0 => 0,
        b if b < 0.0 => 1,
        0.0 => 2,
        b if b < 1.0 => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler;

    fn words(bias: u32) -> [u32; 27] {
        let mut words = [0; 27];
        words[1] = 1;
        words[2] = 1;
        words[3] = 2;
        words[10] = 32.0_f32.to_bits();
        words[11] = bias;
        words
    }

    #[test]
    fn mip_audit_gate_is_opt_in() {
        assert!(!enabled(None));
        for value in ["", "0", "off", "auto", "10"] {
            assert!(!enabled(Some(OsStr::new(value))));
        }
        assert!(enabled(Some(OsStr::new("1"))));
    }

    #[test]
    fn mip_audit_distinguishes_sampler_classes_from_host_descs() {
        let base = words(0);
        let classify = |change: &[(usize, u32)]| {
            let mut words = base;
            for &(at, value) in change {
                words[at] = value;
            }
            filter_class(&sampler::console(&words))
        };
        assert_eq!(classify(&[]), FilterClass::Filtered);
        assert_eq!(classify(&[(16, 4)]), FilterClass::Comparison);
        for mode in [1, 2] {
            assert_eq!(classify(&[(5, mode), (16, 4)]), FilterClass::MinMax);
        }
        assert_eq!(classify(&[(1, 0), (2, 0)]), FilterClass::Point);
        assert_eq!(classify(&[(3, 0)]), FilterClass::FixedLod);
        // The sampler's description brings these into the host's bounds.
        assert_eq!(classify(&[(9, 40.0_f32.to_bits())]), FilterClass::FixedLod);
        assert_eq!(classify(&[(10, f32::NAN.to_bits())]), FilterClass::FixedLod);
        assert_eq!(classify(&[(1, 3), (2, 3), (13, 8)]), FilterClass::Filtered);
    }

    #[test]
    fn mip_audit_counts_bias_bits_and_stops_at_the_limit() {
        let audit = Audit::default();
        let biases = [-1.0_f32, -0.5, -0.0, 0.5, 1.0, f32::from_bits(0x7fc0_0007)];
        let mut checkpoints = Vec::new();
        let mut last = None;
        for (i, bias) in biases.into_iter().cycle().take(LIMIT as usize + 32).enumerate() {
            let original = bias.to_bits();
            let mut desc = sampler::console(&words(original));
            if bias.is_nan() {
                // The host gets 0; the counter's non-finite bucket is still tried.
                assert_eq!(desc.MipLODBias, 0.0);
                desc.MipLODBias = bias;
            }
            assert_eq!(desc.MipLODBias.to_bits(), original);
            // One synthetic difference, including the sign of zero, to exercise the bit counter.
            let guest_bias = if i == 2 { 0.0_f32.to_bits() } else { original };
            if let Some(sample) = audit.record(guest_bias, &desc) {
                checkpoints.push(sample.total);
                last = Some(sample);
            }
        }
        let last = last.unwrap();
        assert_eq!(checkpoints, [1, 16, 64, LIMIT]);
        assert_eq!(last.bias, [43, 43, 43, 43, 42, 42]);
        assert_eq!(last.filters, [0, 0, 0, 0, 0, LIMIT]);
        assert_eq!(last.changed, 1);
        assert_eq!(audit.sample.lock().unwrap().total, LIMIT);
    }
}
