//! Fur-mask texture colours: zone colours for M6 (`73a62cb1`), M7 (`86d1eaad`), M9 (`e97fe5f6`)
//! and "4" (`b6f2da7a`), and an eye colour for those and Cat (`f253ef95`) / Fox (`c69879c5`),
//! drawn into the masks' diffuse textures by the platform's texture override (`crate::platform::tex`).
//!
//! The colours live in the same book as the map-19 part colours (`villain-wear-mat-colours.txt`,
//! `MatOverrideBook`), under part ids the map-19 worker never writes: [`PART_ZONES`] (Main, Accent, Trim, Nose Tip,
//! Inner Ears) and [`PART_EYE`]. On unless `texture_override = off` in villain-wear-render.txt.

use std::sync::atomic::{AtomicBool, Ordering::{Acquire, AcqRel}};

/// True while M9 (`0xe97f_e5f6`) is worn on the player or preview copy.
/// M9 shares the title's generic black placeholder texture `0x2e67_9672_2388_9f9d` (`1_3:1142`, referenced by
/// 960 stock metaped records in `packs.rpf`), so we only activate its texture override while M9 is actually worn.
static M9_WORN: AtomicBool = AtomicBool::new(false);

/// Updates whether M9 (`0xe97f_e5f6`) is currently worn, refreshing its texture override only on transition.
pub fn set_m9_worn(worn: bool) {
    if M9_WORN.swap(worn, AcqRel) != worn {
        crate::mat_override::refresh_mask_textures();
    }
}

/// Swappable painted-eye style stamped into a mask's eye UV box (matches PengVIn host ABI `u8`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EyeStyle {
    #[default]
    Default = 0,
    Star = 1,
    Heart = 2,
    Round = 3,
}

impl EyeStyle {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Star,
            2 => Self::Heart,
            3 => Self::Round,
            _ => Self::Default,
        }
    }
}

/// Static 1.0.2.1 fur-mask texture definition (item ID, texture name hash, label, default eye stamp).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaskDef {
    pub item: u32,
    pub name_hash: u64,
    pub label: &'static str,
    pub default_stamp: Option<EyeStyle>,
}

/// The 6 supported fur masks (exact 1.0.2.1 item IDs, name hashes, labels, and default stamps).
pub const MASKS: [MaskDef; 6] = [
    MaskDef {
        item: 0xf253_ef95,
        name_hash: 0x535c_c4de_b6bb_ec59,
        label: "Cat",
        default_stamp: None,
    },
    MaskDef {
        item: 0xc698_79c5,
        name_hash: 0xe2d4_03b6_9a71_23dd,
        label: "Fox",
        default_stamp: None,
    },
    MaskDef {
        item: 0xb6f2_da7a,
        name_hash: 0x43c1_bfcb_eefc_5ec2,
        label: "4",
        default_stamp: None,
    },
    MaskDef {
        item: 0x73a6_2cb1,
        name_hash: 0xfac2_2274_869d_3941,
        label: "M6",
        default_stamp: None,
    },
    MaskDef {
        item: 0x86d1_eaad,
        name_hash: 0x13ae_82af_e572_136a,
        label: "M7",
        default_stamp: Some(EyeStyle::Star),
    },
    MaskDef {
        item: 0xe97f_e5f6,
        name_hash: 0x2e67_9672_2388_9f9d,
        label: "M9",
        default_stamp: Some(EyeStyle::Heart),
    },
];

/// Called once per overlay frame.
pub fn tick() {}

/// Book part ids of the texture zones Main, Accent, Trim, Nose Tip, Inner Ears (map-19 parts are 0..=7).
pub use cac_core::mat_override::TEX_ZONE_PARTS as PART_ZONES;
/// Book part id of the painted-eye colour.
pub use cac_core::mat_override::TEX_EYE_PART as PART_EYE;
/// Book part id of the swappable eye style (`[style_u8, 0, 0]`: 0=Default, 1=Star, 2=Heart, 3=Round).
pub use cac_core::mat_override::TEX_EYE_STYLE_PART as PART_EYE_STYLE;
/// Zones a mask's colours hold (PengVIn's texture override draws the same five).
pub const ZONES: usize = PART_ZONES.len();

/// Reads `texture_override = on|off` (default off) and sets PengVIn's switch. Call before the title streams
/// textures (install).
pub fn configure(cfg_text: &str) {
    // on unless the config says `texture_override = off`: iris colours always work; a lead with no chosen colour keeps
    // the model's own eyes
    let on = crate::probe_logic::config_value(cfg_text, "texture_override").is_none_or(|v| !v.trim().eq_ignore_ascii_case("off"));
    crate::platform::tex::set_enabled(on);
    if on {
        crate::log("texture_override: on (fur mask zones and eye colours drawn into their textures)");
    }
    let nose_ears = crate::platform::tex::draws_nose_ears();
    cac_core::mat_override::set_tex_nose_ears(nose_ears);
    if !nose_ears {
        crate::log("texture_override: PengVIn recolours Main, Accent and Trim of texture masks; their Nose Tip and Inner Ears keep the mask's paint (no PengVIn interface for those yet)");
    }
}

/// One mask's zone colours and eye colour from a book lookup.
/// Fox (`c69879c5`) maps its parts 0..=2 (Main Fur, Cheeks & Brows, Muzzle & Ruff) into `5723.dds` so the solid mask
/// skin matches its strands; its Nose Tip and Inner Ears are map-19 parts 3 and 4, not drawn into the texture. All
/// other masks use the texture zone parts [`PART_ZONES`].
pub fn colours_of(get: impl Fn(u32, u8) -> Option<[u8; 3]>, item: u32) -> ([Option<[u8; 3]>; ZONES], Option<[u8; 3]>) {
    let zones = if item == 0xc698_79c5 {
        [get(item, 0), get(item, 1), get(item, 2), None, None]
    } else {
        PART_ZONES.map(|p| get(item, p))
    };
    (zones, get(item, PART_EYE))
}

/// `zones` for a texture drawer that colours Nose Tip and Inner Ears (`nose_ears`) or not: without, those two keep
/// the mask's paint, so colours saved where they are drawn (Windows) do not stop the other three from being drawn.
fn without_nose_ears(mut zones: [Option<[u8; 3]>; ZONES], nose_ears: bool) -> [Option<[u8; 3]>; ZONES] {
    if !nose_ears {
        zones[3] = None;
        zones[4] = None;
    }
    zones
}

/// Hands every mask's colours and eye style in `get` to the texture override; changed ones are re-staged off the frame
/// thread. Gives the masks whose colours changed.
pub fn apply(get: impl Fn(u32, u8) -> Option<[u8; 3]>) -> usize {
    if !crate::platform::tex::enabled() {
        return 0;
    }
    let mut changed = 0;
    let nose_ears = crate::platform::tex::draws_nose_ears();
    let m9_worn = M9_WORN.load(Acquire);
    for m in &MASKS {
        let (zones, eye, style) = if m.item == 0xe97f_e5f6 && !m9_worn {
            // Keep shared `1_3:1142` untouched across the 960 stock garments whenever M9 is not worn.
            ([None; ZONES], None, EyeStyle::Default)
        } else {
            let (zones, eye) = colours_of(&get, m.item);
            let zones = without_nose_ears(zones, nose_ears);
            let style = get(m.item, PART_EYE_STYLE)
                .map(|rgb| EyeStyle::from_u8(rgb[0]))
                .unwrap_or_else(|| m.default_stamp.unwrap_or(EyeStyle::Default));
            (zones, eye, style)
        };
        if crate::platform::tex::set_mask_colours_styled(m.name_hash, zones, eye, style as u8) {
            changed += 1;
            crate::log(&format!(
                "texture_override: {} ({:08x}) zones={zones:?} eye={eye:?} style={style:?}",
                m.label, m.item
            ));
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_parts_map_to_zones_and_eye_and_map19_parts_are_not_read() {
        let get = |item: u32, part: u8| match (item, part) {
            (0x73a6_2cb1, 16) => Some([1, 2, 3]),
            (0x73a6_2cb1, 18) => Some([7, 8, 9]),
            (0x73a6_2cb1, 22) => Some([2, 2, 2]),
            (0x73a6_2cb1, 23) => Some([3, 3, 3]),
            (0x73a6_2cb1, 20) => Some([4, 5, 6]),
            (0x73a6_2cb1, 0) => Some([9, 9, 9]),
            (0xc698_79c5, 3) => Some([5, 5, 5]),
            (0xc698_79c5, 22) => Some([6, 6, 6]),
            _ => None,
        };
        assert_eq!(
            colours_of(get, 0x73a6_2cb1),
            ([Some([1, 2, 3]), None, Some([7, 8, 9]), Some([2, 2, 2]), Some([3, 3, 3])], Some([4, 5, 6]))
        );
        // the Fox's nose is its map-19 part 3, never a texture zone
        assert_eq!(colours_of(get, 0xc698_79c5), ([None; ZONES], None));
    }

    #[test]
    fn six_masks_match_known_ids_and_default_stamps() {
        assert_eq!(MASKS.len(), 6);
        assert_eq!(MASKS[4].default_stamp, Some(EyeStyle::Star));
        assert_eq!(MASKS[5].default_stamp, Some(EyeStyle::Heart));
    }
    /// Saved Nose Tip and Inner Ears colours are left out on PengVIn, so Main, Accent and Trim are still drawn there;
    /// kept where they are drawn (Windows).
    #[test]
    fn nose_tip_and_inner_ears_are_left_out_only_where_not_drawn() {
        let zones = [Some([1, 1, 1]), None, Some([3, 3, 3]), Some([4, 4, 4]), Some([5, 5, 5])];
        assert_eq!(without_nose_ears(zones, true), zones);
        assert_eq!(without_nose_ears(zones, false), [Some([1, 1, 1]), None, Some([3, 3, 3]), None, None]);
    }

}
