//! The graphics cards as DXGI lists them: the desktop's own first.

use std::ffi::c_void;
use std::path::PathBuf;

use super::Gpu;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// `DXGI_ADAPTER_DESC1`.
#[repr(C)]
struct Desc {
    name: [u16; 128],
    vendor: u32,
    device: u32,
    subsystem: u32,
    revision: u32,
    video_memory: usize,
    system_memory: usize,
    shared_memory: usize,
    luid: [u32; 2],
    flags: u32,
}

const FACTORY1: Guid = Guid(0x770a_ae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);
const DEVICE: Guid = Guid(0x54ec_77fa, 0x1377, 0x44e6, [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c]);
/// `DXGI_ADAPTER_FLAG_SOFTWARE`.
const SOFTWARE: u32 = 2;

#[link(name = "dxgi")]
unsafe extern "system" {
    fn CreateDXGIFactory1(iid: *const Guid, factory: *mut *mut c_void) -> i32;
}

/// # Safety
/// `object` is a live COM object whose table has `slot`, a function of type `F`.
unsafe fn method<F: Copy>(object: *mut c_void, slot: usize) -> F {
    unsafe { *(*object.cast::<*const *const c_void>()).add(slot).cast::<F>() }
}

/// # Safety
/// `object` is a COM reference the caller owns and gives up.
unsafe fn release(object: *mut c_void) {
    unsafe {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = method(object, 2);
        release(object);
    }
}

/// Names which of several entries of the same card is used, counted from 0.
pub const ENTRY: &str = "PENGVIN_CARD_ENTRY";

/// Windows can list one card more than once (a virtual screen's driver adds an entry), and not every entry has to work. The first
/// is used unless the driver check found that only a later one starts (`driver_windows.rs`).
pub fn entry() -> usize {
    static NAMED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *NAMED.get_or_init(|| std::env::var(ENTRY).ok().and_then(|named| named.parse().ok()).unwrap_or(0))
}

pub(super) fn list() -> Vec<Gpu> {
    let mut factory = std::ptr::null_mut();
    // SAFETY: a factory made here and released below; the slots are IDXGIFactory1's and IDXGIAdapter1's.
    unsafe {
        if CreateDXGIFactory1(&FACTORY1, &mut factory) < 0 || factory.is_null() {
            return Vec::new();
        }
        let next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = method(factory, 12);
        let mut found: Vec<Gpu> = Vec::new();
        for index in 0..32 {
            let mut adapter = std::ptr::null_mut();
            if next(factory, index, &mut adapter) < 0 || adapter.is_null() {
                break;
            }
            let describe: unsafe extern "system" fn(*mut c_void, *mut Desc) -> i32 = method(adapter, 10);
            let mut desc: Desc = std::mem::zeroed();
            if describe(adapter, &mut desc) >= 0 && desc.flags & SOFTWARE == 0 {
                found.push(Gpu {
                    sysfs: PathBuf::from(format!("adapter-{index}")),
                    vendor: desc.vendor,
                    device: format!("{:#06x}", desc.device),
                    revision: format!("{:#04x}", desc.revision),
                    boot: found.is_empty(),
                    memory: desc.video_memory as u64,
                });
            }
            release(adapter);
        }
        release(factory);
        // (Test) `PENGVIN_TEST_CARD_TWICE=1`: the first card is listed twice.
        if std::env::var_os("PENGVIN_TEST_CARD_TWICE").is_some() && let Some(card) = found.first().cloned() {
            found.push(Gpu { boot: false, ..card });
        }
        found
    }
}

/// The PC's memory a card may use as its own ("shared GPU memory", half of the RAM), and how it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedMemory {
    pub total: u64,
    /// What Windows lets this process have now, and what it uses.
    pub budget: u64,
    pub used: u64,
}

/// `DXGI_QUERY_VIDEO_MEMORY_INFO`.
#[repr(C)]
#[derive(Default)]
struct Room {
    budget: u64,
    used: u64,
    reservable: u64,
    reserved: u64,
}

const ADAPTER3: Guid = Guid(0x6459_67a4, 0x1392, 0x4310, [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd]);
/// `DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL`.
const NON_LOCAL: u32 = 1;

/// The card's `IDXGIAdapter3` with the shared memory it lists, kept for the life of the process: the entry in use (`entry`).
fn adapter3(vendor: u32, device: u32) -> Option<(usize, u64)> {
    let mut factory = std::ptr::null_mut();
    // SAFETY: as in `list`; the interface asked for is owned by the reference `QueryInterface` gave.
    unsafe {
        if CreateDXGIFactory1(&FACTORY1, &mut factory) < 0 || factory.is_null() {
            return None;
        }
        let next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = method(factory, 12);
        let mut found: Option<(usize, u64)> = None;
        let mut before = entry();
        for index in 0..32 {
            let mut adapter = std::ptr::null_mut();
            if (found.is_some() && before == 0) || next(factory, index, &mut adapter) < 0 || adapter.is_null() {
                break;
            }
            let describe: unsafe extern "system" fn(*mut c_void, *mut Desc) -> i32 = method(adapter, 10);
            let mut desc: Desc = std::mem::zeroed();
            if describe(adapter, &mut desc) >= 0 && (desc.vendor, desc.device) == (vendor, device) && desc.flags & SOFTWARE == 0 {
                let query: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 = method(adapter, 0);
                let mut newer = std::ptr::null_mut();
                if query(adapter, &ADAPTER3, &mut newer) >= 0 && !newer.is_null() {
                    if let Some((older, _)) = found.replace((newer as usize, desc.shared_memory as u64)) {
                        release(older as *mut c_void);
                        before -= 1;
                    }
                }
            }
            release(adapter);
        }
        release(factory);
        found
    }
}

/// The card's share of the PC's memory; cheap after the first call. One card is asked for in a run.
pub fn shared_memory(vendor: u32, device: u32) -> Option<SharedMemory> {
    memory(vendor, device, NON_LOCAL)
}

/// The card's own memory as Windows sees it: what it lets this process have now, and what the process uses. Above the budget Windows
/// moves blocks out to the PC's memory. `total` is still the shared memory's.
///
/// `QueryVideoMemoryInfo` leaves out the page tables, about 300 MB here, and Windows counts them against the budget: a block of 16 MB asked
/// for with 290 to 380 MB of room by that figure was "over the budget", and Windows then stopped every program for 1.5 to 3 s to make room
/// (measured, 30 Dec). So this is Windows' own count.
/// (Test) `PENGVIN_TEST_TABLES=0`: without them.
pub fn card_memory(vendor: u32, device: u32) -> Option<SharedMemory> {
    static WHOLE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("PENGVIN_TEST_TABLES").as_deref() != Ok("0"));
    let told = memory(vendor, device, 0)?;
    let used = if *WHOLE { counted(vendor, device).map_or(told.used, |all| all.used.max(told.used)) } else { told.used };
    Some(SharedMemory { used, ..told })
}

/// `segment`: a `DXGI_MEMORY_SEGMENT_GROUP`.
fn memory(vendor: u32, device: u32, segment: u32) -> Option<SharedMemory> {
    static ADAPTER: std::sync::OnceLock<Option<(usize, u64)>> = std::sync::OnceLock::new();
    let (adapter, total) = (*ADAPTER.get_or_init(|| adapter3(vendor, device)))?;
    let adapter = adapter as *mut c_void;
    let mut room = Room::default();
    // SAFETY: a live `IDXGIAdapter3`, whose slot 14 is `QueryVideoMemoryInfo`; free-threaded.
    let status = unsafe {
        let ask: unsafe extern "system" fn(*mut c_void, u32, u32, *mut Room) -> i32 = method(adapter, 14);
        ask(adapter, 0, segment, &mut room)
    };
    (status >= 0).then_some(SharedMemory { total, budget: room.budget, used: room.used })
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTQueryStatistics(query: *mut Statistics) -> i32;
}

/// `D3DKMT_QUERYSTATISTICS`: the question of its kind 9 (one process, one of the card's two memories) and the answer.
#[repr(C)]
struct Statistics {
    kind: u32,
    luid: [u32; 2],
    process: *mut c_void,
    budget: u64,
    wished: u64,
    used: u64,
    moved: [u64; 5],
    other: [u64; 89],
    segment: u64,
}

const _: () = assert!(size_of::<Statistics>() == 808);

/// How much of this process's card memory Windows itself has moved to the PC's memory, by priority from the lowest up. A block that comes back
/// costs a rebuild of all page tables, 1.3 to 2.9 s of standstill (measured by KittenSX, `host_card.rs`).
pub fn moved_out(vendor: u32, device: u32) -> Option<[u64; 5]> {
    counted(vendor, device).map(|all| all.moved)
}

fn counted(vendor: u32, device: u32) -> Option<Statistics> {
    static LUID: std::sync::OnceLock<Option<[u32; 2]>> = std::sync::OnceLock::new();
    let luid = (*LUID.get_or_init(|| luid_of(vendor, device)))?;
    // SAFETY: plain data; zero is a value of each field.
    let mut asked: Statistics = unsafe { std::mem::zeroed() };
    (asked.kind, asked.luid, asked.process) = (9, luid, -1isize as *mut c_void);
    // SAFETY: a live question about this process, answered in place.
    (unsafe { D3DKMTQueryStatistics(&mut asked) } >= 0).then_some(asked)
}

fn luid_of(vendor: u32, device: u32) -> Option<[u32; 2]> {
    let (adapter, _) = adapter3(vendor, device)?;
    let adapter = adapter as *mut c_void;
    // SAFETY: a live `IDXGIAdapter3`, never released; slot 10 is `GetDesc1`.
    unsafe {
        let describe: unsafe extern "system" fn(*mut c_void, *mut Desc) -> i32 = method(adapter, 10);
        let mut desc: Desc = std::mem::zeroed();
        (describe(adapter, &mut desc) >= 0).then_some(desc.luid)
    }
}

/// The release of the first card's Windows driver, as four numbers of 16 bits.
pub fn driver_release() -> Option<u64> {
    let mut factory = std::ptr::null_mut();
    // SAFETY: as in `list`; slot 9 is IDXGIAdapter's `CheckInterfaceSupport`.
    unsafe {
        if CreateDXGIFactory1(&FACTORY1, &mut factory) < 0 || factory.is_null() {
            return None;
        }
        let next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = method(factory, 12);
        let mut adapter = std::ptr::null_mut();
        let mut release_no = None;
        if next(factory, 0, &mut adapter) >= 0 && !adapter.is_null() {
            let support: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u64) -> i32 = method(adapter, 9);
            let mut version = 0;
            release_no = (support(adapter, &DEVICE, &mut version) >= 0).then_some(version);
            release(adapter);
        }
        release(factory);
        release_no
    }
}
