use super::*;

pub(super) fn build_fur_picker_view<'a>(
    palettes: &'a cac_core::fur_palette::PaletteTable,
    colourways: &cac_core::colourway::ColourwayBook,
    mat_overrides: &cac_core::mat_override::MatOverrideBook,
    lead: Option<cac_core::colourway::Lead>,
    item: u32,
    mask_only: bool,
) -> Option<crate::fur_colour_panel::PickerView<'a>> {
    use crate::fur_colour_panel::{PickerMode, PickerView, ZoneSlot, ZONE_LABELS};
    let groups = palettes.deck();
    if cac_core::mat_override::editable(item) {
        let zones = cac_core::mat_override::edit_parts(item)
            .map(|p| ZoneSlot {
                id: p.part,
                label: p.label,
                rgb: mat_overrides.effective_rgb(item, p.part).unwrap_or(p.default_rgb),
                row: None,
            })
            .collect();
        return Some(PickerView {
            lead,
            mode: PickerMode::MatRgb,
            suit_toggle: false,
            eye_style: cac_core::mat_override::supports_eye_style(item).then(|| mat_overrides.eye_style(item)),
            current: cac_core::colourway::Colourway { palette: 0, rows: [0; 3] },
            has_custom: mat_overrides.has_any(item),
            zones,
            palettes,
            groups,
        });
    }
    if let Some(preset) = cac_core::mat_override::preset_of(item) {
        let mask_can_edit = cac_core::mat_override::editable(preset.mask)
            || palettes.palette_owned_by_item(preset.mask).is_some();
        if mask_only && mask_can_edit {
            if cac_core::mat_override::editable(preset.mask) {
                let zones = cac_core::mat_override::edit_parts(preset.mask)
                    .map(|p| ZoneSlot {
                        id: p.part,
                        label: p.label,
                        rgb: mat_overrides.effective_rgb(preset.mask, p.part).unwrap_or(p.default_rgb),
                        row: None,
                    })
                    .collect();
                return Some(PickerView {
                    lead,
                    mode: PickerMode::MatRgb,
                    suit_toggle: true,
                    eye_style: cac_core::mat_override::supports_eye_style(preset.mask).then(|| mat_overrides.eye_style(preset.mask)),
                    current: cac_core::colourway::Colourway { palette: 0, rows: [0; 3] },
                    has_custom: mat_overrides.has_any(preset.mask),
                    zones,
                    palettes,
                    groups,
                });
            }
            if let Some(p) = palettes.palette_owned_by_item(preset.mask) {
                let (current, has_custom) = if let Some(lead) = lead {
                    let current = cac_core::colourway::start_for(palettes, colourways, lead, preset.mask)
                        .unwrap_or(cac_core::colourway::Colourway { palette: p.hash, rows: [0; 3] });
                    (current, colourways.get(lead, preset.mask).is_some())
                } else {
                    (cac_core::colourway::Colourway { palette: p.hash, rows: [0; 3] }, false)
                };
                let pal = palettes.by_hash(current.palette);
                let zones = (0..3)
                    .map(|z| {
                        let row = current.rows[z];
                        let rgb = pal.and_then(|pl| pl.rows.iter().find(|r| r.row == row).map(|s| s.mid)).unwrap_or([90, 90, 90]);
                        ZoneSlot { id: z as u8, label: ZONE_LABELS[z], rgb, row: Some(row) }
                    })
                    .collect();
                return Some(PickerView {
                    lead,
                    mode: PickerMode::PaletteZones,
                    suit_toggle: true,
                    eye_style: None,
                    current,
                    has_custom,
                    zones,
                    palettes,
                    groups,
                });
            }
        }
        let body_zone_rgb = |z: usize, fallback: [u8; 3]| -> [u8; 3] {
            let body = preset.zone_items.first().copied().unwrap_or(0);
            let cw = lead.and_then(|l| {
                cac_core::mat_override::preset_piece_colourway(colourways, l, preset, body).or_else(|| cac_core::colourway::start_for(palettes, colourways, l, body))
            });
            cw.and_then(|c| palettes.by_hash(c.palette).and_then(|pl| pl.rows.iter().find(|r| r.row == c.rows[z]).map(|s| s.mid)))
                .unwrap_or(fallback)
        };
        let z0 = preset.mask_z0_parts.first().and_then(|&p| mat_overrides.effective_rgb(preset.mask, p)).unwrap_or_else(|| body_zone_rgb(0, [188, 74, 0]));
        let z1 = preset.mask_z1_parts.first().and_then(|&p| mat_overrides.effective_rgb(preset.mask, p)).unwrap_or_else(|| body_zone_rgb(1, [172, 168, 124]));
        let z2 = preset.mask_z2_parts.first().and_then(|&p| mat_overrides.effective_rgb(preset.mask, p)).unwrap_or_else(|| body_zone_rgb(2, [34, 26, 21]));
        let has_custom = mat_overrides.has_any(preset.mask)
            || lead.is_some_and(|l| colourways.get(l, preset.mask).is_some() || preset.zone_items.iter().any(|&zi| colourways.get(l, zi).is_some()));
        let zones = vec![
            ZoneSlot { id: 0, label: "Main fur", rgb: z0, row: None },
            ZoneSlot { id: 1, label: "Accent / Ears", rgb: z1, row: None },
            ZoneSlot { id: 2, label: "Trim / Nose", rgb: z2, row: None },
        ];
        return Some(PickerView {
            lead,
            mode: PickerMode::SuitPreset,
            suit_toggle: mask_can_edit,
            eye_style: cac_core::mat_override::supports_eye_style(preset.mask).then(|| mat_overrides.eye_style(preset.mask)),
            current: cac_core::colourway::Colourway { palette: 0x1a5e_6fbf, rows: [0; 3] },
            has_custom,
            zones,
            palettes,
            groups,
        });
    }
    let p = palettes.palette_owned_by_item(item)?;
    let (current, has_custom) = if let Some(lead) = lead {
        let current = cac_core::colourway::start_for(palettes, colourways, lead, item)?;
        (current, colourways.get(lead, item).is_some())
    } else {
        let current = cac_core::colourway::start_for(palettes, &cac_core::colourway::ColourwayBook::new(), cac_core::colourway::Lead::Jason, item)
            .unwrap_or(cac_core::colourway::Colourway { palette: p.hash, rows: [0; 3] });
        (current, false)
    };
    let pal = palettes.by_hash(current.palette);
    let labels = crate::fur_colour_panel::zone_labels(item);
    let zones = (0..3)
        .map(|z| {
            let row = current.rows[z];
            let rgb = pal.and_then(|pl| pl.rows.iter().find(|r| r.row == row).map(|s| s.mid)).unwrap_or([90, 90, 90]);
            ZoneSlot { id: z as u8, label: labels[z], rgb, row: Some(row) }
        })
        .collect();
    Some(PickerView { lead, mode: PickerMode::PaletteZones, suit_toggle: false, eye_style: None, current, has_custom, zones, palettes, groups })
}

/// Body, face or bounce sliders moved since their last save (owner 12-12: body and face changes go on the character
/// only through Wear too). The game side saves them on Wear and sets `loaded_rev` to the saved revision; Just exit
/// leaves the file as it was and the next preview copy loads it.
pub(super) fn body_face_unworn() -> bool {
    let b = cac_body_pure::shared::lock();
    let body = b.rev != b.loaded_rev;
    drop(b);
    let f = cac_body_pure::face::lock();
    let face = f.rev != f.loaded_rev;
    drop(f);
    let j = cac_body_pure::jiggle::lock();
    let jiggle = j.rev != j.loaded_rev;
    drop(j);
    let e = cac_body_pure::eyes::lock();
    let eyes = e.rev != e.loaded_rev;
    drop(e);
    let addon = cac_body_pure::addon_panel::any_dirty();
    let hc = cac_body_pure::haircol::lock();
    let hair = hc.edit_lead.is_some_and(|l| hc.has_trial() || hc.leads[l].kept != hc.leads[l].worn);
    body || face || jiggle || eyes || addon || hair
}

/// A worn chip's name: the catalog's, else `Item XXXXXXXX` (also for items no catalog lists).
pub(crate) fn worn_name(cat: &cac_core::catalog::Catalog, item: u32) -> String {
    cat.get(item).map(|i| i.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Item {item:08X}"))
}

/// A head or body part (people data, or Lucia's own body list): never offered for taking off.
pub(crate) fn is_body_part(item: u32) -> bool {
    cac_core::people::is_head_or_body(item) || cac_core::outfits::LUCIA_BODY.contains(&item)
}

/// `base`, or `base 2`, `base 3`... when a saved look already has the name.
pub(super) fn unique_name(base: &str, saved: &[(String, Appearance)]) -> String {
    if !saved.iter().any(|(s, _)| s == base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|n| !saved.iter().any(|(s, _)| s == n)).unwrap()
}

pub(super) fn next_look_name(saved: &[(String, Appearance)]) -> String {
    (1..).map(|i| format!("Look {i:02}")).find(|n| !saved.iter().any(|(s, _)| s == n)).unwrap()
}

/// A search for one item by its ID (Modmee 0.31.16 wear_ui.inc `WdSearch`): exactly eight hex digits, `0x` allowed.
pub fn exact_item_id(search: &str) -> Option<u32> {
    let t = search.trim();
    let h = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    (h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

/// Hue (degrees), saturation and value (0..1) to 8-bit RGB, for random garment dyes.
pub(super) fn dye_hsv(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8]
}

/// Moves the entry at `i` one place up (`up`) or down; the entry's new index, or `None` at the end of the list.
pub(super) fn move_entry<T>(list: &mut [T], i: usize, up: bool) -> Option<usize> {
    let j = if up { i.checked_sub(1)? } else { i + 1 };
    if i >= list.len() || j >= list.len() {
        return None;
    }
    list.swap(i, j);
    Some(j)
}

/// How long a Random card pick may take to draw on the preview copy before the next Random goes ahead anyway (ms).
pub(super) const RANDOM_WAIT_MS: u64 = 2500;

#[cfg(test)]
mod unique_name_tests {
    use super::*;

    #[test]
    fn an_entry_moves_one_place_and_stops_at_the_ends() {
        let mut v = vec!['a', 'b', 'c'];
        assert_eq!(move_entry(&mut v, 1, true), Some(0));
        assert_eq!(v, ['b', 'a', 'c']);
        assert_eq!(move_entry(&mut v, 0, true), None);
        assert_eq!(move_entry(&mut v, 2, false), None);
        assert_eq!(move_entry(&mut v, 0, false), Some(1));
        assert_eq!(v, ['a', 'b', 'c']);
        assert_eq!(move_entry(&mut v, 7, false), None);
    }

    #[test]
    fn a_taken_name_is_numbered() {
        let book = vec![("NPC: Bob".to_string(), Appearance::new()), ("NPC: Bob 2".to_string(), Appearance::new())];
        assert_eq!(unique_name("NPC: Bob", &book), "NPC: Bob 3");
        assert_eq!(unique_name("NPC: Ann", &book), "NPC: Ann");
    }
}
