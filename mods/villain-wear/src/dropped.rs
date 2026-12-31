//! Fur items the game did not show on a body, this run only: the menu marks their cards and never hides them. No card is
//! ever hidden for failing to show (owner 12-23: only the cards we chose to hide are hidden): the old `auto_hide` list
//! (`villain-wear-dropped.tsv`) hid good hairstyles for ever after two late readbacks. The file is no longer read.

use std::sync::Mutex;

/// (item, body): body 1 male, 2 female (`probe_logic::body_byte`).
static UNSHOWN: Mutex<Vec<(u32, u8)>> = Mutex::new(Vec::new());

/// A fur item the game did not show on a body (not persisted, never hides the card).
pub(crate) fn note_unshown(item: u32, body: u8) {
    if let Ok(mut u) = UNSHOWN.lock() {
        if item != 0 && !u.contains(&(item, body)) && u.len() < 512 {
            u.push((item, body));
        }
    }
}

/// Fur items not shown on the edited body: their cards get a "won't show on this body" note.
pub fn unshown_items() -> Vec<u32> {
    let body = crate::probe_logic::body_byte();
    UNSHOWN.lock().map(|u| u.iter().filter(|(_, b)| *b == 0 || *b == body).map(|(i, _)| *i).collect()).unwrap_or_default()
}
