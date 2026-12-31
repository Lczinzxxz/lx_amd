//! What an instruction's name says of its operands, taken apart once for each opcode.
//! `build.rs` counts this file as part of every shader: nothing here is tracked by itself.

use std::sync::LazyLock;

use super::Encoding;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Names {
    pub salu: (u8, u8, u8),
    pub valu: (u8, [u8; 3]),
    pub data: u8,
    pub pair: bool,
    pub vop3b: bool,
    /// A VOP3 opcode of two sources.
    pub two_sources: bool,
    /// `v_*_co_ci_u32`.
    pub carries: bool,
    /// A VOP3P opcode of two sources.
    pub packed_pair: bool,
}

impl Names {
    fn of(name: &str) -> Self {
        Self {
            salu: salu_dwords(name),
            valu: valu_dwords(name),
            data: data_dwords(name),
            pair: ds_pair(name),
            vop3b: VOP3B.contains(&name),
            two_sources: VOP3_TWO_SOURCES.contains(&name),
            carries: name.ends_with("_co_ci_u32"),
            packed_pair: name.starts_with("v_pk_") && !name.contains("_fma_") && !name.contains("_mad_"),
        }
    }
}

const OPCODES: usize = 1024;

/// `name`: that of the opcode.
pub(super) fn of(encoding: Encoding, opcode: u16, name: Option<&'static str>) -> &'static Names {
    static KNOWN: LazyLock<Vec<std::sync::OnceLock<Names>>> =
        LazyLock::new(|| (0..32 * OPCODES).map(|_| std::sync::OnceLock::new()).collect());
    static NONE: LazyLock<Names> = LazyLock::new(|| Names::of(""));
    match (name, usize::from(opcode)) {
        (Some(name), op) if op < OPCODES => KNOWN[encoding as usize * OPCODES + op].get_or_init(|| Names::of(name)),
        _ => &NONE,
    }
}

/// VOP3-only opcodes that take two sources (the rest take three).
const VOP3_TWO_SOURCES: &[&str] = &[
    "v_add_f64",
    "v_mul_f64",
    "v_min_f64",
    "v_max_f64",
    "v_ldexp_f64",
    "v_mul_lo_u32",
    "v_mul_hi_u32",
    "v_mul_lo_i32",
    "v_mul_hi_i32",
    "v_trig_preop_f64",
    "v_lshlrev_b64",
    "v_lshrrev_b64",
    "v_ashrrev_i64",
    "v_add_nc_u16",
    "v_sub_nc_u16",
    "v_mul_lo_u16",
    "v_lshrrev_b16",
    "v_ashrrev_i16",
    "v_max_u16",
    "v_max_i16",
    "v_min_u16",
    "v_min_i16",
    "v_add_nc_i16",
    "v_sub_nc_i16",
    "v_add_co_u32",
    "v_sub_co_u32",
    "v_subrev_co_u32",
    "v_pack_b32_f16",
    "v_cvt_pknorm_i16_f16",
    "v_cvt_pknorm_u16_f16",
    "v_lshlrev_b16",
    "v_interp_p1ll_f16",
    "v_readlane_b32",
    "v_writelane_b32",
    "v_ldexp_f32",
    "v_bfm_b32",
    "v_bcnt_u32_b32",
    "v_mbcnt_lo_u32_b32",
    "v_mbcnt_hi_u32_b32",
    "v_cvt_pknorm_i16_f32",
    "v_cvt_pknorm_u16_f32",
    "v_cvt_pk_u16_u32",
    "v_cvt_pk_i16_i32",
    "v_sub_nc_i32",
    "v_add_nc_i32",
];

/// VOP3 opcodes whose bits 14:8 hold a scalar destination instead of `abs`/`opsel`.
pub(super) const VOP3B: &[&str] = &[
    "v_add_co_u32",
    "v_sub_co_u32",
    "v_subrev_co_u32",
    "v_add_co_ci_u32",
    "v_sub_co_ci_u32",
    "v_subrev_co_ci_u32",
    "v_div_scale_f32",
    "v_div_scale_f64",
    "v_mad_u64_u32",
    "v_mad_i64_i32",
];

/// LDS opcodes on two addresses (`ds_read2_b32`...), with `offset0`/`offset1`.
pub(crate) fn ds_pair(name: &str) -> bool {
    name.split('_').any(|t| {
        ["read2", "write2", "wrxchg2"]
            .iter()
            .any(|p| t.starts_with(p))
    })
}

fn type_dwords(token: &str) -> u8 {
    match token {
        "b64" | "u64" | "i64" | "f64" => 2,
        _ => 1,
    }
}

fn salu_dwords(name: &str) -> (u8, u8, u8) {
    match name {
        "s_lshl_b64" | "s_lshr_b64" | "s_ashr_i64" | "s_bfe_u64" | "s_bfe_i64"
        | "s_bitcmp0_b64" | "s_bitcmp1_b64" => (2, 2, 1),
        "s_bfm_b64" | "s_bitset0_b64" | "s_bitset1_b64" | "s_bitreplicate_b64_b32" => (2, 1, 1),
        "s_bcnt0_i32_b64" | "s_bcnt1_i32_b64" | "s_ff0_i32_b64" | "s_ff1_i32_b64"
        | "s_flbit_i32_b64" | "s_flbit_i32_i64" => (1, 2, 2),
        _ => {
            let n = type_dwords(name.rsplit('_').next().unwrap_or(""));
            (n, n, n)
        }
    }
}

fn valu_dwords(name: &str) -> (u8, [u8; 3]) {
    let parts: Vec<&str> = name.split('_').collect();
    match name {
        "v_lshlrev_b64" | "v_lshrrev_b64" | "v_ashrrev_i64" => (2, [1, 2, 2]),
        "v_ldexp_f64" | "v_trig_preop_f64" | "v_cmp_class_f64" | "v_cmpx_class_f64" => {
            (2, [2, 1, 2])
        }
        "v_mad_u64_u32" | "v_mad_i64_i32" => (2, [1, 1, 2]),
        "v_qsad_pk_u16_u8" | "v_mqsad_pk_u16_u8" => (2, [2, 1, 2]),
        "v_mqsad_u32_u8" => (4, [2, 1, 4]),
        "v_frexp_exp_i32_f64" => (1, [2; 3]),
        _ if parts.len() == 4 && parts[1] == "cvt" => {
            (type_dwords(parts[2]), [type_dwords(parts[3]); 3])
        }
        _ => {
            let n = type_dwords(parts.last().copied().unwrap_or(""));
            (n, [n; 3])
        }
    }
}

pub(crate) fn data_dwords(name: &str) -> u8 {
    let mut n: u8 = 1;
    for token in name.split('_') {
        n = match token {
            "dwordx2" | "x2" | "xy" | "b64" | "u64" | "i64" | "f64" => 2,
            "dwordx3" | "xyz" | "b96" => 3,
            "dwordx4" | "xyzw" | "b128" => 4,
            "dwordx8" => 8,
            "dwordx16" => 16,
            _ => n,
        };
    }
    if name.contains("cmpswap") {
        n *= 2;
    }
    if name.contains("format_d16") {
        n = n.div_ceil(2);
    }
    n
}
