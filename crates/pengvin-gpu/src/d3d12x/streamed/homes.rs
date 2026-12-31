use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use pengvin_core::switch;
use pengvin_vk::residency::HeapBudget;

use super::Front;
use crate::d3d12x::host_textures::HostTexture;
use crate::vk::VkError;
use crate::vk::context::VkContext;
use crate::vk::texture_heap::{BLOCK, Class, Load, MoveTo};

switch!(TEXTURE_RETURN = "dev.gpu.texture_return", NvidiaAndWindows, Live,
    "Textures that went to RAM while the card was full come back once it has room.");
switch!(TEXTURE_COMPACT = "dev.gpu.texture_compact", NvidiaAndWindows, Live,
    "Texture blocks left mostly empty are emptied into the others and given back while the card is short of memory.");
switch!(TEXTURE_YIELD = "dev.gpu.texture_yield", NvidiaAndWindows, Live,
    "Textures leave the card when render targets and geometry have taken half of the room kept free.");

const MIB: u64 = 1 << 20;
const TICK: Duration = Duration::from_millis(100);
const REST: Duration = Duration::from_millis(1000);
const TELL_EVERY: Duration = Duration::from_secs(5);
const COVERED_EVERY: Duration = Duration::from_secs(30);
const DRAIN_MOST: Duration = Duration::from_secs(5);
const DRAIN_AGAIN: Duration = Duration::from_secs(20);
/// The most blocks emptied at the same time, and what lies unused in the blocks for each of them. A block is free only
/// once the frames that used it have ended, so one after the other gives back little while frames are slow.
const DRAINS: u64 = 8;
const DRAIN_EACH: u64 = 64 * MIB;
const RETURN_AGAIN: Duration = Duration::from_secs(10);
const PASS_BYTES: u64 = 24 * MIB;
const PASS_BYTES_NVK: u64 = 8 * MIB;
const PASS_TEXTURES: usize = 96;
const REFUSALS: usize = 8;
const RETURN_SPARE: u64 = 64 * MIB;
const GEOMETRY_SPARE: u64 = 256 * MIB;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    pub free: u64,
    pub headroom: u64,
    pub reserve: u64,
    pub spilled: u64,
    pub geometry: u64,
    pub shortfall: u64,
}

impl Seen {
    pub(super) fn short(&self) -> bool {
        self.spilled != 0 || self.geometry != 0 || self.free < self.reserve
    }

    pub(super) fn squeezed(&self) -> bool {
        self.shortfall != 0 || self.free < self.headroom / 2
    }

    pub(super) fn relieved(&self) -> bool {
        self.shortfall == 0 && self.free >= self.headroom / 4 * 3
    }

    pub(super) fn spare(&self) -> u64 {
        RETURN_SPARE + self.geometry.min(GEOMETRY_SPARE)
    }
}

/// The least filled block whose textures fit into the others of its class, beside those of the blocks being emptied.
pub(super) fn victim(loads: &[Load], draining: &[Load], resting: impl Fn(usize) -> bool) -> Option<Load> {
    let mut loads = loads.to_vec();
    loads.sort_unstable_by_key(|load| (load.used, load.block));
    loads.iter().copied().find(|load| {
        let room: u64 = loads.iter().filter(|other| other.class == load.class && other.block != load.block).map(|other| BLOCK - other.used).sum();
        let moving = load.used + draining.iter().filter(|other| other.class == load.class).map(|other| other.used).sum::<u64>();
        load.used * 4 <= BLOCK * 3 && room >= moving + moving / 4 && !resting(load.block)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Carried {
    Moved,
    NoRoom,
    Refused,
}

struct Drain {
    load: Load,
    since: Instant,
    to_ram: bool,
}

#[derive(Default)]
struct Done {
    returned: (u64, u64),
    packed: (u64, u64),
    left: (u64, u64),
    emptied: u64,
    targets_returned: u64,
    refused: u64,
}

struct Homes {
    ctx: &'static VkContext,
    heap: u32,
    pass_bytes: u64,
    drains: Vec<Drain>,
    drained: HashMap<usize, Instant>,
    returns_after: Option<Instant>,
    done: Done,
    told: Instant,
    covered: Option<(Instant, u64)>,
}

pub(super) fn start(front: &'static Front) {
    let ctx = front.hosts.ctx();
    let pool = &ctx.host().pool;
    let Some(heap) = card_heap(ctx).filter(|_| pool.spill_textures_on_budget || TEXTURE_COMPACT.on()) else {
        return;
    };
    let nvk = ctx.driver_id == crate::vk::ffi::VK_DRIVER_ID_MESA_NVK;
    let mut homes = Homes {
        ctx,
        heap,
        pass_bytes: if nvk { PASS_BYTES_NVK } else { PASS_BYTES },
        drains: Vec::new(),
        drained: HashMap::new(),
        returns_after: None,
        done: Done::default(),
        told: Instant::now(),
        covered: None,
    };
    let spawned = pengvin_linux::thread::spawn(pengvin_linux::thread::Class::Io, "texture homes", 0, move || {
        crate::topology::pin_background_worker();
        while !crate::vk::memory::exiting() {
            let moved = homes.pass(front);
            std::thread::sleep(if moved { TICK } else { REST });
        }
    });
    if let Err(why) = spawned {
        tracing::warn!(%why, "streamed: textures stay where they are first placed");
    }
}

pub(super) fn card_heap(ctx: &VkContext) -> Option<u32> {
    use crate::vk::ffi::VK_MEMORY_HEAP_DEVICE_LOCAL_BIT;
    let props = &ctx.memory_properties;
    let heaps = &props.memoryHeaps[..props.memoryHeapCount as usize];
    (0..heaps.len())
        .filter(|&h| heaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT != 0)
        .max_by_key(|&h| heaps[h].size)
        .map(|h| h as u32)
}

impl Homes {
    fn pass(&mut self, front: &Front) -> bool {
        let Some(room) = self.ctx.texture_room(self.heap) else {
            return false;
        };
        let mut seen = self.look(front, room);
        if seen.short() && crate::vk::shared_targets::any() {
            let returned = crate::vk::shared_targets::return_unclaimed();
            self.done.targets_returned += returned;
            if returned != 0 && let Some(room) = self.ctx.texture_room(self.heap) {
                seen.free = room.free;
            }
        }
        let now = Instant::now();
        self.tell(front, seen, now);
        self.settle(front, seen, now);
        let mut left = self.pass_bytes;
        let mut busy = false;
        self.choose(front, seen, now);
        if !self.drains.is_empty() {
            busy = true;
            self.empty(front, &mut left);
        }
        if TEXTURE_RETURN.on() && seen.spilled != 0 && !seen.squeezed() && self.returns_after.is_none_or(|after| now >= after) {
            busy |= self.bring_back(front, seen, &mut left);
        }
        if (TEXTURE_YIELD.on() || TEXTURE_COMPACT.on())
            && (seen.geometry != 0 || (seen.free < seen.reserve && (seen.spilled == 0 || seen.squeezed())))
        {
            front.trim_heap(self.heap, true);
        }
        busy
    }

    fn look(&self, front: &Front, room: HeapBudget) -> Seen {
        let blocks = front.hosts.heap().stats();
        let kept = front.model.kept_stats().map_or(0, |kept| kept.kept_spilled_bytes);
        let spilled = (blocks.spilled_used_bytes + blocks.spilled_own_bytes).saturating_sub(kept);
        crate::um::textures_wait(spilled, blocks.block_bytes);
        Seen {
            free: room.free,
            headroom: room.headroom,
            reserve: room.reserve,
            spilled,
            geometry: crate::um::waiting_for_card(),
            shortfall: crate::um::texture_shortfall(),
        }
    }

    fn settle(&mut self, front: &Front, seen: Seen, now: Instant) {
        self.drained.retain(|_, until| now < *until);
        let heap = front.hosts.heap();
        for Drain { load, since, to_ram } in std::mem::take(&mut self.drains) {
            let wanted = if to_ram { TEXTURE_YIELD.on() && !seen.relieved() } else { TEXTURE_COMPACT.on() };
            let empty = heap.is_empty(load.block);
            if !empty && wanted && now.duration_since(since) < DRAIN_MOST {
                self.drains.push(Drain { load, since, to_ram });
                continue;
            }
            heap.drain(load.block, false);
            if empty {
                self.done.emptied += 1;
            } else {
                self.drained.insert(load.block, now + DRAIN_AGAIN);
            }
        }
    }

    fn choose(&mut self, front: &Front, seen: Seen, now: Instant) {
        let squeezed = TEXTURE_YIELD.on() && seen.squeezed();
        if !squeezed && !(TEXTURE_COMPACT.on() && seen.short()) {
            return;
        }
        let heap = front.hosts.heap();
        let blocks = heap.stats();
        let needed = if squeezed { seen.shortfall.div_ceil(BLOCK) } else { 0 };
        let packing = blocks.block_bytes.saturating_sub(blocks.used_bytes) / DRAIN_EACH;
        let most = packing.max(needed).clamp(1, DRAINS) as usize;
        while self.drains.len() < most {
            let loads = heap.loads();
            let draining: Vec<Load> = self.drains.iter().map(|drain| drain.load).collect();
            let fits = victim(&loads, &draining, |block| self.drained.contains_key(&block)).map(|load| (load, false));
            let leave = squeezed && if needed == 0 {
                !self.drains.iter().any(|drain| drain.to_ram)
            } else {
                self.drains.len() < needed as usize
            };
            let least = || loads.iter().copied().filter(|load| !self.drained.contains_key(&load.block)).min_by_key(|load| load.used);
            let Some((load, to_ram)) = fits.filter(|_| TEXTURE_COMPACT.on()).or_else(|| leave.then(least).flatten().map(|load| (load, true))) else {
                return;
            };
            if to_ram {
                self.returns_after = Some(now + RETURN_AGAIN);
            }
            heap.drain(load.block, true);
            front.model.drop_kept(|t| t.block() == Some(load.block) && !t.spilled());
            self.drains.push(Drain { load, since: now, to_ram });
        }
    }

    fn empty(&mut self, front: &Front, left: &mut u64) {
        let mut inside: HashMap<usize, Vec<_>> = self.drains.iter().map(|drain| (drain.load.block, Vec::new())).collect();
        for (handle, from) in front.model.resting(|t| t.block().is_some_and(|b| inside.contains_key(&b)) && !t.spilled() && t.settled()) {
            if let Some(textures) = from.block().and_then(|b| inside.get_mut(&b)) {
                textures.push((handle, from));
            }
        }
        let drains: Vec<_> = self.drains.iter().map(|drain| (drain.load.block, drain.to_ram)).collect();
        let mut tries = PASS_TEXTURES;
        for (block, to_ram) in drains {
            let mut textures = inside.remove(&block).unwrap_or_default();
            textures.sort_unstable_by_key(|(_, t)| Reverse(t.bytes()));
            let mut refused = 0;
            for (handle, from) in textures {
                if tries == 0 || *left < from.bytes() && *left != self.pass_bytes {
                    return;
                }
                tries -= 1;
                if self.carry(front, handle, &from, MoveTo::Held, left) == Carried::Moved {
                    self.done.packed.0 += 1;
                    self.done.packed.1 += from.bytes();
                } else if to_ram && self.carry(front, handle, &from, MoveTo::Ram, left) == Carried::Moved {
                    self.done.left.0 += 1;
                    self.done.left.1 += from.bytes();
                } else {
                    refused += 1;
                    if refused == REFUSALS {
                        break;
                    }
                }
            }
        }
    }

    fn bring_back(&mut self, front: &Front, seen: Seen, left: &mut u64) -> bool {
        let mut away = front.model.resting(|t| t.spilled() && t.settled());
        away.sort_unstable_by_key(|(_, t)| Reverse(t.born()));
        let to = MoveTo::Card { spare: crate::um::texture_return_spare(seen.headroom, seen.spare()) };
        let mut unfit = HashMap::new();
        let (mut tries, mut refused, mut moved) = (0, 0, false);
        for (handle, from) in away {
            let bytes = from.bytes();
            let unfit = unfit.entry((Class::of(bytes), from.fits_by())).or_insert(u64::MAX);
            if bytes >= *unfit || !front.model.may_move(handle, &from) {
                continue;
            }
            if tries == 4 * PASS_TEXTURES || *left < bytes && *left != self.pass_bytes {
                break;
            }
            tries += 1;
            match self.carry(front, handle, &from, to, left) {
                Carried::Moved => {
                    self.done.returned.0 += 1;
                    self.done.returned.1 += bytes;
                    moved = true;
                }
                Carried::NoRoom => *unfit = bytes,
                Carried::Refused => {
                    refused += 1;
                    if refused == REFUSALS {
                        break;
                    }
                }
            }
        }
        moved
    }

    fn carry(&mut self, front: &Front, handle: u64, from: &Arc<HostTexture>, to: MoveTo, left: &mut u64) -> Carried {
        let carried = match front.hosts.moved(from, to) {
            Ok(into) => {
                front.views.make_ready(handle, into.first(), &into);
                let _gate = super::locked(&front.gate);
                if front.model.moves(handle, from, &into) { Carried::Moved } else { Carried::Refused }
            }
            Err(VkError::NoRoom) => Carried::NoRoom,
            Err(_) => Carried::Refused,
        };
        if carried == Carried::Moved {
            *left = left.saturating_sub(from.bytes());
        } else {
            self.done.refused += 1;
        }
        carried
    }

    fn tell(&mut self, front: &Front, seen: Seen, now: Instant) {
        if now.duration_since(self.told) < TELL_EVERY {
            return;
        }
        self.told = now;
        if self.covered.is_none_or(|(at, _)| now.duration_since(at) >= COVERED_EVERY) {
            self.covered = Some((now, crate::um::covered_by_images()));
        }
        let shared = crate::vk::shared_targets::held();
        let blocks = front.hosts.heap().stats();
        let targets = crate::vk::memory::targets_in_ram();
        let card = crate::d3d12x::accounts::cached_budget_sample();
        let done = &self.done;
        let mb = |bytes: u64| bytes / MIB;
        tracing::info!(
            free_mb = mb(seen.free),
            texture_shortfall_mb = seen.shortfall.div_ceil(MIB),
            headroom_mb = mb(seen.headroom),
            ram_side_used_mb = mb(card.gtt_used),
            ram_side_cap_mb = mb(card.gtt_total),
            cpu_blocks = crate::pager_vram::CPU_BLOCKS.load(Relaxed),
            backed_ram_mb = mb(crate::pager_vram::PLAIN_RAM.load(Relaxed)),
            targets_in_ram_mb = mb(targets),
            targets_shared = shared.images,
            targets_shared_mb = mb(shared.asked),
            targets_shared_hold_mb = mb(shared.blocks),
            targets_shared_occupied_mb = mb(shared.occupied),
            targets_shared_unclaimed_mb = mb(shared.unclaimed),
            targets_shared_returned_mb = mb(done.targets_returned),
            title_memory_under_images_mb = self.covered.map_or(0, |(_, bytes)| mb(bytes)),
            geometry_in_ram_mb = mb(seen.geometry),
            textures_in_ram_mb = mb(seen.spilled),
            texture_blocks_mb = mb(blocks.block_bytes),
            texture_blocks_unused_mb = mb(blocks.block_bytes.saturating_sub(blocks.used_bytes)),
            returned = done.returned.0,
            returned_mb = mb(done.returned.1),
            packed = done.packed.0,
            packed_mb = mb(done.packed.1),
            blocks_emptied = done.emptied,
            sent_to_ram = done.left.0,
            sent_to_ram_mb = mb(done.left.1),
            refused = done.refused,
            "card memory order: what waits in RAM, and what moved since the start"
        );
    }
}
