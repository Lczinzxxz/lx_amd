//! Which blocks of the title's card memory nothing read the last time, kept between sessions. What rests can no longer leave the
//! card for good in play (Windows moved 64 to 128 of 1072 MB out at 4K, and a block cannot be shown from elsewhere while the
//! card works), so the next start makes these blocks in RAM: 25.1 and 24.2 fps against 21.2 and 20.1 at native 4K on 16 GB. Pages
//! of theirs that are read after all get card memory in play: with every block of the heap in the list 1 GB came back in the first
//! 30 s and the flight was as fast.
//!
//! Only places in the heap are kept, for each size of picture and heap. New ones only of a card that was full.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use super::{TICK, lock};

pengvin_core::switch!(UNREAD_IN_RAM = "dev.gpu.unread_in_ram", WindowsNotNvidia, Launch,
    "Card memory of the title that nothing read the last time is made in RAM, where the card was full.");

/// Less than this left of what Windows allows us is a full card.
pub(crate) const FULL: u64 = 1 << 30;
const FULL_FOR: u32 = 300;
/// The title and the program want about 10 GB of RAM: with less free at the start nothing of the card's goes there.
const RAM_LEAST: usize = 13 << 30;
const BLOCK: usize = 16 << 20;
/// Other sizes of picture kept beside this one.
const OTHERS: usize = 7;

static FULL_AT: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
struct Heap {
    at: usize,
    len: usize,
    key: String,
    blocks: BTreeSet<usize>,
    /// Whether this session goes by the blocks.
    used: bool,
    changed: bool,
}

static HEAP: Mutex<Heap> = Mutex::new(Heap { at: 0, len: 0, key: String::new(), blocks: BTreeSet::new(), used: false, changed: false });

pub(crate) fn card_is_full() {
    FULL_AT.store(TICK.load(Ordering::Relaxed), Ordering::Relaxed);
}

fn file() -> PathBuf {
    pengvin_core::paths::cache_home().join("unread-card-memory.txt")
}

fn read(text: &str, key: &str) -> BTreeSet<usize> {
    let blocks = text.lines().filter_map(|line| line.split_once(':')).find(|(of, _)| *of == key).map(|(_, blocks)| blocks);
    blocks.into_iter().flat_map(str::split_whitespace).filter_map(|at| usize::from_str_radix(at, 16).ok()).collect()
}

/// `text` with `blocks` for `key` first, the others in the order they were last written.
fn written(text: &str, key: &str, blocks: &BTreeSet<usize>) -> String {
    let own: String = blocks.iter().map(|at| format!(" {at:x}")).collect();
    let others = text.lines().filter(|line| line.split_once(':').is_some_and(|(of, _)| of != key)).take(OTHERS);
    std::iter::once(format!("{key}:{own}")).chain(others.map(str::to_owned)).map(|line| line + "\n").collect()
}

/// The title's heap was reserved.
pub fn title_heap(at: usize, len: usize) {
    if !UNREAD_IN_RAM.on() {
        return;
    }
    let (width, height) = crate::frame::output().unwrap_or_default();
    let key = format!("{width}x{height}/{len:x}");
    let blocks = read(&std::fs::read_to_string(file()).unwrap_or_default(), &key);
    let free = pengvin_linux::mem::available();
    let used = !blocks.is_empty() && free >= RAM_LEAST + blocks.len() * BLOCK;
    tracing::info!(key, blocks = blocks.len(), used, free_ram_mb = free >> 20, "card memory nothing read the last time");
    *lock(&HEAP) = Heap { at, len, key, blocks, used, changed: false };
}

/// Whether nothing read the block at `at` the last time.
pub fn before(at: usize) -> bool {
    let heap = lock(&HEAP);
    heap.used && at.checked_sub(heap.at).is_some_and(|at| heap.blocks.contains(&at))
}

/// The block at `at` rests, or it does not.
pub(crate) fn learnt(at: usize, rests: bool) {
    let mut heap = lock(&HEAP);
    let Some(place) = at.checked_sub(heap.at).filter(|&place| place < heap.len) else { return };
    let full = || {
        let at = FULL_AT.load(Ordering::Relaxed);
        at != 0 && TICK.load(Ordering::Relaxed).wrapping_sub(at) < FULL_FOR
    };
    let changed = if !rests { heap.blocks.remove(&place) } else { full() && heap.blocks.insert(place) };
    heap.changed |= changed;
}

pub(crate) fn save() {
    let (key, blocks) = {
        let mut heap = lock(&HEAP);
        if !std::mem::take(&mut heap.changed) {
            return;
        }
        (heap.key.clone(), heap.blocks.clone())
    };
    let text = written(&std::fs::read_to_string(file()).unwrap_or_default(), &key, &blocks);
    let part = file().with_extension("part");
    let saved = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, file()));
    tracing::info!(blocks = blocks.len(), saved = saved.is_ok(), "card memory nothing reads: remembered for the next start");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_size_of_picture_keeps_its_own_blocks() {
        let first = written("", "3840x2160/10", &BTreeSet::from([0x1000000, 0x3000000]));
        let both = written(&first, "2560x1440/10", &BTreeSet::from([0x2000000]));
        assert_eq!(read(&both, "3840x2160/10"), BTreeSet::from([0x1000000, 0x3000000]));
        assert_eq!(read(&both, "2560x1440/10"), BTreeSet::from([0x2000000]));
        let none = written(&both, "3840x2160/10", &BTreeSet::new());
        assert!(read(&none, "3840x2160/10").is_empty());
        assert_eq!(none.lines().count(), 2);
        assert!(read("no list\n: zz\n", "3840x2160/10").is_empty());
    }

    #[test]
    fn only_the_latest_sizes_are_kept() {
        let text = (0..20).fold(String::new(), |text, size| written(&text, &format!("{size}x1/10"), &BTreeSet::from([size])));
        assert_eq!(text.lines().count(), OTHERS + 1);
        assert!(read(&text, "0x1/10").is_empty() && read(&text, "19x1/10").contains(&19));
    }
}
