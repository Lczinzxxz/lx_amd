use super::*;

/// The neutral briefs that go on when a strip leaves the groin bare (owner 12-11: "never a bare torso or groin in a
/// card"): Menyoo "Black Briefs Underwear #01" (F) and "Black Boxers Underwear #01" (M). Look UNVERIFIED in game.
/// Mandy's bikini bottom piece (`0x662d_9bf7`), paired with `PARLOR_BRA` (`0x191c_995c`).
pub const PARLOR_BRIEF_F: u32 = 0x662d_9bf7;
pub const PARLOR_BRIEF_M: u32 = 0x4f17_7835;
/// Low-hash main-table female fallback underwear (`0x008ef27d` Black Patterned Bra #01, `0x04f10343` Swimwear
/// Underwear #01): both hashes are strictly below every `Animal Suits` item (`>= 0x1a63cd8e`), so the fursuit
/// wins when it equips while these keep Lucia covered if the fursuit fails or is still streaming.
pub const FUR_FALLBACK_BRA_F: u32 = 0x008e_f27d;
pub const FUR_FALLBACK_BRIEF_F: u32 = 0x04f1_0343;
/// What covers the groin / a woman's chest (a strip that leaves one of them bare puts the parlor's piece there).
pub const LOWER_COVER: [&str; 11] = ["Pants", "Shorts", "Skirts", "Leggings", "Underwear", "Bikini Bottoms & Leggings", "Dresses & Jumpsuits", "Coveralls & Unitards", "Outfits & Uniforms", "Animal Suits", "Bodysuits & Swimsuits"];
pub const UPPER_COVER: [&str; 11] = [
    "T-Shirts & Tops",
    "Shirts",
    "Hoodies",
    "Sweatshirts",
    "Body Armor",
    "Dresses & Jumpsuits",
    "Coveralls & Unitards",
    "Outfits & Uniforms", "Animal Suits",
    "Bodysuits & Swimsuits",
    "Bras & Bikini Tops",
];

/// The finer slot of a piece of the Menyoo "Underwear" category, which holds bras, briefs and swimsuits alike (owner
/// 12-11: a bra card stripped her bottoms; every Underwear card used the hips view): by its name, "Bras & Bikini Tops"
/// for a bra or bikini top, "Bodysuits & Swimsuits" for a one-piece, None (stays "Underwear": a bottom) otherwise.
/// A piercing's place by its name (owner 12-12: "Nose rings don't go to nose cam", "brow piercings aren't going to brow
/// cam either"): nose, septum, brow, lip, medusa, beauty mark and tongue pieces frame the face, the rest the ear.
pub fn piercing_part(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    ["nose", "septum", "brow", "lip", "medusa", "monroe", "beauty mark", "tongue", "nostril", "bridge", "cheek", "labret"]
        .iter()
        .any(|w| n.contains(w))
        .then_some("Face Piercings")
}

/// Which wrist a Bracelet or Watch sits on (proven offline from `packs.rpf` LOD0 mesh vertex X bounds:
/// `+X` = ped right wrist, `-X` = ped left wrist, spans both = both wrists).
pub fn wrist_part(item: u32) -> &'static str {
    const RIGHT_WRIST: [u32; 20] = [
        0x0aad_7ffb, 0x1411_47a2, 0x1565_74ec, 0x24b8_a213, 0x36f9_4694, 0x4275_e4af, 0x481c_ccc9, 0x5054_794a,
        0x543c_083b, 0x69f2_33a7, 0x75c4_8204, 0x7baf_d722, 0x887b_dc26, 0x8b6b_7699, 0x9595_5ccb, 0x9d35_9a2d,
        0xc80f_00cb, 0xd6ee_987e, 0xde36_a70e, 0xecac_6fce,
    ];
    const BOTH_WRISTS: [u32; 2] = [0x0cce_72ab, 0xc30a_df25];
    if BOTH_WRISTS.binary_search(&item).is_ok() {
        "Bracelets"
    } else if RIGHT_WRIST.binary_search(&item).is_ok() {
        "Right Wrist"
    } else {
        "Left Wrist"
    }
}

/// Full-torso body chains filed under `Necklaces & Chains` frame as `Upper` instead of `Neck`.
pub fn necklace_part(name: &str) -> Option<&'static str> {
    name.to_ascii_lowercase().contains("body chain").then_some("T-Shirts & Tops")
}

pub fn underwear_part(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    let words: Vec<&str> = n.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| matches!(*w, "bodysuit" | "swimsuit" | "one-piece" | "teddy" | "corset" | "monokini")) || n.contains("one piece") {
        return Some("Bodysuits & Swimsuits");
    }
    if words.iter().any(|w| matches!(*w, "bra" | "bralette" | "bandeau")) || n.contains("bikini top") {
        return Some("Bras & Bikini Tops");
    }
    None
}

/// Covers a bare lower (or female upper) with the parlor's briefs (and bra) so removing or replacing a covering
/// garment never leaves the character unclothed in SFW mode.
pub fn cover_bare_pieces(look: &mut Vec<u32>, gender: Option<cac_core::Gender>, cat: &mut dyn FnMut(u32) -> Option<String>) -> bool {
    let cats: Vec<Option<String>> = look.iter().map(|&i| cat(i)).collect();
    let has = |set: &[&str], extra: &[u32]| {
        cats.iter().zip(look.iter()).any(|(k, &i)| {
            extra.contains(&i) || k.as_deref().is_some_and(|k| set.contains(&k))
        })
    };
    let lower = has(&LOWER_COVER, &[PARLOR_BRIEF_F, PARLOR_BRIEF_M, FUR_FALLBACK_BRIEF_F]);
    let upper = has(&UPPER_COVER, &[PARLOR_BRA, FUR_FALLBACK_BRA_F]);
    let mut changed = false;
    if !lower {
        look.push(if gender == Some(cac_core::Gender::Male) { PARLOR_BRIEF_M } else { PARLOR_BRIEF_F });
        changed = true;
    }
    if !upper && gender == Some(cac_core::Gender::Female) {
        look.push(PARLOR_BRA);
        changed = true;
    }
    if changed {
        look.sort_unstable();
        look.dedup();
    }
    changed
}

/// A preview's strip (or replacing a covering garment) left the groin (or a woman's chest) bare: the parlor's briefs
/// (and bra) go on. Never for an external add-on category.
pub fn cover_bare(c: &mut Composed, preview_cat: Option<&str>, gender: Option<cac_core::Gender>, cat: &mut dyn FnMut(u32) -> Option<String>) {
    if preview_cat.is_some_and(cac_core::addon::is_addon_category) {
        return;
    }
    // For female models wearing or previewing an Animal Suit, include low-hash main-table fallback bra/briefs
    // even when nothing was stripped/replaced (e.g. committed base render) so Lucia is never left bare if the
    // fursuit drops or streams slowly, without out-hashing any fursuit (>= 0x1a63cd8e).
    if gender == Some(cac_core::Gender::Female) {
        let animal_suit_hashes: Vec<u32> = c
            .look
            .iter()
            .copied()
            .filter(|&i| cat(i).as_deref() == Some("Animal Suits"))
            .collect();
        // her own fitted copy of a suit (a female fur item) sits over her body: a real bra and briefs under it poke
        // through the chest and the waist (owner 12-20 run, fox and cat suits), so they go on only under a male fit
        if !animal_suit_hashes.is_empty()
            && !animal_suit_hashes.iter().any(|&h| crate::add_items_logic::has_female_fur_copy(h))
            && animal_suit_hashes.iter().all(|&h| h > FUR_FALLBACK_BRA_F && h > FUR_FALLBACK_BRIEF_F)
        {
            if !c.look.contains(&FUR_FALLBACK_BRA_F) {
                c.look.push(FUR_FALLBACK_BRA_F);
            }
            if !c.look.contains(&FUR_FALLBACK_BRIEF_F) {
                c.look.push(FUR_FALLBACK_BRIEF_F);
            }
            c.look.sort_unstable();
            c.look.dedup();
        }
    }
    let replaced_cover = c.replaced.iter().any(|&i| {
        cat(i).as_deref().is_some_and(|k| ONE_PIECE.contains(&k) || UPPER_COVER.contains(&k) || LOWER_COVER.contains(&k))
    });
    if c.stripped.is_empty() && !replaced_cover {
        return;
    }
    cover_bare_pieces(&mut c.look, gender, cat);
}

/// Everything but underwear, stripped while any tattoo is previewed (owner 12-11: "strip them to underwear for
/// visibility, same as the parlor does"): tops, bottoms, one-pieces, shoes and socks, head gear, neck, wrist and hand
/// pieces. Bras, bikini tops, underwear, hair (replaced by `PARLOR_UPDO` for a woman), piercings and makeup stay.
pub const TATTOO_STRIP_ALL: [&str; 30] = [
    "T-Shirts & Tops",
    "Shirts",
    "Hoodies",
    "Sweatshirts",
    "Jackets & Coats",
    "Vests & Gilets",
    "Body Armor",
    "Dresses & Jumpsuits",
    "Coveralls & Unitards",
    "Outfits & Uniforms", "Animal Suits",
    "Bodysuits & Swimsuits",
    "Pants",
    "Shorts",
    "Skirts",
    "Leggings",
    "Bikini Bottoms & Leggings",
    "Shoes",
    "Socks",
    "Masks",
    "Hats & Caps",
    "Helmets",
    "Glasses",
    "Necklaces & Chains",
    "Scarves",
    "Gloves",
    "Watches",
    "Bracelets",
    "Rings",
    "Bags",
];
/// Leg cover: stripped while a leg tattoo is previewed.
pub const TATTOO_STRIP_LEGS: [&str; 10] = [
    "Pants",
    "Shorts",
    "Skirts",
    "Leggings",
    "Bikini Bottoms & Leggings",
    "Dresses & Jumpsuits",
    "Coveralls & Unitards",
    "Outfits & Uniforms", "Animal Suits",
    "Bodysuits & Swimsuits",
];
/// Outer layers over underwear bottoms: stripped while underwear (briefs, bikini bottoms) is previewed.
pub const UNDERWEAR_STRIP_LOWER: [&str; 8] = ["Pants", "Shorts", "Skirts", "Dresses & Jumpsuits", "Coveralls & Unitards", "Outfits & Uniforms", "Animal Suits", "Bodysuits & Swimsuits"];
/// Outer layers over a bra or bikini top: stripped while one is previewed.
pub const UNDERWEAR_STRIP_UPPER: [&str; 12] = [
    "T-Shirts & Tops",
    "Shirts",
    "Hoodies",
    "Sweatshirts",
    "Jackets & Coats",
    "Vests & Gilets",
    "Body Armor",
    "Dresses & Jumpsuits",
    "Coveralls & Unitards",
    "Outfits & Uniforms", "Animal Suits",
    "Bodysuits & Swimsuits",
];
/// Neck and head cover: stripped while a neck or head tattoo is previewed.
pub const TATTOO_STRIP_NECK: [&str; 4] = ["Masks", "Hats & Caps", "Helmets", "Necklaces & Chains"];
/// Upper-body worn slots (Menyoo names.json cat_hash; parlor_logic COVERING_SLOTS' tops plus gloves): a piece with no
/// catalog name whose slot is one of these comes off for a torso, back or arm tattoo (owner 12-12: Lucia's own fishnet
/// sleeves stayed on, an unnamed base piece the category strip could not see).
pub const TOP_COVER_SLOTS: [u32; 10] = [0xb717_4333, 0x3f50_f104, 0x1b3e_549c, 0xb82d_0dba, 0x70d4_be6a, 0x485e_e834, 0x690f_fee0, 0xe067_789f, 0x37ae_0be7, 0xeabe_0032];

/// Whether an unnamed piece's `slot:<hex>` category falls under a top strip.
pub(super) fn slot_covers(cover: &[&str], c: &str) -> bool {
    cover.contains(&"T-Shirts & Tops")
        && c.strip_prefix("slot:").and_then(|h| u32::from_str_radix(h, 16).ok()).is_some_and(|v| TOP_COVER_SLOTS.contains(&v))
}

pub fn hidden_cover(cat: &str) -> Vec<u32> {
    crate::addon_host::hidden_strip_ids_for_cat(cat)
}

/// The clothing categories a previewed tattoo strips (parlor style, owner 12-10): by the area its category names
/// (catalog-tattoo-zones.tsv, applied to the catalog by core `set_tattoo_zones`). An unplaced "Tattoos" item strips
/// nothing.
pub fn tattoo_strip(cat: &str) -> &'static [&'static str] {
    match cat {
        "Left Arm Tattoos" | "Right Arm Tattoos" | "Torso Tattoos" | "Back Tattoos" => &TATTOO_STRIP_TOP,
        "Left Leg Tattoos" | "Right Leg Tattoos" | "Back of Left Leg Tattoos" | "Back of Right Leg Tattoos" => &TATTOO_STRIP_LEGS,
        "Neck Tattoos" | "Face Tattoos" => &TATTOO_STRIP_NECK,
        // underwear is shown uncovered too (owner 12-10 run 12: "underwear should strip other clothing"); a keep still
        // goes under the saved outfit
        "Underwear" | "Bikini Bottoms & Leggings" => &UNDERWEAR_STRIP_LOWER,
        "Bras & Bikini Tops" => &UNDERWEAR_STRIP_UPPER,
        // hair and face are shown uncovered (owner 12-10 run 12: "mask should be taken off when trying to apply new
        // hairs/facial hair")
        "Hairstyles" | "Hair Color" => &["Masks", "Hats & Caps", "Helmets"],
        // the wrist shown bare (owner 12-12: "remove the arm covering to show the watch"): sleeves and gloves off
        "Watches" | "Bracelets" => &["Shirts", "Hoodies", "Sweatshirts", "Jackets & Coats", "Gloves"],
        "Facial Hair" | "Facial Hair & Brow Color" | "Eyebrows" | "Brows" | "Lashes" | "Makeup" | "Lipstick" | "Eyeshadow" | "Eyeliner" | "Blush" | "Grills" => &["Masks", "Helmets"],
        "Toenails" => &["Shoes", "Socks"],
        _ => &[],
    }
}

/// Composes a whole-body preset look owned by a registered external add-on over `base`.
pub fn preset_look(base: &[u32], preset: u32, body: Option<cac_core::Gender>, cat: &mut dyn FnMut(u32) -> Option<String>) -> Composed {
    let g = body.unwrap_or(cac_core::Gender::Any);
    match crate::addon_host::preset_look(preset, g, base, cat) {
        Some((mut look, mut stripped)) => {
            look.truncate(COLL_MAX_ITEMS);
            look.sort_unstable();
            stripped.sort_unstable();
            Composed { look, replaced: Vec::new(), stripped }
        }
        None => Composed { look: base.to_vec(), replaced: Vec::new(), stripped: Vec::new() },
    }
}

/// A preview id that is a whole look and no game item: an external add-on preset or an outfit of the Outfits category
/// (`cac_core::outfits`). Never equipped, never looked up, never in a base.
pub fn is_whole_look(id: u32) -> bool {
    cac_core::addon::is_preset(id) || cac_core::outfits::is_outfit(id)
}

/// Non-clothing appearance categories kept when dressing an outfit over `base`.
pub(super) fn outfit_keeps_category(cat: &str) -> bool {
    matches!(
        cat,
        "Hairstyles"
            | "Hair Color"
            | "Facial Hair"
            | "Facial Hair & Brow Color"
            | "Eyebrows"
            | "Brows"
            | "Lashes"
            | "Makeup"
            | "Lipstick"
            | "Eyeshadow"
            | "Eyeliner"
            | "Blush"
            | "Nails"
            | "Fingernails"
            | "Toenails"
            | "Grills"
    ) || cat == "Tattoos"
        || cat.ends_with(" Tattoos")
}
