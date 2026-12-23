//! Compact LX HUD, refreshed at 4 Hz while visible. Counts rendered frames
//! and successful swap chain presents over the same time interval.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Band, Panel, Row, Span, Tone};

const COLUMNS: u16 = 42;
const RIGHT_METRIC: u16 = 22;
const HISTORY: usize = 120;
const REFRESH: Duration = Duration::from_millis(250);
const ACCENT: Tone = Tone::Rgb([231, 91, 99]);

/// Optional sections of the live corner HUD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    SmallDetail,
    Rate,
    Pipelines,
    Picture,
    Gpu,
    Memory,
    Cpu,
    Specs,
    Graphs,
    Cost,
}

const PARTS: &[(Part, &str, Option<&str>)] = &[
    (Part::SmallDetail, "LARP_PANEL_SMALL_DETAIL", None),
    (Part::Rate, "LARP_PANEL_RATE", Some("DARNER_PANEL_FPS")),
    (Part::Pipelines, "LARP_PANEL_PIPELINES", Some("DARNER_PANEL_GAME")),
    (Part::Picture, "LARP_PANEL_PICTURE", Some("DARNER_PANEL_PICTURE")),
    (Part::Gpu, "LARP_PANEL_GPU", Some("DARNER_PANEL_GPU")),
    (Part::Memory, "LARP_PANEL_MEMORY", Some("DARNER_PANEL_MEMORY")),
    (Part::Cpu, "LARP_PANEL_CPU", Some("DARNER_PANEL_CPU")),
    (Part::Specs, "LARP_PANEL_SPECS", Some("DARNER_PANEL_SPECS")),
    (Part::Graphs, "LARP_PANEL_GRAPHS", Some("DARNER_PANEL_GRAPHS")),
    (Part::Cost, "LARP_PANEL_COST", Some("DARNER_PANEL_COST")),
];

fn part_hidden(part: Part, value: &str) -> bool {
    match value.trim() {
        "0" | "off" | "false" => true,
        "1" | "on" | "true" => false,
        _ => part == Part::Cost,
    }
}

fn shows(part: Part) -> bool {
    static HIDDEN: OnceLock<u32> = OnceLock::new();
    let hidden = *HIDDEN.get_or_init(|| {
        PARTS.iter().fold(0, |mask, &(part, lx, darner)| {
            let current = std::env::var(lx).ok().filter(|value| !value.trim().is_empty());
            let value = current.or_else(|| darner.and_then(|key| std::env::var(key).ok()));
            mask | (u32::from(part_hidden(part, value.as_deref().unwrap_or_default())) << part as u32)
        })
    });
    hidden & (1 << part as u32) == 0
}

#[cfg(test)]
#[test]
fn only_panel_cost_is_hidden_by_default() {
    for &(part, ..) in PARTS {
        assert_eq!(part_hidden(part, ""), part == Part::Cost);
        assert_eq!(part_hidden(part, "unknown"), part == Part::Cost);
        assert!(part_hidden(part, " off "));
        assert!(!part_hidden(part, "1"));
    }
}

const UNREAD: u32 = u32::MAX;
/// What the panel shows: [`OFF`], [`SMALL`] (F3: one line) or [`MEDIUM`] (F9: the full panel).
static TOGGLES: AtomicU32 = AtomicU32::new(UNREAD);
static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);
static PRESENTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static PANEL_GENERATION: AtomicU64 = AtomicU64::new(0);
static NATIVE_FRAMES: AtomicU64 = AtomicU64::new(0);
static PANEL_SENDER: OnceLock<Option<std::sync::mpsc::SyncSender<PanelFrame>>> = OnceLock::new();
const OFF: u32 = 0;
const SMALL: u32 = 1;
const MEDIUM: u32 = 2;
const MINUTE_MS: f32 = 60_000.0;

/// The size now, read from `LARP_PERF_OVERLAY` the first time (`1` or any other value but `0`: the small panel, F3;
/// `full`, `big`, `medium` or `2`: the full panel, F9).
fn toggles() -> u32 {
    let state = TOGGLES.load(Ordering::Acquire);
    if state != UNREAD {
        return state;
    }
    let start = match std::env::var("LARP_PERF_OVERLAY").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "" | "0" | "off" => OFF,
        "full" | "big" | "medium" | "2" => MEDIUM,
        _ => SMALL,
    };
    let _ = TOGGLES.compare_exchange(UNREAD, start, Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// Shows `size`, or hides the panel when it is the one shown already.
fn switch(size: u32) {
    let now = toggles();
    let next = if now == size { OFF } else { size };
    let mut sampler = SAMPLER.lock().unwrap_or_else(|error| error.into_inner());
    TOGGLES.store(next, Ordering::Release);
    if next == OFF {
        PANEL_GENERATION.fetch_add(1, Ordering::Release);
        *sampler = None;
        super::hide_corner();
    }
}

/// Whether the full panel is the one shown (what the readings of the sensors wait for).
pub(super) fn is_medium() -> bool {
    toggles() == MEDIUM && (shows(Part::Cpu) || shows(Part::Gpu))
}

/// F9: the full panel, or off.
pub fn toggle() {
    switch(MEDIUM);
}

/// F3: the small panel (the rate, the frame time and the 1 % low), or off.
pub fn toggle_small() {
    switch(SMALL);
}

/// Count each actual, successful Present, including frames from the FG pacer.
pub(crate) fn presented(generated: bool) {
    PRESENTS[usize::from(generated)].fetch_add(1, Ordering::Relaxed);
}

/// Count extra frames reported by a proxy after a successful Present.
pub(crate) fn presented_generated(count: u32) {
    PRESENTS[1].fetch_add(u64::from(count), Ordering::Relaxed);
}

struct Sampler {
    last: Instant,
    history: VecDeque<f32>,
    /// The last minute of frame times, for the 1 % low.
    minute: VecDeque<f32>,
    minute_ms: f64,
    samples: VecDeque<Sample>,
    frames: u64,
    hardware: Hardware,
}

#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    native: u64,
    output: [u64; 2],
}

struct Rates {
    native: f64,
    ms: f64,
    with_fg: Option<f64>,
}

impl Sample {
    fn since(self, first: Self) -> Option<Rates> {
        let elapsed = self.at.checked_duration_since(first.at)?.as_secs_f64();
        let native = self.native.checked_sub(first.native)?;
        if native == 0 || elapsed == 0.0 {
            return None;
        }
        let base = self.output[0].saturating_sub(first.output[0]);
        let generated = self.output[1].saturating_sub(first.output[1]);
        Some(Rates {
            native: native as f64 / elapsed,
            ms: elapsed * 1000.0 / native as f64,
            with_fg: (generated > 0).then(|| (base + generated) as f64 / elapsed),
        })
    }
}

struct PanelFrame {
    generation: u64,
    sample: Sample,
}

/// Records a frame without waiting for the system queries or the HUD to be painted.
pub(crate) fn frame() {
    let presents = || PRESENTS.each_ref().map(|n| n.load(Ordering::Relaxed));
    crate::frame_trace::sample(presents);
    let generation = PANEL_GENERATION.load(Ordering::Acquire);
    if toggles() == OFF {
        return;
    }
    let sample = Sample {
        at: Instant::now(),
        native: NATIVE_FRAMES.fetch_add(1, Ordering::Relaxed) + 1,
        output: presents(),
    };
    let sender = PANEL_SENDER.get_or_init(|| {
        let (sender, frames) = std::sync::mpsc::sync_channel(256);
        let worker = std::thread::Builder::new().name("lx-performance-panel".into()).spawn(move || {
            while let Ok(frame) = frames.recv() {
                take_panel_frame(frame);
            }
        });
        match worker {
            Ok(_) => Some(sender),
            Err(error) => {
                tracing::warn!(%error, "performance panel worker failed to start");
                None
            }
        }
    });
    if let Some(sender) = sender {
        let _ = sender.try_send(PanelFrame { generation, sample });
    }
}

fn take_panel_frame(frame: PanelFrame) {
    let mut sampler = SAMPLER.lock().unwrap_or_else(|error| error.into_inner());
    let size = TOGGLES.load(Ordering::Acquire);
    if size == OFF || size == UNREAD || frame.generation != PANEL_GENERATION.load(Ordering::Acquire) {
        return;
    }
    let sample = frame.sample;
    let now = sample.at;
    let state = sampler.get_or_insert_with(|| Sampler {
        last: now,
        history: VecDeque::with_capacity(HISTORY),
        minute: VecDeque::new(),
        minute_ms: 0.0,
        samples: VecDeque::with_capacity(5),
        frames: 0,
        hardware: Hardware::read(),
    });
    if sample.native <= state.frames {
        return;
    }
    // A full queue can omit intervals, but the total frame count stays exact.
    if state.frames != 0 && sample.native == state.frames + 1 {
        if state.history.len() == HISTORY {
            state.history.pop_front();
        }
        let ms = now.duration_since(state.last).as_secs_f32() * 1000.0;
        state.history.push_back(ms);
        push_frame_time(&mut state.minute, &mut state.minute_ms, ms);
    }
    state.frames = sample.native;
    state.last = now;
    if state.samples.back().is_some_and(|s| now.duration_since(s.at) < REFRESH) {
        return;
    }
    if state.samples.len() == 5 {
        state.samples.pop_front();
    }
    state.samples.push_back(sample);
    let rates = state.samples.front().and_then(|first| sample.since(*first));
    let panel = if size == SMALL { state.small(rates) } else { state.panel(rates) };
    super::show_in_corner(panel);
}

fn push_frame_time(times: &mut VecDeque<f32>, total: &mut f64, ms: f32) {
    times.push_back(ms);
    *total += f64::from(ms);
    while *total > f64::from(MINUTE_MS) && times.len() > 1 {
        *total -= f64::from(times.pop_front().expect("at least two frame times"));
    }
}

#[cfg(test)]
#[test]
fn frame_time_window_uses_the_same_sixty_second_boundary_without_recounting() {
    let mut times = VecDeque::new();
    let mut total = 0.0;
    for sample in [10_000.0, 40_000.0, 10_000.0] {
        push_frame_time(&mut times, &mut total, sample);
    }
    assert_eq!(total, 60_000.0);
    assert_eq!(times.len(), 3);
    push_frame_time(&mut times, &mut total, 20_000.0);
    assert_eq!(times.iter().copied().collect::<Vec<_>>(), [10_000.0, 20_000.0]);
    assert_eq!(total, 30_000.0);
    push_frame_time(&mut times, &mut total, 80_000.0);
    assert_eq!(times.iter().copied().collect::<Vec<_>>(), [80_000.0]);
    assert_eq!(total, 80_000.0);
}

struct Hardware {
    label: String,
    installed_ram: Option<u64>,
    dedicated_vram: Option<u64>,
}

impl Hardware {
    fn read() -> Self {
        use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
        let mut kib = 0;
        // SAFETY: a plain query with one initialized output value.
        let known = unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 && kib > 0;
        let installed_ram = known.then(|| kib.saturating_mul(1024))
            .or_else(|| crate::host::memory_status().map(|m| m.ullTotalPhys));
        let (gpu, dedicated_vram) = crate::host::host().and_then(|host| host.adapter_info())
            .unwrap_or_else(|| ("GPU N/D".into(), 0));
        let ram = installed_ram.map_or("RAM N/D".into(), |bytes| format!("{:.0} GB", gib(bytes)));
        let label = format!(
            "{} / {} / {ram}",
            compact_name(&cpu_name(), 17),
            compact_name(&gpu, COLUMNS.saturating_sub(23 + width(&ram))),
        );
        Self { label, installed_ram, dedicated_vram: (dedicated_vram != 0).then_some(dedicated_vram) }
    }
}

fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            let mut raw = [0u8; 48];
            for (index, leaf) in (0x8000_0002..=0x8000_0004).enumerate() {
                let info = __cpuid(leaf);
                let words = [info.eax, info.ebx, info.ecx, info.edx];
                for (dst, word) in raw[index * 16..][..16].chunks_exact_mut(4).zip(words) {
                    dst.copy_from_slice(&word.to_le_bytes());
                }
            }
            return String::from_utf8_lossy(&raw).trim_matches(|c: char| c.is_whitespace() || c == '\0').into();
        }
    }
    "CPU N/D".into()
}

fn compact_name(original: &str, limit: u16) -> String {
    let name = original.replace("(R)", "").replace("(TM)", "").to_ascii_uppercase();
    let name = ["AMD RADEON ", "AMD ", "NVIDIA GEFORCE ", "INTEL "].into_iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(&name);
    name.chars().filter(char::is_ascii).take(limit.into()).collect::<String>().trim_end().into()
}

fn width(text: &str) -> u16 {
    larp_core::i18n::display_width(text) as u16
}

fn right(text: String, tone: Tone) -> Span {
    span(COLUMNS.saturating_sub(width(&text)), text, tone)
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

fn decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

fn memory(label: &str, used: Option<u64>, total: Option<u64>) -> String {
    match (used, total) {
        (Some(used), Some(total)) => format!("{label} {} / {:.0} GB", decimal(gib(used)), gib(total)),
        (Some(used), None) => format!("{label} {} GB", decimal(gib(used))),
        _ => format!("{label} N/D"),
    }
}


/// The build a panel names: the product and the version of the installed set (the folder the
/// engine runs from, under `versoes`), else `LX_VERSION`, else the engine's own number.
fn build() -> &'static str {
    static BUILD: OnceLock<String> = OnceLock::new();
    BUILD.get_or_init(|| format!("{} {}", crate::host::product_name(), lx_version())).as_str()
}

/// The release this build was made for: only the last resort (bump it with each release).
/// The version shown comes first from `LX_VERSION`, then from the folder the engine runs from
/// (`versoes\<version>\motores\dxr\...`), so a new installed set names itself.
const RELEASE: &str = match option_env!("LARP_BUILD") {
    Some(version) => version,
    None => "2.0.3.37",
};

/// `versoes\<version>` above the running exe, when the folder's name is a version number.
fn installed_version() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find_map(|dir| {
        let name = dir.file_name()?.to_str()?;
        let parent = dir.parent()?.file_name()?.to_str()?;
        let numbers: Vec<&str> = name.split('.').collect();
        (parent.eq_ignore_ascii_case("versoes")
            && (2..=4).contains(&numbers.len())
            && numbers.iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
        .then(|| name.to_owned())
    })
}

fn lx_version() -> String {
    std::env::var("LX_VERSION")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(installed_version)
        .unwrap_or_else(|| RELEASE.to_owned())
}

/// A frame time as the rate it makes and itself: "<rate> FPS <time> MS".
fn rate_and_time(ms: f32) -> String {
    let time = if ms < 99.95 { format!("{ms:.1}") } else { format!("{ms:.0}") };
    format!("{:>3.0} FPS {:>6} MS", 1000.0 / ms.max(0.001), time.replace('.', ","))
}

fn line(label: &str, value: impl Into<String>, tone: Tone) -> Row {
    Row { band: Band::Plain, spans: vec![span(0, label, Tone::Dim), right(value.into(), tone)] }
}

fn size_text(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{} GB", decimal(gib(bytes))) } else { format!("{} MB", bytes >> 20) }
}

const POOL_COLOURS: [[u8; 3]; 8] = [
    [86, 156, 255],
    [255, 146, 72],
    [96, 206, 124],
    [236, 206, 76],
    [184, 124, 255],
    [255, 98, 124],
    [80, 214, 214],
    [244, 124, 206],
];
const FREE: [u8; 3] = [112, 132, 162];
const OTHER: [u8; 3] = [136, 140, 150];
const UNNAMED: [u8; 3] = [84, 92, 110];
const GENERATED: [u8; 3] = [132, 204, 148];
/// A pool with less than this on the card has no row of its own.
const ROW_LEAST: u64 = 64 << 20;

/// The card's memory by the layer's pools: a bar of the pools stacked, largest first, with a mark
/// at the budget; then a row for each pool of [`ROW_LEAST`] or more, the smaller ones in one.
fn pools(rows: &mut Vec<Row>, budget: u64, used: u64) {
    use crate::hostmem::Place;
    let account = crate::hostmem::now();
    let mut parts: Vec<(String, u64, [u8; 3])> = account
        .largest(Place::Card)
        .into_iter()
        .map(|(pool, bytes)| (pool.name().to_owned(), bytes, POOL_COLOURS[pool as usize % POOL_COLOURS.len()]))
        .collect();
    if account.free[Place::Card as usize] > 0 {
        parts.push(("HEAPS LIVRES".into(), account.free[Place::Card as usize], FREE));
    }
    parts.sort_by_key(|part| std::cmp::Reverse(part.1));
    let named = account.total(Place::Card);
    let unnamed = used.saturating_sub(named);
    let scale = budget.max(used).max(named).max(1);
    let share = |bytes: u64| (u128::from(bytes) * u128::from(u16::MAX) / u128::from(scale)) as u16;
    let meter = |parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8| Row {
        band: Band::Meter { parts, mark, thick },
        spans: Vec::new(),
    };
    let stacked = parts.iter().map(|part| (share(part.1), part.2)).chain([(share(unnamed), UNNAMED)]).collect();
    rows.push(meter(stacked, Some(share(budget)), 4));
    if unnamed > 0 {
        let at = parts.iter().position(|part| part.1 < unnamed).unwrap_or(parts.len());
        parts.insert(at, ("SEM NOME".into(), unnamed, UNNAMED));
    }
    let small: u64 = parts.iter().filter(|part| part.1 < ROW_LEAST).map(|part| part.1).sum();
    parts.retain(|part| part.1 >= ROW_LEAST);
    if small > 0 {
        parts.push(("OUTROS".into(), small, OTHER));
    }
    for (name, bytes, colour) in parts {
        let tone = if colour == UNNAMED { Tone::Dim } else { Tone::Rgb(colour) };
        rows.push(Row { band: Band::Plain, spans: vec![span(0, name.to_ascii_uppercase(), tone), right(size_text(bytes), Tone::Value)] });
        rows.push(meter(vec![(share(bytes), colour)], None, 2));
    }
}

impl Sampler {
    /// F9's panel: the frame rate and times, the processor and the card, what the picture is
    /// drawn with, and the memory by pools.
    fn panel(&self, rates: Option<Rates>) -> Panel {
        let before = shows(Part::Cost).then(Instant::now);
        let loading = crate::pipeline::holding_input();
        let rates = rates.filter(|_| !loading);
        let native = rates.as_ref().map_or("--".into(), |rates| decimal(rates.native));
        let ms = rates.as_ref().map_or("-- MS".into(), |rates| format!("{} MS", decimal(rates.ms)));
        let with_fg = rates.as_ref().and_then(|rates| rates.with_fg);
        let fg_number = with_fg.map_or("--".into(), decimal);
        let fg_label = if with_fg.is_some() {
            if crate::xefg::takes_over() { "FPS COM XESS" } else { "FPS DE SAIDA COM FG" }
        } else if crate::xefg::takes_over() {
            if crate::xefg::presents() { "XESS AGUARDANDO" } else { "XESS INDISPONIVEL" }
        } else if crate::dlssfg::requested() {
            "FG AGUARDANDO"
        } else {
            "FG OFF"
        };
        let show_rate = shows(Part::Rate);
        let mut heading = vec![span(0, build(), ACCENT)];
        if show_rate {
            heading.push(right(ms, Tone::Dim));
        }
        let mut rows = vec![Row { band: Band::Plain, spans: heading }];
        if show_rate || shows(Part::Specs) || shows(Part::Graphs) {
            rows.push(Row { band: Band::Rule, spans: Vec::new() });
        }
        if shows(Part::Specs) {
            rows.push(Row { band: Band::Plain, spans: vec![span(0, &self.hardware.label, Tone::Dim)] });
        }
        if show_rate {
            rows.push(Row {
                band: Band::Metrics,
                spans: vec![span(0, native, Tone::Heading), span(RIGHT_METRIC, fg_number, Tone::Rgb(GENERATED))],
            });
            rows.push(Row {
                band: Band::Plain,
                spans: vec![span(0, if loading { "CARREGANDO" } else { "FPS NATIVOS" }, Tone::Dim), span(RIGHT_METRIC, fg_label, Tone::Dim)],
            });
        }
        if shows(Part::Graphs) {
            let bars = self.history.iter().map(|ms| (((ms / 66.7).clamp(0.0, 1.0) * 255.0) as u8, ACCENT)).collect();
            rows.push(Row { band: Band::Bars(bars), spans: Vec::new() });
        }
        if show_rate {
            // The slowest hundredth and thousandth of the last minute's frames, and the longest.
            if let Some([one, tenth, longest]) = frame_lows(self.minute.iter().copied()) {
                rows.push(line("1% BAIXO", rate_and_time(one), Tone::Value));
                rows.push(line("0,1% BAIXO", rate_and_time(tenth), Tone::Value));
                rows.push(line("MAIS LONGO", rate_and_time(longest), Tone::Dim));
            } else {
                for label in ["1% BAIXO", "0,1% BAIXO", "MAIS LONGO"] {
                    rows.push(line(label, "-", Tone::Dim));
                }
            }
        }
        // The processor and the card, as a hardware monitor shows them.
        if shows(Part::Cpu) || shows(Part::Gpu) {
            let reading = super::sensors::latest().unwrap_or_default();
            let joined = |parts: &[Option<String>]| {
                let parts: Vec<&str> = parts.iter().flatten().map(String::as_str).collect();
                (!parts.is_empty()).then(|| parts.join("  "))
            };
            let percent = |v: Option<f32>| v.map(|v| format!("{v:.0}%"));
            let clock = |v: Option<f32>| v.map(|v| if v >= 1000.0 { format!("{} GHZ", format!("{:.2}", v / 1000.0).replace('.', ",")) } else { format!("{v:.0} MHZ") });
            let mut hardware = Vec::new();
            if shows(Part::Cpu) {
                if let Some(cpu) = joined(&[percent(reading.cpu), clock(reading.cpu_mhz)]) {
                    hardware.push(line("CPU", cpu, Tone::Value));
                }
                if let Some(core) = reading.cpu_core {
                    hardware.push(line("NUCLEO MAIS USADO", format!("{core:.0}%"), if core >= 95.0 { Tone::Fixed } else { Tone::Value }));
                }
                if let Some(game) = reading.cpu_game {
                    hardware.push(line("JOGO", format!("{game:.0}%"), Tone::Value));
                }
                if let Some(thread) = reading.cpu_thread {
                    let tone = if thread >= 95.0 { Tone::Fixed } else { Tone::Value };
                    hardware.push(line("THREAD MAIS OCUPADA", format!("{thread:.0}%"), tone));
                }
            }
            if shows(Part::Gpu) {
                let celsius = reading.gpu_celsius.map(|c| format!("{c:.0} C"));
                if let Some(gpu) = joined(&[percent(reading.gpu), clock(reading.gpu_mhz), celsius]) {
                    hardware.push(line("GPU", gpu, if reading.gpu_hot { Tone::Fixed } else { Tone::Value }));
                }
                if let Some(clock) = clock(reading.vram_mhz) {
                    hardware.push(line("CLOCK DA VRAM", clock, Tone::Value));
                }
                if let Some(rpm) = reading.fan_rpm {
                    hardware.push(line("VENTOINHA", format!("{rpm} RPM"), Tone::Value));
                }
                if let Some(power) = percent(reading.power) {
                    hardware.push(line("ENERGIA", power, Tone::Value));
                }
            }
            if !hardware.is_empty() {
                rows.push(Row { band: Band::Rule, spans: Vec::new() });
                rows.append(&mut hardware);
            }
        }
        // What the picture is drawn with.
        let upscaler = match crate::dlssfg::running() {
            Some(crate::dlssfg::Generator::Fsr) => "FSR + FG",
            Some(_) => "DLSS + FG",
            None if crate::xefg::takes_over() => "XESS + FG",
            None if crate::dlss::on() => "DLSS",
            None if larp_core::TITLE_SCENE_NATIVE.load(Ordering::Relaxed) => "DESLIGADO",
            None => "DO JOGO",
        };
        if shows(Part::Picture) || shows(Part::Memory) || shows(Part::Pipelines) {
            rows.push(Row { band: Band::Rule, spans: Vec::new() });
        }
        if shows(Part::Picture) {
            rows.push(line("UPSCALER", upscaler, Tone::Value));
        }
        // Memory: the PC's and the card's.
        if shows(Part::Memory) {
            let installed = self.hardware.installed_ram;
            let used_ram = crate::host::memory_status().map(|m| m.ullTotalPhys.saturating_sub(m.ullAvailPhys));
            let game = crate::host::private_resident();
            if let (Some(installed), Some(used)) = (installed, used_ram) {
                let tone = if used * 10 > installed * 9 { Tone::Fixed } else { Tone::Value };
                rows.push(line(
                    "RAM",
                    format!("{} / {} / {:.0} GB", decimal(gib(game)), decimal(gib(used)), gib(installed)),
                    tone,
                ));
            }
            rows.push(line("COMMIT", format!("{} GB", decimal(gib(crate::host::private_bytes()))), Tone::Value));
            if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
                let over = |group: [u64; 4]| if group[1] > group[0] { Tone::Fixed } else { Tone::Value };
                let [budget, used, ..] = g[0];
                if budget == 0 {
                    rows.push(line("VRAM", format!("{} GiB", decimal(gib(used))), Tone::Value));
                } else {
                    rows.push(line(
                        "VRAM",
                        format!("{} / {} GiB", decimal(gib(used)), decimal(gib(budget))),
                        over(g[0]),
                    ));
                    if let Some(figures) = crate::cardmem::figures() {
                        let target = figures.target();
                        let tone = if used > target { Tone::Fixed } else { Tone::Value };
                        rows.push(line("META DE VRAM", format!("{} GiB", decimal(gib(target))), tone));
                    }
                    let remaining = (i128::from(budget) - i128::from(used)) >> 20;
                    rows.push(line("MARGEM DO SISTEMA", format!("{remaining} MiB"), over(g[0])));
                }
                pools(&mut rows, g[0][0], g[0][1]);
                if g[1][1] >= 1 << 29 {
                    rows.push(line("COMPARTILHADA", format!("{} / {} GB", decimal(gib(g[1][1])), decimal(gib(g[1][0]))), over(g[1])));
                }
            }
        }
        // Host pipelines made and loaded so far, and those being made now.
        if shows(Part::Pipelines) {
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            rows.push(line("PIPELINES", format!("{}", made + loaded), Tone::Value));
            if waiting > 0 {
                let queued = waiting.saturating_sub(making);
                rows.push(line("COMPILANDO", format!("{making} AGORA, {queued} NA FILA"), Tone::Fixed));
            }
        }
        if let Some(before) = before {
            let elapsed = before.elapsed().as_micros();
            rows.push(line("PREPARO DO PAINEL", format!("{elapsed} µS"), Tone::Dim));
        }
        Panel { columns: COLUMNS, rows }
    }

    /// F3's panel, one row in Clancy's order: the rate (and the rate frame generation presents at),
    /// the frame time, the 1 % low of the last minute, then the build.
    fn small(&self, rates: Option<Rates>) -> Panel {
        let loading = crate::pipeline::holding_input();
        let rates = rates.filter(|_| !loading);
        let mut spans = Vec::new();
        let mut column = 0u16;
        let mut push = |text: String, tone: Tone, gap: u16| {
            let at = column;
            column += width(&text) + gap;
            spans.push(span(at, text, tone));
        };
        if loading {
            push("CARREGANDO".into(), Tone::Dim, 2);
        } else if let Some(rates) = &rates {
            push(format!("{:.0}", rates.native), Tone::Value, 1);
            push("FPS".into(), Tone::Dim, if rates.with_fg.is_some() { 1 } else { 3 });
            if let Some(shown) = rates.with_fg {
                push("FG".into(), Tone::Dim, 1);
                push(format!("{shown:.0}"), Tone::Rgb(GENERATED), 3);
            }
            if shows(Part::SmallDetail) {
                push(decimal(rates.ms), Tone::Value, 1);
                push("MS".into(), Tone::Dim, 1);
                if let Some([one, ..]) = frame_lows(self.minute.iter().copied()) {
                    push("1%".into(), Tone::Dim, 1);
                    push(format!("{:.0}", 1000.0 / one.max(0.001)), Tone::Value, 2);
                }
            }
        } else {
            push("-- FPS".into(), Tone::Dim, 2);
        }
        push(build().to_owned(), Tone::Dim, 0);
        Panel { columns: column.max(8), rows: vec![Row { band: Band::Plain, spans }] }
    }
}

/// Frame times (ms) of the slowest hundredth and thousandth of the frames and the longest:
/// the first two as the mean of those frames' times. `None` under 100 frames.
fn frame_lows(times: impl ExactSizeIterator<Item = f32>) -> Option<[f32; 3]> {
    let count = times.len();
    if count < 100 {
        return None;
    }
    let mut samples: Vec<_> = times.collect();
    let one = count.div_ceil(100);
    let tenth = count.div_ceil(1000);
    let descending = |a: &f32, b: &f32| b.total_cmp(a);
    samples.select_nth_unstable_by(one - 1, descending);
    let tail = &mut samples[..one];
    tail.sort_unstable_by(descending);
    Some([tail.iter().sum::<f32>() / one as f32, tail[..tenth].iter().sum::<f32>() / tenth as f32, tail[0]])
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f3_reports_measured_generated_rate_without_multiplying_native_frames() {
        let start = Sample { at: Instant::now(), native: 10, output: [10, 0] };
        let end = Sample { at: start.at + Duration::from_secs(1), native: 40, output: [39, 22] };
        let rates = end.since(start).unwrap();
        assert_eq!(rates.native, 30.0);
        assert_eq!(rates.with_fg, Some(51.0));
        let quiet = Sample { output: [39, 0], ..end };
        assert_eq!(quiet.since(start).unwrap().with_fg, None);
        assert!(start.since(start).is_none());
    }

    #[test]
    fn the_one_percent_low_is_the_mean_of_the_slowest_hundredth() {
        assert!(frame_lows((0..99).map(|_| 16.0).collect::<Vec<f32>>().into_iter()).is_none());
        let mut times = vec![10.0f32; 198];
        times.extend([40.0, 60.0]);
        let [one, tenth, longest] = frame_lows(times.into_iter()).unwrap();
        assert_eq!(one, 50.0);
        assert_eq!(tenth, 60.0);
        assert_eq!(longest, 60.0);
    }
}
