//! The Fur tab's per-card zone colourway picker panel (findings/DX-colour-zones-live.md).
//!
//! Draws over the Fur tab's card grid when opened from a tintable Fur card ("Zones" button or keyboard/pad).
//! Shares `spectrum_wheel` with the Hair panel:
//! - Zone selector (`Main fur` / `Markings` / `Belly and limbs`) showing each zone's current palette colour
//! - Smooth 120-seg hue ring + 40-strip gradient S/V square colour wheel that snaps to the nearest palette row
//!   via OKLab `cac_core::colourway::pick_colour`
//! - Active zone readout with split `Picked | Snapped` preview chip when using the wheel, `#RRGGBB` + `R G B`,
//!   and up to 8 clickable Recent colour dots
//! - Family-filterable, shade-sorted scrollable game swatch deck (`SwatchDeck`, `PaletteTable::deck`): the five
//!   garment palettes on top, then `ped_tint_hair` by family; a swatch from another palette snaps to the item's own
//! - Reset / Default button to clear the current lead's colourway
//! - Clear notice ("Colourways apply to Jason or Lucia only") when targeting an NPC (`lead` is None)

use cac_core::colourway::{Colourway, Lead};
use cac_core::fur_palette::{PaletteTable, Swatch};

use crate::app::Key;
use crate::canvas::{Color, Rect};
use crate::gfx::{Align, Gfx};
use crate::spectrum_wheel::{self as sw, Recents, SwatchDeck, WheelGeo};
use crate::text::Weight;
use crate::theme::*;

pub use crate::spectrum_wheel::{hsv_to_rgb, rgb_to_hsv};

/// Prominent notice shown inside the panel when the edited target is an NPC (no lead).
pub const NPC_NOTICE: &str = "Colourways apply to Jason or Lucia only";

/// Human-friendly zone labels proven by modkit on fursuit zone maps.
pub const ZONE_LABELS: [&str; 3] = ["Main fur", "Markings", "Belly and limbs"];
/// Paw gloves and paw shoes: their second zone is the paw pads (the bean shapes of their zone maps 3_3:3546,
/// 1_3:3049, 1_3:4225, 2_3:6367 and 3_3:2133, findings/DD-fur-materials.md).
const PAW_ITEMS: [u32; 8] = [0xd33c_31b3, 0x23a0_040f, 0x31e1_a092, 0x07e7_5ff4, 0x8c89_6b7a, 0x37d1_4207, 0xa839_d1ac, 0x7c92_e429];
pub const PAW_ZONE_LABELS: [&str; 3] = ["Fur", "Paw pads", "Trim"];

/// The names of an item's three colour zones.
pub fn zone_labels(item: u32) -> [&'static str; 3] {
    if PAW_ITEMS.contains(&item) {
        PAW_ZONE_LABELS
    } else {
        ZONE_LABELS
    }
}

const PAD: f32 = 16.0;
const HEAD_H: f32 = 40.0;
const NOTE_H: f32 = 26.0;
const ZONE_H: f32 = 44.0;
const RING_W: f32 = 22.0;

/// What an interaction with the Fur colourway panel asks `App` to perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Close,
    /// A deck swatch: `palette` is the swatch's own palette. The deck shows every palette (garment palettes on top,
    /// then `ped_tint_hair`); a row of a palette other than the item's is snapped to the item's palette by colour.
    PickRow { item: u32, zone: u8, palette: u32, row: u8 },
    PickColour { item: u32, zone: u8, rgb: [u8; 3] },
    Reset { item: u32 },
    ToggleMaskOnly,
    CycleEyeStyle { item: u32 },
}

/// How the Fur colour panel applies edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    /// Standard 3-zone palette tint (lead-only, snaps to item's palette).
    PaletteZones,
    /// Per-part full-RGB material override (applies to any character; painted eyes stay intact).
    MatRgb,
    /// Whole-suit preset (3 zones: Main / Accent / Trim — syncs mask RGB + body/gloves/shoes/tail palette).
    SuitPreset,
}

/// One selectable zone or sub-material part in the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoneSlot {
    /// Zone index (0..=2) for 3-zone/preset items, or sub-material part id for `MatRgb`.
    pub id: u8,
    pub label: &'static str,
    pub rgb: [u8; 3],
    /// Palette row when in `PaletteZones` mode; `None` for free-RGB / whole-suit modes.
    pub row: Option<u8>,
}

/// Read-only snapshot of a Fur item's palette and current lead state for drawing and input.
pub struct PickerView<'a> {
    pub lead: Option<Lead>,
    pub mode: PickerMode,
    /// True when opened from a full-suit preset (`PRESET_FOX`/`PRESET_CAT`), enabling the Mask-only toggle.
    pub suit_toggle: bool,
    /// Current swappable eye style (1=Star, 2=Heart, 3=Round) when the mask supports interchangeable stamped eyes.
    pub eye_style: Option<u8>,
    pub current: Colourway,
    pub has_custom: bool,
    pub zones: Vec<ZoneSlot>,
    pub palettes: &'a PaletteTable,
    pub groups: Vec<(String, Vec<&'a Swatch>)>,
}

impl<'a> PickerView<'a> {
    fn swatch_by_row(&self, row: u8) -> Option<&'a Swatch> {
        if let Some(s) = self.palettes.row(self.current.palette, row) {
            return Some(s);
        }
        for (_, swatches) in &self.groups {
            if let Some(s) = swatches.iter().find(|s| s.palette == self.current.palette && s.row == row) {
                return Some(*s);
            }
        }
        None
    }

    fn is_live(&self) -> bool {
        self.mode == PickerMode::MatRgb || self.lead.is_some()
    }

    fn zone_at(&self, idx: u8) -> ZoneSlot {
        self.zones
            .get(idx as usize)
            .copied()
            .or_else(|| self.zones.first().copied())
            .unwrap_or(ZoneSlot { id: 0, label: ZONE_LABELS[0], rgb: [90, 90, 90], row: Some(0) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Back,
    MaskToggle,
    EyeStyle,
    Reset,
    Zone(u8),
    Wheel,
    Swatch(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Ring,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hover {
    Back,
    MaskToggle,
    EyeStyle,
    Reset,
    Zone(u8),
    Recent(usize),
}

pub struct FurColourPanel {
    /// Model index of the open card, if open.
    model: Option<usize>,
    /// Item id of the open card's selected variation, if open.
    item: Option<u32>,
    /// Display name of the open card.
    card_name: String,
    /// When editing a full-suit preset, true swaps the picker to per-part Mask-only RGB editing (+ Face camera).
    suit_mask_only: bool,
    /// Active zone (0, 1, or 2).
    zone: u8,
    /// Current colour wheel HSV state: hue [0..360), saturation [0..1], value [0..1].
    wheel_h: f32,
    wheel_s: f32,
    wheel_v: f32,
    /// Last free RGB picked on the wheel (for split `Picked | Snapped` comparison).
    last_picked_rgb: Option<[u8; 3]>,
    /// Up to 8 recently picked RGB colours (clickable dots).
    recents: Recents,
    /// Family-filterable, shade-sorted scrollable palette swatch deck.
    deck: SwatchDeck,
    /// Keyboard / gamepad focus element.
    focus: Focus,
    /// Active pointer drag on the wheel ring or square.
    drag: Option<Drag>,
    /// Hovered control under the mouse pointer.
    hover: Option<Hover>,
}

impl Default for FurColourPanel {
    fn default() -> Self {
        Self::new()
    }
}

struct Layout {
    back: Rect,
    title: Rect,
    mask_toggle: Option<Rect>,
    eye_style: Option<Rect>,
    reset: Rect,
    note: Rect,
    zones: Vec<Rect>,
    wheel: WheelGeo,
    info: Rect,
    recent_dots: Vec<Rect>,
    deck_head: Rect,
    deck_area: Rect,
}

fn layout(view: Rect, recent_count: usize, zone_count: usize, has_mask_toggle: bool, has_eye_style: bool) -> Layout {
    let x = view.x + PAD;
    let w = (view.w - 2.0 * PAD).max(260.0);
    let y0 = view.y + 8.0;
    let back_w = 100.0;
    let reset_w = 96.0;
    let toggle_w = 112.0;
    let eye_w = 116.0;
    let back = Rect::new(x, y0, back_w, HEAD_H);
    let reset = Rect::new(x + w - reset_w, y0, reset_w, HEAD_H);
    let mut right_edge = reset.x;
    let eye_style = has_eye_style.then(|| {
        let r = Rect::new(right_edge - 8.0 - eye_w, y0, eye_w, HEAD_H);
        right_edge = r.x;
        r
    });
    let mask_toggle = has_mask_toggle.then(|| {
        let r = Rect::new(right_edge - 8.0 - toggle_w, y0, toggle_w, HEAD_H);
        right_edge = r.x;
        r
    });
    let title = Rect::new(back.right() + 10.0, y0, (right_edge - back.right() - 18.0).max(40.0), HEAD_H);

    let y1 = y0 + HEAD_H + 6.0;
    let note = Rect::new(x, y1, w, NOTE_H);

    let y2 = y1 + NOTE_H + 8.0;
    let n = zone_count.max(1);
    let zgap = 8.0;
    let mut zones = Vec::with_capacity(n);
    let zones_total_h = if n <= 3 {
        let zw = (w - (n.saturating_sub(1) as f32) * zgap) / n as f32;
        for i in 0..n {
            zones.push(Rect::new(x + i as f32 * (zw + zgap), y2, zw, ZONE_H));
        }
        ZONE_H
    } else {
        let cols = (n + 1) / 2;
        let row_h = 34.0;
        let row_gap = 6.0;
        for row in 0..2 {
            let start = row * cols;
            let count = (n - start).min(cols);
            if count == 0 {
                break;
            }
            let zw = (w - (count.saturating_sub(1) as f32) * zgap) / count as f32;
            let ry = y2 + row as f32 * (row_h + row_gap);
            for c in 0..count {
                zones.push(Rect::new(x + c as f32 * (zw + zgap), ry, zw, row_h));
            }
        }
        row_h * 2.0 + row_gap
    };

    let y3 = y2 + zones_total_h + 12.0;
    let r = (view.h * 0.132).clamp(64.0, 94.0).min((w * 0.22).max(60.0));
    let wheel = WheelGeo::new(x + r + 4.0, y3 + r + 2.0, r, RING_W);

    let info_x = x + r * 2.0 + 20.0;
    let info = Rect::new(info_x, y3 + 2.0, (x + w - info_x).max(160.0), r * 2.0);

    // Recent dots along the bottom inside `info`
    let dot_d = 18.0;
    let ry = info.bottom() - 26.0;
    let rx0 = info.x + 62.0;
    let mut recent_dots = Vec::with_capacity(recent_count.min(sw::MAX_RECENTS));
    for i in 0..recent_count.min(sw::MAX_RECENTS) {
        let rx = rx0 + i as f32 * (dot_d + 5.0);
        if rx + dot_d <= info.right() - 10.0 {
            recent_dots.push(Rect::new(rx, ry, dot_d, dot_d));
        }
    }

    let y4 = y3 + r * 2.0 + 14.0;
    let deck_head = Rect::new(x, y4, w, 20.0);
    let deck_y = deck_head.bottom() + 6.0;
    let deck_h = (view.bottom() - 8.0 - deck_y).max(110.0);
    let deck_area = Rect::new(x, deck_y, w, deck_h);

    Layout { back, title, mask_toggle, eye_style, reset, note, zones, wheel, info, recent_dots, deck_head, deck_area }
}

impl FurColourPanel {
    pub fn new() -> Self {
        FurColourPanel {
            model: None,
            item: None,
            card_name: String::new(),
            suit_mask_only: false,
            zone: 0,
            wheel_h: 24.0,
            wheel_s: 0.85,
            wheel_v: 0.85,
            last_picked_rgb: None,
            recents: Recents::new(),
            deck: SwatchDeck::new(),
            focus: Focus::Zone(0),
            drag: None,
            hover: None,
        }
    }

    pub fn open(&mut self, model: usize, item: u32, card_name: String, initial_rgb: [u8; 3]) {
        self.model = Some(model);
        self.item = Some(item);
        self.card_name = card_name;
        self.suit_mask_only = false;
        self.zone = 0;
        let (h, s, v) = rgb_to_hsv(initial_rgb, 24.0);
        self.wheel_h = h;
        self.wheel_s = s;
        self.wheel_v = v;
        self.last_picked_rgb = None;
        self.deck.reset();
        self.focus = Focus::Zone(0);
        self.drag = None;
        self.hover = None;
    }

    pub fn close(&mut self) {
        self.model = None;
        self.item = None;
        self.suit_mask_only = false;
        self.drag = None;
        self.hover = None;
        self.last_picked_rgb = None;
    }

    pub fn suit_mask_only(&self) -> bool {
        self.suit_mask_only
    }

    pub fn toggle_suit_mask_only(&mut self, initial_rgb: [u8; 3]) {
        self.suit_mask_only = !self.suit_mask_only;
        self.zone = 0;
        let (h, s, v) = rgb_to_hsv(initial_rgb, self.wheel_h);
        self.wheel_h = h;
        self.wheel_s = s;
        self.wheel_v = v;
        self.last_picked_rgb = None;
        self.drag = None;
    }

    pub fn open_item(&self) -> Option<u32> {
        self.item
    }

    pub fn open_model(&self) -> Option<usize> {
        self.model
    }

    pub fn active_zone(&self) -> u8 {
        self.zone
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn deck_filter(&self) -> Option<&str> {
        self.deck.filter.as_deref()
    }

    pub fn recents(&self) -> &[[u8; 3]] {
        self.recents.items()
    }

    pub fn last_picked_rgb(&self) -> Option<[u8; 3]> {
        self.last_picked_rgb
    }

    fn sync_wheel_from_zone(&mut self, pv: &PickerView<'_>) {
        let slot = pv.zone_at(self.zone);
        let (h, sat, val) = rgb_to_hsv(slot.rgb, self.wheel_h);
        self.wheel_h = h;
        self.wheel_s = sat;
        self.wheel_v = val;
        self.last_picked_rgb = None;
    }

    fn select_zone(&mut self, z: u8, pv: &PickerView<'_>) {
        let max_z = pv.zones.len().saturating_sub(1) as u8;
        self.zone = z.min(max_z);
        self.sync_wheel_from_zone(pv);
    }

    fn ensure_vibrant_for_hue_pick(&mut self) {
        if self.wheel_s < 0.25 {
            self.wheel_s = 0.85;
        }
        if self.wheel_v < 0.25 {
            self.wheel_v = 0.85;
        }
    }

    /// The pad's selector is on the wheel (sticks may drive it, `App::wheel_sticks_on`).
    pub fn wheel_focused(&self) -> bool {
        self.focus == Focus::Wheel
    }

    /// The sticks on the wheel (owner 12-12), as the Hair panel's: the left stick points at a hue on the outer ring,
    /// the right stick moves in the inner square (right: more saturation, up: brighter).
    pub fn stick(&mut self, pv: &PickerView<'_>, left: (f32, f32), right: (f32, f32), dt_s: f32) -> Option<Action> {
        let item = self.item?;
        if self.zone as usize >= pv.zones.len().max(1) {
            return None;
        }
        let active_id = pv.zone_at(self.zone).id;
        let (h0, s0, v0) = (self.wheel_h, self.wheel_s, self.wheel_v);
        if let Some(h) = sw::stick_hue(left) {
            self.wheel_h = h;
            if (h - h0).abs() > 0.5 {
                self.ensure_vibrant_for_hue_pick();
            }
        }
        self.wheel_s = (self.wheel_s + right.0 * sw::STICK_RATE * dt_s).clamp(0.0, 1.0);
        self.wheel_v = (self.wheel_v + right.1 * sw::STICK_RATE * dt_s).clamp(0.0, 1.0);
        let moved = (self.wheel_h - h0).abs() > 0.5 || (self.wheel_s - s0).abs() > 0.004 || (self.wheel_v - v0).abs() > 0.004;
        if !moved {
            (self.wheel_h, self.wheel_s, self.wheel_v) = (h0, s0, v0);
            return None;
        }
        let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
        self.last_picked_rgb = Some(rgb);
        Some(Action::PickColour { item, zone: active_id, rgb })
    }

    /// Keyboard / gamepad input while the panel is open. Returns the action for `App` (or `None` if unused).
    pub fn key(&mut self, view: Rect, pv: &PickerView<'_>, k: Key) -> Option<Action> {
        let item = self.item?;
        let n_zones = pv.zones.len().max(1) as u8;
        if self.zone >= n_zones {
            self.zone = 0;
        }
        let active_id = pv.zone_at(self.zone).id;
        let l = layout(view, self.recents.items().len(), pv.zones.len(), pv.suit_toggle, pv.eye_style.is_some());
        let n_swatches = self.deck.visible_count(l.deck_area, &pv.groups);

        match k {
            Key::Back => return Some(Action::Close),
            Key::Reset => {
                self.last_picked_rgb = None;
                return Some(Action::Reset { item });
            }
            Key::CatPrev => {
                let z = if self.zone == 0 { n_zones - 1 } else { self.zone - 1 };
                self.select_zone(z, pv);
                if matches!(self.focus, Focus::Zone(_)) {
                    self.focus = Focus::Zone(z);
                }
                return Some(Action::None);
            }
            Key::CatNext => {
                let z = (self.zone + 1) % n_zones;
                self.select_zone(z, pv);
                if matches!(self.focus, Focus::Zone(_)) {
                    self.focus = Focus::Zone(z);
                }
                return Some(Action::None);
            }
            _ => {}
        }

        match (self.focus, k) {
            (Focus::Back, Key::Right) => {
                self.focus = if pv.suit_toggle {
                    Focus::MaskToggle
                } else if pv.eye_style.is_some() {
                    Focus::EyeStyle
                } else {
                    Focus::Reset
                };
                Some(Action::None)
            }
            (Focus::Back, Key::Down) => {
                self.focus = Focus::Zone(self.zone);
                Some(Action::None)
            }
            (Focus::Back, Key::Accept) => Some(Action::Close),

            (Focus::MaskToggle, Key::Left) => {
                self.focus = Focus::Back;
                Some(Action::None)
            }
            (Focus::MaskToggle, Key::Right) => {
                self.focus = if pv.eye_style.is_some() { Focus::EyeStyle } else { Focus::Reset };
                Some(Action::None)
            }
            (Focus::MaskToggle, Key::Down) => {
                self.focus = Focus::Zone(self.zone);
                Some(Action::None)
            }
            (Focus::MaskToggle, Key::Accept) => Some(Action::ToggleMaskOnly),

            (Focus::EyeStyle, Key::Left) => {
                self.focus = if pv.suit_toggle { Focus::MaskToggle } else { Focus::Back };
                Some(Action::None)
            }
            (Focus::EyeStyle, Key::Right) => {
                self.focus = Focus::Reset;
                Some(Action::None)
            }
            (Focus::EyeStyle, Key::Down) => {
                self.focus = Focus::Zone(self.zone);
                Some(Action::None)
            }
            (Focus::EyeStyle, Key::Accept) => Some(Action::CycleEyeStyle { item }),

            (Focus::Reset, Key::Left) => {
                self.focus = if pv.eye_style.is_some() {
                    Focus::EyeStyle
                } else if pv.suit_toggle {
                    Focus::MaskToggle
                } else {
                    Focus::Back
                };
                Some(Action::None)
            }
            (Focus::Reset, Key::Down) => {
                self.focus = Focus::Zone(self.zone);
                Some(Action::None)
            }
            (Focus::Reset, Key::Accept) => {
                self.last_picked_rgb = None;
                Some(Action::Reset { item })
            }

            (Focus::Zone(z), Key::Left) => {
                let nz = z.saturating_sub(1);
                self.select_zone(nz, pv);
                self.focus = Focus::Zone(nz);
                Some(Action::None)
            }
            (Focus::Zone(z), Key::Right) => {
                let nz = (z + 1).min(n_zones - 1);
                self.select_zone(nz, pv);
                self.focus = Focus::Zone(nz);
                Some(Action::None)
            }
            (Focus::Zone(z), Key::Up) => {
                self.focus = if z + 1 == n_zones {
                    Focus::Reset
                } else if pv.eye_style.is_some() && z > 0 {
                    Focus::EyeStyle
                } else if pv.suit_toggle && z > 0 {
                    Focus::MaskToggle
                } else {
                    Focus::Back
                };
                Some(Action::None)
            }
            (Focus::Zone(_), Key::Down) => {
                self.focus = Focus::Wheel;
                Some(Action::None)
            }
            (Focus::Zone(z), Key::Accept) => {
                self.select_zone(z, pv);
                if n_swatches > 0 {
                    let slot = pv.zone_at(self.zone);
                    let idx = slot
                        .row
                        .and_then(|r| self.deck.resolve_row(l.deck_area, &pv.groups, pv.palettes, pv.current.palette, r).map(|(i, _, _)| i))
                        .or_else(|| self.deck.nearest_swatch(l.deck_area, &pv.groups, slot.rgb).map(|(i, _, _)| i))
                        .unwrap_or(0);
                    self.focus = Focus::Swatch(idx);
                    self.deck.scroll_into_view(l.deck_area, &pv.groups, idx);
                } else {
                    self.focus = Focus::Wheel;
                }
                Some(Action::None)
            }

            (Focus::Wheel, Key::Left | Key::Right) => {
                let delta = if k == Key::Right { 12.0 } else { -12.0 };
                self.wheel_h = (self.wheel_h + delta).rem_euclid(360.0);
                self.ensure_vibrant_for_hue_pick();
                let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                self.last_picked_rgb = Some(rgb);
                Some(Action::PickColour { item, zone: active_id, rgb })
            }
            (Focus::Wheel, Key::VarPrev | Key::VarNext) => {
                let delta = if k == Key::VarNext { 0.1 } else { -0.1 };
                self.wheel_s = (self.wheel_s + delta).clamp(0.0, 1.0);
                let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                self.last_picked_rgb = Some(rgb);
                Some(Action::PickColour { item, zone: active_id, rgb })
            }
            (Focus::Wheel, Key::Up) => {
                if self.wheel_v < 0.99 {
                    self.wheel_v = (self.wheel_v + 0.15).min(1.0);
                    let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                    self.last_picked_rgb = Some(rgb);
                    Some(Action::PickColour { item, zone: active_id, rgb })
                } else {
                    self.focus = Focus::Zone(self.zone);
                    Some(Action::None)
                }
            }
            (Focus::Wheel, Key::Down) => {
                if self.wheel_v > 0.01 {
                    self.wheel_v = (self.wheel_v - 0.15).max(0.0);
                    let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                    self.last_picked_rgb = Some(rgb);
                    Some(Action::PickColour { item, zone: active_id, rgb })
                } else if n_swatches > 0 {
                    self.focus = Focus::Swatch(0);
                    self.deck.scroll_into_view(l.deck_area, &pv.groups, 0);
                    Some(Action::None)
                } else {
                    Some(Action::None)
                }
            }
            (Focus::Wheel, Key::Accept) => {
                let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                self.last_picked_rgb = Some(rgb);
                if pv.is_live() {
                    self.recents.push(rgb);
                }
                Some(Action::PickColour { item, zone: active_id, rgb })
            }

            (Focus::Swatch(idx), Key::Left | Key::Right | Key::Up | Key::Down) if n_swatches > 0 => {
                match self.deck.move_focus(l.deck_area, &pv.groups, idx, k) {
                    Some(next) => self.focus = Focus::Swatch(next),
                    None if k == Key::Up => self.focus = Focus::Wheel,
                    None => {}
                }
                Some(Action::None)
            }
            (Focus::Swatch(idx), Key::Accept) if n_swatches > 0 => {
                if let Some(s) = self.deck.entry_at(l.deck_area, &pv.groups, idx.min(n_swatches - 1)) {
                    let (h, sat, val) = rgb_to_hsv(s.mid, self.wheel_h);
                    self.wheel_h = h;
                    self.wheel_s = sat;
                    self.wheel_v = val;
                    self.last_picked_rgb = None;
                    if pv.is_live() {
                        self.recents.push(s.mid);
                    }
                    if pv.mode == PickerMode::PaletteZones {
                        Some(Action::PickRow { item, zone: active_id, palette: s.palette, row: s.row })
                    } else {
                        Some(Action::PickColour { item, zone: active_id, rgb: s.mid })
                    }
                } else {
                    Some(Action::None)
                }
            }
            _ => None,
        }
    }

    /// Mouse input in design units. Returns `(pointer_consumed, action)`.
    pub fn update(
        &mut self,
        view: Rect,
        pv: &PickerView<'_>,
        mouse: Option<(f32, f32)>,
        down: bool,
        click: bool,
        wheel: f32,
    ) -> (bool, Action) {
        let Some(item) = self.item else {
            self.drag = None;
            return (false, Action::None);
        };
        let n_zones = pv.zones.len().max(1);
        if self.zone as usize >= n_zones {
            self.zone = 0;
        }
        let active_id = pv.zone_at(self.zone).id;
        let l = layout(view, self.recents.items().len(), pv.zones.len(), pv.suit_toggle, pv.eye_style.is_some());

        let Some((x, y)) = mouse else {
            if self.drag.is_some() {
                if pv.is_live() {
                    if let Some(rgb) = self.last_picked_rgb {
                        self.recents.push(rgb);
                    }
                }
            }
            self.drag = None;
            self.hover = None;
            return (false, Action::None);
        };

        // Release wheel drag: record picked colour in Recents
        if !down {
            if self.drag.is_some() && pv.is_live() {
                if let Some(rgb) = self.last_picked_rgb {
                    self.recents.push(rgb);
                }
            }
            self.drag = None;
        }

        // Hit-test header, zones, recents
        self.hover = if l.back.contains(x, y) {
            Some(Hover::Back)
        } else if l.mask_toggle.is_some_and(|r| r.contains(x, y)) {
            Some(Hover::MaskToggle)
        } else if l.eye_style.is_some_and(|r| r.contains(x, y)) {
            Some(Hover::EyeStyle)
        } else if l.reset.contains(x, y) {
            Some(Hover::Reset)
        } else if let Some(z) = l.zones.iter().position(|zr| zr.contains(x, y)) {
            Some(Hover::Zone(z as u8))
        } else if let Some(ri) = l.recent_dots.iter().position(|r| r.inset(-2.0).contains(x, y)) {
            Some(Hover::Recent(ri))
        } else {
            None
        };

        // Swatch deck (family filter chips, swatch clicks, scroll)
        if self.drag.is_none() {
            let (deck_used, pick) = self.deck.update(l.deck_area, &pv.groups, Some((x, y)), click, wheel);
            if let Some(pick) = pick {
                let (h, s, v) = rgb_to_hsv(pick.mid, self.wheel_h);
                self.wheel_h = h;
                self.wheel_s = s;
                self.wheel_v = v;
                self.last_picked_rgb = None;
                if pv.is_live() {
                    self.recents.push(pick.mid);
                }
                let act = if pv.mode == PickerMode::PaletteZones {
                    Action::PickRow { item, zone: active_id, palette: pick.palette, row: pick.row }
                } else {
                    Action::PickColour { item, zone: active_id, rgb: pick.mid }
                };
                return (true, act);
            }
            if deck_used && (click || wheel != 0.0) {
                return (true, Action::None);
            }
        }

        // Start drag or handle click (click-only drag start avoids accidental hijack while holding LMB)
        if click {
            if l.wheel.ring_hue(x, y, 4.0).is_some() {
                self.drag = Some(Drag::Ring);
                self.focus = Focus::Wheel;
            } else if l.wheel.square.contains(x, y) {
                self.drag = Some(Drag::Square);
                self.focus = Focus::Wheel;
            } else {
                match self.hover {
                    Some(Hover::Back) => {
                        self.focus = Focus::Back;
                        return (true, Action::Close);
                    }
                    Some(Hover::MaskToggle) => {
                        self.focus = Focus::MaskToggle;
                        return (true, Action::ToggleMaskOnly);
                    }
                    Some(Hover::EyeStyle) => {
                        self.focus = Focus::EyeStyle;
                        return (true, Action::CycleEyeStyle { item });
                    }
                    Some(Hover::Reset) => {
                        self.focus = Focus::Reset;
                        self.last_picked_rgb = None;
                        return (true, Action::Reset { item });
                    }
                    Some(Hover::Zone(z)) => {
                        self.select_zone(z, pv);
                        self.focus = Focus::Zone(z);
                        return (true, Action::None);
                    }
                    Some(Hover::Recent(ri)) => {
                        if let Some(&rgb) = self.recents.items().get(ri) {
                            let (h, s, v) = rgb_to_hsv(rgb, self.wheel_h);
                            self.wheel_h = h;
                            self.wheel_s = s;
                            self.wheel_v = v;
                            self.last_picked_rgb = Some(rgb);
                            return (true, Action::PickColour { item, zone: active_id, rgb });
                        }
                    }
                    None => {}
                }
            }
        }

        // Active wheel drag
        match self.drag {
            Some(Drag::Ring) => {
                self.wheel_h = sw::hue_at(x - l.wheel.cx, y - l.wheel.cy);
                self.ensure_vibrant_for_hue_pick();
                let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                self.last_picked_rgb = Some(rgb);
                return (true, Action::PickColour { item, zone: active_id, rgb });
            }
            Some(Drag::Square) => {
                let (s, v) = l.wheel.square_sv(x, y);
                self.wheel_s = s;
                self.wheel_v = v;
                let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
                self.last_picked_rgb = Some(rgb);
                return (true, Action::PickColour { item, zone: active_id, rgb });
            }
            None => {}
        }

        // Mouse wheel over wheel rotates hue
        if wheel != 0.0 && (l.wheel.ring_hue(x, y, 4.0).is_some() || l.wheel.square.contains(x, y)) {
            let delta = if wheel > 0.0 { 6.0 } else { -6.0 };
            self.wheel_h = (self.wheel_h + delta).rem_euclid(360.0);
            self.ensure_vibrant_for_hue_pick();
            let rgb = hsv_to_rgb(self.wheel_h, self.wheel_s, self.wheel_v);
            self.last_picked_rgb = Some(rgb);
            return (true, Action::PickColour { item, zone: active_id, rgb });
        }

        (view.contains(x, y), Action::None)
    }

    pub fn draw(&self, g: &mut Gfx, view: Rect, pv: &PickerView<'_>, pad: bool) {
        let l = layout(view, self.recents.items().len(), pv.zones.len(), pv.suit_toggle, pv.eye_style.is_some());
        let live = pv.is_live();
        let dim = |c: Color| if live { c } else { c.faded(0.38) };

        // Panel backdrop
        g.rrect(view, RADIUS, SLATE.mix(GRAPHITE, 0.25));
        g.stroke(view, RADIUS, 1.0, STEEL_HI.faded(0.7));

        // Header: Back, title, optional Mask-only toggle, Reset
        self.draw_pill(g, l.back, "< Back", false, true, self.hover == Some(Hover::Back), pad && self.focus == Focus::Back);
        g.text_in(&self.card_name, l.title, T_SECTION - 2.0, Weight::Semibold, IVORY, Align::Center);
        if let Some(tr) = l.mask_toggle {
            self.draw_pill(g, tr, "Mask only", self.suit_mask_only, true, self.hover == Some(Hover::MaskToggle), pad && self.focus == Focus::MaskToggle);
        }
        if let (Some(er), Some(st)) = (l.eye_style, pv.eye_style) {
            let label = match st {
                2 => "Eyes: Heart",
                3 => "Eyes: Round",
                _ => "Eyes: Star",
            };
            self.draw_pill(g, er, label, true, true, self.hover == Some(Hover::EyeStyle), pad && self.focus == Focus::EyeStyle);
        }
        self.draw_pill(g, l.reset, "Reset", pv.has_custom && live, live && pv.has_custom, self.hover == Some(Hover::Reset), pad && self.focus == Focus::Reset);

        // Status / Lead notice
        match pv.mode {
            PickerMode::MatRgb => {
                let status = if pv.has_custom {
                    "Full-RGB material override active. Painted eyes stay intact."
                } else {
                    "Pick any part & drag the wheel for exact RGB (painted eyes stay intact)."
                };
                g.text_in(status, l.note, T_CAPTION - 1.0, Weight::Regular, MIST_DIM, Align::Left);
            }
            PickerMode::SuitPreset => {
                if let Some(lead) = pv.lead {
                    let lead_name = match lead {
                        Lead::Jason => "Jason",
                        Lead::Lucia => "Lucia",
                    };
                    let status = format!("Editing whole suit for {lead_name}: syncs mask RGB + body, gloves, shoes & tail.");
                    g.text_in(&status, l.note, T_CAPTION - 1.0, Weight::Regular, MIST_DIM, Align::Left);
                } else {
                    g.rrect(l.note, 6.0, WARNING.faded(0.16));
                    g.stroke(l.note, 6.0, 1.0, WARNING.faded(0.55));
                    g.text_in(NPC_NOTICE, l.note, T_CAPTION, Weight::Semibold, WARNING, Align::Center);
                }
            }
            PickerMode::PaletteZones => {
                if let Some(lead) = pv.lead {
                    let lead_name = match lead {
                        Lead::Jason => "Jason",
                        Lead::Lucia => "Lucia",
                    };
                    let status = if pv.has_custom {
                        format!("{lead_name}'s colourway active. Live on preview; Wear applies in game.")
                    } else {
                        format!("Editing {lead_name}'s colourway (default). Pick a swatch or drag the wheel.")
                    };
                    g.text_in(&status, l.note, T_CAPTION - 1.0, Weight::Regular, MIST_DIM, Align::Left);
                } else {
                    g.rrect(l.note, 6.0, WARNING.faded(0.16));
                    g.stroke(l.note, 6.0, 1.0, WARNING.faded(0.55));
                    g.text_in(NPC_NOTICE, l.note, T_CAPTION, Weight::Semibold, WARNING, Align::Center);
                }
            }
        }

        // Zone / part selector pills
        let compact = pv.zones.len() > 3;
        for (zi, &slot) in pv.zones.iter().enumerate() {
            let Some(&r) = l.zones.get(zi) else { break };
            let z = zi as u8;
            let active = self.zone == z;
            let hov = self.hover == Some(Hover::Zone(z));
            let fill = if active {
                CHAMPAGNE.faded(0.18)
            } else if hov {
                STEEL.faded(0.85)
            } else {
                STEEL.faded(0.45)
            };
            let rad = if compact { 11.0 } else { 14.0 };
            g.rrect(r, rad, fill);
            if active {
                g.stroke(r, rad, 1.5, CHAMPAGNE.faded(0.8));
            } else {
                g.stroke(r, rad, 1.0, STEEL_HI.faded(0.6));
            }
            let dot_r = if compact { 7.5 } else { 9.5 };
            let cx = r.x + if compact { 15.0 } else { 20.0 };
            let cy = r.y + r.h / 2.0;
            g.circle(cx, cy, dot_r, dim(sw::rgb_color(slot.rgb)));
            g.ring(cx, cy, dot_r, 1.1, Color::rgba(0xFFFFFF, 95));
            let tx = r.x + if compact { 28.0 } else { 36.0 };
            g.text_in(
                slot.label,
                Rect::new(tx, r.y, (r.right() - tx - 6.0).max(20.0), r.h),
                if compact { T_CAPTION - 1.0 } else { T_CAPTION + 1.0 },
                Weight::Semibold,
                if !live { MIST_DIM } else if active { IVORY } else { MIST },
                Align::Left,
            );
            if pad && self.focus == Focus::Zone(z) {
                g.stroke(r.inset(-3.0), rad + 3.0, 3.0, CHAMPAGNE_HI);
            }
        }

        // Shared smooth spectrum wheel
        sw::draw_wheel(g, l.wheel, self.wheel_h, self.wheel_s, self.wheel_v, live, true, pad && self.focus == Focus::Wheel);

        // Right info card
        g.rrect(l.info, 10.0, STEEL.faded(0.35));
        g.stroke(l.info, 10.0, 1.0, STEEL_HI.faded(0.6));
        let cur_slot = pv.zone_at(self.zone);
        let ix = l.info.x + 12.0;
        let iw = (l.info.w - 24.0).max(40.0);
        let bar_y = l.info.y + 36.0;
        let bar_h = 38.0;
        let bar_r = Rect::new(ix, bar_y, iw, bar_h);

        if pv.mode == PickerMode::PaletteZones {
            let cur_row = cur_slot.row.unwrap_or(0);
            let cur_sw = pv.swatch_by_row(cur_row);
            let title_str = match cur_sw {
                Some(s) => format!("Zone {} ({}): {}", self.zone + 1, cur_slot.label, s.label),
                None => format!("Zone {} ({}): Row 0x{:02x}", self.zone + 1, cur_slot.label, cur_row),
            };
            g.text_in(&title_str, Rect::new(ix, l.info.y + 8.0, iw, 24.0), T_BODY - 2.0, Weight::Semibold, if live { IVORY } else { MIST_DIM }, Align::Left);

            if let Some(s) = cur_sw {
                if let Some(picked) = self.last_picked_rgb.filter(|&p| p != s.mid) {
                    sw::draw_split_preview(g, bar_r, picked, s.mid, live);
                    let hex_line = format!("Snapped to {}  {}  row 0x{:02x}", s.label, sw::rgb_to_hex(s.mid), s.row);
                    g.text_in(&hex_line, Rect::new(ix, bar_y + bar_h + 6.0, iw, 20.0), T_CAPTION - 1.0, Weight::Regular, MIST, Align::Left);
                    let rgb_line = format!("Picked {}  ({} {} {})", sw::rgb_to_hex(picked), picked[0], picked[1], picked[2]);
                    g.text_in(&rgb_line, Rect::new(ix, bar_y + bar_h + 26.0, iw, 20.0), T_CAPTION - 2.0, Weight::Regular, MIST_DIM, Align::Left);
                } else {
                    let w_dark = iw * 0.22;
                    let w_mid = iw * 0.56;
                    let w_light = iw - w_dark - w_mid;
                    g.rrect(Rect::new(ix, bar_y, w_dark, bar_h), 5.0, dim(sw::rgb_color(s.dark)));
                    g.rrect(Rect::new(ix + w_dark + 3.0, bar_y, w_mid - 6.0, bar_h), 5.0, dim(sw::rgb_color(s.mid)));
                    g.rrect(Rect::new(ix + w_dark + w_mid, bar_y, w_light, bar_h), 5.0, dim(sw::rgb_color(s.light)));
                    g.stroke(bar_r, 5.0, 1.0, Color::rgba(0xFFFFFF, 55));
                    let hex_line = format!("{}   {} {} {}   row 0x{:02x}", sw::rgb_to_hex(s.mid), s.mid[0], s.mid[1], s.mid[2], s.row);
                    g.text_in(&hex_line, Rect::new(ix, bar_y + bar_h + 6.0, iw, 20.0), T_CAPTION - 1.0, Weight::Regular, MIST, Align::Left);
                    let fam_line = format!("Family: {}  |  Wheel snaps to nearest row", sw::capitalize(&s.family));
                    g.text_in(&fam_line, Rect::new(ix, bar_y + bar_h + 26.0, iw, 20.0), T_CAPTION - 2.0, Weight::Regular, MIST_DIM, Align::Left);
                }
            } else {
                g.rrect(bar_r, 5.0, STEEL.faded(0.5));
            }
        } else {
            let rgb = cur_slot.rgb;
            let shade = cac_core::mat_override::shade_for(rgb);
            let title_str = if pv.mode == PickerMode::MatRgb {
                format!("Part {}: {}", cur_slot.id, cur_slot.label)
            } else {
                format!("Suit Zone {} ({})", self.zone + 1, cur_slot.label)
            };
            g.text_in(&title_str, Rect::new(ix, l.info.y + 8.0, iw, 24.0), T_BODY - 2.0, Weight::Semibold, if live { IVORY } else { MIST_DIM }, Align::Left);
            let w_dark = iw * 0.28;
            let w_main = iw - w_dark - 3.0;
            g.rrect(Rect::new(ix, bar_y, w_dark, bar_h), 5.0, dim(sw::rgb_color(shade)));
            g.rrect(Rect::new(ix + w_dark + 3.0, bar_y, w_main, bar_h), 5.0, dim(sw::rgb_color(rgb)));
            g.stroke(bar_r, 5.0, 1.0, Color::rgba(0xFFFFFF, 55));
            let hex_line = format!("{}   R {}  G {}  B {}", sw::rgb_to_hex(rgb), rgb[0], rgb[1], rgb[2]);
            g.text_in(&hex_line, Rect::new(ix, bar_y + bar_h + 6.0, iw, 20.0), T_CAPTION - 1.0, Weight::Regular, MIST, Align::Left);
            let hint = if pv.mode == PickerMode::MatRgb {
                "Exact full-RGB override (no palette snapping)"
            } else {
                "Exact RGB on mask + nearest vibrant swatch on suit"
            };
            g.text_in(hint, Rect::new(ix, bar_y + bar_h + 26.0, iw, 20.0), T_CAPTION - 2.0, Weight::Regular, MIST_DIM, Align::Left);
        }

        // Recents row along the bottom of info card
        let ry = l.info.bottom() - 26.0;
        g.text_in("Recent", Rect::new(ix, ry, 48.0, 18.0), T_CAPTION - 3.0, Weight::Regular, MIST_DIM, Align::Left);
        if self.recents.items().is_empty() {
            g.text_in("none yet", Rect::new(ix + 50.0, ry, (iw - 50.0).max(40.0), 18.0), T_CAPTION - 3.0, Weight::Regular, MIST_DIM.faded(0.7), Align::Left);
        } else {
            for (i, dr) in l.recent_dots.iter().enumerate() {
                let c = self.recents.items()[i];
                let cx = dr.x + dr.w / 2.0;
                let cy = dr.y + dr.h / 2.0;
                let rad = dr.w / 2.0;
                g.circle(cx, cy, rad, dim(sw::rgb_color(c)));
                if self.hover == Some(Hover::Recent(i)) {
                    g.ring(cx, cy, rad + 1.5, 2.0, CHAMPAGNE_HI);
                } else {
                    g.ring(cx, cy, rad, 1.0, Color::rgba(0xFFFFFF, 65));
                }
            }
        }

        // Palette swatches header + shared SwatchDeck
        let total: usize = pv.groups.iter().map(|(_, v)| v.len()).sum();
        let sw_title = format!("GAME SWATCHES ({total})");
        g.text_in(&sw_title, l.deck_head, T_CAPTION - 2.0, Weight::Semibold, MIST_DIM, Align::Left);
        let pad_sw = match self.focus {
            Focus::Swatch(idx) if pad => Some(idx),
            _ => None,
        };
        let active_sw = cur_slot
            .row
            .and_then(|r| self.deck.resolve_row(l.deck_area, &pv.groups, pv.palettes, pv.current.palette, r).map(|(_, p, row)| (p, row)))
            .or_else(|| self.deck.nearest_swatch(l.deck_area, &pv.groups, cur_slot.rgb).map(|(_, p, r)| (p, r)));
        self.deck.draw(g, l.deck_area, &pv.groups, active_sw, pad_sw, live, view);
    }

    fn draw_pill(&self, g: &mut Gfx, r: Rect, label: &str, on: bool, live: bool, hover: bool, focused: bool) {
        let fill = if on {
            CHAMPAGNE.faded(0.18)
        } else if hover && live {
            STEEL.faded(0.85)
        } else {
            STEEL.faded(0.45)
        };
        g.rrect(r, 18.0, fill);
        if on {
            g.stroke(r, 18.0, 1.5, CHAMPAGNE.faded(0.75));
        } else if hover && live {
            g.stroke(r, 18.0, 1.2, MIST.faded(0.6));
        }
        g.text_in(label, r, T_BODY - 2.0, Weight::Semibold, if !live { MIST_DIM } else if on || hover { IVORY } else { MIST }, Align::Center);
        if focused {
            g.stroke(r.inset(-3.0), 21.0, 3.0, CHAMPAGNE_HI);
        }
    }

    // ---- Layout query helpers (for tests and scripted drivers)

    pub fn back_rect(&self, view: Rect) -> Rect {
        layout(view, self.recents.items().len(), 3, false, false).back
    }

    pub fn reset_rect(&self, view: Rect) -> Rect {
        layout(view, self.recents.items().len(), 3, false, false).reset
    }

    pub fn zone_rect(&self, view: Rect, zone: u8) -> Rect {
        layout(view, self.recents.items().len(), 3, false, false).zones[zone.min(2) as usize]
    }

    pub fn wheel_ring_pos(&self, view: Rect, hue_deg: f32) -> (f32, f32) {
        layout(view, self.recents.items().len(), 3, false, false).wheel.ring_pos(hue_deg)
    }

    pub fn wheel_square_pos(&self, view: Rect, s: f32, v: f32) -> (f32, f32) {
        layout(view, self.recents.items().len(), 3, false, false).wheel.square_pos(s, v)
    }

    /// Screen rect of palette `palette`'s row `row` in the deck.
    pub fn swatch_rect(&self, view: Rect, groups: &[(String, Vec<&Swatch>)], palette: u32, row: u8) -> Option<Rect> {
        let l = layout(view, self.recents.items().len(), 3, false, false);
        self.deck.swatch_rect(l.deck_area, groups, palette, row)
    }

    pub fn filter_chip_rect(&self, view: Rect, groups: &[(String, Vec<&Swatch>)], family: Option<&str>) -> Option<Rect> {
        let l = layout(view, self.recents.items().len(), 3, false, false);
        self.deck.filter_chip_rect(l.deck_area, groups, family)
    }

    pub fn recent_rect(&self, view: Rect, idx: usize) -> Option<Rect> {
        layout(view, self.recents.items().len(), 3, false, false).recent_dots.get(idx).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paw_gloves_and_shoes_name_their_second_zone_paw_pads() {
        assert_eq!(zone_labels(0xa839_d1ac)[1], "Paw pads");
        assert_eq!(zone_labels(0xd33c_31b3)[1], "Paw pads");
        assert_eq!(zone_labels(0x6df7_e091), ZONE_LABELS);
    }

    #[test]
    fn hsv_rgb_round_trip_and_primaries() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), [255, 0, 0]);
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), [0, 255, 0]);
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), [0, 0, 255]);
        assert_eq!(hsv_to_rgb(0.0, 0.0, 1.0), [255, 255, 255]);
        assert_eq!(hsv_to_rgb(0.0, 0.0, 0.0), [0, 0, 0]);
        let orange = [0xd6, 0x60, 0x13];
        let (h, s, v) = rgb_to_hsv(orange, 0.0);
        let back = hsv_to_rgb(h, s, v);
        for i in 0..3 {
            assert!((back[i] as i32 - orange[i] as i32).abs() <= 1);
        }
        assert_eq!(rgb_to_hsv([0x14, 0x14, 0x14], 42.0).0, 42.0);
    }

    #[test]
    fn layout_geometry_stays_inside_view() {
        let view = Rect::new(280.0, 260.0, 676.0, 900.0);
        let l = layout(view, 4, 3, false, false);
        for r in [l.back, l.title, l.reset, l.note, l.zones[0], l.zones[1], l.zones[2], l.wheel.square, l.info, l.deck_head, l.deck_area] {
            assert!(r.x >= view.x - 0.5 && r.right() <= view.right() + 0.5, "horizontal overflow: {r:?} vs {view:?}");
            assert!(r.y >= view.y - 0.5 && r.bottom() <= view.bottom() + 0.5, "vertical overflow: {r:?} vs {view:?}");
        }
        let h0 = l.wheel.ring_hue(l.wheel.cx, l.wheel.cy - l.wheel.r + RING_W / 2.0, 0.0).unwrap();
        let h90 = l.wheel.ring_hue(l.wheel.cx + l.wheel.r - RING_W / 2.0, l.wheel.cy, 0.0).unwrap();
        let h180 = l.wheel.ring_hue(l.wheel.cx, l.wheel.cy + l.wheel.r - RING_W / 2.0, 0.0).unwrap();
        assert!(h0.abs() < 1.0 || (h0 - 360.0).abs() < 1.0);
        assert!((h90 - 90.0).abs() < 1.0);
        assert!((h180 - 180.0).abs() < 1.0);
        assert!(l.wheel.ring_hue(l.wheel.cx, l.wheel.cy, 0.0).is_none());
    }
}
