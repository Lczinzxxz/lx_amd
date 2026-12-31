//! Per-part RGB material overrides (`data.rpf` map 19, param `0xf574261b` / `0x587b7f6d`) for the 8-part ID-map fur
//! masks (`c69879c5` Fox `060`, `f253ef95` Cat `059`), plus Fox and Cat whole-suit presets.
//!
//! Unlike the 3-zone UNORM tint masks (`86d1eaad`), `c69879c5` and `f253ef95` keep sub-material 7 (`0x12776349`, painted
//! eyes) untouched while sub-materials `0..6` (`0x8ef4face`) accept independent full-RGB overrides.

use std::collections::BTreeMap;

use crate::colourway::{Colourway, ColourwayBook, Lead};
use crate::fur_palette::PaletteTable;

/// File beside the DLL storing per-part RGB material overrides.
pub const MAT_FILE: &str = "villain-wear-mat-colours.txt";

/// Param hash for the per-sub-material main diffuse colour in map-19 material overrides.
pub const PARAM_PART_COLOUR: u32 = 0xf574_261b;
/// Param hash for the per-sub-material shade colour in map-19 material overrides.
pub const PARAM_PART_SHADE: u32 = 0x587b_7f6d;

/// One editable sub-material part of a map-19 ID-map item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatPart {
    pub part: u8,
    pub label: &'static str,
    pub default_rgb: [u8; 3],
    pub default_shade: [u8; 3],
}

/// Static data.rpf map-19 specification for one recolourable ID-map item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatSpec {
    pub item: u32,
    pub mat_key: u32,
    pub label: &'static str,
    /// Exact 8 sub-material shader IDs at slot `+0x10..+0x30` (used to verify live memory before writing).
    pub shaders: [u32; 8],
    /// Exact colour entry count at slot `+0x80`.
    pub colour_count: u32,
    pub parts: &'static [MatPart],
}

/// Fox / Mascot 060 (`c69879c5`, `mat = 0x893dc5f7`, ID map `0_3:5539`): 7 editable parts; part 7 (eyes) stays painted.
pub const FOX_PARTS: &[MatPart] = &[
    MatPart { part: 0, label: "Main Fur", default_rgb: [0xbc, 0x4a, 0x00], default_shade: [0xa8, 0x3c, 0x00] },
    MatPart { part: 1, label: "Cheeks & Brows", default_rgb: [0xbc, 0x4a, 0x00], default_shade: [0xa8, 0x3c, 0x00] },
    MatPart { part: 2, label: "Muzzle & Ruff", default_rgb: [0xd7, 0xd7, 0xd7], default_shade: [0x90, 0x90, 0x90] },
    MatPart { part: 3, label: "Nose Tip", default_rgb: [0x22, 0x1a, 0x15], default_shade: [0x23, 0x15, 0x06] },
    MatPart { part: 4, label: "Inner Ears", default_rgb: [0xac, 0xa8, 0x7c], default_shade: [0x5a, 0x52, 0x33] },
    MatPart { part: 5, label: "Eye Rims", default_rgb: [0x23, 0x23, 0x23], default_shade: [0x32, 0x32, 0x32] },
    MatPart { part: 6, label: "Tongue", default_rgb: [0x7b, 0x0c, 0x0c], default_shade: [0x24, 0x09, 0x06] },
];

/// Cat 059 (`f253ef95`, `mat = 0xb12fbfd1`, ID map `1_3:894`): 7 editable parts; part 7 (eyes/iris) stays painted.
pub const CAT_PARTS: &[MatPart] = &[
    MatPart { part: 0, label: "Main Fur", default_rgb: [0x5b, 0x43, 0x26], default_shade: [0x5b, 0x43, 0x26] },
    MatPart { part: 1, label: "Cheeks", default_rgb: [0x56, 0x42, 0x24], default_shade: [0x50, 0x22, 0x1b] },
    MatPart { part: 2, label: "Muzzle", default_rgb: [0x9f, 0x78, 0x5c], default_shade: [0x50, 0x22, 0x1b] },
    MatPart { part: 3, label: "Nose Tip", default_rgb: [0x6d, 0x39, 0x23], default_shade: [0x50, 0x22, 0x1b] },
    MatPart { part: 4, label: "Inner Ears", default_rgb: [0x68, 0x30, 0x1b], default_shade: [0x6c, 0x33, 0x1c] },
    MatPart { part: 5, label: "Eye Rims", default_rgb: [0x28, 0x28, 0x28], default_shade: [0x32, 0x32, 0x32] },
    MatPart { part: 6, label: "Eye Outer", default_rgb: [0x80, 0x65, 0x3c], default_shade: [0x50, 0x22, 0x1b] },
];

pub const SPECS: &[MatSpec] = &[
    MatSpec {
        item: 0xc698_79c5,
        mat_key: 0x893d_c5f7,
        label: "Fox Mascot Mask",
        shaders: [0x8ef4_face, 0x8ef4_face, 0xe61a_cf75, 0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x1277_6349],
        colour_count: 44,
        parts: FOX_PARTS,
    },
    MatSpec {
        item: 0xf253_ef95,
        mat_key: 0xb12f_bfd1,
        label: "Cat Mascot Mask",
        shaders: [0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x8ef4_face, 0x1277_6349],
        colour_count: 40,
        parts: CAT_PARTS,
    },
];

pub fn spec_of(item: u32) -> Option<&'static MatSpec> {
    SPECS.iter().find(|s| s.item == item)
}

/// Book part ids drawn into a mask's diffuse texture by PengVIn's texture override (villain-wear
/// `mask_texture.rs`), never by the map-19 worker: the five zones Main, Accent, Trim, Nose Tip, Inner Ears (in that
/// order), and the painted eyes.
pub const TEX_ZONE_PARTS: [u8; 5] = [16, 17, 18, 22, 23];
pub const TEX_EYE_PART: u8 = 20;
/// Book part id storing the swappable painted-eye style (`[style_u8, 0, 0]`: 1=Star, 2=Heart, 3=Round).
pub const TEX_EYE_STYLE_PART: u8 = 21;

/// Swappable eye style ids stored in `TEX_EYE_STYLE_PART`.
pub const EYE_STYLES: [(u8, &str); 3] = [(1, "Star"), (2, "Heart"), (3, "Round")];

/// True when `item` supports interchangeable stamped eye styles (Fox, Cat, M7 Fox, M9 Cat, M6 GS, Mask 4).
pub fn supports_eye_style(item: u32) -> bool {
    matches!(item, 0xc698_79c5 | 0xf253_ef95 | 0x86d1_eaad | 0xe97f_e5f6 | 0x73a6_2cb1 | 0xb6f2_da7a)
}

/// Default eye style id for `item` when no explicit `TEX_EYE_STYLE_PART` is saved.
pub fn default_eye_style(item: u32) -> u8 {
    match item {
        0xe97f_e5f6 => 2, // M9 Cat -> Heart
        0xb6f2_da7a => 3, // Mask 4 -> Round
        _ => 1,           // Fox / Cat / M7 Fox / M6 GS -> Star
    }
}

/// Texture-drawn parts of one mask (see [`TEX_ZONE_PARTS`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TexSpec {
    pub item: u32,
    pub parts: &'static [MatPart],
}

const fn tex_part(part: u8, label: &'static str, rgb: [u8; 3]) -> MatPart {
    MatPart { part, label, default_rgb: rgb, default_shade: rgb }
}

/// Default colours are the medians of each region on the title's textures (display only: nothing is drawn until a
/// colour is set). M7's texture is a zone map, so its zones have no painted colour to show. Nose Tip and Inner Ears are
/// parts 3 and 4 of the model's own ID map (medians over the texels the mesh draws); on M9 they draw Main Fur until
/// set, so they show its colour.
pub const TEX_SPECS: &[TexSpec] = &[
    TexSpec {
        item: 0xb6f2_da7a,
        parts: &[
            tex_part(16, "Main Fur", [0x25, 0x25, 0x25]),
            tex_part(18, "Trim", [0x13, 0x13, 0x13]),
            tex_part(22, "Nose Tip", [0x10, 0x11, 0x10]),
            tex_part(23, "Inner Ears", [0x29, 0x28, 0x29]),
            tex_part(TEX_EYE_PART, "Eyes", [0x9f, 0x6e, 0x08]),
        ],
    },
    TexSpec {
        item: 0x73a6_2cb1,
        parts: &[
            tex_part(16, "Main Fur", [0x40, 0x39, 0x2e]),
            tex_part(17, "Accent", [0xa8, 0x85, 0x4c]),
            tex_part(18, "Trim", [0x28, 0x24, 0x1f]),
            tex_part(22, "Nose Tip", [0x2d, 0x2c, 0x2b]),
            tex_part(23, "Inner Ears", [0xa4, 0x63, 0x5d]),
            tex_part(TEX_EYE_PART, "Eyes", [0x54, 0x37, 0x20]),
        ],
    },
    TexSpec {
        item: 0x86d1_eaad,
        parts: &[
            tex_part(16, "Main Fur", [0x80, 0x80, 0x80]),
            tex_part(17, "Accent", [0x80, 0x80, 0x80]),
            tex_part(18, "Trim", [0x80, 0x80, 0x80]),
            tex_part(22, "Nose Tip", [0x80, 0x80, 0x80]),
            tex_part(23, "Inner Ears", [0x80, 0x80, 0x80]),
            tex_part(TEX_EYE_PART, "Eyes", [0x5a, 0x38, 0x1e]),
        ],
    },
    TexSpec {
        item: 0xe97f_e5f6,
        parts: &[
            tex_part(16, "Main Fur", [0x9b, 0x7b, 0x52]),
            tex_part(17, "Cheeks", [0x8a, 0x6a, 0x42]),
            tex_part(18, "Muzzle", [0xd2, 0xc2, 0xa8]),
            tex_part(22, "Nose Tip", [0x9b, 0x7b, 0x52]),
            tex_part(23, "Inner Ears", [0x9b, 0x7b, 0x52]),
            tex_part(TEX_EYE_PART, "Eyes", [0x75, 0x96, 0xb5]),
        ],
    },
    TexSpec {
        item: 0xc698_79c5,
        parts: &[tex_part(TEX_EYE_PART, "Eyes", [0x9f, 0x6e, 0x08])],
    },
    // Cat's painted eye sits where M9's does (both 059 UVs; PengVIn's recolour knows its eye), so it takes the same
    // eye colour and stamped styles. Owner run 12-20: the Cat head had no eye controls.
    TexSpec {
        item: 0xf253_ef95,
        parts: &[tex_part(TEX_EYE_PART, "Eyes", [0x75, 0x96, 0xb5])],
    },
];

pub fn tex_spec_of(item: u32) -> Option<&'static TexSpec> {
    TEX_SPECS.iter().find(|s| s.item == item)
}

/// Whether the texture drawer colours Nose Tip and Inner Ears of texture-drawn masks (parts 22 and 23): the Windows
/// build does, no shipped PengVIn does. Set once at load (`set_tex_nose_ears`).
static TEX_NOSE_EARS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Sets whether texture-drawn Nose Tip and Inner Ears are drawn (see [`edit_parts`]).
pub fn set_tex_nose_ears(on: bool) {
    TEX_NOSE_EARS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether texture-drawn Nose Tip and Inner Ears are drawn.
pub fn tex_nose_ears() -> bool {
    TEX_NOSE_EARS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Every part the Fur colour panel edits on `item`: map-19 parts first, then texture-drawn ones (without Nose Tip
/// and Inner Ears where the texture drawer cannot colour them).
pub fn edit_parts(item: u32) -> impl Iterator<Item = &'static MatPart> {
    edit_parts_for(item, tex_nose_ears())
}

/// [`edit_parts`] with the texture drawer's Nose Tip and Inner Ears support given.
pub fn edit_parts_for(item: u32, nose_ears: bool) -> impl Iterator<Item = &'static MatPart> {
    let map19 = spec_of(item).map_or(&[][..], |s| s.parts);
    let tex = tex_spec_of(item).map_or(&[][..], |s| s.parts);
    map19.iter().chain(tex.iter().filter(move |p| nose_ears || !TEX_NOSE_EAR_PARTS.contains(&p.part)))
}

/// Book part ids of the texture-drawn Nose Tip and Inner Ears (the last two of [`TEX_ZONE_PARTS`]).
pub const TEX_NOSE_EAR_PARTS: [u8; 2] = [TEX_ZONE_PARTS[3], TEX_ZONE_PARTS[4]];

/// True when the Fur colour panel edits `item` by free RGB parts (map 19, texture, or both).
pub fn editable(item: u32) -> bool {
    edit_parts(item).next().is_some()
}

/// Darkened shade colour (65% brightness) for `PARAM_PART_SHADE` when a part is given a custom RGB.
pub fn shade_for(rgb: [u8; 3]) -> [u8; 3] {
    [
        ((u16::from(rgb[0]) * 65) / 100) as u8,
        ((u16::from(rgb[1]) * 65) / 100) as u8,
        ((u16::from(rgb[2]) * 65) / 100) as u8,
    ]
}

/// Whole-suit fur preset: links a mask (per-part RGB) with matching body, gloves, shoes, and tail (3-zone tint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FurSuitPreset {
    pub id: u32,
    pub name: &'static str,
    pub mask: u32,
    pub zone_items: &'static [u32],
    /// Mask parts synced with suit Zone 0 (Main), Zone 1 (Accent), and Zone 2 (Trim).
    pub mask_z0_parts: &'static [u8],
    pub mask_z1_parts: &'static [u8],
    pub mask_z2_parts: &'static [u8],
}

/// Synthetic preset IDs inside `cac_core::outfits::ID_BASE..=ID_END` (below `PLACEHOLDER`, above `ID_STORY`)
/// so the wardrobe takeover equips all pieces of the suit automatically via `outfit_pairs`.
pub const PRESET_FOX: u32 = 0xfffd_0f01;
pub const PRESET_CAT: u32 = 0xfffd_0f02;
pub const PRESET_WOLF: u32 = 0xfffd_0f03;
pub const PRESET_SHEPHERD: u32 = 0xfffd_0f04;

pub const SUIT_PRESETS: &[FurSuitPreset] = &[
    FurSuitPreset {
        id: PRESET_FOX,
        name: "Fox Suit (Full Set)",
        mask: 0xc698_79c5,
        // Orange/Chase Fox suit, gloves (31e1a092, pack 2571), its own fox feet (07e75ff4, pack 2571; owner 12-18: the Cat
        // set's paws carried the Cat colours onto the Fox), tail
        zone_items: &[0x4084_05aa, 0x31e1_a092, 0x07e7_5ff4, 0x7fe3_98da],
        mask_z0_parts: &[0, 1], // Main Fur + Cheeks & Brows
        mask_z1_parts: &[2, 4], // Muzzle & Ruff + Inner Ears
        mask_z2_parts: &[3, 5], // Nose Tip + Eye Rims
    },
    FurSuitPreset {
        id: PRESET_CAT,
        name: "Cat Suit (Full Set)",
        mask: 0xf253_ef95,
        // Gold/tan Cat bodysuit, matching gold/tan Cat gloves (d33c31b3), Cat paws (a839d1ac), tail (all pack 2571)
        zone_items: &[0x1a63_cd8e, 0xd33c_31b3, 0xa839_d1ac, 0x5424_b945],
        mask_z0_parts: &[0, 1, 6], // Main Fur + Cheeks + Eye Outer
        mask_z1_parts: &[2], // Muzzle (leave stock warm Inner Ears part 4 intact unless user edits it)
        mask_z2_parts: &[3, 5], // Nose Tip + Eye Rims
    },
    FurSuitPreset {
        id: PRESET_WOLF,
        name: "Wolf Suit (Full Set)",
        mask: 0xed18_ae9d,
        // Wolf mask (ed18ae9d, pack 3850) + the Apex Lioness suit (6df7e091), her own novelty gloves (23a0040f) and shoes
        // (8c896b7a, pack 972; owner 12-17: the right ones), tail (918a3c27)
        zone_items: &[0x6df7_e091, 0x23a0_040f, 0x8c89_6b7a, 0x918a_3c27],
        mask_z0_parts: &[],
        mask_z1_parts: &[],
        mask_z2_parts: &[],
    },
    FurSuitPreset {
        id: PRESET_SHEPHERD,
        name: "German Shepherd Suit (Full Set)",
        mask: 0x73a6_2cb1,
        // Painted German Shepherd mask (73a62cb1) + the Apex Lioness suit (6df7e091), her own novelty gloves (23a0040f) and
        // shoes (8c896b7a, pack 972; owner 12-17: the right ones), tail (918a3c27)
        zone_items: &[0x6df7_e091, 0x23a0_040f, 0x8c89_6b7a, 0x918a_3c27],
        // texture-drawn zones (TEX_ZONE_PARTS)
        mask_z0_parts: &[16],
        mask_z1_parts: &[17],
        mask_z2_parts: &[18],
    },
];

pub fn preset_of(id: u32) -> Option<&'static FurSuitPreset> {
    SUIT_PRESETS.iter().find(|p| p.id == id)
}

/// All `(item, DEFAULT_PACK)` pairs of a Fox/Cat whole-suit preset (mask + body + gloves + shoes + tail).
pub fn preset_pairs(id: u32) -> Option<Vec<(u32, u32)>> {
    let p = preset_of(id)?;
    let mut out = Vec::with_capacity(1 + p.zone_items.len());
    out.push((p.mask, crate::outfit::DEFAULT_PACK));
    for &it in p.zone_items {
        out.push((it, crate::outfit::DEFAULT_PACK));
    }
    Some(out)
}

pub fn preset_for_mask(mask: u32) -> Option<&'static FurSuitPreset> {
    SUIT_PRESETS.iter().find(|p| p.mask == mask)
}

/// Whether a suit piece belongs to more than one suit set (Fox, Wolf and Shepherd share gloves and paws).
pub fn shared_piece(item: u32) -> bool {
    SUIT_PRESETS.iter().filter(|p| p.zone_items.contains(&item)).count() > 1
}

/// The colourway book key that holds `preset`'s own colours for its piece `item`: a synthetic id (never a catalog
/// item) per set and piece, so a colour picked on one set's shared gloves never dyes another set's (owner 12-17 video:
/// Shepherd colours turned the Fox gloves green). None when `item` is not one of the set's pieces.
pub fn scoped_key(preset: &FurSuitPreset, item: u32) -> Option<u32> {
    let idx = preset.zone_items.iter().position(|&z| z == item)?;
    Some(0xfffd_0e00 | ((preset.id & 0xff) << 4) | idx as u32)
}

/// Whether colourway book key `key` belongs to a look wearing `items`: one of the items, or a suit set's own key
/// (`scoped_key`) of a set whose mask is worn. A look keeps and puts back only these (owner 12-19: rabbit masks never
/// coloured showed zones, carried in every saved look from the lead's whole book).
pub fn colour_key_worn(items: &[u32], key: u32) -> bool {
    items.contains(&key)
        || SUIT_PRESETS.iter().any(|p| items.contains(&p.mask) && p.zone_items.iter().any(|&z| scoped_key(p, z) == Some(key)))
}

/// The colourway `preset` wears on its piece `item` for `lead`: the set's own colour, else (a piece no other set
/// shares) the piece's own entry. A shared piece without a set colour has none here, so its default shows.
pub fn preset_piece_colourway(book: &ColourwayBook, lead: Lead, preset: &FurSuitPreset, item: u32) -> Option<Colourway> {
    if let Some(c) = scoped_key(preset, item).and_then(|k| book.get(lead, k)) {
        return Some(c);
    }
    (!shared_piece(item)).then(|| book.get(lead, item)).flatten()
}

/// The colours a set's piece wears when nothing was picked for it, where the set's own differ from the item's:
/// the Cat set's gloves (`d33c31b3`) wear the Cat suit body's rows, not the stock blue (owner 12-20: tan with black
/// pads did not match the suit).
pub fn preset_piece_default(preset: &FurSuitPreset, item: u32) -> Option<Colourway> {
    (preset.id == PRESET_CAT && item == 0xd33c_31b3).then_some(Colourway { palette: 0x1a5e_6fbf, rows: [0xe9, 0xe8, 0xe8] })
}

/// Whether the player picked colours for any of `preset`'s pieces (a piece holding its set default does not count).
pub fn preset_has_colours(book: &ColourwayBook, lead: Lead, preset: &FurSuitPreset) -> bool {
    preset.zone_items.iter().any(|&zi| {
        let c = book.get(lead, zi).or_else(|| scoped_key(preset, zi).and_then(|k| book.get(lead, k)));
        c.is_some() && c != preset_piece_default(preset, zi)
    })
}

/// Saved per-part RGB overrides: `(item, part) -> [r, g, b]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatOverrideBook {
    /// The player's own colours.
    entries: BTreeMap<(u32, u8), [u8; 3]>,
    /// The colours a mask takes from its worn suit ([`sync_mask_to_suit`]): drawn where the player set none, but never
    /// the player's own, so Reset clears none of them, the mask shows no custom colours and no look saves them. Run
    /// 12-20: kept among the player's colours, they came back the frame after every Cat mask Reset.
    suit: BTreeMap<(u32, u8), [u8; 3]>,
}

impl MatOverrideBook {
    /// The colour drawn on `part`: the player's own, else the one the mask takes from its suit.
    pub fn get(&self, item: u32, part: u8) -> Option<[u8; 3]> {
        self.entries.get(&(item, part)).or_else(|| self.suit.get(&(item, part))).copied()
    }

    /// Puts the colour a mask takes from its worn suit on `part` (see `suit`). Returns true if the book changed.
    pub fn set_suit(&mut self, item: u32, part: u8, rgb: [u8; 3]) -> bool {
        edit_parts(item).any(|p| p.part == part) && self.suit.insert((item, part), rgb) != Some(rgb)
    }

    /// Clears all suit-synced colours on `item` (used when the worn suit is back on its stock default colours so the
    /// mask keeps its rich stock material untouched). Returns true if any were removed.
    pub fn clear_suit(&mut self, item: u32) -> bool {
        let before = self.suit.len();
        self.suit.retain(|(i, _), _| *i != item);
        self.suit.len() != before
    }

    /// Takes `other`'s suit colours (a saved look holds only the player's own).
    pub fn keep_suit_of(&mut self, other: &MatOverrideBook) {
        self.suit.clone_from(&other.suit);
    }

    pub fn effective_rgb(&self, item: u32, part: u8) -> Option<[u8; 3]> {
        if let Some(rgb) = self.get(item, part) {
            return Some(rgb);
        }
        edit_parts(item).find(|p| p.part == part).map(|p| p.default_rgb)
    }

    pub fn has_any(&self, item: u32) -> bool {
        self.entries.keys().any(|(i, _)| *i == item)
    }

    /// Sets or clears one part's RGB override. Returns true if the book changed.
    pub fn set(&mut self, item: u32, part: u8, rgb: Option<[u8; 3]>) -> bool {
        let valid_style = part == TEX_EYE_STYLE_PART && supports_eye_style(item);
        if !valid_style && !edit_parts(item).any(|p| p.part == part) {
            return false;
        }
        match rgb {
            Some(c) => self.entries.insert((item, part), c) != Some(c),
            None => self.entries.remove(&(item, part)).is_some(),
        }
    }

    /// Selected swappable eye style id for `item` (1=Star, 2=Heart, 3=Round).
    pub fn eye_style(&self, item: u32) -> u8 {
        self.get(item, TEX_EYE_STYLE_PART)
            .map(|rgb| rgb[0])
            .filter(|v| (1..=3).contains(v))
            .unwrap_or_else(|| default_eye_style(item))
    }

    /// Sets the swappable eye style id for `item` (1=Star, 2=Heart, 3=Round).
    pub fn set_eye_style(&mut self, item: u32, style: u8) -> bool {
        if !supports_eye_style(item) || !(1..=3).contains(&style) {
            return false;
        }
        self.set(item, TEX_EYE_STYLE_PART, Some([style, 0, 0]))
    }

    /// Clears all custom part overrides for `item`. Returns true if any were removed.
    pub fn clear_item(&mut self, item: u32) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(i, _), _| *i != item);
        self.entries.len() != before
    }

    pub fn entries(&self) -> impl Iterator<Item = (u32, u8, [u8; 3])> + '_ {
        self.entries.iter().map(|(&(i, p), &c)| (i, p, c))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn to_file_text(&self) -> String {
        let mut out = String::from("# Villain Wear per-part RGB material overrides (c69879c5 Fox, f253ef95 Cat)\n# parts 16..18, 22, 23 (zones) and 20 (eyes) are drawn into the mask texture (Cat, Fox, 4, M6, M7, M9)\n# format: mat <item_hex> <part_u8> <rrggbb>; suit: the same for a colour the mask takes from its worn suit\n");
        for (item, part, [r, g, b]) in self.entries() {
            out.push_str(&format!("mat {item:08x} {part} {r:02x}{g:02x}{b:02x}\n"));
        }
        for (&(item, part), [r, g, b]) in &self.suit {
            out.push_str(&format!("suit {item:08x} {part} {r:02x}{g:02x}{b:02x}\n"));
        }
        out
    }

    pub fn from_file_text(text: &str) -> Self {
        let mut book = Self::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() != 4 || (f[0] != "mat" && f[0] != "suit") {
                continue;
            }
            let Ok(item) = u32::from_str_radix(f[1].trim_start_matches("0x"), 16) else { continue };
            let Ok(part) = f[2].parse::<u8>() else { continue };
            if f[3].len() != 6 {
                continue;
            }
            let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&f[3][0..2], 16),
                u8::from_str_radix(&f[3][2..4], 16),
                u8::from_str_radix(&f[3][4..6], 16),
            ) else {
                continue;
            };
            if f[0] == "suit" {
                book.set_suit(item, part, [r, g, b]);
            } else {
                book.set(item, part, Some([r, g, b]));
            }
        }
        book
    }
}

/// Applies one RGB colour to a whole fur suit preset zone (`zone`: 0 = Main, 1 = Accent, 2 = Trim):
/// - Updates the mask's corresponding ID-map part(s) in `mat_book` with the colour of the palette row the body
///   snaps to, so mask and body match.
/// - Snaps the RGB to the nearest `ped_tint_garment_vibrant` palette row and updates that zone on every
///   zone-tinted piece (`body`, `gloves`, `shoes`, `tail`) in `cw_book` for `lead`.
pub fn apply_suit_zone_rgb(
    palette: &PaletteTable,
    cw_book: &mut ColourwayBook,
    mat_book: &mut MatOverrideBook,
    lead: Lead,
    preset: &FurSuitPreset,
    zone: usize,
    rgb: [u8; 3],
) -> bool {
    let mut changed = false;
    let parts = match zone {
        0 => preset.mask_z0_parts,
        1 => preset.mask_z1_parts,
        2 => preset.mask_z2_parts,
        _ => return false,
    };
    let default_pal = palette.by_hash(0x1a5e_6fbf_u32); // ped_tint_garment_vibrant
    // ONE colour source (owner 12-17, Cat; 12-19 Maxsspeaker): the row the suit body snaps to. The mask's parts wear
    // that row's colour and every other piece wears that same row (`piece_row`), never its own nearest guess
    let body_pal = preset.zone_items.first().and_then(|&body| palette.palette_owned_by_item(body).or(default_pal));
    let body_sel = body_pal.and_then(|pal| palette.nearest(pal, rgb));
    let shown = body_sel.map_or(rgb, |s| s.mid);
    for &p in parts {
        changed |= mat_book.set(preset.mask, p, Some(shown));
    }
    // If the preset's mask is 3-zone palette-tinted (e.g. Wolf 5e569f2f), sync its zone too.
    let mask_zone_iter = palette.palette_owned_by_item(preset.mask).is_some().then_some(preset.mask);
    for item in mask_zone_iter.into_iter().chain(preset.zone_items.iter().copied()) {
        let Some(pal) = palette.palette_owned_by_item(item).or(default_pal) else { continue };
        let Some(row) = piece_row(palette, body_pal, body_sel.map(|s| s.row), pal, rgb) else { continue };
        let mut cw = cw_book.get(lead, item).or_else(|| preset_piece_default(preset, item)).unwrap_or_else(|| {
            let rows = palette.item_zones(item).unwrap_or([0, 0, 0]);
            Colourway { palette: pal.hash, rows }
        });
        if let Some(c) = scoped_key(preset, item).and_then(|k| cw_book.get(lead, k)) {
            cw = c; // the set's own colours of a piece another set may have dyed since
        }
        cw.palette = pal.hash;
        cw.rows[zone] = row;
        changed |= cw_book.set(lead, item, Some(cw));
        if let Some(k) = scoped_key(preset, item) {
            changed |= cw_book.set(lead, k, Some(cw));
        }
    }
    // the zones not picked yet follow the body too, so no part of the mask keeps its own brown next to a tan suit
    changed |= sync_mask_to_suit(palette, cw_book, mat_book, lead, preset);
    changed
}

/// The row of `pal` a suit piece wears when the body snapped to `body_row` of `body_pal`. The game's tint palettes
/// keep their rows aligned (the Cat tail `5424b945` is on `ped_tint_generic_vibrant`, the rest of the set on
/// `ped_tint_garment_vibrant`: the same row draws within dE 0.6 of the body, mean 0.1, where each palette's own
/// nearest-to-picked-colour guess missed by up to 6.6, offline 12-19): the same palette or a palette that has the
/// row takes the body's row; only a palette without it, or no body row, falls back to its own nearest.
pub fn piece_row(
    palette: &PaletteTable,
    body_pal: Option<&crate::fur_palette::Palette>,
    body_row: Option<u8>,
    pal: &crate::fur_palette::Palette,
    rgb: [u8; 3],
) -> Option<u8> {
    if let (Some(bp), Some(row)) = (body_pal, body_row) {
        if bp.hash == pal.hash || pal.rows.iter().any(|r| r.row == row && row != crate::fur_palette::NOT_A_ROW) {
            return Some(row);
        }
    }
    palette.nearest(pal, rgb).map(|s| s.row)
}

/// The colourway the suit body of `preset` wears for `lead` now: the set's own colour, else the body's own book entry,
/// else the body item's record colours (`@zones`, what the game draws with nothing picked).
pub fn suit_body_colourway(palette: &PaletteTable, book: &ColourwayBook, lead: Lead, preset: &FurSuitPreset) -> Option<Colourway> {
    let body = *preset.zone_items.first()?;
    preset_piece_colourway(book, lead, preset, body).or_else(|| book.get(lead, body)).or_else(|| {
        let pal = palette.palette_owned_by_item(body)?;
        Some(Colourway { palette: pal.hash, rows: palette.item_zones(body)? })
    })
}

/// The colour each zone (Main, Accent, Trim) of the suit body draws: the palette's mid colour of the row, the very
/// swatch the picker shows. None for a zone whose row is not in the palette.
pub fn suit_zone_rgbs(palette: &PaletteTable, cw: &Colourway) -> [Option<[u8; 3]>; 3] {
    let Some(p) = palette.by_hash(cw.palette) else { return [None; 3] };
    cw.rows.map(|row| p.rows.iter().find(|s| s.row == row && row != crate::fur_palette::NOT_A_ROW).map(|s| s.mid))
}

/// Puts the mask of a worn `preset` on the suit body's colours (the one source) once the player has customized the
/// suit's zone colours: each zone's mask parts take the body's zone colour as their suit colour, drawn where the
/// player set none of their own. When the suit is still on its stock default colours, any stale suit overrides on the
/// mask are cleared so stock Cat (`f253ef95`) and Fox (`c69879c5`) masks render with their rich stock materials
/// untouched (avoiding washed-out pale forehead/cheeks on stock Cat). Returns true if `mat_book` changed.
pub fn sync_mask_to_suit(palette: &PaletteTable, cw_book: &ColourwayBook, mat_book: &mut MatOverrideBook, lead: Lead, preset: &FurSuitPreset) -> bool {
    if !preset_has_colours(cw_book, lead, preset) {
        return mat_book.clear_suit(preset.mask);
    }
    let Some(cw) = suit_body_colourway(palette, cw_book, lead, preset) else { return false };
    let rgbs = suit_zone_rgbs(palette, &cw);
    let zones = [preset.mask_z0_parts, preset.mask_z1_parts, preset.mask_z2_parts];
    let mut changed = false;
    for (z, parts) in zones.iter().enumerate() {
        let Some(rgb) = rgbs[z] else { continue };
        for &p in *parts {
            changed |= mat_book.set_suit(preset.mask, p, rgb);
        }
    }
    changed
}

/// Clears `preset`'s own colours of all its pieces for `lead`. Returns true if the book changed.
pub fn clear_preset_colours(cw_book: &mut ColourwayBook, lead: Lead, preset: &FurSuitPreset) -> bool {
    let mut changed = false;
    for &item in preset.zone_items {
        if let Some(k) = scoped_key(preset, item) {
            changed |= cw_book.set(lead, k, None);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_owns_only_the_colours_of_what_it_wears() {
        let fox = preset_of(PRESET_FOX).unwrap();
        let gloves = scoped_key(fox, 0x31e1_a092).unwrap();
        assert!(colour_key_worn(&[0x5255_520e], 0x5255_520e));
        assert!(!colour_key_worn(&[0x1111_0001], 0x5255_520e), "a rabbit mask not worn");
        assert!(colour_key_worn(&[fox.mask], gloves), "the Fox set's own glove colour while its mask is worn");
        assert!(!colour_key_worn(&[0x1111_0001], gloves));
    }

    #[test]
    fn a_colour_picked_on_one_suit_set_never_dyes_another_sets_shared_paws() {
        let (pal, _) = PaletteTable::parse("ped_tint_garment_vibrant\t1a5e6fbf\t00\t141414\t0b0b0b\t575757\tblack\tBlack\t\n\
            ped_tint_garment_vibrant\t1a5e6fbf\taf\t345a34\t132213\t718771\tgreen\tGreen\t\n");
        let (mut cw, mut mat) = (ColourwayBook::new(), MatOverrideBook::default());
        // the Wolf and Shepherd share the whole Apex set; the Fox and Cat share nothing
        let (gs, fox) = (preset_of(PRESET_SHEPHERD).unwrap(), preset_of(PRESET_WOLF).unwrap());
        const GLOVES: u32 = 0x23a0_040f;
        assert!(shared_piece(GLOVES) && !shared_piece(0xa839_d1ac) && !shared_piece(0x07e7_5ff4) && !shared_piece(0x4084_05aa));
        assert!(apply_suit_zone_rgb(&pal, &mut cw, &mut mat, Lead::Lucia, gs, 0, [0x34, 0x5a, 0x34]));
        assert_eq!(preset_piece_colourway(&cw, Lead::Lucia, gs, GLOVES).map(|c| c.rows[0]), Some(0xaf));
        assert_eq!(preset_piece_colourway(&cw, Lead::Lucia, fox, GLOVES), None, "the Wolf keeps its own gloves");
        assert_ne!(scoped_key(gs, GLOVES), scoped_key(fox, GLOVES));
        assert!(clear_preset_colours(&mut cw, Lead::Lucia, gs));
        assert_eq!(preset_piece_colourway(&cw, Lead::Lucia, gs, GLOVES), None);
    }

    #[test]
    fn a_picked_suit_colour_shows_the_same_on_mask_and_body() {
        let (pal, _) = PaletteTable::parse("ped_tint_garment_vibrant\t1a5e6fbf\t00\t141414\t0b0b0b\t575757\tblack\tBlack\t\n\
            ped_tint_garment_vibrant\t1a5e6fbf\taf\t345a34\t132213\t718771\tgreen\tGreen\t\n");
        let (mut cw, mut mat) = (ColourwayBook::new(), MatOverrideBook::default());
        let cat = preset_of(PRESET_CAT).unwrap();
        assert!(apply_suit_zone_rgb(&pal, &mut cw, &mut mat, Lead::Lucia, cat, 0, [0x40, 0x70, 0x30]));
        assert_eq!(cw.get(Lead::Lucia, cat.zone_items[0]).map(|c| c.rows[0]), Some(0xaf));
        for &p in cat.mask_z0_parts {
            assert_eq!(mat.get(cat.mask, p), Some([0x34, 0x5a, 0x34]), "mask part {p} wears the body's row");
        }
    }

    const GARMENT: &str = "ped_tint_garment_vibrant\t1a5e6fbf\t00\t141414\t0b0b0b\t575757\tblack\tBlack\t\n\
        ped_tint_garment_vibrant\t1a5e6fbf\te8\tcca67f\t44362b\te2c09f\tcopper\tOrange\t1a63cd8e\n\
        ped_tint_garment_vibrant\t1a5e6fbf\te9\tb89e6c\t3e3526\td1ba8f\tcopper\tOrange\t1a63cd8e,a839d1ac\n\
        ped_tint_garment_vibrant\t1a5e6fbf\taf\t345a34\t132213\t718771\tgreen\tGreen\t\n\
        ped_tint_generic_vibrant\t385e3f0d\t00\t181818\t000000\t000000\tblack\tBlack\t5424b945\n\
        ped_tint_generic_vibrant\t385e3f0d\te9\tc7aa74\t000000\t000000\tcopper\tOrange\t5424b945\n\
        ped_tint_generic_vibrant\t385e3f0d\t26\tc6a972\t000000\t000000\tcopper\tTan\t\n\
        ped_tint_generic_vibrant\t385e3f0d\taf\t3a623a\t000000\t000000\tgreen\tGreen\t\n\
        @zones\t1a63cd8e\te9\te8\te8\n";

    #[test]
    fn a_piece_on_another_palette_wears_the_bodys_row_not_its_own_nearest_guess() {
        let (pal, bad) = PaletteTable::parse(GARMENT);
        assert!(bad.is_empty(), "{bad:?}");
        let cat = preset_of(PRESET_CAT).unwrap();
        let (mut cw, mut mat) = (ColourwayBook::new(), MatOverrideBook::default());
        // the picked colour is the suit's e9 shade
        assert!(apply_suit_zone_rgb(&pal, &mut cw, &mut mat, Lead::Lucia, cat, 0, [0xb8, 0x9e, 0x6c]));
        assert_eq!(cw.get(Lead::Lucia, 0x1a63_cd8e).map(|c| c.rows[0]), Some(0xe9));
        let tail = cw.get(Lead::Lucia, 0x5424_b945).unwrap();
        assert_eq!((tail.palette, tail.rows[0]), (0x385e_3f0d, 0xe9), "the tail's own nearest to b89e6c would be row 26");
        assert_eq!(pal.nearest(pal.by_hash(0x385e_3f0d).unwrap(), [0xb8, 0x9e, 0x6c]).map(|s| s.row), Some(0x26));
    }

    #[test]
    fn piece_row_falls_back_to_its_own_nearest_without_the_body_row() {
        let (pal, _) = PaletteTable::parse(GARMENT);
        let gar = pal.by_hash(0x1a5e_6fbf);
        let generic = pal.by_hash(0x385e_3f0d).unwrap();
        assert_eq!(piece_row(&pal, gar, Some(0xaf), generic, [1, 2, 3]), Some(0xaf));
        assert_eq!(piece_row(&pal, gar, Some(0xe8), generic, [0xc6, 0xa9, 0x72]), Some(0x26), "no row e8 on the generic palette");
        assert_eq!(piece_row(&pal, None, None, generic, [0x3a, 0x62, 0x3a]), Some(0xaf));
    }

    #[test]
    fn the_cat_mask_follows_the_suits_colours_in_all_three_zones_before_and_after_a_pick() {
        let (pal, _) = PaletteTable::parse(GARMENT);
        let cat = preset_of(PRESET_CAT).unwrap();
        let (mut cw, mut mat) = (ColourwayBook::new(), MatOverrideBook::default());
        // nothing picked: the suit draws its record rows e9 / e8 / e8
        let body = suit_body_colourway(&pal, &cw, Lead::Lucia, cat).unwrap();
        assert_eq!((body.palette, body.rows), (0x1a5e_6fbf, [0xe9, 0xe8, 0xe8]));
        assert_eq!(suit_zone_rgbs(&pal, &body), [Some([0xb8, 0x9e, 0x6c]), Some([0xcc, 0xa6, 0x7f]), Some([0xcc, 0xa6, 0x7f])]);
        // Stock suit (no user colours picked): mask stays on its rich stock materials untouched
        assert!(!sync_mask_to_suit(&pal, &cw, &mut mat, Lead::Lucia, cat));
        for &p in cat.mask_z0_parts { assert_eq!(mat.get(cat.mask, p), None); }
        for &p in cat.mask_z1_parts { assert_eq!(mat.get(cat.mask, p), None); }
        for &p in cat.mask_z2_parts { assert_eq!(mat.get(cat.mask, p), None); }
        // a green pick on Main: the mask's Main follows, the other zones take the suit's e8
        assert!(apply_suit_zone_rgb(&pal, &mut cw, &mut mat, Lead::Lucia, cat, 0, [0x34, 0x5a, 0x34]));
        let body = suit_body_colourway(&pal, &cw, Lead::Lucia, cat).unwrap();
        assert_eq!(body.rows, [0xaf, 0xe8, 0xe8]);
        for &p in cat.mask_z0_parts { assert_eq!(mat.get(cat.mask, p), Some([0x34, 0x5a, 0x34])); }
        for &p in cat.mask_z1_parts { assert_eq!(mat.get(cat.mask, p), Some([0xcc, 0xa6, 0x7f])); }
        for &p in cat.mask_z2_parts { assert_eq!(mat.get(cat.mask, p), Some([0xcc, 0xa6, 0x7f])); }
        assert!(!sync_mask_to_suit(&pal, &cw, &mut mat, Lead::Lucia, cat), "second pass: nothing to do");
    }

    #[test]
    fn a_mask_colour_the_player_set_draws_over_the_suits_and_reset_leaves_only_the_suits() {
        let (pal, _) = PaletteTable::parse(GARMENT);
        let cat = preset_of(PRESET_CAT).unwrap();
        let (mut cw, mut mat) = (ColourwayBook::new(), MatOverrideBook::default());
        // Customize Zone 0 on the suit so suit-sync activates, then override part 2 manually on the mask
        assert!(apply_suit_zone_rgb(&pal, &mut cw, &mut mat, Lead::Lucia, cat, 0, [0x34, 0x5a, 0x34]));
        mat.set(cat.mask, 2, Some([1, 2, 3]));
        assert!(!sync_mask_to_suit(&pal, &cw, &mut mat, Lead::Lucia, cat));
        assert_eq!(mat.get(cat.mask, 2), Some([1, 2, 3]), "the player's own wins");
        assert_eq!(mat.get(cat.mask, 1), Some([0x34, 0x5a, 0x34]), "another zone's part wears the suit's");
        assert_eq!(mat.get(cat.mask, 4), None, "stock warm inner ears stay untouched by suit sync");
        assert!(mat.clear_item(cat.mask));
        assert!(!mat.has_any(cat.mask), "after Reset the mask shows no custom colours");
        assert_eq!(mat.get(cat.mask, 2), Some([0xcc, 0xa6, 0x7f]));
        assert!(!sync_mask_to_suit(&pal, &cw, &mut mat, Lead::Lucia, cat), "the next frame's sync puts nothing back");
        assert!(!mat.has_any(cat.mask));
        assert_eq!(mat.entries().count(), 0, "a saved look holds none of the suit's colours");
        let back = MatOverrideBook::from_file_text(&mat.to_file_text());
        assert_eq!(back, mat, "the suit's colours survive a restart");
        // Clearing suit colours back to stock clears the suit-synced mask overrides too
        for &zi in cat.zone_items {
            cw.set(Lead::Lucia, zi, None);
            if let Some(k) = scoped_key(cat, zi) {
                cw.set(Lead::Lucia, k, None);
            }
        }
        assert!(sync_mask_to_suit(&pal, &cw, &mut mat, Lead::Lucia, cat));
        assert_eq!(mat.get(cat.mask, 1), None, "back to pure stock");
    }

    #[test]
    fn the_cat_gloves_default_is_no_edit_and_a_first_pick_keeps_the_suit_rows() {
        let (pal, _) = PaletteTable::parse("ped_tint_garment_vibrant\t1a5e6fbf\t00\t141414\t0b0b0b\t575757\tblack\tBlack\t\n\
            ped_tint_garment_vibrant\t1a5e6fbf\taf\t345a34\t132213\t718771\tgreen\tGreen\t\n");
        let cat = preset_of(PRESET_CAT).unwrap();
        let mut cw = ColourwayBook::new();
        cw.set(Lead::Lucia, 0xd33c_31b3, preset_piece_default(cat, 0xd33c_31b3));
        assert!(!preset_has_colours(&cw, Lead::Lucia, cat), "the set default shows no Zones dots");
        let mut cw = ColourwayBook::new();
        apply_suit_zone_rgb(&pal, &mut cw, &mut MatOverrideBook::default(), Lead::Lucia, cat, 0, [0x34, 0x5a, 0x34]);
        assert_eq!(cw.get(Lead::Lucia, 0xd33c_31b3).map(|c| c.rows), Some([0xaf, 0xe8, 0xe8]));
        assert!(preset_has_colours(&cw, Lead::Lucia, cat));
    }

    #[test]
    fn roundtrip_mat_override_book() {
        let mut b = MatOverrideBook::default();
        assert!(b.set(0xc698_79c5, 0, Some([0xff, 0x20, 0x40])));
        assert!(b.set(0xc698_79c5, 6, Some([0x10, 0xaa, 0xdd])));
        assert!(!b.set(0xc698_79c5, 7, Some([0x00, 0xff, 0x00])), "part 7 (painted eyes) not in editable spec");
        assert!(!b.set(0xdead_beef, 0, Some([1, 2, 3])));
        let text = b.to_file_text();
        let b2 = MatOverrideBook::from_file_text(&text);
        assert_eq!(b, b2);
        assert_eq!(b2.effective_rgb(0xc698_79c5, 3), Some([0x22, 0x1a, 0x15]));
        assert!(b.clear_item(0xc698_79c5));
        assert!(b.is_empty());
    }

    #[test]
    fn texture_parts_are_editable_only_on_the_masks_that_draw_them() {
        let cases: &[(u32, u8, bool)] = &[
            (0x73a6_2cb1, 16, true),
            (0x73a6_2cb1, TEX_EYE_PART, true),
            (0x86d1_eaad, 18, true),
            (0x86d1_eaad, TEX_EYE_PART, true),
            (0xe97f_e5f6, 16, true),
            (0xe97f_e5f6, TEX_EYE_PART, true),
            (0xc698_79c5, TEX_EYE_PART, true),
            (0xf253_ef95, TEX_EYE_PART, true),
            (0xf253_ef95, 16, false), // Cat zones stay map-19 parts
            (0xc698_79c5, 16, false), // Fox zones stay map-19 parts
            (0xc698_79c5, 0, true),
            (0xb6f2_da7a, 0, false),
        ];
        for &(item, part, ok) in cases {
            let mut b = MatOverrideBook::default();
            assert_eq!(b.set(item, part, Some([1, 2, 3])), ok, "{item:08x} part {part}");
        }
        let mut b = MatOverrideBook::default();
        b.set(0x73a6_2cb1, 17, Some([9, 8, 7]));
        assert_eq!(MatOverrideBook::from_file_text(&b.to_file_text()), b);
        assert_eq!(b.effective_rgb(0x73a6_2cb1, 18), Some([0x28, 0x24, 0x1f]));
        assert_eq!(edit_parts(0xf253_ef95).map(|p| p.part).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, TEX_EYE_PART]);
        assert!(supports_eye_style(0xf253_ef95));
        assert!(editable(0x86d1_eaad) && !editable(0xdead_beef));
    }

    #[test]
    fn fox_and_cat_presets_match_specs() {
        for p in SUIT_PRESETS {
            if p.mask_z0_parts.is_empty() && p.mask_z1_parts.is_empty() && p.mask_z2_parts.is_empty() {
                continue;
            }
            for &part in p.mask_z0_parts.iter().chain(p.mask_z1_parts).chain(p.mask_z2_parts) {
                assert!(edit_parts(p.mask).any(|mp| mp.part == part), "part {part} missing on {}", p.name);
            }
        }
    }
    /// A texture drawer without Nose Tip and Inner Ears (PengVIn) offers only Main, Accent and Trim on texture masks;
    /// map-19 Nose Tip and Inner Ears (Fox, Cat) stay.
    #[test]
    fn nose_tip_and_inner_ears_are_offered_only_where_drawn() {
        let parts = |item: u32, on: bool| edit_parts_for(item, on).map(|p| p.part).collect::<Vec<_>>();
        for item in [0x86d1_eaad, 0xe97f_e5f6, 0xb6f2_da7a, 0x73a6_2cb1] {
            let all = parts(item, true);
            assert!(TEX_NOSE_EAR_PARTS.iter().all(|p| all.contains(p)), "{item:08x} {all:?}");
            let three = parts(item, false);
            assert_eq!(three, all.iter().copied().filter(|p| !TEX_NOSE_EAR_PARTS.contains(p)).collect::<Vec<_>>());
            assert!(three.contains(&TEX_ZONE_PARTS[0]), "{item:08x} keeps Main");
        }
        for item in [0xc698_79c5, 0xf253_ef95] {
            assert_eq!(parts(item, false), parts(item, true), "{item:08x}: map-19 parts");
            assert!(parts(item, false).contains(&3) && parts(item, false).contains(&4));
        }
    }

}
