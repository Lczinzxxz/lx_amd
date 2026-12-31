//! Lines of text for PengVIn's own panels over the title, where a name is what the player typed and a label may be
//! in the launcher's language: the HUD's atlas has few letters past ASCII. A letter Inter lacks is drawn from a
//! font of this system that has it, found with fontconfig's `fc-match`; one no font has shows as Inter's empty box.
use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::sync::{Mutex, RwLock};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};

/// The system's fonts taken for letters Inter lacks, in the order they were found.
static OTHERS: RwLock<Vec<FontVec>> = RwLock::new(Vec::new());
/// Letters no font of this system was found for: not looked for again.
static NOWHERE: Mutex<BTreeSet<char>> = Mutex::new(BTreeSet::new());
/// A script takes one font, and a panel shows few scripts.
const MAX_OTHERS: usize = 4;

fn has<F: Font>(font: &F, letter: char) -> bool {
    font.glyph_id(letter).0 != 0
}

/// The font fontconfig gives for `letter`, when it does have it.
fn system_font(letter: char) -> Option<FontVec> {
    let found = Command::new("fc-match")
        .args(["--format", "%{file}\n%{index}", &format!(":charset={:x}", u32::from(letter))])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|found| found.status.success())?;
    let found = String::from_utf8(found.stdout).ok()?;
    let (file, index) = found.split_once('\n')?;
    // The high half names an instance of a variable font; the face is the low half.
    let face = index.trim().parse::<u32>().unwrap_or(0) & 0xffff;
    let font = FontVec::try_from_vec_and_index(std::fs::read(file).ok()?, face).ok()?;
    has(&font, letter).then_some(font)
}

/// Finds the system's fonts for the letters of `texts` that Inter lacks. It runs a program and reads a font file:
/// not for a thread that draws. Text drawn without it has an empty box for each such letter.
pub fn prepare<'a>(texts: impl IntoIterator<Item = &'a str>) {
    let inter = crate::dwrite::ui_font();
    for letter in texts.into_iter().flat_map(str::chars) {
        if letter.is_whitespace() || letter.is_control() || has(&inter, letter) {
            continue;
        }
        let known = OTHERS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|font| has(font, letter));
        let mut nowhere = NOWHERE.lock().unwrap_or_else(|e| e.into_inner());
        if known || nowhere.contains(&letter) {
            continue;
        }
        let mut others = OTHERS.write().unwrap_or_else(|e| e.into_inner());
        match system_font(letter).filter(|_| others.len() < MAX_OTHERS) {
            Some(font) => others.push(font),
            None => _ = nowhere.insert(letter),
        }
    }
}

/// `letter` at `pen` on the baseline, `em` pixels to the em, added to `cell`; gives its advance. Without a cell it
/// is only measured.
fn put<F: Font>(font: &F, letter: char, em: f32, pen: (f32, f32), cell: Option<(&mut [u8], usize)>) -> f32 {
    let scale = PxScale::from(em * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0));
    let id = font.glyph_id(letter);
    let advance = font.as_scaled(scale).h_advance(id);
    let (Some((cell, width)), Some(outline)) = (cell, font.outline_glyph(id.with_scale_and_position(scale, point(pen.0, pen.1))))
    else {
        return advance;
    };
    let bounds = outline.px_bounds();
    outline.draw(|x, y, coverage| {
        let (x, y) = (bounds.min.x as i64 + i64::from(x), bounds.min.y as i64 + i64::from(y));
        if x < 0 || y < 0 || x as usize >= width {
            return;
        }
        if let Some(at) = cell.get_mut(y as usize * width + x as usize) {
            *at = at.saturating_add((coverage * 255.0).round() as u8);
        }
    });
    advance
}

/// One line of `text` in the UI font, `size` pixels tall: a byte of coverage a pixel, rows from the top, then its
/// width and height.
pub fn coverage(text: &str, size: f32) -> (Vec<u8>, u32, u32) {
    let inter = crate::dwrite::ui_font();
    let others = OTHERS.read().unwrap_or_else(|e| e.into_inner());
    let scaled = inter.as_scaled(PxScale::from(size.max(1.0)));
    let em = size.max(1.0) * inter.units_per_em().unwrap_or(1000.0) / inter.height_unscaled();
    // +1: a descender's last row can round past ascent - descent.
    let height = (scaled.ascent() - scaled.descent()).ceil().max(1.0) as usize + 1;
    let line = |mut cell: Option<(&mut [u8], usize)>| {
        let mut pen = 0.0;
        for letter in text.chars() {
            let at = (pen, scaled.ascent());
            let cell = cell.as_mut().map(|(cell, width)| (&mut **cell, *width));
            pen += match others.iter().find(|font| !has(&inter, letter) && has(*font, letter)) {
                Some(font) => put(font, letter, em, at, cell),
                None => put(&inter, letter, em, at, cell),
            };
        }
        pen
    };
    let width = line(None).ceil().max(0.0) as usize;
    let mut cell = vec![0; width * height];
    line(Some((&mut cell, width)));
    (cell, width as u32, height as u32)
}
