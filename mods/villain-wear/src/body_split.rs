//! Runtime side of the body/clothing split (`body_split_logic`): reads the title's appearance copy of a ped
//! (`_COPY_APPEARANCE_OF_PED_TO_OUTFIT_COLLECTION` 0xC4A66B60B1AB2291) next to its whole outfit and learns which
//! pieces are the body's own. Port of "port of Modmee 0.41.1 creator.inc pg_learn / pg_cls" (KLVS and Z-ROX,
//! GPL-3.0-or-later). Script thread only for the natives; `is_body` answers from any thread without blocking.
//! The played lead is read once per look change (a few seconds apart at most), other people when a feature that
//! dresses them asks (`observe`). The map is kept beside the config.

use crate::body_split_logic as bl;
use crate::preview_copy::H;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

static SPLIT: Mutex<Option<bl::Split>> = Mutex::new(None);
/// (ped key, look signature) read last, newest last.
static SEEN: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
/// Key and signature of the played lead's look as read live, last time.
static LIVE: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(0);
/// Least time between two reads of the played lead, and the wait after a refusal.
const EVERY_MS: u64 = 3_000;
const BACKOFF_MS: u64 = 15_000;
const SEEN_MAX: usize = 16;

fn load_split() -> bl::Split {
    crate::read_beside(bl::FILE, 512 * 1024).and_then(Result::ok).map(|t| bl::Split::from_text(&t)).unwrap_or_default()
}

/// Startup (`startup::configure_features`): loads `SPLIT` once so `is_body()` on the frame thread avoids synchronous disk I/O.
pub fn init() {
    if SPLIT.lock().is_ok_and(|g| g.is_some()) {
        return;
    }
    let split = load_split();
    if let Ok(mut g) = SPLIT.lock() {
        g.get_or_insert(split);
    }
}

fn with<R>(f: impl FnOnce(&mut bl::Split) -> R) -> Option<R> {
    let mut g = SPLIT.try_lock().ok()?;
    let s = g.get_or_insert_with(load_split);
    Some(f(s))
}

/// Any thread: the learnt answer for "this piece is the body's own" (false while unknown or locked).
pub fn is_body(item: u32) -> bool {
    bl::forced_body(item) || with(|s| s.is_body(item, crate::people_slots::learned_slot(item))).unwrap_or(false)
}

/// Script thread: learns from a ped whose whole-outfit pairs the caller has just read. Once per ped per look change.
pub fn observe(ped: H, worn: &[(u32, u32)]) {
    let items: Vec<u32> = worn.iter().map(|p| p.0).collect();
    let key = ped.0 ^ ped.1.rotate_left(32);
    let sig = bl::signature(&items);
    if let Ok(mut seen) = SEEN.lock() {
        if seen.iter().any(|&(k, s)| k == key && s == sig) {
            return;
        }
        seen.retain(|&(k, _)| k != key);
        if seen.len() >= SEEN_MAX {
            seen.remove(0);
        }
        seen.push((key, sig));
    }
    let appearance: Vec<u32> = match crate::player_wear::capture_appearance(ped) {
        Ok(a) => a.iter().map(|p| p.0).collect(),
        Err(e) => {
            crate::log(&format!("body_split: {e}"));
            NEXT.store(crate::preview_copy::now_ms() + BACKOFF_MS, Relaxed);
            return;
        }
    };
    let changed = with(|s| {
        let n = s.learn(&appearance, &items, &|i| crate::people_slots::learned_slot(i));
        (n, s.len(), s.take_dirty().then(|| s.to_text()))
    });
    if let Some((n, total, text)) = changed {
        if let Some(t) = text {
            let _ = crate::write_beside_atomic(bl::FILE, &t);
        }
        if n > 0 {
            crate::log(&format!("body_split: learnt {n} pieces (appearance {}, worn {}, known {total})", appearance.len(), items.len()));
        }
    }
}

/// Another look was picked: the player is read again, also when they wear what they wore at the last reading.
pub fn read_again() {
    LIVE.store(0, Relaxed);
}

/// Script thread, every tick: the played lead's look, once per change.
pub fn tick() {
    let now = crate::preview_copy::now_ms();
    if now < NEXT.load(Relaxed) || crate::preview_copy::WANT.load(Relaxed) || crate::player_wear::busy() {
        return;
    }
    NEXT.store(now + EVERY_MS, Relaxed);
    let Some(me) = crate::preview_copy::player() else { return };
    if crate::player_wear::blocked(me).is_some() {
        return;
    }
    let Some(live) = crate::player_wear::live_worn_items() else { return };
    let sig = bl::signature(&live) ^ me.0.rotate_left(7) ^ me.1;
    if LIVE.swap(sig, Relaxed) == sig {
        return;
    }
    if let Ok(pairs) = crate::player_wear::capture(me) {
        if !pairs.is_empty() {
            observe(me, &pairs);
            crate::pswap::wears::note_swapped_look(&pairs);
        }
    }
}
