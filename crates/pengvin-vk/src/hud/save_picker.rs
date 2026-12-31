//! The boot screen's Saves picker, drawn last on the controls plane: over the console, in the middle of the picture.
//!
//! Its text is drawn from the fonts themselves ([`pengvin_win32::lines`]) and kept as pictures, not from the HUD's
//! atlas: a save or a playthrough has the name the player typed, its labels are in the launcher's language, and
//! the atlas has few letters past ASCII.
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use pengvin_core::save_picker::{Places, View};
use pengvin_mod::overlay::Overlay;

use super::paint::Colour;
use super::theme;

/// The saves shown at once; the list follows the highlight.
const ROWS: usize = 7;
/// The text's height on a picture of 1080 rows, and the heading's: read from the sofa, as the boot screen's prompts.
const BODY: f32 = 22.0;
const HEADING: f32 = 34.0;

/// The lines of text the overlay holds as pictures, and the size of each.
static LINES: Mutex<Option<HashMap<u64, (u32, u32)>>> = Mutex::new(None);
static HOLDS_LINES: AtomicBool = AtomicBool::new(false);

fn ink(Colour(r, g, b, a): Colour) -> [f32; 4] {
    [r, g, b, a].map(|part| f32::from(part) / 255.0)
}

fn fill(surface: &Overlay, [x, y, w, h]: [f32; 4], colour: Colour, radius: f32) {
    surface.rect(x, y, w, h, ink(colour), radius);
}

/// Hands the overlay `s` at `size` as a white picture under `key`, and gives its size.
fn load(surface: &Overlay, key: u64, s: &str, size: f32) -> Option<(u32, u32)> {
    let (coverage, w, h) = pengvin_win32::lines::coverage(s, size);
    let rgba = coverage.iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let picture = image::RgbaImage::from_raw(w, h, rgba).filter(|_| w > 0 && h > 0)?;
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
    surface.image_load_memory(key, png.get_ref())
}

/// Draws `s` with its top-left at `(x, y)`, or its top-right when `from_right`, and gives its width.
fn text(surface: &Overlay, (x, y): (f32, f32), s: &str, size: f32, colour: Colour, from_right: bool) -> f32 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (s, size.to_bits()).hash(&mut hasher);
    let key = hasher.finish();
    let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
    let lines = lines.get_or_insert_with(HashMap::new);
    let place = |(w, h): (u32, u32)| (if from_right { x - w as f32 } else { x }, y, w as f32, h as f32);
    let draw = |size| {
        let (x, y, w, h) = place(size);
        surface.image_draw_memory(key, x, y, w, h, ink(colour), false)
    };
    // The overlay may have let a picture go since it was handed over: it is handed over again.
    let held = lines.get(&key).copied().filter(|&size| draw(size));
    let size = held.or_else(|| load(surface, key, s, size).inspect(|&size| _ = draw(size)));
    match size {
        Some(size) => {
            lines.insert(key, size);
            HOLDS_LINES.store(true, Ordering::Release);
            size.0 as f32
        }
        None => {
            lines.remove(&key);
            0.0
        }
    }
}

/// Whether the overlay still holds the picker's text: once the picker is closed it is let go with [`forget`].
pub fn holds_text() -> bool {
    HOLDS_LINES.load(Ordering::Acquire)
}

/// Lets the picker's text go.
pub fn forget(surface: &Overlay) {
    let held = LINES.lock().unwrap_or_else(|e| e.into_inner()).take();
    HOLDS_LINES.store(false, Ordering::Release);
    for key in held.into_iter().flat_map(HashMap::into_keys) {
        surface.image_release_memory(key);
    }
}

/// The first of `shown` rows out of `rows` that keeps `selected` in the middle where it can be.
fn first_row(selected: usize, rows: usize, shown: usize) -> usize {
    selected.saturating_sub(shown / 2).min(rows.saturating_sub(shown))
}

pub fn draw(surface: &Overlay, view: &View) {
    let unit = (surface.height / 1080.0).clamp(0.75, 2.5);
    let (font, heading) = ((BODY * unit).round(), (HEADING * unit).round());
    let pad = (font / 2.0).round();
    let row = 2.0 * font + 2.0 * pad;
    let w = (surface.width - 2.0 * pad).min(36.0 * font);
    let shown = view.rows.len().clamp(1, ROWS);
    let head = 2.0 * pad + heading + pad + font + 2.0 * pad + font + 2.0 * pad;
    let foot = pad + font + 2.0 * pad;
    let h = head + row * shown as f32 + foot;
    if w < 16.0 * font || h > surface.height {
        return;
    }
    let (x, y) = (((surface.width - w) / 2.0).round(), ((surface.height - h) / 2.0).round());
    // The boot screen stays in view behind the panel, but no longer asks to be pressed.
    surface.rect(0.0, 0.0, surface.width, surface.height, [0.0, 0.0, 0.0, 0.6], 0.0);
    fill(surface, [x, y, w, h], theme::PAGE, pad);
    surface.outline(x, y, w, h, ink(theme::LINE), pad, 1.0);
    let (left, right) = (x + 2.0 * pad, x + w - 2.0 * pad);
    surface.push_clip(x + pad, y, w - 2.0 * pad, h);
    let body = |at: (f32, f32), s: &str, colour: Colour| text(surface, at, s, font, colour, false);
    let body_right = |at: (f32, f32), s: &str, colour: Colour| text(surface, at, s, font, colour, true);

    let mut top = y + 2.0 * pad;
    text(surface, (left, top), &view.labels.heading, heading, theme::TEXT, false);
    top += heading + pad;
    body((left, top), &view.labels.caption, theme::MUTED);
    top += font + 2.0 * pad;

    let turn = |there: bool| if there { theme::TEXT } else { theme::DISABLED };
    let mut across = left + body((left, top), &view.labels.playthrough, theme::MUTED) + font;
    let before = across;
    across += body((across, top), "<", turn(view.turns[0])) + pad;
    body((across, top), &view.playthrough, theme::TEXT);
    let after = right - body_right((right, top), ">", turn(view.turns[1]));
    let arrows = [[before - pad, top - pad, across, top + font + pad], [after - pad, top - pad, right + pad, top + font + pad]];
    top += font + 2.0 * pad;

    if view.rows.is_empty() {
        body((left, top + pad), &view.labels.empty, theme::MUTED);
    }
    let last = view.rows.len().saturating_sub(shown);
    let first = view.first.map_or_else(|| first_row(view.selected, view.rows.len(), shown), |first| first.min(last));
    let part = |[l, t, r, b]: [f32; 4]| [l / surface.width, t / surface.height, r / surface.width, b / surface.height];
    pengvin_core::save_picker::drawn(Places {
        rows: part([x + pad, top, x + w - pad, top + row * shown as f32]),
        row: row / surface.height,
        first,
        shown,
        turns: arrows.map(part),
    });
    for (index, (title, detail)) in view.rows.iter().enumerate().skip(first).take(shown) {
        let at = top + row * (index - first) as f32;
        if index == view.selected {
            fill(surface, [x + pad, at, w - 2.0 * pad, row - pad / 2.0], theme::RAISED, 0.0);
            fill(surface, [x + pad, at, (pad / 3.0).max(2.0), row - pad / 2.0], theme::ACCENT, 0.0);
        }
        body((left, at + pad * 0.75), title, theme::TEXT);
        body((left, at + pad * 0.75 + font), detail, theme::MUTED);
    }
    top += row * shown as f32 + pad;

    let keys = if view.by_pad { &view.labels.buttons } else { &view.labels.keys };
    body((left, top), keys, theme::MUTED);
    if view.rows.len() > shown {
        body_right((right, top), &format!("{} / {}", view.selected + 1, view.rows.len()), theme::MUTED);
    }
    surface.pop_clip();
}
