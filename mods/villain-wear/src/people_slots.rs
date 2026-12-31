//! The worn-slot sweep of "People's Pieces" (owner 12-12: a piece shows under the body slot it is worn in).
//!
//! `catalog-people.tsv` knows ~3100 pieces worn by the game's people only as "People's Pieces"; the kind is not known
//! offline. Once the MetaPed item tables are built, this walks those pieces for the player's body type (one pass per
//! type per session, `PER_TICK` lookups per frame, memory reads only: `probe_logic::metaped_lookup`, the record's slot
//! hash at +0x54 `DEF_CAT`, +0x50 `DEF_ITEM` checked to be the item), maps each slot with
//! `probe_logic::worn_slot_category` and merges `item TAB category` rows into `people-slots.tsv` beside the DLL. The
//! catalog load (lib.rs) reads that file the next start and lists the pieces under those categories
//! (`cac_core::people::load_pieces_slotted`); pieces it cannot place stay out of the menu as before.
//!
//! The tables of the player's body type hold none of these pieces (12-13: `found=0 absent=1942` every run), so the
//! slots are also learned where the game already pairs an item with its slot: the worn lists of the people in the ped
//! pool (ambient people, scene twins, the menu's calm peds, the parlor and preview copies; `learn_tick`, `SCAN_PEDS`
//! peds every `SCAN_EVERY` frames, memory reads only) and the lists other modules read anyway (`observe`). Every
//! (item, slot) seen is kept (`LEARN_CAP` items) for `learned_slot` (the parlor's piece kinds); unsorted pieces whose
//! slot `worn_slot_category` names are merged into the same file, at most once per `WRITE_EVERY_MS`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use crate::probe_logic::worn_slot_category;

/// Items whose worn slot is remembered at most (any item seen worn).
pub const LEARN_CAP: usize = 16384;
/// Frames between two looks at the people around.
pub const SCAN_EVERY: u32 = 90;
/// Peds whose worn lists are read per look (the pool is walked in turns).
pub const SCAN_PEDS: usize = 32;
/// Live peds taken from the pool per look at most.
pub const POOL_MAX: usize = 512;
/// Least time between two writes of learned rows.
pub const WRITE_EVERY_MS: u64 = 30_000;

/// Worn slots learned from worn lists: (item, slot) pairs the game already holds.
#[derive(Debug, Default)]
pub struct Learned {
    slots: HashMap<u32, u32>,
    /// Unsorted "People's Pieces" with no row yet.
    wanted: HashSet<u32>,
    /// Rows learned and not written yet.
    pending: BTreeMap<u32, &'static str>,
    /// Rows learned this session.
    pub rows: usize,
}

impl Learned {
    pub fn new(wanted: impl IntoIterator<Item = u32>) -> Learned {
        Learned { wanted: wanted.into_iter().collect(), ..Learned::default() }
    }

    /// Takes in one worn list's (item, slot) pairs. The first slot seen for an item is kept; past `LEARN_CAP` items
    /// only wanted pieces are still placed. Returns the rows it added.
    pub fn learn(&mut self, pairs: &[(u32, u32)]) -> usize {
        let mut n = 0;
        for &(item, slot) in pairs {
            if item == 0 || slot == 0 {
                continue;
            }
            if self.slots.len() < LEARN_CAP {
                self.slots.entry(item).or_insert(slot);
            }
            if let Some(c) = worn_slot_category(slot) {
                if self.wanted.remove(&item) {
                    self.pending.insert(item, c);
                    self.rows += 1;
                    n += 1;
                }
            }
        }
        n
    }

    pub fn slot(&self, item: u32) -> Option<u32> {
        self.slots.get(&item).copied()
    }

    pub fn known(&self) -> usize {
        self.slots.len()
    }

    /// Unsorted pieces still without a row.
    pub fn left(&self) -> usize {
        self.wanted.len()
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Rows a failed write gave back: written with the next ones.
    pub fn give_back(&mut self, rows: BTreeMap<u32, &'static str>) {
        for (item, c) in rows {
            self.pending.entry(item).or_insert(c);
        }
    }

    pub fn take_pending(&mut self) -> BTreeMap<u32, &'static str> {
        std::mem::take(&mut self.pending)
    }
}

/// The next `n` of `len` items from `cursor`, wrapping (the pool walked in turns): (start, count, next cursor).
pub fn window(cursor: usize, len: usize, n: usize) -> (usize, usize, usize) {
    if len == 0 {
        return (0, 0, 0);
    }
    let start = cursor % len;
    let count = n.min(len - start);
    (start, count, (start + count) % len)
}

/// `existing` (the file as it is, `#` comments) with `add` merged in: one row per item, sorted, `add` wins.
pub fn merge_rows(existing: &str, add: &BTreeMap<u32, &str>) -> String {
    let mut rows: BTreeMap<u32, String> = BTreeMap::new();
    for line in existing.lines() {
        let t = line.trim_end_matches('\r');
        if t.starts_with('#') {
            continue;
        }
        let mut f = t.split('\t');
        if let (Some(id), Some(cat)) = (f.next().and_then(|h| u32::from_str_radix(h.trim(), 16).ok()), f.next()) {
            if id != 0 && !cat.trim().is_empty() {
                rows.insert(id, cat.trim().to_string());
            }
        }
    }
    for (id, c) in add {
        rows.insert(*id, c.to_string());
    }
    let mut out = String::from("# People's Pieces by the slot they are worn in (villain-wear people_slots.rs, from the game's MetaPed tables and the worn lists of the people around). item TAB category\n");
    for (id, c) in rows {
        out.push_str(&format!("{id:08x}\t{c}\n"));
    }
    out
}

// ------------------------------------------------------------------------------------------------ live

struct LearnState {
    learned: Option<Learned>,
    frame: u32,
    cursor: usize,
    last_write_ms: u64,
    writes: usize,
}

static LEARN: Mutex<LearnState> = Mutex::new(LearnState { learned: None, frame: 0, cursor: 0, last_write_ms: 0, writes: 0 });
/// One writer of `SLOTS_FILE` at a time (the sweep and the learned rows both read, merge and replace it).
static WRITE: Mutex<()> = Mutex::new(());
/// Rows a failed write could not keep: taken back into the next write.
static UNWRITTEN: Mutex<BTreeMap<u32, &'static str>> = Mutex::new(BTreeMap::new());

fn with_learned<R>(f: impl FnOnce(&mut Learned) -> R) -> Option<R> {
    let mut g = LEARN.try_lock().ok()?;
    let l = learned(&mut g)?;
    Some(f(l))
}

/// The learned slots, made once the catalog is loaded (People's Pieces known by then, `lib.rs` sets both).
fn learned(g: &mut LearnState) -> Option<&mut Learned> {
    if g.learned.is_none() && crate::CATALOG.get().is_some() {
        g.learned = Some(Learned::new(unsorted_ids()));
    }
    g.learned.as_mut()
}

fn unsorted_ids() -> Vec<u32> {
    crate::PEOPLE_PIECES.get().map(|p| p.unsorted.iter().map(|(id, _)| *id).collect()).unwrap_or_default()
}

/// Merges `rows` into `SLOTS_FILE` beside the DLL (read, merge, atomic replace).
fn write_rows(rows: &BTreeMap<u32, &str>) -> bool {
    if rows.is_empty() {
        return false;
    }
    let _w = WRITE.lock();
    let path = crate::beside(cac_core::people::SLOTS_FILE);
    let existing = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    crate::write_beside_atomic(cac_core::people::SLOTS_FILE, &merge_rows(&existing, rows))
}

/// Any thread: a worn list's (item, slot) pairs another module read anyway (the parlor copy's, once per copy).
pub fn observe(pairs: &[(u32, u32)]) {
    let _ = with_learned(|l| l.learn(pairs));
}

/// The worn slot an item was seen in this session (any worn list), for pieces the MetaPed tables do not hold.
pub fn learned_slot(item: u32) -> Option<u32> {
    LEARN.try_lock().ok()?.learned.as_ref()?.slot(item)
}

/// Once per frame from the takeover (probe_live): every `SCAN_EVERY` frames reads the worn lists of the next
/// `SCAN_PEDS` peds of the pool, and writes the rows learned (on a thread, `WRITE_EVERY_MS` apart). Returns the log
/// line's fields after a write.
pub fn learn_tick(base: usize) -> Option<Vec<(&'static str, String)>> {
    use crate::live::ProcMem;
    let mut guard = LEARN.try_lock().ok()?;
    let g: &mut LearnState = &mut guard;
    g.frame = g.frame.wrapping_add(1);
    if g.frame % SCAN_EVERY != 0 || base == 0 {
        return None;
    }
    learned(g)?;
    let peds = crate::preview_copy::pool_peds(base, POOL_MAX);
    let (start, count, next) = window(g.cursor, peds.len(), SCAN_PEDS);
    g.cursor = next;
    let l = g.learned.as_mut()?;
    for &ped in &peds[start..start + count] {
        let r = crate::probe_logic::read_ped(&ProcMem, base, ped);
        let Some(meta) = r.meta else { continue };
        if let Ok((w, _)) = crate::probe_logic::read_worn(&ProcMem, meta) {
            let pairs: Vec<(u32, u32)> = w.iter().map(|s| (s.item, s.cat)).collect();
            l.learn(&pairs);
        }
    }
    if let Ok(mut u) = UNWRITTEN.try_lock() {
        l.give_back(std::mem::take(&mut *u));
    }
    let now = crate::preview_copy::now_ms();
    if !l.has_pending() || now.saturating_sub(g.last_write_ms) < WRITE_EVERY_MS {
        return None;
    }
    let rows = l.take_pending();
    let (known, total, left) = (l.known(), l.rows, l.left());
    g.last_write_ms = now;
    g.writes += 1;
    let n = rows.len();
    let _ = std::thread::Builder::new().name("vw-people-slots".into()).spawn(move || {
        let ok = write_rows(&rows);
        if !ok {
            UNWRITTEN.lock().unwrap_or_else(|e| e.into_inner()).extend(rows.iter().map(|(&i, &c)| (i, c)));
        }
        crate::log(&format!("people_slots: {n} learned rows merged into {} ({})", cac_core::people::SLOTS_FILE, if ok { "written" } else { "write failed" }));
    });
    Some(vec![
        ("rows", n.to_string()),
        ("learned_total", total.to_string()),
        ("unsorted_left", left.to_string()),
        ("items_known", known.to_string()),
        ("peds", peds.len().to_string()),
        ("writes", g.writes.to_string()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learned_places_wanted_pieces_by_worn_slot_once() {
        let mut l = Learned::new([0x10, 0x11, 0x12]);
        // 0x10 shoes, 0x11 an unnamed slot, 0x99 not a People's Piece, zero slot ignored
        assert_eq!(l.learn(&[(0x10, 0x777e_c6ef), (0x11, 0x0bad_0001), (0x99, 0x1d4c_528a), (0x12, 0)]), 1);
        assert_eq!(l.slot(0x11), Some(0x0bad_0001));
        assert_eq!(l.slot(0x99), Some(0x1d4c_528a));
        assert_eq!(l.slot(0x12), None);
        // seen again: no second row; the first slot seen stays
        assert_eq!(l.learn(&[(0x10, 0x9925_c067)]), 0);
        assert_eq!(l.slot(0x10), Some(0x777e_c6ef));
        assert_eq!(l.take_pending().into_iter().collect::<Vec<_>>(), vec![(0x10, "Shoes")]);
        assert!(!l.has_pending());
        assert_eq!((l.rows, l.left(), l.known()), (1, 2, 3));
    }

    #[test]
    fn learned_stays_bounded() {
        let mut l = Learned::new([u32::MAX]);
        let many: Vec<(u32, u32)> = (1..=LEARN_CAP as u32 + 100).map(|i| (i, 0x777e_c6ef)).collect();
        l.learn(&many);
        assert_eq!(l.known(), LEARN_CAP);
        // a wanted piece past the cap still gets its row
        assert_eq!(l.learn(&[(u32::MAX, 0x9925_c067)]), 1);
        assert_eq!(l.slot(u32::MAX), None);
    }

    #[test]
    fn window_walks_the_pool_in_turns() {
        assert_eq!(window(0, 0, 32), (0, 0, 0));
        assert_eq!(window(0, 50, 32), (0, 32, 32));
        assert_eq!(window(32, 50, 32), (32, 18, 0));
        assert_eq!(window(70, 50, 32), (20, 30, 0));
        assert_eq!(window(0, 10, 32), (0, 10, 0));
    }

    #[test]
    fn merge_keeps_old_rows_and_new_win() {
        let mut add = BTreeMap::new();
        add.insert(0x10u32, "Shoes");
        add.insert(0x2u32, "Bags");
        let out = merge_rows("# c\n00000002\tHats & Caps\n00000003\tWatches\nzz\tx\n", &add);
        assert_eq!(out.lines().skip(1).collect::<Vec<_>>(), vec!["00000002\tBags", "00000003\tWatches", "00000010\tShoes"]);
    }
}
