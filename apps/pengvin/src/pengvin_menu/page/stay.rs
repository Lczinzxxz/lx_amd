//! A tab built anew starts on its first row: the row the player was on is chosen again, so that a change far down
//! the page leaves them where they were.

use super::*;

const HIDDEN: u8 = 2;
/// Updates of the interface within which the new rows are there.
const TRIES: u8 = 40;

/// A row by its setting, or by its title where it has none.
type Name = (u32, u32);

struct Wanted {
    tab: u32,
    name: Name,
    tries: u8,
}

static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);

/// The open tab's rows as the title counts them.
fn shown() -> Vec<Name> {
    let Ok(items) = ACTIVE_TAB_ITEMS.lock() else { return Vec::new() };
    let seen = |ptr: usize| read32(ptr + 0x38).is_some_and(|state| state as u8 != HIDDEN);
    items.iter().filter(|&&(_, ptr, _)| seen(ptr)).map(|&(sid, ptr, _)| (sid, read32(ptr + 0x1c).unwrap_or(0))).collect()
}

fn focused(app: usize) -> Option<usize> {
    read32(app + SETTINGS_VM + SETTINGS_VM_FOCUSED_ROW).map(|row| row as usize)
}

fn place(rows: &[Name], name: Name) -> Option<usize> {
    rows.iter().position(|&row| if name.0 != 0 { row.0 == name.0 } else { row == name })
}

/// Before the open tab is built anew.
pub(super) fn note(app: usize) {
    let name = focused(app).and_then(|row| shown().get(row).copied());
    let tab = ACTIVE_TAB_ID.load(Ordering::Relaxed);
    if let Ok(mut wanted) = WANTED.lock() {
        *wanted = name.map(|name| Wanted { tab, name, tries: TRIES });
    }
}

/// Where row `to` is in the interface's list of `rows` rows. It has a heading for each section too, and in some pages
/// a gap between two.
fn in_list(sections: &[usize], to: usize, rows: usize) -> Option<i32> {
    let (of, all) = (*sections.get(to)?, sections.last()? + 1);
    let before = match rows.checked_sub(sections.len())? {
        0 => 0,
        more if more == all => of + 1,
        more if more == 2 * all - 1 => 2 * of + 1,
        _ => return None,
    };
    Some((to + before) as i32)
}

/// Before the interface's update: `choose(place)` moves the list for whose number of rows `place` knows the row, and
/// answers whether there was one.
pub(in crate::pengvin_menu) fn restore(choose: impl FnOnce(&dyn Fn(usize) -> Option<i32>) -> bool) {
    let Ok(mut kept) = WANTED.lock() else { return };
    let Some(wanted) = kept.as_mut() else { return };
    wanted.tries -= 1;
    let gone = wanted.tries == 0 || !PENGVIN_PAGE_ACTIVE.load(Ordering::Acquire) || ACTIVE_TAB_ID.load(Ordering::Acquire) != wanted.tab;
    let app = drag::app();
    // The rows' places are read once the interface has taken the new ones.
    if !gone && (app == 0 || wanted.tries > TRIES - 3) {
        return;
    }
    let rows = shown();
    let at = focused(app).zip(place(&rows, wanted.name)).filter(|_| !gone);
    let done = match at {
        Some((now, to)) if now != to => {
            let sections = drag::sections_of_rows();
            choose(&|rows| in_list(&sections, to, rows))
        }
        // Already there for a while: the page kept it.
        Some(_) => wanted.tries < TRIES - 10,
        None => false,
    };
    if gone || done || at.is_none() {
        tracing::debug!(target: "pengvin_menu", ?at, rows = rows.len(), sections = ?drag::sections_of_rows().last(), done, tries = wanted.tries, "Pause menu: the row chosen before");
        *kept = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{in_list, place};

    #[test]
    fn headings_count_in_the_list() {
        let sections = [0, 1, 1, 1, 2];
        assert_eq!(in_list(&sections, 3, 5), Some(3));
        assert_eq!(in_list(&sections, 0, 8), Some(1));
        assert_eq!(in_list(&sections, 3, 8), Some(5));
        assert_eq!(in_list(&sections, 4, 8), Some(7));
        assert_eq!(in_list(&sections, 3, 10), Some(6));
        assert_eq!(in_list(&sections, 4, 10), Some(9));
        assert_eq!(in_list(&sections, 4, 9), None);
        assert_eq!(in_list(&sections, 5, 8), None);
        assert_eq!(in_list(&[], 0, 3), None);
    }

    #[test]
    fn a_row_is_found_by_its_setting_or_its_title() {
        let rows = [(0, 5), (7, 1), (0, 6), (9, 2)];
        assert_eq!(place(&rows, (7, 99)), Some(1));
        assert_eq!(place(&rows, (0, 6)), Some(2));
        assert_eq!(place(&rows, (0, 7)), None);
        assert_eq!(place(&rows, (8, 1)), None);
    }
}
