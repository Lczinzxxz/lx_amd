//! The items the title never kept on a body (`villain-wear-capture-unwearable.tsv`, written by the testkit's card
//! capture, read here): the menu hides them and dressing leaves them out.

use std::collections::HashSet;
use std::sync::Mutex;

/// Items the title never kept on the copy for a body (the card capture's `Action::Unwearable`), from `FILE` and this run:
/// skipped by the capture and hidden by the menu.
pub(crate) static UNWEARABLE: Mutex<Option<HashSet<(u32, u64)>>> = Mutex::new(None);
pub(crate) const FILE: &str = "villain-wear-capture-unwearable.tsv";

/// `item<TAB>body` lines (hex), `#` and bad lines skipped.
pub(crate) fn parse(text: &str) -> HashSet<(u32, u64)> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let item = u32::from_str_radix(f.next()?.trim(), 16).ok()?;
            let body = u64::from_str_radix(f.next()?.trim(), 16).ok()?;
            (item != 0 && body != 0).then_some((item, body))
        })
        .collect()
}

/// Every item the title never kept on `body` (the menu hides them, dressing leaves them out). A pack item the hold
/// loads is left out of it: the capture saw it dropped because its pack was not in, which says nothing about the body
/// (run 12-20: the Fox and Apex pack shoes 07e75ff4 / 8c896b7a were stripped from every fur look before the female
/// fur swap, so Lucia went barefoot).
pub(crate) fn unwearable_on(body: u64) -> Vec<u32> {
    let _ = unwearable(0, body); // loads the file once
    let all: Vec<u32> = UNWEARABLE.lock().map(|g| g.as_ref().map(|s| s.iter().filter(|(_, b)| *b == body).map(|(i, _)| *i).collect()).unwrap_or_default()).unwrap_or_default();
    let hold = crate::pack_hold::ON.load(std::sync::atomic::Ordering::Relaxed);
    crate::pack_hold_logic::still_unavailable(all, &crate::pack_hold::owners(), hold)
}

fn unwearable(item: u32, body: u64) -> bool {
    let Ok(mut g) = UNWEARABLE.lock() else { return false };
    let set = g.get_or_insert_with(|| {
        let s = match crate::read_beside(FILE, 1024 * 1024) {
            Some(Ok(t)) => parse(&t),
            _ => HashSet::new(),
        };
        if !s.is_empty() {
            crate::log(&format!("card_capture: {} items skipped as unwearable ({FILE})", s.len()));
        }
        s
    });
    set.contains(&(item, body))
}

#[cfg(feature = "testkit")]
/// Adds a pair to the set (loading the file first); false when it was already there.
pub(crate) fn remember(item: u32, body: u64) -> bool {
    let _ = unwearable(item, body);
    UNWEARABLE.lock().map(|mut g| g.get_or_insert_with(HashSet::new).insert((item, body))).unwrap_or(false)
}
