pub const PEOPLES_PIECES: &str = "People's Pieces";

/// The stand-in's worn (item, slot) pairs, set by the live side each takeover tick (`set_copy_slots`).
pub static COPY_SLOTS: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
static COPY_SLOTS_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn set_copy_slots(pairs: Vec<(u32, u32)>) {
    if let Ok(mut g) = COPY_SLOTS.try_lock() {
        if *g != pairs {
            *g = pairs;
            COPY_SLOTS_REV.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
    }
}

pub fn copy_slots_rev() -> u64 {
    COPY_SLOTS_REV.load(std::sync::atomic::Ordering::Acquire)
}

pub fn copy_slots_snapshot() -> Vec<(u32, u32)> {
    COPY_SLOTS.try_lock().map(|g| g.clone()).unwrap_or_default()
}

/// Eye slots kept in Saved Looks (excluded from `MODEL_ANATOMY_SLOTS` so saved looks can carry eye pieces).
pub const EYE_SLOTS: [u32; 3] = [0xEA24_B45E, 0x87BB_F6B1, 0x53A7_715F];

/// Character-model anatomy slots that belong to the ped model itself, NOT to a Saved Look
/// (all of `ESSENTIAL_ANATOMY_SLOTS` except `EYE_SLOTS` and brows `0x7C50_AD43`).
pub const MODEL_ANATOMY_SLOTS: [u32; 32] = [
    // basetops / basebottoms (+alt, proxy)
    0x3459_6CE1, 0x4E34_7DC1, 0xB094_E700, 0x6EDE_472E, 0x05DC_C7A8, 0x121D_2B2B,
    // bodyuppers / bodylowers (+alt, proxy)
    0x3817_131D, 0x4492_5BFD, 0xCFDF_F07D, 0x4B89_4C48, 0x71D8_70AD, 0xA684_DF51,
    // fullbody
    0xAC82_AD6B, 0x20AA_FA4D, 0x5E03_C64B,
    // heads
    0x378A_D10C, 0xC43C_D230, 0x6132_6BC9,
    // teeth
    0x96ED_AE5C, 0x5CA2_11D2, 0xC348_277E,
    // eyelashes
    0xDE72_533B, 0x9FA9_B61D, 0xDD78_6BF7,
    // eyecaps
    0xF87B_A513, 0xEE60_2204, 0x123A_A1AB,
    // fingernails
    0xB7F3_ECA1, 0xC97C_0C01, 0x2F85_56CD,
    // skintone, fitness
    0x2B7F_9BC8, cac_body_pure::FITNESS_SLOT,
];

/// Returns `true` if `item`'s known engine slot (`COPY_SLOTS` or `people_slots::learned_slot`)
/// is a character-model anatomy slot (`MODEL_ANATOMY_SLOTS`).
pub fn is_model_anatomy_piece(item: u32) -> bool {
    let slot = COPY_SLOTS
        .try_lock()
        .ok()
        .and_then(|g| g.iter().find(|p| p.0 == item).map(|p| p.1))
        .or_else(|| crate::people_slots::learned_slot(item));
    slot.is_some_and(|s| MODEL_ANATOMY_SLOTS.contains(&s))
}

/// Owner 12-13 (hair did not go on Mandy; her bikini changed for a tattoo): a piece no catalog or body table knows
/// gets the catalog category of the slot it is worn in (the stand-in's worn list, else a slot learned from people).
pub fn worn_piece_category(item: u32) -> Option<String> {
    worn_slot_category(known_slot(item)?).map(str::to_string)
}

/// The slot `item` was seen worn in: the stand-in's worn list, else a slot learned from people.
pub fn known_slot(item: u32) -> Option<u32> {
    COPY_SLOTS.try_lock().ok().and_then(|g| g.iter().find(|p| p.0 == item).map(|p| p.1)).or_else(|| crate::people_slots::learned_slot(item))
}

/// Eyelashes (+alt, proxy) and lashes, as in `appearance_logic::PERSON_CATS`.
pub fn is_lash_slot(slot: u32) -> bool {
    matches!(slot, 0xde72_533b | 0x9fa9_b61d | 0xdd78_6bf7 | 0x83a6_64e7)
}

/// Small things on the clothes that no shop sells (primary + alt + proxy, Kerosene metaped.cpp `kAccessories`), with
/// their name on a card: the lamp on the shoulder of Jason's scuba outfit is one.
fn worn_extra(slot: u32) -> Option<&'static str> {
    Some(match slot {
        0xa478_703e | 0x6d70_04fe | 0x3e43_3b5f => "light",
        0x3f7f_3587 | 0x35bc_0933 | 0x3abf_c3ee => "badge",
        0xf833_735a | 0xf463_f569 | 0x3620_668e => "pin",
        0x5374_a87e | 0x98c1_c4ce | 0xae0c_adf3 => "patch",
        0x2bba_24d3 | 0x71c2_ec23 | 0x041e_206d => "belt buckle",
        0x36f7_8b53 | 0x198c_9a6e | 0xbb96_160d => "bag strap",
        0xef9f_3dc2 | 0x46b0_d46f | 0x25ed_e02a => "wings",
        _ => return None,
    })
}

pub fn worn_slot_category(slot: u32) -> Option<&'static str> {
    // an accessory category that stacks: a single pick leaves them on, another outfit takes them off
    if worn_extra(slot).is_some() {
        return Some("Necklaces & Chains");
    }
    Some(match slot {
        // Headwear (primary + alt + proxy, Kerosene metaped.cpp)
        0x9925_c067 | 0x1d79_b81c | 0xf9c3_eb12
        | 0xb8f8_d0ae | 0x2406_af37 | 0x5519_b61a
        | 0x8325_8230 | 0x515c_25f5 | 0xd252_b18f
        | 0xcdd4_aeb5 | 0x1b59_d99e | 0x589a_d0ae => "Hats & Caps",
        0x119f_1244 | 0xfc12_c26e | 0x6aa9_8185 => "Helmets",
        // Accessories (primary + alt + proxy)
        0x7505_ef42 | 0xad29_236e | 0xd06b_d5b2 => "Masks",
        0xd49a_5421 | 0xbe05_4c73 | 0x1c1d_d8ce
        | 0x7a4c_dfc3 | 0xbd36_ae49 | 0x3599_a872 => "Glasses",
        0xeabe_0032 | 0xbf41_715d | 0x8947_a41c => "Gloves",
        0xbcc9_a791 | 0xc721_c2ab | 0x2997_2bf5 => "Headphones & Earbuds",
        0x284f_1925 | 0xc978_9984 | 0x3576_38ea
        | 0x5fc2_9285 | 0xfe75_e818 | 0xe552_53e8 => "Necklaces & Chains",
        0x7939_aa29 | 0x804b_c50d | 0x7b43_4c9a => "Rings",
        0xe42f_a6f7 | 0xa268_acaa | 0x0ca8_9e78 => "Bracelets",
        0x7fe8_4e9e | 0xfa35_111f | 0x5b72_184a => "Watches",
        0x1b2a_e76c | 0x0f33_4493 | 0x4835_f342
        | 0x8ac8_0303 | 0xb37e_0058 => "Piercings & Earrings",
        0x9ee0_c21a | 0xa0d2_7180 | 0x874e_227f | 0x1c25_fcff
        | 0x8d15_0d40 | 0xb699_a081 | 0x5fa9_3914
        | 0xb57e_3aa1 | 0x9b20_585a | 0x6a35_25f3
        | 0xbc87_a0f7 | 0xf8f6_ea7d | 0xb6aa_477f
        | 0x1ed4_d745 | 0x7506_0bed | 0x9899_d996
        | 0x9bd3_32fb | 0x2bef_17a5 | 0x3efb_f17a
        | 0xe193_801e | 0xf6c2_9cf8 | 0x423d_8367
        | 0xeca1_a362 | 0x95c3_92b3 | 0x813b_3d06
        | 0x8fbe_d3b0 => "Bags",
        // Clothing (primary + alt + proxy; story/NPC outfits often use alt* / proxy* slots)
        0x1b3e_549c | 0xd0c4_e8d3 | 0xc4f2_5eb5 => "Shirts",
        0x3f50_f104 | 0xcdc8_e407 | 0xc188_15d6
        | 0xb717_4333 | 0x2530_336d | 0x1d36_a415 => "T-Shirts & Tops",
        0x690f_fee0 | 0x2caa_4535 | 0x332e_92d8 => "Sweatshirts",
        0x70d4_be6a | 0x0818_a780 | 0x7c3c_43e7 => "Hoodies",
        0xb82d_0dba | 0xad66_4d61 | 0x53d3_02d9
        | 0xe06d_30ce | 0xece2_d351 | 0x9deb_fcc2 => "Jackets & Coats",
        0x485e_e834 | 0x52b1_6a2e | 0x995b_4f19
        | 0xac64_1c9a | 0x69be_105f | 0x58fe_d40c => "Vests & Gilets",
        0xe067_789f | 0xf6da_9db6 | 0x9864_7411 => "Dresses & Jumpsuits",
        0x1d4c_528a | 0xc9a2_3663 | 0xaed5_6539 => "Pants",
        0x9173_11a8 | 0x49c1_2ce0 | 0xf5d2_08e9 => "Shorts",
        0xa0e3_ab7f | 0xdab8_7ace | 0xfc36_4cf7 => "Skirts",
        0xf408_b0aa | 0x69aa_3651 | 0xeb06_8982 | 0x4217_f5c3 => "Leggings",
        0x777e_c6ef | 0x2393_dfc8 | 0xabde_f141
        | 0xd7c6_badd | 0xc694_e875 | 0xf861_e7ca => "Shoes",
        0x7b42_0f92 | 0x0f8c_1911 | 0x6034_e61e => "Socks",
        0xa997_270c | 0x0502_8601 | 0xf8b7_60f6 => "Bras & Bikini Tops",
        0x768b_c00a | 0x3e3e_663e | 0xc78a_7e1b
        | 0xb26e_035d | 0x156c_4292 | 0x8be5_b104 => "Underwear",
        0x1fa3_2872 | 0x12e1_16b2 | 0xdbf7_78a1 | 0xf6d4_976d => "Bodysuits & Swimsuits",
        0xf8bb_65be | 0xd619_25ee | 0x67c0_9ec8
        | 0x2385_8dce | 0xdf42_ddf8 | 0x1280_5080
        | 0x8e88_bcde | 0xf310_23b4 | 0xd881_4344 => "Body Armor",
        0x596d_bab8 | 0x37ae_0be7
        | 0x76f0_e272 | 0x35c9_7fe3 | 0x1d59_e7c9
        | 0xbf71_8b3a | 0xd2f5_5047 | 0x398a_31b5
        | 0x877a_2cf7 | 0x8133_2d8c | 0x507c_807d => "Outfits & Uniforms",
        // Non-clothing (never become removable chips via worn_piece_label)
        0x864b_03ae | 0x7c36_89dc | 0xdcee_8c18 => "Hairstyles",
        0x83bc_550a => "Hair Color",
        0x44d2_709f | 0x1a19_ee85 | 0x129c_4311 => "Facial Hair",
        _ if crate::parlor_logic::is_tattoo_slot(slot) => "Tattoos",
        _ => return None,
    })
}

/// A general name for a worn piece no catalog names (owner 12-13: "Item 03FF7..." chips; "describe them generally"),
/// from the slot its worn list gives it: "Top", "Shoes", "Skin detail". `whose` (the story character whose look it
/// came with) is added as "Mandy's top". Not a clothing slot (hair, head, body, skin): empty, no chip.
pub fn worn_piece_label(slot: u32, whose: Option<&str>) -> String {
    let what = match worn_slot_category(slot) {
        _ if worn_extra(slot).is_some() => worn_extra(slot).unwrap_or_default(),
        Some("Masks") => "mask",
        Some("Hats & Caps") => "hat",
        Some("Helmets") => "helmet",
        Some("Glasses") => "glasses",
        Some("Gloves") => "gloves",
        Some("Headphones & Earbuds") => "headphones",
        Some("Necklaces & Chains") => "necklace",
        Some("Rings") => "ring",
        Some("Bracelets") => "bracelet",
        Some("Watches") => "watch",
        Some("Piercings & Earrings") => "piercing",
        Some("Bags") => "bag",
        Some("Shirts") => "shirt",
        Some("T-Shirts & Tops") => "top",
        Some("Sweatshirts") => "sweatshirt",
        Some("Hoodies") => "hoodie",
        Some("Jackets & Coats") => "jacket",
        Some("Vests & Gilets") => "vest",
        Some("Dresses & Jumpsuits") => "dress",
        Some("Pants") => "pants",
        Some("Shorts") => "shorts",
        Some("Skirts") => "skirt",
        Some("Leggings") => "leggings",
        Some("Shoes") => "shoes",
        Some("Socks") => "socks",
        Some("Bras & Bikini Tops") => "bikini top",
        Some("Underwear") => "underwear or swimwear",
        Some("Bodysuits & Swimsuits") => "swimsuit",
        Some("Body Armor") => "armor",
        Some("Outfits & Uniforms") => "outfit piece",
        // owner 12-13: hair, head, body and skin pieces are no clothing: no chip (taking one off stripped Mandy's look)
        _ => return String::new(),
    };
    match whose {
        Some(w) if !w.is_empty() => format!("{w}'s {what}"),
        _ => {
            let mut c = what.chars();
            c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
        }
    }
}

/// Names for the uncatalogued pieces of a worn list (`worn_piece_label`); a second piece of the same kind is
/// numbered ("Mandy's top 2"). `named` says which items a catalog already names (left out).
pub fn worn_piece_labels(worn: &[(u32, u32)], whose: Option<&str>, named: &dyn Fn(u32) -> bool) -> Vec<(u32, String, String)> {
    let mut out: Vec<(u32, String, String)> = Vec::new();
    for &(item, slot) in worn {
        if item == 0 || named(item) || out.iter().any(|(i, _, _)| *i == item) {
            continue;
        }
        let base = worn_piece_label(slot, whose);
        if base.is_empty() {
            continue;
        }
        let n = out.iter().filter(|(_, l, _)| *l == base || l.strip_prefix(base.as_str()).is_some_and(|r| r.starts_with(' ') && r[1..].parse::<u32>().is_ok())).count();
        let category = worn_slot_category(slot).unwrap_or_default().to_string();
        out.push((item, if n == 0 { base } else { format!("{base} {}", n + 1) }, category));
    }
    out
}

#[cfg(test)]
pub(crate) static TEST_COPY_SLOT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
