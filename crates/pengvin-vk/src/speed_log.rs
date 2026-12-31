//! How the title ran, one line in the log every half minute: the frame rate and how even it was, what the processor, the
//! card and the memory did, and the long pauses. A log from another PC says little of its speed without it.
//!
//! A present costs a clock read and a few adds; everything else is on a thread of its own.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Once;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(30);
/// Frame times are counted in steps of 0.25 ms up to 256 ms.
const STEP_NS: u64 = 250_000;
const STEPS: usize = 1024;
const PAUSE_NS: u64 = 100_000_000;
/// Two neighbours this far apart are no even picture: the longer at least this many times the shorter.
const UNEVEN: u64 = 3;

static COUNTS: [AtomicU32; STEPS] = [const { AtomicU32::new(0) }; STEPS];
static ELAPSED_NS: AtomicU64 = AtomicU64::new(0);
static LONGEST_NS: AtomicU64 = AtomicU64::new(0);
/// A stop the player sees as one, in ms, not yet written to the log; and from what length on it gets a line of its own.
static STOP: AtomicU64 = AtomicU64::new(0);
const STOP_NS: u64 = 400_000_000;
static PAUSES: AtomicU32 = AtomicU32::new(0);
static UNEVEN_PAIRS: AtomicU32 = AtomicU32::new(0);
/// Nanoseconds the title's frames waited in line behind other work, as the frame's own timing counts it.
static HELD_NS: AtomicU64 = AtomicU64::new(0);

/// The driver's calls that hand something to the system, which an overlay, the graphics driver or the system can make slow.
#[derive(Clone, Copy)]
pub enum Call {
    Submit,
    Bind,
    Present,
}

/// For each call: how many, and the time in them.
static CALLS: [[AtomicU64; 2]; 3] = [const { [const { AtomicU64::new(0) }; 2] }; 3];

pub fn timed<R>(call: Call, run: impl FnOnce() -> R) -> R {
    let from = crate::frame::monotonic_ns();
    let out = run();
    let [count, ns] = &CALLS[call as usize];
    count.fetch_add(1, Relaxed);
    ns.fetch_add(crate::frame::monotonic_ns().saturating_sub(from), Relaxed);
    out
}

thread_local! {
    /// The last present and the time before it, on the thread that presents.
    static LAST: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// A frame of the title's own was given to be shown.
pub fn presented() {
    static STARTED: Once = Once::new();
    let now = crate::frame::monotonic_ns();
    let (then, before) = LAST.get();
    if then == 0 {
        LAST.set((now, 0));
        STARTED.call_once(|| {
            if let Err(why) = std::thread::Builder::new().name("speed log".into()).spawn(tell) {
                tracing::warn!(%why, "the speed is not written to the log");
            }
            #[cfg(windows)]
            if let Some(asked) = std::env::var("PENGVIN_TEST_BALLAST").ok().and_then(|said| ballast(&said)) {
                let _ = std::thread::Builder::new().name("ballast".into()).spawn(move || carry(asked));
            }
        });
        return;
    }
    let took = now.saturating_sub(then);
    LAST.set((now, took));
    COUNTS[((took / STEP_NS) as usize).min(STEPS - 1)].fetch_add(1, Relaxed);
    ELAPSED_NS.fetch_add(took, Relaxed);
    LONGEST_NS.fetch_max(took, Relaxed);
    if took >= STOP_NS {
        STOP.store(took / 1_000_000, Relaxed);
    }
    if took >= PAUSE_NS {
        PAUSES.fetch_add(1, Relaxed);
    }
    if before != 0 && took.max(before) > UNEVEN * took.min(before).max(STEP_NS) {
        UNEVEN_PAIRS.fetch_add(1, Relaxed);
    }
}

pub fn held(ns: u64) {
    HELD_NS.fetch_add(ns, Relaxed);
}

/// The time below which `share` of the counted frames were, in ms.
fn at(counts: &[u32], share: f64) -> f64 {
    let all: u64 = counts.iter().map(|&n| u64::from(n)).sum();
    let wanted = (all as f64 * share).ceil() as u64;
    let mut seen = 0;
    let step = counts.iter().position(|&n| {
        seen += u64::from(n);
        seen >= wanted.max(1)
    });
    (step.unwrap_or(0) as f64 + 0.5) * STEP_NS as f64 / 1e6
}

#[derive(Default)]
struct Means {
    sum: [u64; 4],
    count: [u64; 4],
}

impl Means {
    fn add(&mut self, at: usize, value: Option<u32>) {
        if let Some(value) = value {
            self.sum[at] += u64::from(value);
            self.count[at] += 1;
        }
    }

    fn said(&self, at: usize) -> String {
        self.sum[at].checked_div(self.count[at]).map_or_else(|| "?".to_owned(), |mean| mean.to_string())
    }
}

/// "4.2 ms in 11.3", the calls of one frame.
fn each([count, ns]: [u64; 2], frames: u64) -> String {
    format!("{:.2} ms in {:.1}", ns as f64 / 1e6 / frames as f64, count as f64 / frames as f64)
}

/// (Test) `PENGVIN_TEST_BALLAST=<MB>,<s>`: from 45 s after the first picture, so much card memory is taken and given back by turns, for so
/// many seconds each (`PENGVIN_TEST_BALLAST_FROM`: another start than 45 s): a full card, on which Windows moves blocks out and brings them back.
/// `PENGVIN_TEST_BALLAST_STAYS=<MB>`: so much of it is taken once and kept: a small card on which another program comes and goes.
#[cfg(windows)]
fn ballast(said: &str) -> Option<(u64, u64)> {
    let (mb, seconds) = said.split_once(',')?;
    Some((mb.parse().ok()?, seconds.parse().ok()?))
}

#[cfg(windows)]
fn carry((mb, seconds): (u64, u64)) {
    use crate::vk::ffi::{VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, VK_SUCCESS, VkMemoryAllocateInfo};
    const PIECE: u64 = 64 << 20;
    let Ok(ctx) = crate::vk::VkContext::global() else { return };
    let types = &ctx.memory_properties.memoryTypes[..ctx.memory_properties.memoryTypeCount as usize];
    let Some(kind) = types.iter().position(|kind| kind.propertyFlags == VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) else { return };
    std::thread::sleep(Duration::from_secs(std::env::var("PENGVIN_TEST_BALLAST_FROM").ok().and_then(|s| s.parse().ok()).unwrap_or(45)));
    let stays: u64 = std::env::var("PENGVIN_TEST_BALLAST_STAYS").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let take = |mb: u64| {
        let mut held = Vec::new();
        for _ in 0..mb >> 6 {
            let info = VkMemoryAllocateInfo {
                sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                pNext: std::ptr::null(),
                allocationSize: PIECE,
                memoryTypeIndex: kind as u32,
            };
            let mut memory = 0;
            // SAFETY: a plain allocation of the live device.
            if unsafe { (ctx.dev.allocate_memory)(ctx.device, &info, std::ptr::null(), &mut memory) } != VK_SUCCESS {
                break;
            }
            held.push(memory);
        }
        held
    };
    let _kept = take(stays);
    if stays != 0 {
        std::thread::sleep(Duration::from_secs(20));
    }
    loop {
        let held = take(mb);
        tracing::info!(stays, mb = held.len() << 6, windows = windows_budget(), "(test) ballast taken");
        std::thread::sleep(Duration::from_secs(seconds));
        for memory in held {
            // SAFETY: made above and never used.
            unsafe { (ctx.dev.free_memory)(ctx.device, memory, std::ptr::null()) };
        }
        tracing::info!(windows = windows_budget(), "(test) ballast given back");
        std::thread::sleep(Duration::from_secs(seconds));
    }
}

/// The card's sensors are asked in the last seconds of a stretch only: AMD's driver holds the processor for it.
const SENSORS: Duration = Duration::from_secs(4);

fn tell() {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
    let mut used = crate::d3d12x::accounts::process_cpu_ns();
    let mut since = Instant::now();
    let mut card = Means::default();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let stop = STOP.swap(0, Relaxed);
        if stop != 0 {
            tracing::warn!("speed: no picture for {stop} ms, over within the last second; Windows allows: {}", windows_budget());
        }
        #[cfg(windows)]
        if since.elapsed() + SENSORS >= EVERY
            && let Some(ctx) = crate::console_side::context()
        {
            let ids = ctx.host().card;
            let load = crate::hud::card_load(ids.vendor, ids.device);
            for (at, value) in [load.busy_percent, load.clock_mhz, load.celsius, load.watts].into_iter().enumerate() {
                card.add(at, value);
            }
        }
        if since.elapsed() < EVERY {
            continue;
        }
        let passed = std::mem::replace(&mut since, Instant::now()).elapsed().as_nanos() as u64;
        let now = crate::d3d12x::accounts::process_cpu_ns();
        let processor = now.zip(used).map_or(0, |(now, then)| now.saturating_sub(then) * 100 / (passed * threads).max(1));
        used = now;
        let counts: Vec<u32> = COUNTS.iter().map(|n| n.swap(0, Relaxed)).collect();
        let frames: u64 = counts.iter().map(|&n| u64::from(n)).sum();
        let elapsed = ELAPSED_NS.swap(0, Relaxed);
        let longest = LONGEST_NS.swap(0, Relaxed) / 1_000_000;
        let (pauses, uneven, held) = (PAUSES.swap(0, Relaxed), UNEVEN_PAIRS.swap(0, Relaxed), HELD_NS.swap(0, Relaxed));
        let means = std::mem::take(&mut card);
        let calls: Vec<[u64; 2]> = CALLS.iter().map(|call| call.each_ref().map(|n| n.swap(0, Relaxed))).collect();
        if frames < 10 || elapsed == 0 {
            continue;
        }
        let memory = crate::d3d12x::accounts::refresh_budget();
        let mb = crate::d3d12x::accounts::mb;
        let ram = crate::d3d12x::accounts::process_rss().total.unwrap_or(0);
        let ms = at(&counts, 0.5);
        let slow = at(&counts, 0.99);
        tracing::info!(
            "speed: {:.1} fps, 1% low {:.1}, frames {ms:.1} ms (slowest 1% {slow:.1}, longest {longest}), uneven {}%, pauses {pauses}, \
             held {:.1} ms, a frame's submits {}, binds {}, present {}; processor {processor}%; card {}% at {} MHz, {} C, {} W; card memory {} of {} MB, moved out {} MB, shared {} MB, Windows allows: {}; RAM {} MB, {} MB free",
            frames as f64 * 1e9 / elapsed as f64,
            1000.0 / slow,
            u64::from(uneven) * 100 / frames,
            held as f64 / 1e6 / frames as f64,
            each(calls[0], frames),
            each(calls[1], frames),
            each(calls[2], frames),
            means.said(0),
            means.said(1),
            means.said(2),
            means.said(3),
            mb(memory.vram_used),
            mb(memory.vram_total),
            crate::vk::own_driver::outside_card().map_or("?".to_owned(), |bytes| mb(bytes).to_string()),
            mb(memory.gtt_used),
            windows_budget(),
            mb(ram),
            pengvin_linux::mem::available() >> 20,
        );
    }
}

/// What Windows lets the title have of the card's memory and of the shared memory, and what it uses of each. At a freeze and in the
/// speed lines: a card too full for all programs makes Windows move blocks, and everything on screen waits.
pub fn windows_budget() -> String {
    #[cfg(windows)]
    if let Some(ctx) = crate::console_side::context() {
        use pengvin_core::gpu::{SharedMemory, card_memory, moved_out, shared_memory};
        let ids = ctx.host().card;
        let said = |room: Option<SharedMemory>| {
            room.map_or("?".to_owned(), |room| format!("{} of {} MB", room.used >> 20, room.budget >> 20))
        };
        let moved = moved_out(ids.vendor, ids.device).map_or("?".to_owned(), |by| {
            // The least needed first.
            format!("{} MB {:?}", by.iter().sum::<u64>() >> 20, by.map(|part| part >> 20))
        });
        return format!(
            "card {}, of it moved out by Windows {moved}, shared {}",
            said(card_memory(ids.vendor, ids.device)),
            said(shared_memory(ids.vendor, ids.device))
        );
    }
    "?".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_and_the_slowest_frames_are_found() {
        let mut counts = vec![0; STEPS];
        counts[40] = 98;
        counts[200] = 2;
        assert!((at(&counts, 0.5) - 10.125).abs() < 0.01);
        assert!((at(&counts, 0.99) - 50.125).abs() < 0.01);
    }
}
