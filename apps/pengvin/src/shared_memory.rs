#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
const LEAST_STREAM: u64 = 2 * GIB;
const LEAST_PINCHED: u64 = 3 * GIB / 2;
/// On Windows with a card of its own, the title keeps this much of its streaming when RAM is short. What is really
/// filled grows far less than this figure, and about half of that is on the card: on a PC with 16 GB, 2 to 4 GiB took
/// 340 MiB more, 58 of them RAM (28 December). Held at 2 GiB, models went missing and textures stayed blurred.
const LEAST_STREAM_WINDOWS: u64 = 5 * GIB;
const LEAST_PINCHED_WINDOWS: u64 = 9 * GIB / 2;
const LOW_RAM_WINDOWS: u64 = 16 * GIB;
const LOW_RAM_SHRINK_FLOOR: u64 = 2 * GIB;
const LOW_RAM_LEAST_STREAM: u64 = 3 * GIB;
const LOW_RAM_LEAST_PINCHED: u64 = 5 * GIB / 2;
/// With less than this left above where streaming shrinks, what it has not used for a while is given back already.
const TIGHT_ROOM: u64 = 2 * GIB;
/// What stays free of Windows' "shared GPU memory", as `shrink_floor` keeps of the RAM.
const WINDOWS_SHARE_LEFT: u64 = 256 * MIB;
const CPU_CHUNKS_MOST: u64 = 2 * GIB;
const TIGHT_GTT: u64 = 12 * GIB;
const SLACK: u64 = 128 * MIB;
const REGROW: u64 = 32 * MIB;
const CALM_ROOM: u64 = 512 * MIB;
const CALM_FOR: Duration = Duration::from_secs(1);
const NEED_FOR: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(100);
const LOOK_EVERY_SHORT: Duration = Duration::from_millis(25);
const LOOK_AT_LIMIT_EVERY: Duration = Duration::from_secs(1);
const OUT_OF_MEMORY_EXIT: i32 = 4;
const TELL_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Machine {
    pub ram: u64,
    pub carve_out: u64,
    pub gtt: u64,
    pub integrated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reading {
    pub available: u64,
    pub gtt_used: u64,
}

impl Reading {
    fn tighter_by(self, bytes: u64) -> Self {
        Self { available: self.available.saturating_sub(bytes), gtt_used: self.gtt_used.saturating_add(bytes) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stream {
    pub backed: u64,
    pub title_budget: u64,
    pub needed: u64,
}

/// (Test) `PENGVIN_TEST_OLD_FLOORS=1`: Linux's limits, as up to 0.1.16.
static OLD_FLOORS: OnceLock<bool> = OnceLock::new();

/// (Test) `PENGVIN_TEST_LEAST_STREAM_MIB`: what streaming keeps when RAM is short, 512 less when it is very short.
static TEST_LEAST: OnceLock<Option<u64>> = OnceLock::new();

impl Machine {
    pub(crate) fn tight_gtt(self) -> bool {
        self.integrated || tight_gtt(self.gtt)
    }

    pub(crate) fn stop_floor(self) -> u64 {
        (self.ram / 40).max(384 * MIB)
    }

    /// Whether the title ends before the RAM runs out. On Linux the kernel then ends programs of its own choice, or the
    /// desktop stands still. Windows moves memory to its page file and refuses what does not fit, so nothing has to
    /// end: a handheld with 16 GB was closed 10 seconds after each start.
    fn ends_when_low(self) -> bool {
        self.integrated && cfg!(not(windows))
    }

    pub(crate) fn shrink_floor(self) -> u64 {
        if self.low_ram_windows() {
            return LOW_RAM_SHRINK_FLOOR;
        }
        self.stop_floor() + if self.pages_out() { 256 * MIB } else { (self.ram / 16).max(768 * MIB) }
    }

    fn low_ram_windows(self) -> bool {
        self.pages_out() && self.ram <= LOW_RAM_WINDOWS
    }

    /// Whether the system makes room by itself when RAM runs low, and the card's memory is not the RAM.
    fn pages_out(self) -> bool {
        cfg!(windows) && !self.integrated && !*OLD_FLOORS.get_or_init(|| std::env::var_os("PENGVIN_TEST_OLD_FLOORS").is_some())
    }

    fn least_stream(self, pinched: bool) -> u64 {
        if let Some(most) = *TEST_LEAST.get_or_init(|| std::env::var("PENGVIN_TEST_LEAST_STREAM_MIB").ok()?.parse::<u64>().ok()) {
            return if pinched { (most - 512) * MIB } else { most * MIB };
        }
        // On 16 GiB PCs the normal Windows floor can exceed the title's entire
        // budget, leaving the guard with no room to release streaming memory.
        if self.low_ram_windows() {
            return if pinched { LOW_RAM_LEAST_PINCHED } else { LOW_RAM_LEAST_STREAM };
        }
        match (self.pages_out(), pinched) {
            (true, false) => LEAST_STREAM_WINDOWS,
            (true, true) => LEAST_PINCHED_WINDOWS,
            (false, false) => LEAST_STREAM,
            (false, true) => LEAST_PINCHED,
        }
    }

    fn gtt_margin(self) -> u64 {
        // Windows counts half the RAM as the card's, and of 8 GiB there the title alone takes 6.8: with 1 GiB to be kept
        // free a PC with 16 GB was short for as long as it played, and its textures stayed blurred with RAM to spare.
        if self.pages_out() {
            return WINDOWS_SHARE_LEFT.min(self.gtt / 4);
        }
        (self.gtt / 16).max(GIB).min(self.gtt / 4)
    }

    pub(crate) fn stream_budget(self, title: u64) -> u64 {
        if !self.integrated {
            return title;
        }
        let card_side = (self.carve_out + self.gtt).saturating_sub(self.gtt_margin());
        let ram_side = self.carve_out + self.ram - self.ram / 4;
        (card_side.min(ram_side) / 4).clamp(LEAST_STREAM.min(title), title)
    }

    fn deficit(self, now: Reading) -> u64 {
        let ram = self.shrink_floor().saturating_sub(now.available);
        let gtt = self.gtt_margin().saturating_sub(self.gtt.saturating_sub(now.gtt_used));
        ram.max(gtt)
    }

    fn pinched(self, now: Reading, before: bool) -> bool {
        let part = if before { 2 } else { 4 };
        now.available < self.stop_floor() + (self.shrink_floor() - self.stop_floor()) / part
            || self.gtt.saturating_sub(now.gtt_used) < self.gtt_margin() / part
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Hold(Option<u64>),
    Stop,
}

#[derive(Debug)]
pub(crate) struct Guard {
    machine: Machine,
    target: Option<u64>,
    low_before: bool,
    pinched: bool,
    calm_since: Option<Instant>,
    need: Option<(u64, Instant)>,
}

impl Guard {
    pub(crate) fn new(machine: Machine) -> Self {
        Self { machine, target: None, low_before: false, pinched: false, calm_since: None, need: None }
    }

    pub(crate) fn step(&mut self, now: Reading, stream: Option<Stream>, at: Instant) -> Step {
        let low = self.machine.ends_when_low() && now.available < self.machine.stop_floor();
        if low && self.low_before {
            return Step::Stop;
        }
        self.low_before = low;
        let Some(stream) = stream else {
            return Step::Hold(None);
        };
        if stream.needed != 0 {
            self.need = Some((stream.needed, at));
        }
        self.need = self.need.filter(|&(_, asked)| at.duration_since(asked) < NEED_FOR);
        let needed = self.need.map_or(0, |(bytes, _)| bytes);
        let most = self.machine.stream_budget(stream.title_budget).max(needed);
        self.pinched = self.machine.pinched(now, self.pinched);
        let least = self.machine.least_stream(self.pinched).min(most).max(needed);
        let target = self.target.get_or_insert(most);
        let deficit = self.machine.deficit(now);
        if deficit > 0 {
            self.calm_since = None;
            let kept = stream.backed.saturating_sub(deficit + SLACK) / 5 * 4;
            *target = (*target).min(kept).max(least);
        } else if self.machine.deficit(now.tighter_by(CALM_ROOM)) == 0 {
            let since = *self.calm_since.get_or_insert(at);
            if at.duration_since(since) >= CALM_FOR {
                *target = target.saturating_add(REGROW).min(most);
            }
        } else {
            self.calm_since = None;
        }
        *target = (*target).clamp(least, most);
        Step::Hold(Some(*target))
    }

    fn short(&self, now: Reading) -> bool {
        self.machine.deficit(now) > 0
    }
}

/// The RAM the title was given for a card that shares it.
pub(crate) static SHARING_MIB: AtomicU64 = AtomicU64::new(0);

/// Gives that RAM back where the card has a copy of the title's memory after all. Once the device is made.
pub(crate) fn settle_limit() {
    let given = SHARING_MIB.swap(0, Ordering::Relaxed);
    if given != 0 && !pengvin_gpu::um::shared() {
        match pengvin_linux::mem::lower_limit(given * MIB) {
            Ok(()) => tracing::info!(given, "shared memory: the card has its own copy, so the title gets less RAM (MiB)"),
            Err(why) => tracing::warn!(%why, given, "shared memory: the title keeps the RAM meant for a card that shares it (MiB)"),
        }
    }
}

struct Shared {
    machine: Machine,
    card: Card,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
static RAM_SHORT: AtomicBool = AtomicBool::new(false);
static GTT_SHORT: AtomicBool = AtomicBool::new(false);
static RAM_TIGHT: AtomicBool = AtomicBool::new(false);

pub(crate) fn machine() -> Option<Machine> {
    SHARED.get().map(|shared| shared.machine)
}

pub(crate) fn ram_short() -> bool {
    RAM_SHORT.load(Ordering::Relaxed)
}

/// Whether RAM is not short yet, but near it, on a PC whose card has memory of its own.
pub(crate) fn ram_tight() -> bool {
    RAM_TIGHT.load(Ordering::Relaxed)
}

pub(crate) fn gtt_short() -> bool {
    GTT_SHORT.load(Ordering::Relaxed)
}

pub(crate) fn meminfo_mib(field: &str) -> u64 {
    pengvin_linux::mem::info_text()
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
        / 1024
}

fn shares_ram(gpus: &[pengvin_core::gpu::Gpu], wanted: Option<pengvin_gpu::settings::Card>) -> bool {
    let mut candidates = gpus
        .iter()
        .filter(|gpu| wanted.is_none_or(|card| gpu.vendor == card.vendor && gpu.device_id() == Some(card.device)))
        .peekable();
    candidates.peek().is_some()
        && candidates.all(|gpu| {
            gpu.sysfs.file_name().and_then(|slot| slot.to_str()).and_then(pengvin_linux::drm::amdgpu_shares_ram_at_pci) == Some(true)
        })
}

pub(crate) fn tight_gtt(bytes: u64) -> bool {
    (1..=TIGHT_GTT).contains(&bytes)
}

fn tight_gtt_amd(gpus: &[pengvin_core::gpu::Gpu], wanted: Option<pengvin_gpu::settings::Card>) -> bool {
    gpus.iter()
        .filter(|gpu| {
            gpu.vendor == pengvin_core::gpu::AMD
                && wanted.is_none_or(|card| gpu.vendor == card.vendor && gpu.device_id() == Some(card.device))
        })
        .any(|gpu| card_share(gpu).is_some_and(tight_gtt))
}

pub(crate) fn cpu_chunks_mib(
    gpus: &[pengvin_core::gpu::Gpu],
    wanted: Option<pengvin_gpu::settings::Card>,
    radv: bool,
    nouveau: bool,
) -> u64 {
    if shares_ram(gpus, wanted)
        || (radv && tight_gtt_amd(gpus, wanted))
        || (nouveau && tight_gtt(pengvin_linux::mem::ttm_ram_limit()))
    {
        CPU_CHUNKS_MOST / MIB
    } else {
        0
    }
}

pub(crate) fn step_room_mib(gpus: &[pengvin_core::gpu::Gpu], wanted: Option<pengvin_gpu::settings::Card>, available_mib: u64) -> u64 {
    if shares_ram(gpus, wanted) { meminfo_mib("MemTotal") } else { available_mib }
}

#[cfg(unix)]
fn card_share(gpu: &pengvin_core::gpu::Gpu) -> Option<u64> {
    sysfs_bytes(&gpu.sysfs, "mem_info_gtt_total")
}

#[cfg(windows)]
fn card_share(gpu: &pengvin_core::gpu::Gpu) -> Option<u64> {
    Some(windows_share(gpu.vendor, gpu.device_id()?)?.0)
}

/// Windows' "shared GPU memory", half of the RAM, and what is taken of it: what Windows withholds from this process
/// counts as used. (Test) `PENGVIN_TEST_SHARED_GIB=<n>`: as if it were so much.
#[cfg(windows)]
fn windows_share(vendor: u32, device: u32) -> Option<(u64, u64)> {
    static ASKED: OnceLock<Option<u64>> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| std::env::var("PENGVIN_TEST_SHARED_GIB").ok()?.parse::<u64>().ok().map(|gib| gib * GIB));
    let mut share = pengvin_core::gpu::shared_memory(vendor, device)?;
    if (share.budget, share.used) == (0, 0) {
        // A graphics chip in the processor: Windows keeps one count for all the memory it uses.
        share = pengvin_core::gpu::card_memory(vendor, device)?;
    }
    let total = asked.unwrap_or(share.total);
    Some((total, share_taken(total, share.total, share.budget, share.used)))
}

/// What is not free any more of `total`, which stands for the `real` bytes that Windows' budget is made from.
#[cfg(windows)]
fn share_taken(total: u64, real: u64, budget: u64, used: u64) -> u64 {
    let budget = budget.saturating_sub(real.saturating_sub(total));
    total.saturating_sub(budget.saturating_sub(used))
}

#[cfg(all(test, windows))]
mod windows_share_tests {
    use super::*;

    #[test]
    fn a_16_gib_desktop_reduces_streaming_before_ram_runs_out() {
        let machine = Machine {
            ram: 16272 * MIB,
            carve_out: 8133 * MIB,
            gtt: 8134 * MIB,
            integrated: false,
        };
        let budget = 3977 * MIB;
        let stream = Stream { title_budget: budget, backed: 2022 * MIB, needed: 0 };
        let healthy = Reading { available: 3 * GIB, gtt_used: 5122 * MIB };
        let pressured = Reading { available: 1700 * MIB, ..healthy };
        let at = Instant::now();
        let mut guard = Guard::new(machine);
        assert_eq!(guard.step(healthy, Some(stream), at), Step::Hold(Some(budget)));
        assert_eq!(guard.step(pressured, Some(stream), at), Step::Hold(Some(LOW_RAM_LEAST_STREAM)));
    }

    /// Ryzen AI Max 385, 32 GB, 8 GiB of them set apart: 0 of 0 shared, 11831 of 19354 MiB in one count.
    #[test]
    fn a_chip_with_one_count_is_not_full() {
        let machine = Machine { ram: 24215 * MIB, carve_out: 8014 * MIB, gtt: 12107 * MIB, integrated: true };
        let reading = |gtt_used| Reading { available: 8330 * MIB, gtt_used };
        let asked_wrongly = share_taken(machine.gtt, machine.gtt, 0, 0);
        assert!(machine.deficit(reading(asked_wrongly)) > 0);
        let taken = share_taken(machine.gtt, machine.gtt, 19354 * MIB, 11831 * MIB);
        assert_eq!(machine.deficit(reading(taken)), 0);
        let full = share_taken(machine.gtt, machine.gtt, 19354 * MIB, 19000 * MIB);
        assert!(machine.deficit(reading(full)) > 0);
    }
}

#[cfg(unix)]
fn sysfs_bytes(dir: &Path, name: &str) -> Option<u64> {
    std::fs::read_to_string(dir.join(name)).ok()?.trim().parse().ok()
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
struct Card {
    vendor: u32,
    device: u32,
    memory: u64,
}

#[cfg(unix)]
type Card = PathBuf;

#[cfg(windows)]
fn card_of(adapter: &pengvin_gpu::vk::context::Adapter) -> Option<Card> {
    let card = pengvin_core::gpu::gpus()
        .into_iter()
        .find(|gpu| gpu.vendor == adapter.vendor && gpu.device_id() == Some(adapter.device))?;
    Some(Card { vendor: adapter.vendor, device: adapter.device, memory: card.memory })
}

#[cfg(windows)]
fn totals(card: &Card) -> (u64, u64) {
    (card.memory, windows_share(card.vendor, card.device).map_or(0, |(total, _)| total))
}

#[cfg(unix)]
fn totals(card: &Card) -> (u64, u64) {
    (sysfs_bytes(card, "mem_info_vram_total").unwrap_or(0), sysfs_bytes(card, "mem_info_gtt_total").unwrap_or(0))
}

/// (Test) `PENGVIN_TEST_RAM_HELD_GIB=<n>`: as if other programs held so much of the RAM.
#[cfg(windows)]
fn read_now(card: &Card) -> Option<Reading> {
    static HELD: OnceLock<u64> = OnceLock::new();
    let held = *HELD.get_or_init(|| std::env::var("PENGVIN_TEST_RAM_HELD_GIB").ok().and_then(|gib| gib.parse::<u64>().ok()).unwrap_or(0) * GIB);
    let available = (meminfo_mib("MemAvailable") * MIB).saturating_sub(held).max(1);
    let (_, gtt_used) = windows_share(card.vendor, card.device)?;
    (available != 0).then_some(Reading { available, gtt_used })
}

#[cfg(unix)]
fn card_of(adapter: &pengvin_gpu::vk::context::Adapter) -> Option<PathBuf> {
    pengvin_core::gpu::gpus()
        .into_iter()
        .filter(|gpu| gpu.vendor == adapter.vendor && gpu.device_id() == Some(adapter.device))
        .map(|gpu| gpu.sysfs)
        .find(|dir| dir.join("mem_info_gtt_total").exists())
}

#[cfg(unix)]
fn read_now(card: &Path) -> Option<Reading> {
    let available = meminfo_mib("MemAvailable") * MIB;
    let gtt_used = sysfs_bytes(card, "mem_info_gtt_used")?;
    (available != 0).then_some(Reading { available, gtt_used })
}

pub(crate) fn start(adapter: &pengvin_gpu::vk::context::Adapter) {
    let Some(card) = card_of(adapter) else {
        if adapter.integrated {
            tracing::warn!(
                vendor = %format_args!("{:#06x}", adapter.vendor),
                device = %format_args!("{:#06x}", adapter.device),
                "shared memory: the integrated GPU's memory counts are not readable; the title is not held to the machine's memory"
            );
        }
        return;
    };
    let (carve_out, gtt) = totals(&card);
    let machine = Machine {
        ram: meminfo_mib("MemTotal") * MIB,
        carve_out,
        gtt,
        integrated: adapter.integrated,
    };
    if machine.ram == 0 || machine.gtt == 0 || read_now(&card).is_none() {
        tracing::warn!(?machine, "shared memory: the machine's memory counts are not readable; the title is not held to them");
        return;
    }
    if SHARED.set(Shared { machine, card }).is_err() {
        return;
    }
    if machine.integrated {
        tracing::info!(
            ram_mib = machine.ram / MIB,
            carve_out_mib = machine.carve_out / MIB,
            gtt_mib = machine.gtt / MIB,
            shrink_below_mib = machine.shrink_floor() / MIB,
            stop_below_mib = machine.stop_floor() / MIB,
            ends_when_low = machine.ends_when_low(),
            "shared memory: the GPU uses the machine's RAM; the title's streaming shrinks when free RAM or the GPU's share runs low"
        );
    } else {
        tracing::info!(
            ram_mib = machine.ram / MIB,
            vram_mib = machine.carve_out / MIB,
            gtt_mib = machine.gtt / MIB,
            gtt_margin_mib = machine.gtt_margin() / MIB,
            shrink_below_mib = machine.shrink_floor() / MIB,
            tight_gtt = machine.tight_gtt(),
            "shared memory: the title's streaming shrinks when free RAM or the kernel's RAM side for the card runs low"
        );
    }
    let spawned = std::thread::Builder::new().name("pengvin-memory-guard".into()).spawn(guard);
    if let Err(why) = spawned {
        tracing::warn!(%why, "shared memory: the memory guard's thread could not start");
    }
}

fn guard() {
    let Some(shared) = SHARED.get() else { return };
    let mut guard = Guard::new(shared.machine);
    let mut told: Option<(bool, u64, Instant)> = None;
    let mut limit: Option<(u64, Instant)> = None;
    let mut held = false;
    let mut save = crate::stream_pager::startup::SaveWait::default();
    loop {
        let Some(now) = read_now(&shared.card) else {
            std::thread::sleep(LOOK_EVERY);
            continue;
        };
        let stream = crate::stream_pager::startup::stream(&mut save);
        let short = guard.short(now);
        let at = Instant::now();
        if limit.is_none_or(|(_, looked)| at.duration_since(looked) >= LOOK_AT_LIMIT_EVERY) {
            limit = Some((pengvin_linux::mem::available() as u64, at));
        }
        let near_limit = limit.is_some_and(|(room, _)| room < shared.machine.stop_floor());
        let gtt_short = shared.machine.gtt.saturating_sub(now.gtt_used) < shared.machine.gtt_margin();
        RAM_SHORT.store(near_limit || now.available < shared.machine.shrink_floor(), Ordering::Relaxed);
        GTT_SHORT.store(gtt_short, Ordering::Relaxed);
        RAM_TIGHT.store(shared.machine.pages_out() && now.available < shared.machine.shrink_floor() + TIGHT_ROOM, Ordering::Relaxed);
        match guard.step(now, stream, at) {
            Step::Stop => stop(shared.machine, now, stream),
            Step::Hold(Some(target)) => {
                let limited = stream.is_some_and(|s| target < s.title_budget);
                if held || limited || short {
                    crate::stream_pager::startup::hold_stream(target);
                    held = limited;
                }
                let tell = told.is_none_or(|(was_short, was_target, when)| {
                    (short != was_short && at.duration_since(when) >= TELL_EVERY) || target < was_target / 4 * 3
                });
                if tell && (short || told.is_some()) {
                    tracing::warn!(
                        short,
                        stream_budget_mib = target / MIB,
                        backed_mib = stream.map_or(0, |s| s.backed / MIB),
                        available_mib = now.available / MIB,
                        gtt_used_mib = now.gtt_used / MIB,
                        gtt_mib = shared.machine.gtt / MIB,
                        "shared memory: {}",
                        if short { "RAM or the GPU's share is short; the title's streaming is held lower" } else { "room again; the title's streaming may grow back" }
                    );
                    told = Some((short, target, at));
                }
            }
            Step::Hold(None) => {}
        }
        std::thread::sleep(if short { LOOK_EVERY_SHORT } else { LOOK_EVERY });
    }
}

fn stop(machine: Machine, now: Reading, stream: Option<Stream>) -> ! {
    let title_anon_mib = std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:")?.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(-1, |kib| (kib >> 10) as i64);
    tracing::error!(
        available_mib = now.available / MIB,
        stop_below_mib = machine.stop_floor() / MIB,
        ram_mib = machine.ram / MIB,
        carve_out_mib = machine.carve_out / MIB,
        gtt_used_mib = now.gtt_used / MIB,
        gtt_mib = machine.gtt / MIB,
        title_anon_mib,
        stream_backed_mib = stream.map_or(-1, |s| (s.backed / MIB) as i64),
        code = OUT_OF_MEMORY_EXIT,
        "shared memory: the machine is about to run out of RAM; the title ends now, before the system does"
    );
    if let Some(channel) = crate::CHANNEL.get() {
        channel.send(&crate::run::channel::Message::OutOfMemory {
            available_mib: now.available / MIB,
            ram_mib: (machine.ram + machine.carve_out) / MIB,
        });
    }
    pengvin_linux::sys::exit_now(OUT_OF_MEMORY_EXIT)
}
