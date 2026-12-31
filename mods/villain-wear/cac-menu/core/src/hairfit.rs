//! Hairstyles and the head they are made for (Modmee 0.31.19 hairfit.inc / hairwear.inc, Modmee; built on Z-ROX
//! research, credit "KLVS and Z-ROX", GPL-3.0-or-later). Facts from the title's 1.0.2.1 wardrobe and drawable tables:
//! each style's base drawable rig (1 = women's fr1, 2 = men's mr1), whether a hat state exists on that rig, and its cut
//! family (the base drawable's cut before the rig suffix). A rig tag is not proof of a fit on every sculpted head.
//!
//! [`rig_twin`]: a style worn on the other body is swapped for the same cut made for that body, only where Modmee
//! checked the pair in game (owner 12-13: "take what you can from Modmee"; their 0.31.17 Mullet fit).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub item: u32,
    /// 1 = made for the women's rig, 2 = the men's rig.
    pub body: u8,
    /// A hat state exists on that rig.
    pub hat: bool,
    pub family: u8,
}

/// Sorted by item.
pub const STYLES: [Style; 196] = [
    Style { item: 0x0099_fbbc, body: 1, hat: true, family: 1 },
    Style { item: 0x02a9_c05c, body: 2, hat: false, family: 2 },
    Style { item: 0x0497_8c49, body: 1, hat: false, family: 3 },
    Style { item: 0x0532_d9d4, body: 1, hat: true, family: 3 },
    Style { item: 0x0666_cda6, body: 2, hat: false, family: 2 },
    Style { item: 0x0776_d216, body: 2, hat: false, family: 4 },
    Style { item: 0x07ac_3411, body: 2, hat: false, family: 4 },
    Style { item: 0x07f3_877b, body: 1, hat: false, family: 5 },
    Style { item: 0x08b6_4701, body: 2, hat: false, family: 2 },
    Style { item: 0x0a04_cd26, body: 1, hat: true, family: 6 },
    Style { item: 0x0ad3_d798, body: 2, hat: false, family: 2 },
    Style { item: 0x0c51_7518, body: 1, hat: true, family: 3 },
    Style { item: 0x0ed3_b80b, body: 1, hat: false, family: 5 },
    Style { item: 0x1037_c777, body: 2, hat: false, family: 7 },
    Style { item: 0x1435_edb4, body: 1, hat: false, family: 8 },
    Style { item: 0x16c2_6e5d, body: 2, hat: false, family: 2 },
    Style { item: 0x19d1_5847, body: 2, hat: false, family: 4 },
    Style { item: 0x1a13_788b, body: 1, hat: true, family: 3 },
    Style { item: 0x1a89_f2ea, body: 2, hat: false, family: 9 },
    Style { item: 0x1b4d_bfc8, body: 1, hat: true, family: 1 },
    Style { item: 0x1d01_3211, body: 1, hat: false, family: 2 },
    Style { item: 0x1db8_7671, body: 2, hat: false, family: 2 },
    Style { item: 0x1df8_fc92, body: 2, hat: false, family: 2 },
    Style { item: 0x2049_fb9c, body: 2, hat: false, family: 2 },
    Style { item: 0x211e_c1b3, body: 2, hat: true, family: 10 },
    Style { item: 0x2410_0908, body: 2, hat: false, family: 2 },
    Style { item: 0x25c8_8d91, body: 2, hat: false, family: 2 },
    Style { item: 0x2800_ef5a, body: 2, hat: false, family: 9 },
    Style { item: 0x282b_1106, body: 2, hat: false, family: 2 },
    Style { item: 0x28d0_14d8, body: 2, hat: false, family: 4 },
    Style { item: 0x29c6_bda7, body: 2, hat: true, family: 10 },
    Style { item: 0x2ee7_4408, body: 2, hat: false, family: 7 },
    Style { item: 0x2f59_d6c2, body: 1, hat: false, family: 2 },
    Style { item: 0x30d3_1103, body: 2, hat: false, family: 10 },
    Style { item: 0x30e2_175c, body: 2, hat: false, family: 2 },
    Style { item: 0x317d_a28b, body: 2, hat: false, family: 2 },
    Style { item: 0x32e4_d122, body: 1, hat: false, family: 3 },
    Style { item: 0x3454_0d68, body: 2, hat: false, family: 4 },
    Style { item: 0x3697_b067, body: 2, hat: false, family: 4 },
    Style { item: 0x36da_eace, body: 1, hat: false, family: 11 },
    Style { item: 0x3a9d_2ad2, body: 2, hat: false, family: 2 },
    Style { item: 0x3b76_e107, body: 2, hat: true, family: 10 },
    Style { item: 0x3cf0_7332, body: 2, hat: false, family: 12 },
    Style { item: 0x3f0a_22d4, body: 2, hat: false, family: 4 },
    Style { item: 0x419f_fb4e, body: 1, hat: false, family: 2 },
    Style { item: 0x4337_6406, body: 2, hat: false, family: 4 },
    Style { item: 0x4340_4776, body: 2, hat: true, family: 10 },
    Style { item: 0x4471_cc0f, body: 2, hat: false, family: 4 },
    Style { item: 0x448d_8e9b, body: 2, hat: false, family: 13 },
    Style { item: 0x450d_4aca, body: 2, hat: false, family: 2 },
    Style { item: 0x481c_cfc9, body: 2, hat: false, family: 2 },
    Style { item: 0x4942_4d94, body: 2, hat: false, family: 2 },
    Style { item: 0x4bcc_dd45, body: 2, hat: true, family: 9 },
    Style { item: 0x4c4e_cae2, body: 2, hat: false, family: 9 },
    Style { item: 0x4c94_0760, body: 1, hat: true, family: 3 },
    Style { item: 0x4d45_ddc3, body: 2, hat: false, family: 4 },
    Style { item: 0x4dc4_5c70, body: 2, hat: false, family: 2 },
    Style { item: 0x4fb4_048f, body: 2, hat: true, family: 14 },
    Style { item: 0x4fdc_ecf8, body: 2, hat: true, family: 6 },
    Style { item: 0x5063_c02a, body: 1, hat: true, family: 10 },
    Style { item: 0x52aa_6880, body: 2, hat: false, family: 4 },
    Style { item: 0x5437_de07, body: 2, hat: false, family: 2 },
    Style { item: 0x55ea_8b7b, body: 2, hat: false, family: 7 },
    Style { item: 0x56d3_ee57, body: 2, hat: false, family: 2 },
    Style { item: 0x57dc_a7c7, body: 1, hat: false, family: 2 },
    Style { item: 0x597b_4e72, body: 2, hat: false, family: 15 },
    Style { item: 0x59a0_5b59, body: 1, hat: true, family: 1 },
    Style { item: 0x59a5_8b7f, body: 1, hat: true, family: 16 },
    Style { item: 0x5b0c_7950, body: 2, hat: false, family: 4 },
    Style { item: 0x5b6e_6ff1, body: 2, hat: false, family: 17 },
    Style { item: 0x5ff9_f58b, body: 2, hat: false, family: 2 },
    Style { item: 0x61ad_ddbe, body: 1, hat: false, family: 5 },
    Style { item: 0x6291_e9e3, body: 2, hat: false, family: 4 },
    Style { item: 0x63b9_62ee, body: 2, hat: false, family: 15 },
    Style { item: 0x645a_a814, body: 2, hat: true, family: 15 },
    Style { item: 0x655e_f880, body: 1, hat: false, family: 8 },
    Style { item: 0x684b_d597, body: 2, hat: true, family: 18 },
    Style { item: 0x685f_13e9, body: 2, hat: false, family: 4 },
    Style { item: 0x69d7_cbbd, body: 1, hat: false, family: 2 },
    Style { item: 0x6a8a_0aab, body: 2, hat: false, family: 2 },
    Style { item: 0x6d1e_e72f, body: 2, hat: false, family: 7 },
    Style { item: 0x6dec_e159, body: 2, hat: false, family: 13 },
    Style { item: 0x73dc_9fb7, body: 2, hat: true, family: 10 },
    Style { item: 0x755e_af1b, body: 2, hat: false, family: 9 },
    Style { item: 0x75e3_010b, body: 1, hat: true, family: 5 },
    Style { item: 0x7605_d5ae, body: 1, hat: false, family: 11 },
    Style { item: 0x78a8_f1d5, body: 2, hat: false, family: 19 },
    Style { item: 0x78a9_6960, body: 1, hat: false, family: 2 },
    Style { item: 0x79c7_07cf, body: 1, hat: true, family: 5 },
    Style { item: 0x7c47_ae26, body: 2, hat: false, family: 2 },
    Style { item: 0x7d4f_9f5e, body: 2, hat: false, family: 4 },
    Style { item: 0x8092_d98e, body: 1, hat: true, family: 14 },
    Style { item: 0x877b_a630, body: 1, hat: false, family: 20 },
    Style { item: 0x89d3_bd7c, body: 2, hat: true, family: 15 },
    Style { item: 0x8b49_eecc, body: 2, hat: false, family: 9 },
    Style { item: 0x8bb2_3c23, body: 2, hat: false, family: 4 },
    Style { item: 0x8bfe_8fc2, body: 1, hat: false, family: 21 },
    Style { item: 0x8efb_448a, body: 2, hat: true, family: 10 },
    Style { item: 0x8f1e_a0da, body: 1, hat: true, family: 5 },
    Style { item: 0x8f30_9024, body: 2, hat: false, family: 22 },
    Style { item: 0x8f90_32d6, body: 1, hat: true, family: 3 },
    Style { item: 0x8fa0_94ef, body: 1, hat: true, family: 5 },
    Style { item: 0x8fed_d572, body: 2, hat: false, family: 2 },
    Style { item: 0x90c2_4643, body: 2, hat: false, family: 4 },
    Style { item: 0x9121_fb18, body: 1, hat: true, family: 11 },
    Style { item: 0x9321_322f, body: 1, hat: false, family: 3 },
    Style { item: 0x935c_3e48, body: 1, hat: true, family: 1 },
    Style { item: 0x963f_2722, body: 2, hat: false, family: 9 },
    Style { item: 0x96aa_2f0d, body: 1, hat: false, family: 11 },
    Style { item: 0x9908_17b3, body: 1, hat: true, family: 1 },
    Style { item: 0x99b2_e8fc, body: 2, hat: false, family: 2 },
    Style { item: 0x99f3_dad5, body: 2, hat: true, family: 6 },
    Style { item: 0x9a1f_f76a, body: 2, hat: false, family: 4 },
    Style { item: 0xa080_3a27, body: 2, hat: false, family: 2 },
    Style { item: 0xa0fb_660a, body: 2, hat: false, family: 2 },
    Style { item: 0xa16f_66bc, body: 2, hat: true, family: 23 },
    Style { item: 0xa21a_9b35, body: 2, hat: false, family: 9 },
    Style { item: 0xa405_8799, body: 2, hat: false, family: 2 },
    Style { item: 0xa4c2_048e, body: 2, hat: false, family: 2 },
    Style { item: 0xa5b5_0d5c, body: 2, hat: false, family: 2 },
    Style { item: 0xa5e3_0dc0, body: 2, hat: false, family: 2 },
    Style { item: 0xa6be_b8f3, body: 1, hat: false, family: 3 },
    Style { item: 0xab8f_7bdd, body: 2, hat: false, family: 4 },
    Style { item: 0xab94_5cbe, body: 2, hat: false, family: 16 },
    Style { item: 0xacbf_2958, body: 1, hat: false, family: 8 },
    Style { item: 0xae35_55cf, body: 1, hat: true, family: 6 },
    Style { item: 0xae3d_0233, body: 2, hat: false, family: 9 },
    Style { item: 0xae89_3a57, body: 2, hat: false, family: 9 },
    Style { item: 0xaef8_b93e, body: 2, hat: false, family: 19 },
    Style { item: 0xb213_371a, body: 1, hat: true, family: 1 },
    Style { item: 0xb3d8_a9a3, body: 2, hat: false, family: 2 },
    Style { item: 0xb54c_9127, body: 2, hat: false, family: 9 },
    Style { item: 0xb5c4_cb2a, body: 2, hat: false, family: 7 },
    Style { item: 0xb82f_e78d, body: 1, hat: false, family: 5 },
    Style { item: 0xb85b_7b98, body: 1, hat: true, family: 1 },
    Style { item: 0xbd0e_e48c, body: 1, hat: false, family: 20 },
    Style { item: 0xbd5d_e29f, body: 1, hat: false, family: 11 },
    Style { item: 0xbf6f_f707, body: 1, hat: false, family: 5 },
    Style { item: 0xbf9d_1d54, body: 1, hat: true, family: 16 },
    Style { item: 0xc095_a5d1, body: 2, hat: false, family: 4 },
    Style { item: 0xc0c1_78e0, body: 1, hat: true, family: 7 },
    Style { item: 0xc128_c443, body: 2, hat: false, family: 2 },
    Style { item: 0xc176_c4e7, body: 2, hat: false, family: 2 },
    Style { item: 0xc254_87c9, body: 2, hat: false, family: 19 },
    Style { item: 0xc3ae_c1fa, body: 2, hat: true, family: 1 },
    Style { item: 0xc3b5_5dbd, body: 2, hat: false, family: 12 },
    Style { item: 0xc803_c0b1, body: 1, hat: true, family: 1 },
    Style { item: 0xc81a_2fcb, body: 2, hat: true, family: 6 },
    Style { item: 0xc8c8_b6d7, body: 2, hat: false, family: 3 },
    Style { item: 0xc973_cdf1, body: 2, hat: false, family: 2 },
    Style { item: 0xcad7_df59, body: 1, hat: true, family: 6 },
    Style { item: 0xcc19_8669, body: 1, hat: true, family: 3 },
    Style { item: 0xcc9f_8ab2, body: 2, hat: false, family: 2 },
    Style { item: 0xcce8_414e, body: 2, hat: false, family: 2 },
    Style { item: 0xcdb1_18a2, body: 1, hat: true, family: 1 },
    Style { item: 0xcf1d_6034, body: 2, hat: false, family: 2 },
    Style { item: 0xcf53_6098, body: 2, hat: false, family: 2 },
    Style { item: 0xcfae_f1ba, body: 1, hat: false, family: 7 },
    Style { item: 0xd037_834b, body: 1, hat: true, family: 1 },
    Style { item: 0xd3ec_9fe9, body: 1, hat: false, family: 2 },
    Style { item: 0xd4d9_b2d2, body: 2, hat: false, family: 24 },
    Style { item: 0xd5ce_1398, body: 1, hat: false, family: 6 },
    Style { item: 0xd6b0_b4d1, body: 2, hat: true, family: 15 },
    Style { item: 0xd710_692a, body: 2, hat: false, family: 2 },
    Style { item: 0xd7c5_362a, body: 2, hat: true, family: 10 },
    Style { item: 0xd86e_d7cb, body: 2, hat: false, family: 4 },
    Style { item: 0xd8c4_d7b9, body: 2, hat: false, family: 24 },
    Style { item: 0xdb36_e947, body: 1, hat: false, family: 8 },
    Style { item: 0xdb48_8b59, body: 2, hat: false, family: 12 },
    Style { item: 0xdeea_2f5c, body: 1, hat: true, family: 6 },
    Style { item: 0xe104_0419, body: 2, hat: false, family: 4 },
    Style { item: 0xe13b_8318, body: 2, hat: false, family: 2 },
    Style { item: 0xe177_ac06, body: 1, hat: true, family: 15 },
    Style { item: 0xe279_6878, body: 1, hat: false, family: 8 },
    Style { item: 0xe2fd_c745, body: 1, hat: false, family: 11 },
    Style { item: 0xe5ac_8e82, body: 2, hat: false, family: 4 },
    Style { item: 0xe5b0_81a3, body: 1, hat: true, family: 1 },
    Style { item: 0xe6a5_5669, body: 2, hat: false, family: 24 },
    Style { item: 0xe77f_53fc, body: 2, hat: true, family: 18 },
    Style { item: 0xe815_9104, body: 2, hat: false, family: 2 },
    Style { item: 0xe8cb_50f5, body: 1, hat: false, family: 7 },
    Style { item: 0xeac5_4d48, body: 1, hat: true, family: 1 },
    Style { item: 0xebf1_92e4, body: 2, hat: false, family: 2 },
    Style { item: 0xedf7_96f8, body: 2, hat: false, family: 2 },
    Style { item: 0xf002_201b, body: 2, hat: true, family: 10 },
    Style { item: 0xf1cc_5e21, body: 1, hat: true, family: 1 },
    Style { item: 0xf2dd_4d8d, body: 1, hat: false, family: 3 },
    Style { item: 0xf37f_3a4b, body: 1, hat: false, family: 3 },
    Style { item: 0xf627_ee5c, body: 1, hat: true, family: 6 },
    Style { item: 0xfa00_b62e, body: 1, hat: true, family: 5 },
    Style { item: 0xfbbf_3287, body: 2, hat: false, family: 2 },
    Style { item: 0xfbe0_74e4, body: 1, hat: true, family: 1 },
    Style { item: 0xfc0b_f729, body: 1, hat: true, family: 6 },
    Style { item: 0xfc9e_bb2e, body: 2, hat: false, family: 2 },
    Style { item: 0xfe4a_da00, body: 1, hat: false, family: 3 },
    Style { item: 0xff09_2f84, body: 2, hat: true, family: 7 },
];

/// Pairs checked in game: (men's rig style, the women's rig style of the same cut).
/// Platinum Undercut Mullet floats on a female head; Choppy Mullet is its fitted cut (Modmee hairwear.inc).
pub const CHECKED: [(u32, u32); 1] = [(0x30d3_1103, 0x5063_c02a)];

pub fn style(item: u32) -> Option<Style> {
    STYLES.binary_search_by_key(&item, |s| s.item).ok().map(|i| STYLES[i])
}

/// The style to put on `female` (true) or male in place of `item`: the checked same-cut style of that body's rig.
pub fn rig_twin(item: u32, female: bool) -> Option<u32> {
    CHECKED.iter().find_map(|&(men, women)| match (female, item) {
        (true, i) if i == men => Some(women),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_the_mullet_pair_is_one_cut_on_two_rigs() {
        assert!(STYLES.windows(2).all(|w| w[0].item < w[1].item));
        let (u, c) = (style(0x30d3_1103).unwrap(), style(0x5063_c02a).unwrap());
        assert_eq!((u.body, c.body, c.hat), (2, 1, true));
        assert_eq!(u.family, c.family);
        assert_eq!(style(0x07f3_877b).map(|s| s.body), Some(1), "the parlor updo is a women's cut");
    }

    #[test]
    fn only_the_checked_pair_swaps_and_only_onto_a_female_head() {
        assert_eq!(rig_twin(0x30d3_1103, true), Some(0x5063_c02a));
        assert_eq!(rig_twin(0x30d3_1103, false), None);
        assert_eq!(rig_twin(0x5063_c02a, true), None);
        assert_eq!(rig_twin(0x02a9_c05c, true), None, "a men's cut with no checked twin stays");
    }
}
