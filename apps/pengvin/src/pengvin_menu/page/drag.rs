//! A settings row's slider moved by the mouse ([`super::super::pointer`]), on our pages and on the title's own.

use super::item::{ItemKind, PengFloatItem, TPL_FLOAT, set_float};
use super::*;
use crate::pengvin_menu::hook::read64;

const VM_SECTIONS: usize = 0x1224;
/// Rows of this state are not shown, and not counted.
const HIDDEN: u8 = 2;

/// The settings app the title updates now.
static APP: AtomicUsize = AtomicUsize::new(0);

pub(super) fn seen(app: usize) {
    APP.store(app, Ordering::Release);
}

pub(super) fn app() -> usize {
    APP.load(Ordering::Acquire)
}

/// The focused row of the settings page open now, by the title's own count.
unsafe fn focused_row() -> Option<usize> {
    let base = GAME_BASE.load(Ordering::Relaxed);
    let app = APP.load(Ordering::Acquire);
    if read64(app)? != base + VT_SETTINGS_APP_RVA {
        return None;
    }
    let vm = app + SETTINGS_VM;
    let mut left = read32(vm + SETTINGS_VM_FOCUSED_ROW)?;
    let (sections, list) = (read32(vm + VM_SECTIONS)?.min(64) as usize, read64(vm + VM_SECTIONS + 4)?);
    for section in (0..sections).map(|i| list + 0x20 * i) {
        let (count, rows) = (read32(section + 4)?.min(512) as usize, read64(section + 8)?);
        for row in (0..count).filter_map(|i| read64(rows + 8 * i)) {
            if read32(row + 0x38)? as u8 == HIDDEN {
                continue;
            }
            if left == 0 {
                return Some(row);
            }
            left -= 1;
        }
    }
    None
}

/// The section of each row of the settings page open now, hidden rows left out; sections with nothing to show do not
/// count.
pub(super) fn sections_of_rows() -> Vec<usize> {
    let read = || {
        let vm = APP.load(Ordering::Acquire) + SETTINGS_VM;
        let (sections, list) = (read32(vm + VM_SECTIONS)?.min(64) as usize, read64(vm + VM_SECTIONS + 4)?);
        let mut of = Vec::new();
        let mut section_no = 0;
        for section in (0..sections).map(|i| list + 0x20 * i) {
            let (count, rows) = (read32(section + 4)?.min(512) as usize, read64(section + 8)?);
            let seen = |row: &usize| read32(row + 0x38).is_some_and(|state| state as u8 != HIDDEN);
            let shown = (0..count).filter_map(|i| read64(rows + 8 * i)).filter(seen).count();
            of.extend(std::iter::repeat_n(section_no, shown));
            section_no += usize::from(shown != 0);
        }
        Some(of)
    };
    if APP.load(Ordering::Acquire) == 0 { Vec::new() } else { read().unwrap_or_default() }
}

/// Whole steps from `value` to the step nearest to `part` (0 to 1) of the way from `min` to `max`.
fn steps_to(part: f32, [value, min, max, step]: [f32; 4]) -> Option<(i32, f32)> {
    if !(value.is_finite() && step > 0.0 && max > min && (max - min) / step <= 100_000.0) {
        return None;
    }
    let last = ((max - min) / step).round();
    let to = (part.clamp(0.0, 1.0) * last).round();
    let steps = to - ((value - min) / step).round();
    Some((steps as i32, (min + to * step).min(max)))
}

/// Whether a bar's ends are those of the row: the value it shows may be a frame behind.
fn is_of(bar: [f32; 2], row: [f32; 4]) -> bool {
    let slack = 1e-3 * (row[2] - row[1]);
    slack > 0.0 && bar.iter().zip(&row[1..3]).all(|(a, b)| (a - b).abs() <= slack)
}

/// Moves the focused row's slider to `part` of its way. Our own rows take the value at once; for the title's own
/// this answers the steps left, which the arrow keys do. `bar`: the least and the greatest value of the bar
/// under the pointer; None if they are not the row's.
pub(in crate::pengvin_menu) fn slide_to(part: f32, bar: [f32; 2]) -> Option<i32> {
    // SAFETY: the settings page's live rows, on the thread of the title's menus.
    unsafe {
        let row = focused_row()?;
        if read32(row + 0x34)? != TPL_FLOAT || read32(row + 0x38)? as u8 != 0 {
            return None;
        }
        let bits = [read32(row + 0x68)?, read32(row + 0x6c)?, read32(row + 0x70)?, read32(row + 0x74)?];
        // The title's own rows of this kind may hold whole numbers.
        let row_is = [bits.map(f32::from_bits), bits.map(|b| b as i32 as f32)]
            .into_iter()
            .find(|&row| is_of(bar, row))?;
        let (steps, value) = steps_to(part, row_is)?;
        let ours = is_active()
            && ACTIVE_TAB_ITEMS.lock().is_ok_and(|items| items.iter().any(|&(_, ptr, kind)| ptr == row && kind == ItemKind::Float));
        if !ours {
            return Some(steps);
        }
        if steps != 0 {
            set_float(row as *mut PengFloatItem, value);
        }
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_known_by_its_numbers() {
        assert!(is_of([0.5, 2.0], [1.6, 0.5, 2.0, 0.1]));
        assert!(!is_of([0.0, 2.0], [1.6, 0.5, 2.0, 0.1]));
        assert!(!is_of([f32::NAN, 2.0], [1.6, 0.5, 2.0, 0.1]));
        assert!(!is_of([0.0, 14.0], [7, 0, 14, 1].map(f32::from_bits)));
    }

    #[test]
    fn a_slider_goes_to_the_nearest_step() {
        assert_eq!(steps_to(0.5, [1.0, 0.0, 10.0, 1.0]), Some((4, 5.0)));
        assert_eq!(steps_to(0.46, [5.0, 0.0, 10.0, 1.0]), Some((0, 5.0)));
        assert_eq!(steps_to(2.0, [0.5, 0.5, 2.0, 0.1]), Some((15, 2.0)));
        assert_eq!(steps_to(-1.0, [1.05, 0.05, 3.0, 0.01]), Some((-100, 0.05)));
        assert_eq!(steps_to(0.5, [1.0, 0.0, 10.0, 0.0]), None);
        assert_eq!(steps_to(0.5, [f32::NAN, 0.0, 10.0, 1.0]), None);
    }
}
