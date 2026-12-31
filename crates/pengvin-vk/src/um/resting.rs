//! What of the title's card memory nobody reads, on Windows with our driver. The title's own memory under a picture that has
//! memory of ours is such: 2.3 GB at 4K. When the card is full Windows moves out only memory the CPU reaches, by the priority it
//! has, and takes its time to bring it back: so what rests gets the lowest one and does not count as used, and what the card reads
//! all the time the highest. The bytes and the addresses stay as they are wherever a block lies.
//!
//! Pages the feed copies from RAM need no copy while they rest: the card would read the RAM itself.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{K64, Keep, MARKS, PLAYED, TICK, Um, lock, take_used, unread, used_pages};
use crate::vk::ffi::{VkBool32, VkDevice, VkDeviceMemory};
use crate::vk::provider::ArenaMemory;

pengvin_core::switch!(UNREAD_LEAVES = "dev.gpu.unread_leaves", WindowsNotNvidia, Live,
    "The title's memory under pictures that have their own leaves a full card first. Off, Windows picks what leaves.");

/// `vkSetMemoryNeedPENGVIN` of our driver.
pub(crate) type SetNeed = unsafe extern "system" fn(VkDevice, VkDeviceMemory, u32) -> VkBool32;
static SET: OnceLock<SetNeed> = OnceLock::new();

pub(crate) fn install(set: SetNeed) {
    let _ = SET.set(set);
}

pub(crate) const FIRST_TO_LEAVE: u32 = 0;
const USUAL: u32 = 2;
pub(crate) const READ_OFTEN: u32 = 3;
pub(crate) const STAYS: u32 = 4;

/// Bytes of the blocks that rest.
static RESTING: AtomicU64 = AtomicU64::new(0);

pub(crate) fn resting() -> u64 {
    RESTING.load(Ordering::Relaxed)
}

/// # Safety
/// `memory` is live until this returns.
pub(crate) unsafe fn need(device: VkDevice, memory: VkDeviceMemory, level: u32) -> bool {
    SET.get().is_some_and(|set| unsafe { set(device, memory, level) } != 0)
}

const EVERY: u32 = 10;
/// 20 s: some of what the title draws comes round only then.
const UNUSED: u32 = 200;
const SETTLED: u32 = 50;
/// Smaller blocks are descriptor tables and parameters.
const BLOCK: u64 = 16 << 20;
/// Pages of 4 MiB: what blocks of that size would let go besides, for the log.
const PART: usize = 64;
/// Between two pictures: their alignment. More than that holds something of the title's.
const GAP: usize = 8;

/// Whether these pages (bit 0: shown, bit 1: some of it lies under no picture) lie under pictures.
fn nothing_else(pages: &[u8]) -> bool {
    // (Test) `PENGVIN_TEST_REST_GAP=<pages>`.
    static ASKED: OnceLock<usize> = OnceLock::new();
    let gap = *ASKED.get_or_init(|| std::env::var("PENGVIN_TEST_REST_GAP").ok().and_then(|pages| pages.parse().ok()).unwrap_or(GAP));
    pages.contains(&1) && pages.split(|&page| page & 2 == 0).all(|run| run.len() <= gap)
}
/// A move of pages waits for the card's work, so it has to pay.
const PAGES_LEAST: usize = 256;
const PAGES_AT_ONCE: usize = 4096;
/// A minute, in ticks of play.
const LEARNT: u32 = 600;
/// Until the title has made its pictures over a new block.
const GRACE: u32 = 150;
const SAVED_EVERY: u32 = 300;
/// Pools that are made resting ([`super::pool_resting`]), until their first pass.
static BORN: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

pub(super) fn born(pool: u64) {
    lock(&BORN).push(pool);
}

#[derive(Default)]
pub(super) struct Rests {
    /// The last tick each page (pool, page of 64 KiB) was named by work for the card.
    used: HashMap<(u64, u64), u32>,
    first: HashMap<u64, u32>,
    levels: HashMap<u64, u32>,
    pages: HashSet<(u64, u64)>,
    moved: u32,
    told: u64,
    /// The pools that were made resting.
    born: HashSet<u64>,
    /// Their pages under pictures that work named after all: they stay on the card, or they would go to and fro.
    wanted: HashSet<(u64, u64)>,
    spent: (std::time::Duration, u32),
    /// Pages that came back so far, and those the card had no room for the last time.
    back: (u64, u64),
    asked: u32,
    /// Whether each block rests, and since when, in ticks of play.
    state: HashMap<u64, (bool, u32)>,
}

struct Shown {
    name: u64,
    bytes: u64,
    views: Vec<(usize, usize, u64)>,
}

fn images() -> Vec<(usize, usize)> {
    let mut images: Vec<(usize, usize)> =
        lock(&MARKS).1.values().filter(|mark| mark.2 == Keep::Host).map(|&(at, len, _)| (at, at.saturating_add(len))).collect();
    images.sort_unstable();
    images.dedup_by(|next, run| {
        let joins = next.0 <= run.1;
        if joins {
            run.1 = run.1.max(next.1);
        }
        joins
    });
    images
}

impl Rests {
    /// What has rested, or not, for a minute of play is what the next start goes by.
    fn learn(&mut self, pool: &Shown, rests: bool, played: u32) {
        let (was, since) = self.state.entry(pool.name).or_insert((rests, played));
        if *was != rests {
            (*was, *since) = (rests, played);
        } else if pool.bytes >= BLOCK
            && played.wrapping_sub(*since) >= LEARNT
            && let Some(&(at, ..)) = pool.views.iter().find(|view| view.2 == 0)
        {
            unread::learnt(at, rests);
        }
    }

    pub(super) fn pass(&mut self, um: &Um, memory: &ArenaMemory) {
        let tick = TICK.load(Ordering::Relaxed);
        if !tick.is_multiple_of(EVERY) || SET.get().is_none() {
            return;
        }
        let began = std::time::Instant::now();
        let used = take_used();
        let pools: Vec<Shown> = {
            let state = um.state();
            for (id, from, len) in used_pages(&state.views, &used) {
                let Some(Some(pool)) = state.pools.get(id as usize) else { continue };
                if pool.vram {
                    let name = pool.name.id();
                    self.used.extend((from / K64 as u64..(from + len).div_ceil(K64 as u64)).map(|page| ((name, page), tick)));
                }
            }
            let mut shown: HashMap<u32, Shown> = HashMap::new();
            for (&at, &(len, id, offset)) in &state.views {
                let Some(Some(pool)) = state.pools.get(id as usize).filter(|pool| pool.as_ref().is_some_and(|pool| pool.vram && !pool.dead)) else { continue };
                shown
                    .entry(id)
                    .or_insert_with(|| Shown { name: pool.name.id(), bytes: pool.bytes, views: Vec::new() })
                    .views
                    .push((at, len, offset));
            }
            shown.into_values().collect()
        };
        let live: HashSet<u64> = pools.iter().map(|pool| pool.name).collect();
        self.used.retain(|(name, _), _| live.contains(name));
        self.first.retain(|name, _| live.contains(name));
        self.levels.retain(|name, _| live.contains(name));
        self.state.retain(|name, _| live.contains(name));
        self.pages.retain(|(name, _)| live.contains(name));
        self.born.retain(|name| live.contains(name));
        self.wanted.retain(|(name, _)| live.contains(name));

        let on = UNREAD_LEAVES.on();
        let images = if on { images() } else { Vec::new() };
        let (mut levels, mut leave, mut back) = (Vec::new(), Vec::new(), Vec::new());
        let (mut resting, mut in_parts) = (0, 0);
        let mut wanted = Vec::new();
        let mut verdicts = Vec::with_capacity(pools.len());
        let played = PLAYED.load(Ordering::Relaxed);
        // Taken in a statement of its own: the loop would hold the lock its body takes.
        let born = std::mem::take(&mut *lock(&BORN));
        for name in born {
            if let Some(pool) = pools.iter().find(|pool| pool.name == name) {
                self.born.insert(name);
                self.pages.extend((0..pool.bytes.div_ceil(K64 as u64)).map(|page| (name, page)));
            } else {
                lock(&BORN).push(name);
            }
        }
        for pool in &pools {
            let since = *self.first.entry(pool.name).or_insert(tick);
            let count = pool.bytes.div_ceil(K64 as u64) as usize;
            // Bit 0: shown, bit 1: some of it lies under no picture.
            let mut pages = vec![0u8; count];
            for &(at, len, offset) in &pool.views {
                for step in (0..len).step_by(K64) {
                    let (from, to) = (at + step, at + (step + K64).min(len));
                    let run = images.partition_point(|run| run.0 <= from);
                    let covered = run > 0 && images[run - 1].1 >= to;
                    if let Some(page) = pages.get_mut(((offset + step as u64) / K64 as u64) as usize) {
                        *page |= 1 | u8::from(!covered) << 1;
                    }
                }
            }
            let lately = |page: usize| self.used.get(&(pool.name, page as u64)).is_some_and(|&last| tick.wrapping_sub(last) <= UNUSED);
            let own = memory.own_card_memory(pool.name);
            if own.is_some() {
                let named = (0..count).filter(|&page| lately(page)).count();
                let level = if pool.bytes < BLOCK {
                    STAYS
                } else if named * 8 >= count {
                    READ_OFTEN
                } else if named == 0 && on && tick.wrapping_sub(since) >= SETTLED && nothing_else(&pages) {
                    FIRST_TO_LEAVE
                } else {
                    // Also where no work names it: the card may read it by an address it finds in memory. Such blocks at a
                    // lower need left before what rests (194 of 306 MB) and cost 2 of 27 fps at 4K.
                    USUAL
                };
                if self.levels.get(&pool.name) != Some(&level) {
                    levels.push((pool.name, level));
                }
                // Blocks of which work names a page now and then rest too once they are made so, but learning them cost 1 to 2 of
                // 28 fps where the card was not yet full.
                verdicts.push((pool, level == FIRST_TO_LEAVE));
                if level == FIRST_TO_LEAVE {
                    resting += pool.bytes;
                } else {
                    for part in (0..count).step_by(PART) {
                        let end = (part + PART).min(count);
                        if nothing_else(&pages[part..end]) && !(part..end).any(lately) {
                            in_parts += ((end - part) * K64) as u64;
                        }
                    }
                }
            } else if tick.wrapping_sub(since) >= SETTLED {
                let rests = (0..count).filter(|&page| self.pages.contains(&(pool.name, page as u64))).count();
                verdicts.push((pool, rests * 8 >= count * 7));
                let recent = |key: &(u64, u64)| self.used.get(key).is_some_and(|&last| tick.wrapping_sub(last) <= 2 * EVERY);
                // What no picture covers may be read by an address the card finds in memory, which no work names: it is taken for read.
                let born = self.born.contains(&pool.name) && tick.wrapping_sub(since) >= GRACE;
                let read = born && !nothing_else(&pages);
                for (page, &state) in pages.iter().enumerate() {
                    let key = (pool.name, page as u64);
                    let rests = self.pages.contains(&key);
                    if !rests && state == 1 && !lately(page) && !self.wanted.contains(&key) {
                        leave.push(key);
                    } else if rests && (!on || state & 2 != 0 && (read || recent(&key)) || born && state == 1 && recent(&key)) {
                        if state == 1 {
                            wanted.push(key);
                        }
                        back.push(key);
                    }
                }
            }
        }
        self.wanted.extend(wanted);
        for (pool, rests) in verdicts {
            self.learn(pool, rests, played);
        }
        self.spent = (self.spent.0 + began.elapsed(), self.spent.1 + 1);
        for (name, level) in levels {
            if memory.need(um.ctx.device, name, level) {
                self.levels.insert(name, level);
            }
        }
        RESTING.store(resting, Ordering::Relaxed);
        if on && tick.is_multiple_of(SAVED_EVERY) {
            unread::save();
        }
        if !back.is_empty() && (self.back.1 == 0 || tick.wrapping_sub(self.asked) >= SETTLED) {
            self.asked = tick;
            back.truncate(PAGES_AT_ONCE);
            let stay: HashSet<(u64, u64)> = memory.pages_back(&back).into_iter().collect();
            self.back.0 += (back.len() - stay.len()) as u64;
            self.back.1 = stay.len() as u64;
            back.iter().filter(|key| !stay.contains(key)).for_each(|key| {
                self.pages.remove(key);
            });
        } else if leave.len() >= PAGES_LEAST && tick.wrapping_sub(self.moved) >= SETTLED {
            leave.truncate(PAGES_AT_ONCE);
            self.moved = tick;
            if memory.pages_rest(&leave) {
                self.pages.extend(leave);
            }
        }
        let pages = self.pages.len() as u64 * K64 as u64;
        if (resting + pages).abs_diff(self.told) >= 128 << 20 {
            self.told = resting + pages;
            let pass_us = self.spent.0.as_micros() as u64 / u64::from(self.spent.1.max(1));
            let [back_mb, waiting_mb] = [self.back.0, self.back.1].map(|pages| pages * K64 as u64 >> 20);
            tracing::info!(pass_us, back_mb, waiting_mb, blocks_mb = resting >> 20, pages_mb = pages >> 20, in_parts_mb = in_parts >> 20, "card memory nobody reads: it leaves a full card first");
        }
    }
}
