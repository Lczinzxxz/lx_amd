//! `LARP_F16_NATIVE=1` (off): the console's 16-bit float results, narrowed
//! toward zero (`v_cvt_pkrtz_f16_f32`, the title's 16-bit interpolation) by a
//! shorter sequence than the bit path of `Lower::f16_bits`, which gives the
//! same bits for every input.
//!
//! From Bogdy V2.4's `f16native`. What the bit path costs: about 42 DXIL
//! operations per narrowing, most of them the path of results below the
//! smallest normal half (a variable shift with a sticky bit and a tie test).
//! The short form uses only operations whose result D3D fixes exactly:
//! integer arithmetic, bit casts, `Round_z` (to an integer, exact by
//! definition) and `fptoui` of an integer-valued float under 2^11 (22
//! operations). Narrowing to nearest even keeps `Lower::f16_bits_rne`, which
//! is shorter still (17), so Bogdy's nearest-even form and its per-operation
//! "exact" variants and operation counting are not carried over.
//!
//! It changes the DXIL of the programs that narrow toward zero, so it is in
//! `LATER_SWITCHES` (part of the shader cache key only when set).

/// Whether translations take the short toward-zero form (`LARP_F16_NATIVE`:
/// `1`, `on`, `true` or `yes`; anything else, or unset, keeps the bit path).
pub fn f16_native_live() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parse(std::env::var("LARP_F16_NATIVE").ok().as_deref()))
}

fn parse(asked: Option<&str>) -> bool {
    asked.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// CPU models of the two emitted sequences, operation for operation as
/// `Lower::f16_bits` (the bit path) and `Lower::f16_short_rtz` emit them (u32
/// wrapping arithmetic; shifts as the hardware takes them, by the low 5 bits).
#[cfg(test)]
pub(crate) mod model {
    pub fn emulated(x: u32, rtz: bool) -> u32 {
        let t = x >> 16;
        let sign = t & 0x8000;
        let a = x & 0x7FFF_FFFF;
        let rebased = a.wrapping_sub(0x3800_0000);
        let normal = if rtz {
            rebased >> 13
        } else {
            let lsb = (rebased >> 13) & 1;
            let up = rebased.wrapping_add(0xFFF).wrapping_add(lsb);
            up >> 13
        };
        let (inf, big) = (0x7C00, if rtz { 0x7BFF } else { 0x7C00 });
        let normal = if normal >= inf { big } else { normal };
        let normal = if a == 0x7F80_0000 { inf } else { normal };
        let e = a >> 23;
        let s = 126u32.wrapping_sub(e);
        let s = if s > 31 { 31 } else { s };
        let mant = (a & 0x7F_FFFF) | 0x80_0000;
        let mant = if e == 0 { 0 } else { mant };
        let q = mant.wrapping_shr(s);
        let den = if rtz {
            q
        } else {
            let s1 = s.wrapping_sub(1);
            let half = mant.wrapping_shr(s1) & 1;
            let below = 1u32.wrapping_shl(s1).wrapping_sub(1);
            let rest = u32::from(mant & below != 0);
            let lsb = q & 1;
            let tie = rest | lsb;
            let up = half & tie;
            q.wrapping_add(up)
        };
        let small = a < 0x3880_0000;
        let r = if small { den } else { normal };
        let is_nan = a > 0x7F80_0000;
        let nan = ((a >> 13) & 0x3FF) | 0x7E00;
        let r = if is_nan { nan } else { r };
        r | sign
    }

    /// `Lower::f16_short_rtz`: toward zero.
    pub fn short_rtz(x: u32) -> u32 {
        let t = x >> 16;
        let sign = t & 0x8000;
        let a = x & 0x7FFF_FFFF;
        let rebased = a.wrapping_sub(0x3800_0000);
        let normal = rebased >> 13;
        let inf = 0x7C00;
        let over = normal >= inf;
        // An overflow is the largest half toward zero; an infinity stays one.
        let big = if over { 0x7BFF } else { normal };
        let normal = if a == 0x7F80_0000 { inf } else { big };
        // Below the smallest normal half: |x| * 2^24 (the exponent field moved up
        // by 24), truncated, is the half's bits; an f32 denormal gives 0.
        let f = f32::from_bits(a.wrapping_add(0x0C00_0000)).trunc();
        let den = f as u32;
        let small = a < 0x3880_0000;
        let r = if small { den } else { normal };
        let is_nan = a > 0x7F80_0000;
        let nan = ((a >> 13) & 0x3FF) | 0x7E00;
        let r = if is_nan { nan } else { r };
        r | sign
    }
}

#[cfg(test)]
mod tests {
    use super::model::{emulated, short_rtz};
    use super::parse;

    #[test]
    fn the_switch_is_off_unless_asked() {
        assert!(!parse(None));
        assert!(!parse(Some("0")));
        assert!(!parse(Some("report")));
        assert!(parse(Some("1")));
        assert!(parse(Some(" On ")));
    }

    /// The f32 of half `h`, exactly, built in f64 (independent of both forms).
    fn widen(h: u32) -> u32 {
        let sign = (h & 0x8000) << 16;
        let e = (h >> 10) & 0x1F;
        let m = h & 0x3FF;
        if e == 0x1F {
            return sign | 0x7F80_0000 | m << 13;
        }
        let v = if e == 0 {
            f64::from(m) * 2f64.powi(-24)
        } else {
            f64::from(m + 1024) * 2f64.powi(e as i32 - 25)
        };
        (v as f32).to_bits() | sign
    }

    /// IEEE binary16 of the f32 `x` toward zero (an overflow gives the largest
    /// half), from its exact value in f64. As the console narrows: an f32
    /// denormal reads as zero; a NaN keeps the top of its payload, quieted.
    fn ieee_rtz(x: u32) -> u32 {
        let sign = (x >> 16) & 0x8000;
        let a = x & 0x7FFF_FFFF;
        if a > 0x7F80_0000 {
            return sign | 0x7E00 | ((a >> 13) & 0x3FF);
        }
        if a == 0x7F80_0000 {
            return sign | 0x7C00;
        }
        if a < 0x80_0000 {
            return sign;
        }
        let v = f64::from(f32::from_bits(a));
        if v < 2f64.powi(-14) {
            return sign | (v * 2f64.powi(24)).trunc() as u32;
        }
        let mut e = v.log2().floor() as i32;
        // (log2 of a value just under a power of two may round up)
        if 2f64.powi(e) > v {
            e -= 1;
        }
        if e > 15 {
            return sign | 0x7BFF;
        }
        let m = (v / 2f64.powi(e - 10)).trunc() as u32;
        sign | ((e + 15) as u32) << 10 | (m - 1024)
    }

    /// Every half, widened, narrows back to itself in both forms; NaNs as the console's.
    #[test]
    fn every_half_round_trips_in_both_forms() {
        for h in 0..=0xFFFFu32 {
            let x = widen(h);
            let nan = (h & 0x7FFF) > 0x7C00;
            let want = if nan { (h & 0x8000) | 0x7E00 | (h & 0x3FF) } else { h };
            assert_eq!(ieee_rtz(x), want, "reference h={h:#06x}");
            assert_eq!(emulated(x, true), want, "emulation h={h:#06x}");
            assert_eq!(short_rtz(x), want, "short h={h:#06x}");
        }
    }

    /// A fixed sample of f32 bit patterns: every top 19 bits (sign, exponent,
    /// top 10 mantissa bits) with the low 13 bits at the rounding edges and
    /// two pseudo-random values.
    fn sample() -> impl Iterator<Item = u32> {
        const LOW: [u32; 12] = [0, 1, 0x7FF, 0x800, 0x801, 0xFFE, 0xFFF, 0x1000, 0x1001, 0x17FF, 0x1800, 0x1FFF];
        let mut seed = 0x9E37_79B9u32;
        (0..1u32 << 19).flat_map(move |hi| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = seed >> 19;
            LOW.iter().copied().chain([r, r ^ 0x1555]).map(move |lo| hi << 13 | lo)
        })
    }

    /// The emulation is IEEE toward zero and the short form is the emulation,
    /// bit for bit, on the sample.
    #[test]
    fn sampled_f32_short_form_is_the_emulation_is_ieee() {
        for x in sample() {
            let e = emulated(x, true);
            assert_eq!(e, ieee_rtz(x), "emulation vs IEEE x={x:#010x}");
            assert_eq!(short_rtz(x), e, "short vs emulation x={x:#010x}");
        }
    }

    /// Every f32 bit pattern: `cargo test --release -p larp-shader -- --ignored f16_every_f32`.
    #[test]
    #[ignore = "2^32 inputs; run with --release"]
    fn f16_every_f32() {
        for x in 0..=u32::MAX {
            assert_eq!(short_rtz(x), emulated(x, true), "x={x:#010x}");
        }
    }
}
