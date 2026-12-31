//! The picture of the focused setting's value, in the empty part of the settings page beside the list. It follows the
//! focus and every change of the value, as the launcher's preview does.

use std::sync::{Arc, Mutex};

use pengvin_gpu::frame::Preview;

use crate::graphics_ui::pictures::{self, Picture};

struct Shown {
    from: &'static Picture,
    preview: Arc<Preview>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// How many lines the title breaks `text` into, at its narrowest.
fn lines(text: &str) -> usize {
    const LINE: usize = 56;
    let width = |word: &str| word.chars().map(|c| if c < '\u{2e80}' { 1 } else { 2 }).sum::<usize>();
    let broken = |line: &str| {
        let (mut lines, mut used) = (1, 0);
        for word in line.split(' ').map(width) {
            if used > 0 && used + 1 + word > LINE {
                (lines, used) = (lines + 1, 0);
            }
            used += word + usize::from(used > 0);
            lines += used.saturating_sub(1) / LINE;
            used -= used.saturating_sub(1) / LINE * LINE;
        }
        lines
    };
    text.lines().map(broken).sum()
}

/// Shows the picture of a setting's key at a value, both as the settings write them, below its help, or none.
pub(super) fn show(setting: Option<(&str, &str, &str)>) {
    let picture = setting.and_then(|(key, value, help)| Some((pictures::at(key, value)?, lines(help))));
    let Ok(mut shown) = SHOWN.lock() else { return };
    let Some((picture, lines)) = picture else {
        *shown = None;
        return;
    };
    let ui_height = pengvin_game::ultrawide::live_ui_height();
    let same = |shown: &Shown| {
        std::ptr::eq(shown.from, picture) && shown.preview.lines == lines && shown.preview.ui_height == ui_height
    };
    if shown.as_ref().is_some_and(same) {
        return;
    }
    let rgba = pictures::decoded(picture).into_rgba8();
    let pixels = rgba.pixels().map(|pixel| pixel.0).collect();
    let preview = Preview::new(lines, ui_height, rgba.dimensions(), pixels, picture.source, picture.value);
    *shown = Some(Shown { from: picture, preview: Arc::new(preview) });
}

pub fn shown() -> Option<Arc<Preview>> {
    SHOWN.lock().ok()?.as_ref().map(|shown| Arc::clone(&shown.preview))
}
