//! What a hardware monitor shows beside the frame rate, for the performance panel at its medium
//! size: the processor's load (all of it, its busiest logical processor, the game's share) and
//! clock, and the graphics card's load, clock, memory clock, temperature, fan and power draw.
//!
//! Read twice a second on a thread of its own, and only while the panel shows at that size, from
//! the system alone, with no vendor library:
//! - the performance counters (`pdh.dll`), named in English so that they are found whatever the
//!   system's language: the logical processors' load, the processor's clock, and the load of each
//!   engine of the card by process, summed by engine (the card's load is its busiest engine's, as
//!   the Task Manager counts it);
//! - the graphics kernel's figures of the adapter and of its first engine
//!   (`D3DKMTQueryAdapterInfo`, the adapter's and the engine's performance data): clocks,
//!   temperature, fan, power. The driver fills what it has; a figure it leaves at zero is not
//!   shown (the fan's is, at zero, where the driver gives the fan's top speed: a fan that stops at
//!   low load);
//! - the game's processor time (`GetProcessTimes`).
//!
//! The panel takes the latest reading without waiting for the thread ([`latest`]). Hidden, or at
//! the small size, the thread only looks at the panel's size twice a second.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One reading. A figure the system did not give is `None`.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Reading {
    /// The load of all the logical processors, in percent.
    pub cpu: Option<f32>,
    /// The busiest logical processor's load, in percent.
    pub cpu_core: Option<f32>,
    /// The game's share of all the logical processors, in percent.
    pub cpu_game: Option<f32>,
    /// Highest processor share among this process's threads, on the scale of one core.
    pub cpu_thread: Option<f32>,
    /// The processor's clock, in MHz.
    pub cpu_mhz: Option<f32>,
    /// The card's load (its busiest engine, every process), in percent.
    pub gpu: Option<f32>,
    /// The card's first engine's clock, in MHz.
    pub gpu_mhz: Option<f32>,
    /// The card's memory clock, in MHz.
    pub vram_mhz: Option<f32>,
    /// The card's temperature, in degrees Celsius.
    pub gpu_celsius: Option<f32>,
    /// Whether the temperature is at or above the card's warning point.
    pub gpu_hot: bool,
    /// The card's fan, in turns a minute.
    pub fan_rpm: Option<u32>,
    /// The card's power draw as a share of its limit, in percent.
    pub power: Option<f32>,
}

/// The processor's and the card's names, short (`i5-13600KF`, `RX 7800 XT`), for the panel's
/// line under the build: the processor's from the registry (`ProcessorNameString` of the first
/// processor), the card's from its driver. Asked once.
pub(super) fn hardware() -> (String, String) {
    static NAMES: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            let gpu = crate::host::host().and_then(|h| h.adapter_info()).map(|(n, _)| short_gpu(&n)).unwrap_or_default();
            (cpu_name().map(|n| short_cpu(&n)).unwrap_or_default(), gpu)
        })
        .clone()
}

fn cpu_name() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), wide("ProcessorNameString"));
    let mut buf = [0u16; 128];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: terminated names, a buffer of `size` bytes.
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    } == 0;
    ok.then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]))
}

/// Words a processor's or a card's name carries that the panel leaves out.
fn without(name: &str, words: &[&str]) -> String {
    let mut s = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "").replace("(r)", "");
    if let Some(at) = s.find(" @ ") {
        s.truncate(at);
    }
    let kept: Vec<&str> = s
        .split_whitespace()
        .filter(|w| !words.iter().any(|x| x.eq_ignore_ascii_case(w)))
        .filter(|w| !(w.ends_with("-Core") || w.ends_with("th") && w[..w.len() - 2].parse::<u32>().is_ok()))
        .collect();
    kept.join(" ")
}

fn short_cpu(name: &str) -> String {
    let s = without(name, &["Intel", "AMD", "Core", "Gen", "CPU", "Processor", "with", "Radeon", "Graphics"]);
    if s.is_empty() { name.trim().to_owned() } else { s }
}

fn short_gpu(name: &str) -> String {
    let s = without(name, &["AMD", "NVIDIA", "GeForce", "Radeon", "Intel", "GPU", "Graphics"]);
    if s.is_empty() { name.trim().to_owned() } else { s }
}

#[cfg(test)]
#[test]
fn hardware_names_are_short() {
    assert_eq!(short_cpu("13th Gen Intel(R) Core(TM) i5-13600KF"), "i5-13600KF");
    assert_eq!(short_cpu("AMD Ryzen 7 5700X 8-Core Processor"), "Ryzen 7 5700X");
    assert_eq!(short_cpu("AMD Ryzen 5 5600G with Radeon Graphics"), "Ryzen 5 5600G");
    assert_eq!(short_cpu("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"), "i7-8700K");
    assert_eq!(short_gpu("AMD Radeon RX 7800 XT"), "RX 7800 XT");
    assert_eq!(short_gpu("NVIDIA GeForce RTX 3060 Laptop GPU"), "RTX 3060 Laptop");
    assert_eq!(short_gpu("Intel(R) Arc(TM) A770 Graphics"), "Arc A770");
    assert_eq!(short_gpu("Microsoft Basic Render Driver"), "Microsoft Basic Render Driver");
}

/// How often a reading is made while the panel shows at the medium size.
const EVERY: Duration = Duration::from_millis(500);
/// How often the counters are made anew, so that the card's engines of processes started since
/// are counted.
const COUNTERS_FOR: Duration = Duration::from_secs(20);

static LATEST: Mutex<Option<Reading>> = Mutex::new(None);

/// The latest reading, if there is one; starts the reading thread the first time.
pub(super) fn latest() -> Option<Reading> {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("lx-sensors".into()).spawn(run);
    });
    LATEST.try_lock().ok().and_then(|r| *r)
}

fn run() {
    let mut counters: Option<(Counters, Instant)> = None;
    let mut game = GameTimes::default();
    let mut threads = ThreadTimes::default();
    let mut card: Option<Card> = None;
    let mut card_tried = false;
    loop {
        std::thread::sleep(EVERY);
        if !super::perf::is_medium() {
            // Nothing kept while the panel does not ask: the counters and the adapter let go.
            counters = None;
            card = None;
            card_tried = false;
            game = GameTimes::default();
            threads = ThreadTimes::default();
            *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = None;
            continue;
        }
        if !card_tried && let Some(luid) = crate::host::host().and_then(|h| h.adapter_luid()) {
            card = Card::open(luid);
            card_tried = true;
        }
        let luid = card.as_ref().map(|c| c.luid);
        let mut reading = Reading::default();
        if let Some((c, _)) = &counters {
            c.read(luid, &mut reading);
        }
        if counters.as_ref().is_none_or(|(_, made)| made.elapsed() >= COUNTERS_FOR) {
            // A new set, read once now so that its rates have a start; it is read from the next
            // reading on, the old one until then.
            counters = Counters::new().map(|c| (c, Instant::now()));
        }
        reading.cpu_game = game.share();
        reading.cpu_thread = threads.busiest();
        if let Some(card) = &card {
            card.read(&mut reading);
        }
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(reading);
    }
}

type ThreadCpu = (u32, u64, u64);

#[derive(Default)]
struct ThreadTimes {
    before: Option<(Instant, Vec<ThreadCpu>)>,
    percent: Option<f32>,
}

impl ThreadTimes {
    fn busiest(&mut self) -> Option<f32> {
        let sampled = Instant::now();
        if self.before.as_ref().is_some_and(|(previous, _)| sampled.duration_since(*previous) < Duration::from_secs(1)) {
            return self.percent;
        }
        let current = read_thread_times()?;
        self.percent = self.before.replace((sampled, current)).and_then(|(time, before)| {
            let (_, after) = self.before.as_ref()?;
            thread_share(&before, after, sampled.duration_since(time))
        });
        self.percent
    }
}

fn thread_share(before: &[ThreadCpu], after: &[ThreadCpu], elapsed: Duration) -> Option<f32> {
    let wall = elapsed.as_nanos() as f64 / 100.0;
    if wall == 0.0 {
        return None;
    }
    let ticks = after.iter().filter_map(|&(id, born, cpu)| {
        let index = before.binary_search_by_key(&(id, born), |&(id, born, _)| (id, born)).ok()?;
        cpu.checked_sub(before[index].2)
    }).max()?;
    Some((ticks as f64 * 100.0 / wall).min(100.0) as f32)
}

fn read_thread_times() -> Option<Vec<ThreadCpu>> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, GetProcessIdOfThread, GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    let mut out = Vec::new();
    // SAFETY: the queries use initialized storage, and we close each handle.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let pid = GetCurrentProcessId();
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                    let (mut born, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
                    if GetProcessIdOfThread(thread) == pid
                        && GetThreadTimes(thread, &mut born, &mut exited, &mut kernel, &mut user) != 0
                    {
                        out.push((entry.th32ThreadID, ticks(born), ticks(kernel) + ticks(user)));
                    }
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out.sort_unstable_by_key(|&(id, born, _)| (id, born));
    Some(out)
}

#[cfg(test)]
#[test]
fn busiest_thread_matches_start_time_and_one_core() {
    let before = [(9, 100, 5_000_000), (11, 100, 0)];
    let after = [(9, 100, 12_500_000), (11, 101, 80_000_000)];
    assert_eq!(thread_share(&before, &after, Duration::from_secs(1)), Some(75.0));
    assert_eq!(thread_share(&before, &after[1..], Duration::from_secs(1)), None);
}

/// The game's processor time between readings, as a share of every logical processor's.
#[derive(Default)]
struct GameTimes {
    last: Option<(Instant, u64)>,
}

impl GameTimes {
    fn share(&mut self) -> Option<f32> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{
            ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes,
        };
        let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        // SAFETY: our own process; four writable FILETIMEs.
        let ok = unsafe {
            GetProcessTimes(GetCurrentProcess(), &mut t[0], &mut t[1], &mut t[2], &mut t[3]) != 0
        };
        if !ok {
            return None;
        }
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        // Kernel and user time, in 100 ns ticks.
        let busy = ticks(t[2]) + ticks(t[3]);
        let now = Instant::now();
        let last = self.last.replace((now, busy));
        // SAFETY: a plain query.
        let processors = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1);
        let (then, before) = last?;
        let wall = now.duration_since(then).as_nanos() as f64 / 100.0;
        (wall > 0.0).then(|| {
            (busy.saturating_sub(before) as f64 / (wall * f64::from(processors)) * 100.0).clamp(0.0, 100.0) as f32
        })
    }
}

/// `PDH_FMT_NOCAP100`: a percentage may go over 100 (the clock's share above its nominal, an
/// engine's load summed over processes).
const NOCAP100: u32 = 0x8000;

/// The performance counters of a reading.
struct Counters {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    /// Each logical processor's load, and `_Total`.
    processors: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
    /// The processor's clock as a share of its nominal clock, and the nominal clock (MHz).
    performance: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
    nominal: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
    /// Each engine of each card, by process.
    engines: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
}

// SAFETY: the handles are only used by the reading thread, one call at a time.
unsafe impl Send for Counters {}

impl Counters {
    fn new() -> Option<Counters> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCollectQueryData, PdhOpenQueryW};
        let mut query = std::ptr::null_mut();
        // SAFETY: a query of our own on this machine.
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
            return None;
        }
        let add = |path: &str| {
            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let mut counter = std::ptr::null_mut();
            // SAFETY: an open query, a terminated path.
            (unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) } == 0).then_some(counter)
        };
        let null = std::ptr::null_mut;
        let counters = Counters {
            query,
            processors: add(r"\Processor(*)\% Processor Time").unwrap_or_else(null),
            performance: add(r"\Processor Information(_Total)\% Processor Performance").unwrap_or_else(null),
            nominal: add(r"\Processor Information(_Total)\Processor Frequency").unwrap_or_else(null),
            engines: add(r"\GPU Engine(*)\Utilization Percentage").unwrap_or_else(null),
        };
        // SAFETY: an open query; the first collection is the rates' start.
        unsafe { PdhCollectQueryData(query) };
        Some(counters)
    }

    fn read(&self, luid: Option<(u32, i32)>, reading: &mut Reading) {
        use windows_sys::Win32::System::Performance::PdhCollectQueryData;
        // SAFETY: an open query.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return;
        }
        let processors = array(self.processors);
        reading.cpu = processors.iter().find(|(n, _)| n == "_Total").map(|p| p.1 as f32);
        reading.cpu_core = processors
            .iter()
            .filter(|(n, _)| n != "_Total")
            .map(|p| p.1 as f32)
            .fold(None, |m: Option<f32>, v| Some(m.map_or(v, |m| m.max(v))));
        if let (Some(share), Some(mhz)) = (value(self.performance), value(self.nominal)) {
            reading.cpu_mhz = (mhz > 0.0).then(|| (share * mhz / 100.0) as f32);
        }
        reading.gpu = card_load(&array(self.engines), luid).map(|v| v.min(100.0) as f32);
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: our open query, closed once; its counters go with it.
        unsafe { windows_sys::Win32::System::Performance::PdhCloseQuery(self.query) };
    }
}

/// A counter's one value, as a double.
fn value(counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER) -> Option<f64> {
    use windows_sys::Win32::System::Performance::{PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhGetFormattedCounterValue};
    if counter.is_null() {
        return None;
    }
    let mut v = PDH_FMT_COUNTERVALUE::default();
    // SAFETY: a counter of an open, collected query; a writable value.
    let ok = unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE | NOCAP100, std::ptr::null_mut(), &mut v) } == 0;
    // SAFETY: asked as a double (any bits are a double).
    (ok && v.CStatus == 0).then_some(unsafe { v.Anonymous.doubleValue })
}

/// A wildcard counter's values by instance, as doubles (an instance without a valid value left
/// out).
fn array(counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER) -> Vec<(String, f64)> {
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA, PdhGetFormattedCounterArrayW,
    };
    if counter.is_null() {
        return Vec::new();
    }
    let (mut bytes, mut count) = (0u32, 0u32);
    // SAFETY: the size asked first, with no buffer.
    let first = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE | NOCAP100, &mut bytes, &mut count, std::ptr::null_mut())
    };
    if first != PDH_MORE_DATA || bytes == 0 {
        return Vec::new();
    }
    // The items, then the names they point to, in one buffer of the size asked (as u64s, for the
    // items' alignment).
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
    let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: a buffer of at least `bytes` bytes, aligned for the items.
    let ok = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE | NOCAP100, &mut bytes, &mut count, items) } == 0;
    if !ok {
        return Vec::new();
    }
    (0..count as usize)
        .filter_map(|i| {
            // SAFETY: `count` items filled in the buffer; each name a terminated string in it.
            unsafe {
                let item = &*items.add(i);
                if item.FmtValue.CStatus != 0 || item.szName.is_null() {
                    return None;
                }
                let len = (0..).take_while(|&k| *item.szName.add(k) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len));
                Some((name, item.FmtValue.Anonymous.doubleValue))
            }
        })
        .collect()
}

/// The card's load from the engines' loads by process (instances named
/// `pid_<n>_luid_0x<high>_0x<low>_phys_<n>_eng_<n>_engtype_<kind>`): each engine's summed over
/// the processes, and the busiest engine's. Only the engines of the card with `luid` (high, low)
/// where it is known.
fn card_load(engines: &[(String, f64)], luid: Option<(u32, i32)>) -> Option<f64> {
    let ours = luid.map(|(low, high)| format!("luid_0x{:08x}_0x{:08x}_", high as u32, low));
    let mut by_engine: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    for (name, load) in engines {
        let Some(at) = name.find("luid_") else { continue };
        let engine = &name[at..];
        if let Some(ours) = &ours
            && !engine.to_ascii_lowercase().starts_with(ours.as_str())
        {
            continue;
        }
        *by_engine.entry(engine).or_default() += load;
    }
    by_engine.into_values().reduce(f64::max)
}

/// The card as the graphics kernel names it, for its adapter's and engine's figures.
struct Card {
    adapter: u32,
    /// The adapter's LUID (low part, high part).
    luid: (u32, i32),
    /// The fan's top speed and the warning temperature (tenths of a degree), 0 where not given.
    max_fan: u32,
    warning: u32,
}

impl Card {
    fn open(luid: (u32, i32)) -> Option<Card> {
        use windows_sys::Wdk::Graphics::Direct3D::{
            D3DKMT_ADAPTER_PERFDATACAPS, D3DKMT_OPENADAPTERFROMLUID, D3DKMTOpenAdapterFromLuid,
            KMTQAITYPE_ADAPTERPERFDATA_CAPS,
        };
        let mut open = D3DKMT_OPENADAPTERFROMLUID::default();
        open.AdapterLuid.LowPart = luid.0;
        open.AdapterLuid.HighPart = luid.1;
        // SAFETY: a writable request.
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } != 0 {
            return None;
        }
        let mut card = Card { adapter: open.hAdapter, luid, max_fan: 0, warning: 0 };
        let mut caps = D3DKMT_ADAPTER_PERFDATACAPS::default();
        if card.query(KMTQAITYPE_ADAPTERPERFDATA_CAPS, &mut caps) {
            card.max_fan = caps.MaxFanRPM;
            card.warning = caps.TemperatureWarning;
        }
        Some(card)
    }

    /// Asks the adapter for `what` into `into`.
    fn query<T>(&self, what: windows_sys::Wdk::Graphics::Direct3D::KMTQUERYADAPTERINFOTYPE, into: &mut T) -> bool {
        use windows_sys::Wdk::Graphics::Direct3D::{D3DKMT_QUERYADAPTERINFO, D3DKMTQueryAdapterInfo};
        let mut ask = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.adapter,
            Type: what,
            pPrivateDriverData: std::ptr::from_mut(into).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        // SAFETY: an open adapter; `into` is the structure `what` fills, of its size.
        unsafe { D3DKMTQueryAdapterInfo(&mut ask) == 0 }
    }

    fn read(&self, reading: &mut Reading) {
        use windows_sys::Wdk::Graphics::Direct3D::{
            D3DKMT_ADAPTER_PERFDATA, D3DKMT_NODE_PERFDATA, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_NODEPERFDATA,
        };
        let mut adapter = D3DKMT_ADAPTER_PERFDATA::default();
        if self.query(KMTQAITYPE_ADAPTERPERFDATA, &mut adapter) {
            let some = |v: u64| (v > 0).then_some(v);
            reading.vram_mhz = some(adapter.MemoryFrequency).map(|hz| hz as f32 / 1e6);
            reading.gpu_celsius = some(u64::from(adapter.Temperature)).map(|t| t as f32 / 10.0);
            reading.gpu_hot = self.warning > 0 && adapter.Temperature >= self.warning;
            reading.fan_rpm = (adapter.FanRPM > 0 || self.max_fan > 0).then_some(adapter.FanRPM);
            reading.power = some(u64::from(adapter.Power)).map(|p| p as f32 / 10.0);
        }
        let mut node = D3DKMT_NODE_PERFDATA::default();
        if self.query(KMTQAITYPE_NODEPERFDATA, &mut node) && node.Frequency > 0 {
            reading.gpu_mhz = Some(node.Frequency as f32 / 1e6);
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        use windows_sys::Wdk::Graphics::Direct3D::{D3DKMT_CLOSEADAPTER, D3DKMTCloseAdapter};
        // SAFETY: our open adapter, closed once.
        unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.adapter }) };
    }
}

#[cfg(test)]
mod tests {
    use super::card_load;

    fn engines() -> Vec<(String, f64)> {
        [
            ("pid_10_luid_0x00000000_0x0000D1A2_phys_0_eng_0_engtype_3D", 60.0),
            ("pid_20_luid_0x00000000_0x0000D1A2_phys_0_eng_0_engtype_3D", 25.0),
            ("pid_10_luid_0x00000000_0x0000D1A2_phys_0_eng_1_engtype_Compute_0", 40.0),
            ("pid_30_luid_0x00000000_0x0000BEEF_phys_0_eng_0_engtype_3D", 99.0),
        ]
        .into_iter()
        .map(|(n, v)| (n.to_owned(), v))
        .collect()
    }

    #[test]
    fn the_card_load_is_its_busiest_engine_summed_over_processes() {
        assert_eq!(card_load(&engines(), Some((0xD1A2, 0))), Some(85.0));
        assert_eq!(card_load(&engines(), Some((0xBEEF, 0))), Some(99.0));
        assert_eq!(card_load(&engines(), Some((0x1234, 0))), None);
        // Without the card's LUID, every card's engines, each on its own.
        assert_eq!(card_load(&engines(), None), Some(99.0));
        assert_eq!(card_load(&[], None), None);
    }
}
