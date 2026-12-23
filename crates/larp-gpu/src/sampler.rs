//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

#[cfg(feature = "diagnostics")]
mod audit;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

/// D3D12_MIP_LOD_BIAS_MIN and D3D12_MIP_LOD_BIAS_MAX.
const BIAS_RANGE: (f32, f32) = (-16.0, 15.99);

/// A console address mode (1 ... 5) as the host's, else clamp.
fn address_mode(mode: u32) -> D3D12_TEXTURE_ADDRESS_MODE {
    match mode {
        1..=5 => D3D12_TEXTURE_ADDRESS_MODE(mode as i32),
        _ => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    }
}

/// A console comparison function (1 ... 8) as the host's, else never.
fn comparison_func(func: u32) -> D3D12_COMPARISON_FUNC {
    match func {
        1..=8 => D3D12_COMPARISON_FUNC(func as i32),
        _ => D3D12_COMPARISON_FUNC_NEVER,
    }
}

/// An LOD bound the host takes: NaN becomes `fallback`, infinities the
/// largest finite values.
fn finite_lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() { fallback } else { value.clamp(-f32::MAX, f32::MAX) }
}

/// A border colour component in the host's range, 0 for NaN.
fn border_component(value: f32) -> f32 {
    if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) }
}

impl Fields {
    /// The host's description. Values out of the host's bounds (the title can
    /// send a NaN) come out inside them; the others as they are.
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        // CreateSamplerX encodes point sampling as ANISO_POINT on both
        // axes. At 1x this is one point tap: D3D12's anisotropic filter
        // would blend neighbouring texels and force linear mip filtering,
        // so the plain point filter (with the requested mip filter) is
        // used (from allan v44).
        let point_1x = self.mag == 2 && self.min == 2 && self.anisotropy == 1;
        // `LARP_ANISOTROPY_ALL=1` (with `LARP_ANISOTROPY`; off unless set, jaxe v2026.12.15.3): trilinear
        // samplers (linear in, out and between mips, no comparison or min/max reduction) filter
        // anisotropically too, as a driver's forced 16x does. Point, comparison and reduction
        // samplers stay as they are.
        let forced = anisotropy_all()
            && anisotropy_floor().is_some()
            && self.mag == 1
            && self.min == 1
            && self.mip == 2
            && self.mode == 0
            && !(2..=7).contains(&self.compare);
        let aniso = !point_1x && (self.mag >= 2 || self.min >= 2 || forced);
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        let min_lod = finite_lod(self.min_lod, 0.0);
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: address_mode(self.address[0]),
            AddressV: address_mode(self.address[1]),
            AddressW: address_mode(self.address[2]),
            MipLODBias: if self.bias.is_nan() { 0.0 } else { self.bias.clamp(BIAS_RANGE.0, BIAS_RANGE.1) },
            MaxAnisotropy: if aniso {
                capped(raised(self.anisotropy.clamp(if forced { 2 } else { 1 }, 16), true, anisotropy_floor()), anisotropy_cap())
            } else {
                1
            },
            ComparisonFunc: comparison_func(self.compare),
            BorderColor: self.border.map(border_component),
            MinLOD: min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                min_lod
            } else {
                finite_lod(self.max_lod, min_lod).max(min_lod)
            },
        }
    }
}

/// `LARP_ANISOTROPY=<2..16>` (off unless set, from jaxe v2026.12.13.1): samplers the title
/// made anisotropic filter at this level at least (the console build asks for 2x to 8x):
/// sharper ground and road textures at flat angles; other samplers stay as they are.
pub(crate) fn anisotropy_floor() -> Option<u32> {
    static FLOOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        let floor = std::env::var("LARP_ANISOTROPY")
            .ok()
            .and_then(|v| v.trim().trim_end_matches(['x', 'X']).parse::<u32>().ok())
            .filter(|n| (2..=16).contains(n));
        if let Some(n) = floor {
            tracing::info!(n, "samplers: anisotropic ones filter at this level at least (LARP_ANISOTROPY)");
        }
        floor
    })
}

/// `LARP_ANISOTROPY_ALL=1` (with `LARP_ANISOTROPY`): trilinear samplers filter anisotropically too.
pub(crate) fn anisotropy_all() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_ANISOTROPY_ALL").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("samplers: trilinear ones filter anisotropically too (LARP_ANISOTROPY_ALL)");
        }
        on
    })
}

/// `LARP_MAX_ANISOTROPY=<1..15>` (off unless set, from Allan v48): the most the samplers the
/// title makes at run time filter at, after `LARP_ANISOTROPY`'s floor: less texture bandwidth at
/// grazing angles for a little less sharpness on roads. Static samplers of pipelines keep their level.
pub(crate) fn anisotropy_cap() -> Option<u32> {
    static CAP: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let cap = std::env::var("LARP_MAX_ANISOTROPY")
            .ok()
            .and_then(|v| v.trim().trim_end_matches(['x', 'X']).parse::<u32>().ok())
            .filter(|n| (1..16).contains(n));
        if let Some(n) = cap {
            tracing::info!(n, "samplers: anisotropic ones filter at this level at most (LARP_MAX_ANISOTROPY)");
        }
        cap
    })
}

/// `level` at most `cap` where there is one.
pub(crate) fn capped(level: u32, cap: Option<u32>) -> u32 {
    cap.map_or(level, |n| level.min(n).max(1))
}

/// The level a sampler filters at on the host: the title's `level`, raised to `floor` when
/// the sampler is anisotropic (its filter says so and its level is over 1).
pub(crate) fn raised(level: u32, anisotropic: bool, floor: Option<u32>) -> u32 {
    match floor {
        Some(n) if anisotropic && level > 1 => level.max(n).min(16),
        _ => level,
    }
}

/// The bias the host gets. With `on`, the console's secondary bias (word 12, signed 1.4) is added
/// to the first (clancy 87084ed, aura d81dd77); else, and without one, the first as it is.
fn level_bias(first: f32, second: f32, on: bool) -> f32 {
    let second = if on && second.is_finite() { second.clamp(-2.0, 31.0 / 16.0) } else { 0.0 };
    if second == 0.0 {
        return first;
    }
    let first = if first.is_finite() { first } else { 0.0 };
    (first + second).clamp(BIAS_RANGE.0, BIAS_RANGE.1)
}

/// `LARP_SECOND_LOD_BIAS=1`: off unless set.
fn second_lod_bias() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool_opt_in(&ON, "LARP_SECOND_LOD_BIAS", "samplers' secondary level bias added")
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    let desc = Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: level_bias(f(11), f(12), second_lod_bias()),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host();
    #[cfg(feature = "diagnostics")]
    audit::observe(words[11], &desc);
    desc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secondary_level_bias_is_added_only_when_asked() {
        assert_eq!(super::level_bias(-0.25, -1.0, false), -0.25);
        assert_eq!(super::level_bias(-0.25, -1.0, true), -1.25);
        assert_eq!(super::level_bias(0.0, -5.0, true), -2.0);
        assert_eq!(super::level_bias(1.0, f32::NAN, true), 1.0);
    }

    fn words() -> [u32; 27] {
        let mut words = [0; 27];
        words[1] = 1;
        words[2] = 1;
        words[3] = 2;
        words[6..9].copy_from_slice(&[1, 3, 5]);
        words[10] = 8.0f32.to_bits();
        words[11] = (-0.5f32).to_bits();
        words[16] = 4;
        words[17] = 0.25f32.to_bits();
        words[20] = 1.0f32.to_bits();
        words
    }

    #[test]
    fn values_the_host_takes_stay_as_they_are() {
        let desc = console(&words());
        assert_eq!([desc.AddressU.0, desc.AddressV.0, desc.AddressW.0], [1, 3, 5]);
        assert_eq!(desc.MipLODBias, -0.5);
        assert_eq!(desc.ComparisonFunc.0, 4);
        assert_eq!(desc.BorderColor, [0.25, 0.0, 0.0, 1.0]);
        assert_eq!((desc.MinLOD, desc.MaxLOD), (0.0, 8.0));
    }

    #[test]
    fn values_the_host_refuses_come_into_its_bounds() {
        let mut words = words();
        words[6..9].copy_from_slice(&[0, 99, 3]);
        words[9] = f32::NAN.to_bits();
        words[10] = (-5.0f32).to_bits();
        words[11] = f32::NAN.to_bits();
        words[16] = 99;
        words[17] = f32::NAN.to_bits();
        words[18] = 2.0f32.to_bits();
        let desc = console(&words);
        assert_eq!([desc.AddressU, desc.AddressV, desc.AddressW], [D3D12_TEXTURE_ADDRESS_MODE_CLAMP; 3]);
        assert_eq!(desc.MipLODBias, 0.0);
        assert_eq!(desc.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);
        assert_eq!((desc.BorderColor[0], desc.BorderColor[1]), (0.0, 1.0));
        assert_eq!((desc.MinLOD, desc.MaxLOD), (0.0, 0.0));
        words[11] = 100.0f32.to_bits();
        assert_eq!(console(&words).MipLODBias, 15.99);
    }

    fn point_1x() -> [u32; 27] {
        let mut words = [0; 27];
        words[1..5].copy_from_slice(&[2, 2, 1, 1]);
        words[6..9].fill(1);
        words[10] = 12.0f32.to_bits();
        words[13] = 1;
        words[16] = 1;
        words
    }

    #[test]
    fn one_tap_point_preserves_the_requested_mip_filter() {
        let mut words = point_1x();
        let desc = console(&words);
        assert_eq!(desc.Filter, D3D12_FILTER_MIN_MAG_MIP_POINT);
        assert_eq!((desc.MinLOD, desc.MaxLOD, desc.MaxAnisotropy), (0.0, 12.0, 1));
        words[3] = 2;
        assert_eq!(console(&words).Filter, D3D12_FILTER_MIN_MAG_POINT_MIP_LINEAR);
    }

    #[test]
    fn anisotropic_linear_and_multiple_taps_keep_anisotropy() {
        for (xy, ratio) in [(3, 1), (3, 4), (3, 16), (2, 4)] {
            let mut words = point_1x();
            words[1..3].fill(xy);
            words[3] = 2;
            words[13] = ratio;
            let desc = console(&words);
            assert_eq!(desc.Filter, D3D12_FILTER_ANISOTROPIC);
            assert_eq!(desc.MaxAnisotropy, ratio);
        }
    }
}
