//! The card's load on Windows.
//!
//! AMD cards: the driver's own `atiadlxx.dll` (ADL), which also gives the clock. Windows' "GPU Engine"
//! counters read about 0% for the title on AMD's driver, so they are not used there.
//! Other makers: the "GPU Engine" performance counters that the Task Manager reads.
//!
//! Read on a thread of its own, once a second: neither must hold up a frame.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Once;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[repr(C)]
struct CounterValue {
    status: u32,
    double: f64,
}

#[repr(C)]
struct CounterItem {
    name: *const u16,
    value: CounterValue,
}

#[link(name = "pdh")]
unsafe extern "system" {
    fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut *mut c_void) -> u32;
    fn PdhAddEnglishCounterW(query: *mut c_void, path: *const u16, user: usize, counter: *mut *mut c_void) -> u32;
    fn PdhCollectQueryData(query: *mut c_void) -> u32;
    fn PdhGetFormattedCounterArrayW(
        counter: *mut c_void,
        format: u32,
        bytes: *mut u32,
        count: *mut u32,
        items: *mut CounterItem,
    ) -> u32;
    fn PdhCloseQuery(query: *mut c_void) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcessHeap() -> *mut c_void;
    fn HeapAlloc(heap: *mut c_void, flags: u32, bytes: usize) -> *mut c_void;
}

const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_MORE_DATA: u32 = 0x8000_07D2;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const AMD: u32 = 0x1002;
const UNKNOWN: u32 = u32::MAX;

static PERCENT: AtomicU32 = AtomicU32::new(UNKNOWN);
static CLOCK_MHZ: AtomicU32 = AtomicU32::new(UNKNOWN);
static CELSIUS: AtomicU32 = AtomicU32::new(UNKNOWN);
static WATTS: AtomicU32 = AtomicU32::new(UNKNOWN);
/// When the HUD last asked, in milliseconds since the sampler started.
static ASKED_MS: AtomicU64 = AtomicU64::new(0);

/// What is known of the card: nothing until the first sample, all but the load only on AMD.
#[derive(Clone, Copy, Default)]
pub(crate) struct Load {
    pub busy_percent: Option<u32>,
    pub clock_mhz: Option<u32>,
    pub celsius: Option<u32>,
    pub watts: Option<u32>,
}

fn since_start() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The load of the card with these PCI ids, the one the title draws on.
pub(crate) fn read(vendor: u32, device: u32) -> Load {
    static STARTED: Once = Once::new();
    ASKED_MS.store(since_start(), Ordering::Relaxed);
    STARTED.call_once(|| {
        let run = move || if vendor == AMD { sample_adl(device) } else { sample_counters() };
        if let Err(error) = std::thread::Builder::new().name("card load".into()).spawn(run) {
            tracing::warn!("the card's load is not shown: {error}");
        }
    });
    let known = |value: &AtomicU32| Some(value.load(Ordering::Relaxed)).filter(|&v| v != UNKNOWN);
    Load { busy_percent: known(&PERCENT), clock_mhz: known(&CLOCK_MHZ), celsius: known(&CELSIUS), watts: known(&WATTS) }
}

/// Waits a second; false while the HUD is off, when nothing is read.
fn wanted_after_a_second() -> bool {
    std::thread::sleep(Duration::from_secs(1));
    let wanted = since_start().saturating_sub(ASKED_MS.load(Ordering::Relaxed)) <= 3000;
    if !wanted {
        PERCENT.store(UNKNOWN, Ordering::Relaxed);
        CLOCK_MHZ.store(UNKNOWN, Ordering::Relaxed);
        CELSIUS.store(UNKNOWN, Ordering::Relaxed);
        WATTS.store(UNKNOWN, Ordering::Relaxed);
    }
    wanted
}

// --- AMD: ADL ---

const ADL_OK: i32 = 0;
const SENSOR_GFX_CLOCK: usize = 1;
const SENSOR_EDGE_CELSIUS: usize = 8;
const SENSOR_GFX_ACTIVITY: usize = 19;
/// The chip alone; cards since the RX 7000 give only the whole board.
const SENSOR_CHIP_WATTS: usize = 23;
const SENSOR_BOARD_WATTS: usize = 73;

type AdlContext = *mut c_void;
type AdlAlloc = unsafe extern "system" fn(i32) -> *mut c_void;
type ControlCreate = unsafe extern "C" fn(AdlAlloc, i32, *mut AdlContext) -> i32;
type AdapterCount = unsafe extern "C" fn(AdlContext, *mut i32) -> i32;
type AdapterInfoGet = unsafe extern "C" fn(AdlContext, *mut AdapterInfo, i32) -> i32;
type PmLogGet = unsafe extern "C" fn(AdlContext, i32, *mut PmLog) -> i32;

/// ADL's `AdapterInfo` as on Windows, 1572 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct AdapterInfo {
    size: i32,
    index: i32,
    udid: [u8; 256],
    bus: i32,
    device: i32,
    function: i32,
    vendor: i32,
    name: [u8; 256],
    display: [u8; 256],
    present: i32,
    exists: i32,
    driver: [u8; 256],
    driver_ext: [u8; 256],
    pnp: [u8; 256],
    os_display: i32,
}

const _: () = assert!(size_of::<AdapterInfo>() == 1572);

#[repr(C)]
#[derive(Clone, Copy)]
struct Sensor {
    supported: i32,
    value: i32,
}

#[repr(C)]
struct PmLog {
    size: i32,
    sensors: [Sensor; 256],
}

/// ADL asks for its memory through this; the little it takes is kept for the process's life.
unsafe extern "system" fn adl_alloc(bytes: i32) -> *mut c_void {
    // SAFETY: the process's own heap.
    unsafe { HeapAlloc(GetProcessHeap(), 0, usize::try_from(bytes).unwrap_or(0)) }
}

struct Adl {
    context: AdlContext,
    adapter: i32,
    log: PmLogGet,
}

fn log_of(log: PmLogGet, context: AdlContext, adapter: i32) -> Option<Box<PmLog>> {
    let mut out = Box::new(PmLog {
        size: size_of::<PmLog>() as i32,
        sensors: [Sensor { supported: 0, value: 0 }; 256],
    });
    // SAFETY: a context from ADL and a buffer of the size it says.
    (unsafe { log(context, adapter, &mut *out) } == ADL_OK).then_some(out)
}

/// The DLL from System32 only; anything missing means no figures, never a failure.
fn open_adl(device: u32) -> Option<Adl> {
    let name: Vec<u16> = "atiadlxx.dll".encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; the module stays loaded.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    macro_rules! function {
        ($name:literal as $kind:ty) => {{
            // SAFETY: a loaded module and a terminated name.
            let found = unsafe { pengvin_linux::winapi::GetProcAddress(module, concat!($name, "\0").as_ptr()) };
            if found.is_null() {
                return None;
            }
            // SAFETY: ADL's documented signature for this export.
            unsafe { std::mem::transmute::<*mut c_void, $kind>(found) }
        }};
    }
    let create = function!("ADL2_Main_Control_Create" as ControlCreate);
    let count = function!("ADL2_Adapter_NumberOfAdapters_Get" as AdapterCount);
    let info = function!("ADL2_Adapter_AdapterInfo_Get" as AdapterInfoGet);
    let log = function!("ADL2_New_QueryPMLogData_Get" as PmLogGet);
    let mut context: AdlContext = std::ptr::null_mut();
    // SAFETY: the callback has ADL's signature, the out pointer is a local.
    if unsafe { create(adl_alloc, 1, &mut context) } != ADL_OK {
        return None;
    }
    let mut adapters = 0i32;
    // SAFETY: the context just made.
    if unsafe { count(context, &mut adapters) } != ADL_OK || !(1..=64).contains(&adapters) {
        return None;
    }
    // SAFETY: a struct of numbers and byte arrays.
    let mut list: Vec<AdapterInfo> = vec![unsafe { std::mem::zeroed() }; adapters as usize];
    // SAFETY: the buffer is as large as said.
    if unsafe { info(context, list.as_mut_ptr(), (list.len() * size_of::<AdapterInfo>()) as i32) } != ADL_OK {
        return None;
    }
    // A processor's own graphics is an AMD adapter too: take the card the title draws on.
    let id = format!("VEN_1002&DEV_{device:04X}");
    let adapter = list
        .iter()
        .filter(|a| String::from_utf8_lossy(&a.pnp).to_ascii_uppercase().contains(&id))
        .map(|a| a.index)
        .find(|&index| log_of(log, context, index).is_some_and(|l| l.sensors[SENSOR_GFX_ACTIVITY].supported != 0))?;
    Some(Adl { context, adapter, log })
}

fn sample_adl(device: u32) {
    let Some(adl) = open_adl(device) else {
        tracing::warn!("the card's load is not shown: AMD's driver library gives none for this card");
        return;
    };
    loop {
        if !wanted_after_a_second() {
            continue;
        }
        let Some(log) = log_of(adl.log, adl.context, adl.adapter) else {
            continue;
        };
        let value = |i: usize| {
            let sensor = log.sensors[i];
            if sensor.supported != 0 { u32::try_from(sensor.value).unwrap_or(UNKNOWN) } else { UNKNOWN }
        };
        let busy = value(SENSOR_GFX_ACTIVITY);
        PERCENT.store(if busy == UNKNOWN { busy } else { busy.min(100) }, Ordering::Relaxed);
        CLOCK_MHZ.store(value(SENSOR_GFX_CLOCK), Ordering::Relaxed);
        CELSIUS.store(value(SENSOR_EDGE_CELSIUS), Ordering::Relaxed);
        let chip = value(SENSOR_CHIP_WATTS);
        WATTS.store(if chip == UNKNOWN { value(SENSOR_BOARD_WATTS) } else { chip }, Ordering::Relaxed);
    }
}

// --- Other makers: performance counters ---

fn sample_counters() {
    let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage".encode_utf16().chain(Some(0)).collect();
    let mut query = std::ptr::null_mut();
    let mut counter = std::ptr::null_mut();
    // SAFETY: out pointers to locals and a NUL-terminated path.
    let status = unsafe {
        match PdhOpenQueryW(std::ptr::null(), 0, &mut query) {
            0 => match PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) {
                0 => 0,
                error => {
                    PdhCloseQuery(query);
                    error
                }
            },
            error => error,
        }
    };
    if status != 0 {
        tracing::warn!("the card's load is not shown: the performance counters answered {status:#x}");
        return;
    }
    let mut primed = false;
    let mut items: Vec<CounterItem> = Vec::new();
    loop {
        if !wanted_after_a_second() {
            primed = false;
            continue;
        }
        // SAFETY: the query opened above.
        if unsafe { PdhCollectQueryData(query) } != 0 {
            continue;
        }
        // A rate needs two collections.
        if !std::mem::replace(&mut primed, true) {
            continue;
        }
        if let Some(percent) = busiest_engine(counter, &mut items) {
            PERCENT.store(percent, Ordering::Relaxed);
        }
    }
}

fn busiest_engine(counter: *mut c_void, items: &mut Vec<CounterItem>) -> Option<u32> {
    let (mut bytes, mut count) = (0u32, 0u32);
    // SAFETY: a size query; no buffer is written.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, std::ptr::null_mut())
    };
    if status != PDH_MORE_DATA {
        return None;
    }
    // The buffer holds the items and, behind them, their names: sized in items, so it is aligned.
    items.clear();
    items.reserve((bytes as usize).div_ceil(size_of::<CounterItem>()));
    let mut bytes = (items.capacity() * size_of::<CounterItem>()) as u32;
    // SAFETY: `bytes` is the size of the buffer.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, items.as_mut_ptr())
    };
    if status != 0 {
        return None;
    }
    // SAFETY: the call wrote `count` items into the capacity.
    let found = unsafe { std::slice::from_raw_parts(items.as_ptr(), count as usize) };
    let entries = found.iter().filter(|item| item.value.status <= 1 && !item.name.is_null()).map(|item| {
        // SAFETY: a NUL-terminated name inside the same buffer.
        let name = unsafe {
            let mut length = 0;
            while *item.name.add(length) != 0 {
                length += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(item.name, length))
        };
        (name, item.value.double)
    });
    busiest(entries, std::process::id())
}

/// `pid_12_luid_0x0_0xD1E2_phys_0_eng_3_engtype_Compute`: the process, the card and the engine.
fn parts(name: &str) -> Option<(u32, &str, &str)> {
    let rest = name.strip_prefix("pid_")?;
    let (pid, rest) = rest.split_once("_luid_")?;
    let (card, engine) = rest.split_once("_eng_")?;
    let engine = engine.split('_').next()?;
    Some((pid.parse().ok()?, card, engine))
}

/// Every process's share is added up per engine, on the card this process uses most (a processor
/// with graphics of its own lists a second one).
fn busiest(entries: impl Iterator<Item = (String, f64)>, own: u32) -> Option<u32> {
    let mut engines: HashMap<(String, String), f64> = HashMap::new();
    let mut ours: HashMap<String, f64> = HashMap::new();
    for (name, percent) in entries {
        let Some((pid, card, engine)) = parts(&name) else {
            continue;
        };
        *engines.entry((card.into(), engine.into())).or_default() += percent;
        if pid == own {
            *ours.entry(card.into()).or_default() += percent;
        }
    }
    let card = ours.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?.0;
    let busiest = engines.iter().filter(|((of, _), _)| *of == card).map(|(_, &percent)| percent).fold(0.0, f64::max);
    Some(busiest.round().clamp(0.0, 100.0) as u32)
}

#[cfg(test)]
mod tests {
    use super::busiest;

    #[test]
    fn the_engines_of_our_card_are_added_up_over_processes() {
        let entries = [
            ("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 40.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_1_luid_0x0_0xA_phys_0_eng_1_engtype_Compute", 20.0),
            ("pid_2_luid_0x0_0xB_phys_0_eng_0_engtype_3D", 99.0),
        ];
        let entries = || entries.iter().map(|&(name, percent)| (name.to_string(), percent));
        assert_eq!(busiest(entries(), 1), Some(70));
        assert_eq!(busiest(entries(), 7), None);
    }
}
