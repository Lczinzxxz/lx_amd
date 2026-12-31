//! DXGI factory and swapchain hooks with an observer. Everything is hand-defined (no DXGI bindings): vtable slot
//! numbers come from `cac_dxgi_pure::slot`, the logic that needs no Windows (statistics, three strikes, busy
//! guard, swapchain registry, mode cell) lives in `cac-dxgi-pure` and is host-tested.
//!
//! Flow: `install` (worker thread, never DllMain) patches the host exe's imports `dxgi.dll!CreateDXGIFactory1/2`.
//! Our versions call the original, then hook the returned factory's vtable (`CreateSwapChain`,
//! `CreateSwapChainForHwnd/CoreWindow/Composition`). Our `CreateSwapChain*` wrappers call the real function and,
//! when it worked and `pDevice` is a D3D12 command queue, hook the new swapchain's vtable (`Present`,
//! `Present1`, `ResizeBuffers`, `ResizeBuffers1`) and note the swapchain and its queue in the registry. The
//! Present hook observes (log, counters), and with a mode other than `Off` hands the newest canvas frame to
//! `Overlay::present` before calling the real Present.
//!
//! Present path rules: never blocks (one `try_lock`; busy means skip the overlay for this call), no allocation
//! in steady state, all inside `catch_unwind`, the overlay call also inside the fault guard.
#![allow(dead_code)]

use std::cell::{Cell, UnsafeCell};
use std::thread::LocalKey;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use cac_dxgi_pure::{
    classify, hook_as_wrapper, is_streamline_owner, should_draw, slot, Busy, DrawInputs, OverlayBeforeFg, Held, PackedCell, PresentStats, Registry, Role, SlotState, Strikes, DXGI_PRESENT_TEST,
};
use cac_render::{Reader, MODE_WORDS};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, GetProcAddress, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_PIN, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_READWRITE};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

use super::d3d12::{Mode, Overlay};
use crate::{guard, iat, log};

type HRESULT = i32;
const E_FAIL: HRESULT = 0x8000_4005u32 as i32;
const DXGI_ERROR_INVALID_CALL: HRESULT = 0x887A_0001u32 as i32;

// ---- interface ids (copied from the `windows` 0.62.2 crate's Dxgi / Direct3D12 modules) ----
const IID_FACTORY: GUID = GUID::from_u128(0x7b7166ec_21c7_44ae_b21a_c9ae321ae369);
const IID_FACTORY1: GUID = GUID::from_u128(0x770aae78_f26f_4dba_a829_253c83d1b387);
const IID_FACTORY2: GUID = GUID::from_u128(0x50c83a1c_e072_4c48_87b0_3630fa36a6d0);
const IID_SWAPCHAIN1: GUID = GUID::from_u128(0x790a45f7_0d42_4876_983a_0a55cfe6f4aa);
const IID_SWAPCHAIN3: GUID = GUID::from_u128(0x94d99bdb_f1f8_4ab0_b236_7da0170edab1);
const IID_D3D12_COMMAND_QUEUE: GUID = GUID::from_u128(0x0ec870a6_5d7e_4c22_8cfc_5baae07616ed);

// ---- function pointer shapes ----
type CreateFactory1Fn = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
type CreateFactory2Fn = unsafe extern "system" fn(u32, *const GUID, *mut *mut c_void) -> HRESULT;
type CreateSwapChainFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
type CreateForHwndFn = unsafe extern "system" fn(
    *mut c_void, *mut c_void, *mut c_void, *const c_void, *const c_void, *mut c_void, *mut *mut c_void,
) -> HRESULT;
type CreateForCoreWindowFn = unsafe extern "system" fn(
    *mut c_void, *mut c_void, *mut c_void, *const c_void, *mut c_void, *mut *mut c_void,
) -> HRESULT;
type CreateForCompositionFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type Present1Fn = unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> HRESULT;
type ResizeFn = unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> HRESULT;
type Resize1Fn =
    unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32, *const u32, *const *mut c_void) -> HRESULT;
type GetDescFn = unsafe extern "system" fn(*mut c_void, *mut SwapChainDesc) -> HRESULT;
type QueryInterfaceFn = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

/// DXGI_SWAP_CHAIN_DESC (x64 layout, 72 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct SwapChainDesc {
    width: u32,
    height: u32,
    rate_num: u32,
    rate_den: u32,
    format: u32,
    scanline: u32,
    scaling: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    buffer_count: u32,
    _pad0: u32,
    hwnd: usize,
    windowed: i32,
    swap_effect: u32,
    flags: u32,
    _pad1: u32,
}
const _: () = assert!(std::mem::size_of::<SwapChainDesc>() == 72);
const _: () = assert!(std::mem::offset_of!(SwapChainDesc, hwnd) == 48);

// ---- vtable tables: for each hooked vtable the original pointer of each hooked kind ----
const TABLE_LEN: usize = 8;

struct VtEntry {
    vtable: AtomicUsize,
    orig: [AtomicUsize; 4],
    /// What the slot held when we first hooked it (never changes; the end of the chain for a re-entered call).
    first: [AtomicUsize; 4],
    /// How often `maintain` put our hook back in each slot.
    rehooks: [AtomicU32; 4],
}

impl VtEntry {
    const fn new() -> VtEntry {
        VtEntry {
            vtable: AtomicUsize::new(0),
            orig: [const { AtomicUsize::new(0) }; 4],
            first: [const { AtomicUsize::new(0) }; 4],
            rehooks: [const { AtomicU32::new(0) }; 4],
        }
    }
}

type Table = [VtEntry; TABLE_LEN];
static FACTORIES: Table = [const { VtEntry::new() }; TABLE_LEN];
static SWAPCHAINS: Table = [const { VtEntry::new() }; TABLE_LEN];

// kinds, factory table: CreateSwapChain, ForHwnd, ForCoreWindow, ForComposition
const F_CREATE: usize = 0;
const F_HWND: usize = 1;
const F_CORE: usize = 2;
const F_COMP: usize = 3;
const FACTORY_SLOTS: [usize; 4] = [
    slot::FACTORY_CREATE_SWAPCHAIN,
    slot::FACTORY2_CREATE_FOR_HWND,
    slot::FACTORY2_CREATE_FOR_CORE_WINDOW,
    slot::FACTORY2_CREATE_FOR_COMPOSITION,
];
// kinds, swapchain table: Present, Present1, ResizeBuffers, ResizeBuffers1
const S_PRESENT: usize = 0;
const S_PRESENT1: usize = 1;
const S_RESIZE: usize = 2;
const S_RESIZE1: usize = 3;
const SWAPCHAIN_SLOTS: [usize; 4] =
    [slot::SWAPCHAIN_PRESENT, slot::SWAPCHAIN1_PRESENT1, slot::SWAPCHAIN_RESIZE_BUFFERS, slot::SWAPCHAIN3_RESIZE_BUFFERS1];

fn factory_ours(kind: usize) -> usize {
    match kind {
        F_CREATE => hk_create_swapchain as *const () as usize,
        F_HWND => hk_create_for_hwnd as *const () as usize,
        F_CORE => hk_create_for_core_window as *const () as usize,
        _ => hk_create_for_composition as *const () as usize,
    }
}

fn swapchain_ours(kind: usize) -> usize {
    match kind {
        S_PRESENT => hk_present as *const () as usize,
        S_PRESENT1 => hk_present1 as *const () as usize,
        S_RESIZE => hk_resize as *const () as usize,
        _ => hk_resize1 as *const () as usize,
    }
}

// ---- statics ----
static INSTALL_ONCE: iat::Once = iat::Once::new();
/// Serialises hooking (creation threads); never taken on the Present path.
static INSTALL_LOCK: Busy = Busy::new();
static UNINSTALLED: AtomicBool = AtomicBool::new(false);
static ORIG_CF1: AtomicUsize = AtomicUsize::new(0);
static ORIG_CF2: AtomicUsize = AtomicUsize::new(0);

static MODE: PackedCell<MODE_WORDS> = PackedCell::new();
static STRIKES: Strikes = Strikes::new();
static STATS: PresentStats = PresentStats::new(600);
static REGISTRY: Registry = Registry::new();
/// Held while a thread is inside the overlay (present, resize, shutdown). Present only ever `try_lock`s it.
static BUSY: Busy = Busy::new();
/// Longest a present waits for another thread's overlay draw before going out without the menu.
const BUSY_WAIT_MS: u64 = 6;
static SKIPPED_BUSY: AtomicU32 = AtomicU32::new(0);
static IGNORED: AtomicU32 = AtomicU32::new(0);
static NON_D3D12_LOGGED: AtomicU32 = AtomicU32::new(0);
/// Present/Present1 calls that reached our hooks (`maintain` leaves swapchain slots alone while this moves).
static PRESENT_HITS: AtomicU64 = AtomicU64::new(0);
static LAST_PRESENT_HITS: AtomicU64 = AtomicU64::new(0);
static MAINTAIN_TICKS: AtomicU32 = AtomicU32::new(0);
static LOGGED_CHAINED: AtomicBool = AtomicBool::new(false);
static LOGGED_NO_SWAPCHAIN: AtomicBool = AtomicBool::new(false);
static LOGGED_UNREGISTERED: AtomicBool = AtomicBool::new(false);
/// Most times `maintain` puts our hook back in one slot.
const MAX_REHOOKS: u32 = 3;
static RESIZES_LOGGED: AtomicU32 = AtomicU32::new(0);

struct State {
    overlay: Overlay,
    reader: Reader,
    /// Registry generation the overlay's resources belong to (u32::MAX = none yet).
    seen_gen: u32,
    /// `Overlay::present` has been called since the last release.
    used: bool,
    reported: (u32, u32),
}

struct StateCell(UnsafeCell<Option<State>>);
// SAFETY: the cell is written once in `install` before any hook exists, and afterwards only touched by the
// holder of `BUSY` (`Held` proves it at every access).
unsafe impl Sync for StateCell {}
static STATE: StateCell = StateCell(UnsafeCell::new(None));

/// SAFETY: the caller holds `BUSY` (proved by `_held`) and calls this at most once per hold.
unsafe fn state<'a>(_held: &'a Held<'_>) -> Option<&'a mut State> {
    (*STATE.0.get()).as_mut()
}

thread_local! {
    static IN_PRESENT: Cell<bool> = const { Cell::new(false) };
    static IN_RESIZE: Cell<bool> = const { Cell::new(false) };
    // The object a hook of ours is currently calling the chain for (0 = none). A call for the same object that
    // arrives while it is set came back to us through the chain (another overlay saved our hook as its original).
    static IN_PRESENT_OBJ: Cell<usize> = const { Cell::new(0) };
    static IN_RESIZE_OBJ: Cell<usize> = const { Cell::new(0) };
    static IN_CREATE_OBJ: Cell<usize> = const { Cell::new(0) };
}

/// Marks `obj` as in a hook of ours on this thread until dropped.
struct Mark {
    cell: &'static LocalKey<Cell<usize>>,
    prev: usize,
}

impl Mark {
    fn set(cell: &'static LocalKey<Cell<usize>>, obj: *mut c_void) -> Mark {
        Mark { cell, prev: cell.with(|c| c.replace(obj as usize)) }
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        self.cell.with(|c| c.set(self.prev));
    }
}

fn reentered(cell: &'static LocalKey<Cell<usize>>, obj: *mut c_void) -> bool {
    cell.with(|c| c.get()) == obj as usize
}

/// The chain target for a hook call: the saved original, or for a re-entered call the first-captured original
/// (no recursion through a chain that leads back to us).
fn chain_target(table: &'static Table, vt: usize, kind: usize, again: bool) -> usize {
    if again {
        first_for(table, vt, kind)
    } else {
        orig_for(table, vt, kind)
    }
}

// ---- mode (in an atomic cell so it can change at run time) ----
/// The mode to draw with now: `Off` after shutdown or after three overlay errors in a row.
fn current_mode() -> Mode {
    if UNINSTALLED.load(Relaxed) || STRIKES.is_disabled() {
        return Mode::Off;
    }
    MODE.load().map_or(Mode::Off, Mode::from_words)
}

/// Changes the mode at run time (spike step 1 `Off`, 2 `SolidRect`, 3 `Canvas`) and forgets earlier errors.
pub fn set_mode(mode: Mode) {
    MODE.store(mode.to_words());
    STRIKES.reset();
}

// ---- small unsafe helpers ----
/// SAFETY: `obj` must point at a COM object (first word = vtable pointer).
unsafe fn vtable_of(obj: *mut c_void) -> usize {
    *(obj as *const usize)
}

/// SAFETY: `vt` must be a vtable with more than `i` entries.
unsafe fn slot_fn(vt: usize, i: usize) -> usize {
    *(vt as *const usize).add(i)
}

/// QueryInterface; returns a new reference (the caller releases) or null.
/// SAFETY: `obj` must be a live COM object.
unsafe fn qi(obj: *mut c_void, iid: &GUID) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let f: QueryInterfaceFn = std::mem::transmute(slot_fn(vtable_of(obj), slot::QUERY_INTERFACE));
    let mut out: *mut c_void = std::ptr::null_mut();
    if f(obj, iid, &mut out) < 0 {
        return std::ptr::null_mut();
    }
    out
}

/// SAFETY: `obj` must be a live COM object with a reference to give up.
unsafe fn release(obj: *mut c_void) {
    let f: ReleaseFn = std::mem::transmute(slot_fn(vtable_of(obj), slot::RELEASE));
    f(obj);
}

/// SAFETY: `sc` must be a live IDXGISwapChain.
unsafe fn get_desc(sc: *mut c_void) -> Option<SwapChainDesc> {
    let f: GetDescFn = std::mem::transmute(slot_fn(vtable_of(sc), slot::SWAPCHAIN_GET_DESC));
    let mut d: SwapChainDesc = std::mem::zeroed();
    (f(sc, &mut d) >= 0).then_some(d)
}

struct ModuleInfo {
    lo: usize,
    hi: usize,
    name: String,
}

/// The module whose image contains `addr`, with its file name. Logging and install paths only (allocates).
unsafe fn module_of(addr: usize) -> Option<ModuleInfo> {
    let mut h: HMODULE = std::ptr::null_mut();
    if GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        addr as *const u16,
        &mut h,
    ) == 0
        || h.is_null()
    {
        return None;
    }
    let base = h as usize;
    // SAFETY: `base` is a loaded module; its DOS and NT headers are mapped.
    let pe = std::ptr::read_unaligned((base + 0x3c) as *const u32) as usize;
    let size = std::ptr::read_unaligned((base + pe + 24 + 56) as *const u32) as usize;
    let mut buf = [0u16; 520];
    let n = GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32) as usize;
    let full = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
    let name = full.rsplit(['\\', '/']).next().unwrap_or("?").to_string();
    Some(ModuleInfo { lo: base, hi: base + size, name })
}

pub(crate) fn owner_name(addr: usize) -> String {
    // SAFETY: only reads the loader's module list and the module's headers.
    unsafe { module_of(addr) }.map_or_else(|| "(no module)".to_string(), |m| m.name)
}

/// Writes one pointer-sized word into read-only data. SAFETY: `addr` must be an aligned, mapped word.
unsafe fn write_word(addr: usize, value: usize) -> bool {
    let mut old = 0u32;
    if VirtualProtect(addr as *const c_void, 8, PAGE_READWRITE, &mut old) == 0 {
        return false;
    }
    (*(addr as *const AtomicUsize)).store(value, Release);
    let mut ignore = 0u32;
    VirtualProtect(addr as *const c_void, 8, old, &mut ignore);
    true
}

fn entry_for(table: &'static Table, vt: usize) -> Option<&'static VtEntry> {
    for e in table.iter() {
        if e.vtable.load(Acquire) == vt {
            return Some(e);
        }
    }
    // Callers hold INSTALL_LOCK, so claiming an empty entry cannot race another claim.
    for e in table.iter() {
        if e.vtable.load(Relaxed) == 0 {
            e.vtable.store(vt, Release);
            return Some(e);
        }
    }
    None
}

fn orig_for(table: &'static Table, vt: usize, kind: usize) -> usize {
    for e in table.iter() {
        if e.vtable.load(Acquire) == vt {
            let o = e.orig[kind].load(Acquire);
            if o != 0 {
                return o;
            }
        }
    }
    0
}

/// Chain target for a call that re-entered our hook for the same object: another overlay's hook sits between us
/// and saved *our* hook as its original. Skip to what we first captured so the chain ends instead of looping, and
/// make that the chain target from now on (the overlay above us already calls us; chaining to it again would run
/// it twice per call). Only while that overlay holds the slot: when we hold it (after a repair) the loop
/// ours -> it -> ours is how it gets called at all.
fn first_for(table: &'static Table, vt: usize, kind: usize) -> usize {
    for e in table.iter() {
        if e.vtable.load(Acquire) == vt {
            let o = e.first[kind].load(Acquire);
            if o != 0 {
                let (slots, ours) = if std::ptr::eq(table, &FACTORIES) {
                    (&FACTORY_SLOTS, factory_ours(kind))
                } else {
                    (&SWAPCHAIN_SLOTS, swapchain_ours(kind))
                };
                // SAFETY: the slot of a vtable we hooked is mapped.
                let held = unsafe { *((vt + slots[kind] * 8) as *const usize) };
                if held == ours {
                    return o;
                }
                let was = e.orig[kind].swap(o, AcqRel);
                if was != o {
                    log(&format!("dxgi: slot {kind} (vtable {vt:#x}): {was:#x} calls back into us; chaining past it to {o:#x}"));
                }
                return o;
            }
        }
    }
    orig_for(table, vt, kind)
}

/// Points `vt[slot]` at `ours`, remembering what was there as the original. If the entry is not inside the
/// module that owns the vtable, another tool has hooked it: the pointer found is the next in the chain and is
/// kept as the original all the same (our hook calls it, so it keeps working), and the log says so. Returns
/// whether the slot was patched now.
/// SAFETY: `vt` must be a vtable with more than `slot` entries; callers hold INSTALL_LOCK.
unsafe fn hook_kind(table: &'static Table, vt: usize, kind: usize, slot_no: usize, ours: usize, tag: &str) -> bool {
    let Some(entry) = entry_for(table, vt) else {
        log(&format!("dxgi: {tag}: more than {TABLE_LEN} distinct vtables; vtable {vt:#x} left alone"));
        return false;
    };
    if entry.orig[kind].load(Relaxed) != 0 {
        return false; // this vtable was hooked before (shared by every object of the class)
    }
    let addr = vt + slot_no * 8;
    let cur = *(addr as *const usize);
    let owner = module_of(vt);
    let (lo, hi) = owner.as_ref().map_or((0, 0), |m| (m.lo, m.hi));
    let owner_s = owner.as_ref().map_or("(no module)", |m| m.name.as_str());
    let state = classify(cur, ours, lo, hi);
    let note = match state {
        SlotState::Ours => return false,
        SlotState::Original => "original".to_string(),
        SlotState::Unknown => "owner range unknown".to_string(),
        SlotState::Chained => {
            format!("CHAINED: points into {}, outside {owner_s}; another tool hooked it first, ours sits in front of it", owner_name(cur))
        }
    };
    // The original is stored before the slot changes, so a call racing the patch always finds it.
    entry.first[kind].store(cur, Release);
    entry.orig[kind].store(cur, Release);
    if !write_word(addr, ours) {
        entry.orig[kind].store(0, Release);
        entry.first[kind].store(0, Release);
        log(&format!("dxgi: {tag}: vtable {vt:#x} slot {slot_no} could not be made writable"));
        return false;
    }
    log(&format!("dxgi: {tag}: vtable {vt:#x} ({owner_s}) slot {slot_no}: orig={cur:#x} [{note}]"));
    true
}

fn sleep_1ms() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

// ---- factory hooking ----
/// Hooks the vtables of the factory `obj` (CreateSwapChain via IDXGIFactory, the three others via IDXGIFactory2;
/// each through its own QueryInterface so a vtable is only written where it has that many entries).
unsafe fn hook_factory(obj: *mut c_void, via: &str) {
    if obj.is_null() || UNINSTALLED.load(Relaxed) {
        return;
    }
    let Some(_lock) = INSTALL_LOCK.lock_spin(2000, sleep_1ms) else {
        log(&format!("dxgi: {via}: install lock busy for 2 s; factory {obj:#x?} not hooked"));
        return;
    };
    let f1 = qi(obj, &IID_FACTORY);
    if !f1.is_null() {
        let vt = vtable_of(f1);
        hook_kind(&FACTORIES, vt, F_CREATE, FACTORY_SLOTS[F_CREATE], factory_ours(F_CREATE), via);
        release(f1);
    }
    let f2 = qi(obj, &IID_FACTORY2);
    if !f2.is_null() {
        let vt = vtable_of(f2);
        for k in [F_HWND, F_CORE, F_COMP] {
            hook_kind(&FACTORIES, vt, k, FACTORY_SLOTS[k], factory_ours(k), via);
        }
        release(f2);
    }
}

unsafe extern "system" fn hk_create_factory1(riid: *const GUID, pp: *mut *mut c_void) -> HRESULT {
    let orig = ORIG_CF1.load(Acquire);
    if orig == 0 {
        return E_FAIL;
    }
    let f: CreateFactory1Fn = std::mem::transmute(orig);
    let hr = f(riid, pp);
    if hr >= 0 && !pp.is_null() {
        let obj = *pp;
        let _ = catch_unwind(AssertUnwindSafe(|| hook_factory(obj, "CreateDXGIFactory1")));
    }
    hr
}

unsafe extern "system" fn hk_create_factory2(flags: u32, riid: *const GUID, pp: *mut *mut c_void) -> HRESULT {
    let orig = ORIG_CF2.load(Acquire);
    if orig == 0 {
        return E_FAIL;
    }
    let f: CreateFactory2Fn = std::mem::transmute(orig);
    let hr = f(flags, riid, pp);
    if hr >= 0 && !pp.is_null() {
        let obj = *pp;
        let _ = catch_unwind(AssertUnwindSafe(|| hook_factory(obj, "CreateDXGIFactory2")));
    }
    hr
}

// ---- swapchain creation wrappers ----
static NATIVE_SC_SEEN: AtomicBool = AtomicBool::new(false);
/// `overlay_before_fg` (0 auto, 1 on, 2 off), read once in `install`.
static POLICY: AtomicU32 = AtomicU32::new(0);
/// The hooked frame-generation wrapper swapchain (Streamline's proxy; 0 = none) and when it last presented
/// (GetTickCount64, 0 = never). Streamline's own pacer thread presents the native swapchain behind it, so these
/// are process-wide, not thread-local.
static WRAPPER_SC: AtomicUsize = AtomicUsize::new(0);
static WRAPPER_LAST_MS: AtomicU64 = AtomicU64::new(0);
/// `slGetNativeInterface` of sl.interposer.dll (0 = not found / not Streamline).
static WRAPPER_UNWRAP: AtomicUsize = AtomicUsize::new(0);
/// The swapchain whose drawing was last logged as the overlay target.
static LOGGED_TARGET: AtomicUsize = AtomicUsize::new(0);
/// Present calls the native swapchain let through untouched because the wrapper draws.
static NATIVE_SKIPPED: AtomicU64 = AtomicU64::new(0);

fn policy() -> OverlayBeforeFg {
    match POLICY.load(Relaxed) {
        1 => OverlayBeforeFg::On,
        2 => OverlayBeforeFg::Off,
        _ => OverlayBeforeFg::Auto,
    }
}

/// Streamline's `slGetNativeInterface(proxy, &native)` if its interposer is loaded.
unsafe fn find_sl_unwrap() -> usize {
    let name: Vec<u16> = "sl.interposer.dll\0".encode_utf16().collect();
    let m = GetModuleHandleW(name.as_ptr());
    if m.is_null() {
        return 0;
    }
    GetProcAddress(m, b"slGetNativeInterface\0".as_ptr()).map_or(0, |p| p as usize)
}

/// After a real CreateSwapChain* returned `hr`: when it worked and `device` is a D3D12 command queue, hook the
/// swapchain's vtables and register it.
unsafe fn after_create(hr: HRESULT, device: *mut c_void, pp: *mut *mut c_void, tag: &str) {
    if hr < 0 || pp.is_null() || UNINSTALLED.load(Relaxed) {
        return;
    }
    let sc = *pp;
    if sc.is_null() {
        return;
    }
    let q = qi(device, &IID_D3D12_COMMAND_QUEUE);
    if q.is_null() {
        if NON_D3D12_LOGGED.fetch_add(1, Relaxed) < 8 {
            log(&format!(
                "dxgi: {tag}: swapchain {sc:#x?}: pDevice {device:#x?} (vtable owner {}) is not a D3D12 command queue (QueryInterface failed); left alone",
                if device.is_null() { "-".to_string() } else { owner_name(vtable_of(device)) }
            ));
        }
        return;
    }
    release(q);
    let sc_owner = owner_name(vtable_of(sc));
    let is_native_dxgi = sc_owner.eq_ignore_ascii_case("dxgi.dll");
    let as_wrapper = hook_as_wrapper(policy(), &sc_owner);
    if is_native_dxgi {
        NATIVE_SC_SEEN.store(true, Release);
    } else if !as_wrapper && NATIVE_SC_SEEN.load(Acquire) {
        // overlay_before_fg = off: the old rule. Streamline / DLSS-G / FSR3-FG / XeSS-FG wrap the real dxgi.dll
        // swapchain in a proxy; the proxy is left alone and the final dxgi.dll Present draws.
        log(&format!(
            "dxgi: {tag}: skipping wrapper swapchain {sc:#x?} (vtable owner {sc_owner}); overlay_before_fg = off, native dxgi.dll swapchain already hooked"
        ));
        return;
    }
    // pDevice is kept exactly as passed: if it is a wrapper (Streamline or another interposer) the overlay
    // must submit through the same object the game does.
    let wrapped = q != device;
    log(&format!(
        "dxgi: {tag}: swapchain {sc:#x?} (vtable owner {sc_owner}) queue {device:#x?} (vtable owner {}){}",
        owner_name(vtable_of(device)),
        if wrapped { format!(", QueryInterface returned {q:#x?}: the queue looks wrapped; the creation argument is used as is") } else { String::new() }
    ));
    hook_swapchain(sc, tag);
    REGISTRY.note_created(sc as usize, device as usize);
    if as_wrapper && !is_native_dxgi {
        // The frame-generation wrapper: the menu is drawn from its Present, into the back buffer, before the
        // wrapper (frame generation) reads it, so every generated frame carries the menu.
        let unwrap = if is_streamline_owner(&sc_owner) { find_sl_unwrap() } else { 0 };
        WRAPPER_UNWRAP.store(unwrap, Release);
        WRAPPER_LAST_MS.store(0, Release);
        WRAPPER_SC.store(sc as usize, Release);
        log(&format!(
            "dxgi: overlay target: wrapper swapchain FOUND {sc:#x?} (vtable owner {sc_owner}, native dxgi.dll swapchain seen first: {}); overlay_before_fg = {}; menu is drawn from the wrapper's Present before frame generation, the native swapchain behind it draws nothing; slGetNativeInterface {} (device and queue {})",
            NATIVE_SC_SEEN.load(Relaxed),
            policy().name(),
            if unwrap != 0 { "found" } else { "not available" },
            if unwrap != 0 { "are unwrapped to native objects" } else { "are used as given" }
        ));
    }
}

/// Hooks Present/ResizeBuffers on the swapchain's base vtable, Present1 on its IDXGISwapChain1 vtable and
/// ResizeBuffers1 on its IDXGISwapChain3 vtable.
unsafe fn hook_swapchain(sc: *mut c_void, tag: &str) {
    let Some(_lock) = INSTALL_LOCK.lock_spin(2000, sleep_1ms) else {
        log(&format!("dxgi: {tag}: install lock busy for 2 s; swapchain {sc:#x?} not hooked"));
        return;
    };
    let vt = vtable_of(sc);
    for k in [S_PRESENT, S_RESIZE] {
        hook_kind(&SWAPCHAINS, vt, k, SWAPCHAIN_SLOTS[k], swapchain_ours(k), tag);
    }
    let s1 = qi(sc, &IID_SWAPCHAIN1);
    if !s1.is_null() {
        hook_kind(&SWAPCHAINS, vtable_of(s1), S_PRESENT1, SWAPCHAIN_SLOTS[S_PRESENT1], swapchain_ours(S_PRESENT1), tag);
        release(s1);
    }
    let s3 = qi(sc, &IID_SWAPCHAIN3);
    if !s3.is_null() {
        hook_kind(&SWAPCHAINS, vtable_of(s3), S_RESIZE1, SWAPCHAIN_SLOTS[S_RESIZE1], swapchain_ours(S_RESIZE1), tag);
        release(s3);
    }
}

unsafe extern "system" fn hk_create_swapchain(
    this: *mut c_void,
    device: *mut c_void,
    desc: *mut c_void,
    pp: *mut *mut c_void,
) -> HRESULT {
    let again = reentered(&IN_CREATE_OBJ, this);
    let orig = chain_target(&FACTORIES, vtable_of(this), F_CREATE, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: CreateSwapChainFn = std::mem::transmute(orig);
    if again {
        return f(this, device, desc, pp);
    }
    let mark = Mark::set(&IN_CREATE_OBJ, this);
    let hr = f(this, device, desc, pp);
    drop(mark);
    let _ = catch_unwind(AssertUnwindSafe(|| after_create(hr, device, pp, "CreateSwapChain")));
    hr
}

unsafe extern "system" fn hk_create_for_hwnd(
    this: *mut c_void,
    device: *mut c_void,
    hwnd: *mut c_void,
    desc: *const c_void,
    fullscreen: *const c_void,
    output: *mut c_void,
    pp: *mut *mut c_void,
) -> HRESULT {
    let again = reentered(&IN_CREATE_OBJ, this);
    let orig = chain_target(&FACTORIES, vtable_of(this), F_HWND, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: CreateForHwndFn = std::mem::transmute(orig);
    if again {
        return f(this, device, hwnd, desc, fullscreen, output, pp);
    }
    let mark = Mark::set(&IN_CREATE_OBJ, this);
    let hr = f(this, device, hwnd, desc, fullscreen, output, pp);
    drop(mark);
    let _ = catch_unwind(AssertUnwindSafe(|| after_create(hr, device, pp, "CreateSwapChainForHwnd")));
    // the window the picture is shown in: hide its mouse presses and wheel from the game while the studio is open
    if hr >= 0 {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if let Some(line) = crate::input::hooks::guard_window(hwnd as usize) {
                log(&line);
            }
        }));
    }
    hr
}

unsafe extern "system" fn hk_create_for_core_window(
    this: *mut c_void,
    device: *mut c_void,
    window: *mut c_void,
    desc: *const c_void,
    output: *mut c_void,
    pp: *mut *mut c_void,
) -> HRESULT {
    let again = reentered(&IN_CREATE_OBJ, this);
    let orig = chain_target(&FACTORIES, vtable_of(this), F_CORE, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: CreateForCoreWindowFn = std::mem::transmute(orig);
    if again {
        return f(this, device, window, desc, output, pp);
    }
    let mark = Mark::set(&IN_CREATE_OBJ, this);
    let hr = f(this, device, window, desc, output, pp);
    drop(mark);
    let _ = catch_unwind(AssertUnwindSafe(|| after_create(hr, device, pp, "CreateSwapChainForCoreWindow")));
    hr
}

unsafe extern "system" fn hk_create_for_composition(
    this: *mut c_void,
    device: *mut c_void,
    desc: *const c_void,
    output: *mut c_void,
    pp: *mut *mut c_void,
) -> HRESULT {
    let again = reentered(&IN_CREATE_OBJ, this);
    let orig = chain_target(&FACTORIES, vtable_of(this), F_COMP, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: CreateForCompositionFn = std::mem::transmute(orig);
    if again {
        return f(this, device, desc, output, pp);
    }
    let mark = Mark::set(&IN_CREATE_OBJ, this);
    let hr = f(this, device, desc, output, pp);
    drop(mark);
    let _ = catch_unwind(AssertUnwindSafe(|| after_create(hr, device, pp, "CreateSwapChainForComposition")));
    hr
}

// ---- Present ----
unsafe extern "system" fn hk_present(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
    let again = reentered(&IN_PRESENT_OBJ, this);
    let orig = chain_target(&SWAPCHAINS, vtable_of(this), S_PRESENT, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: PresentFn = std::mem::transmute(orig);
    if again {
        return f(this, sync, flags);
    }
    PRESENT_HITS.fetch_add(1, Relaxed);
    let _mark = Mark::set(&IN_PRESENT_OBJ, this);
    if flags & DXGI_PRESENT_TEST != 0 || UNINSTALLED.load(Relaxed) || IN_PRESENT.replace(true) {
        // Test presents draw nothing; a nested call (this Present reached through another hooked Present)
        // was already handled by the outer hook.
        return f(this, sync, flags);
    }
    let drew = catch_unwind(AssertUnwindSafe(|| present_gate(this))).unwrap_or(false);
    if !drew {
        IN_PRESENT.set(false);
    }
    let hr = f(this, sync, flags);
    IN_PRESENT.set(false);
    hr
}

unsafe extern "system" fn hk_present1(this: *mut c_void, sync: u32, flags: u32, params: *const c_void) -> HRESULT {
    let again = reentered(&IN_PRESENT_OBJ, this);
    let orig = chain_target(&SWAPCHAINS, vtable_of(this), S_PRESENT1, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: Present1Fn = std::mem::transmute(orig);
    if again {
        return f(this, sync, flags, params);
    }
    PRESENT_HITS.fetch_add(1, Relaxed);
    let _mark = Mark::set(&IN_PRESENT_OBJ, this);
    if flags & DXGI_PRESENT_TEST != 0 || UNINSTALLED.load(Relaxed) || IN_PRESENT.replace(true) {
        return f(this, sync, flags, params);
    }
    let drew = catch_unwind(AssertUnwindSafe(|| present_gate(this))).unwrap_or(false);
    if !drew {
        IN_PRESENT.set(false);
    }
    let hr = f(this, sync, flags, params);
    IN_PRESENT.set(false);
    hr
}

/// Which swapchain draws (`cac_dxgi_pure::should_draw`): with a frame-generation wrapper hooked, the wrapper's Present
/// draws and the native swapchain it presents into only passes through (a nested native Present on the wrapper's own
/// thread never gets here: `IN_PRESENT` is still set by the wrapper's hook). No wrapper: unchanged, the native
/// swapchain draws. Returns what `on_present` returns (true = selected as the draw target).
unsafe fn present_gate(sc: *mut c_void) -> bool {
    let wrapper = WRAPPER_SC.load(Acquire);
    let is_wrapper = wrapper != 0 && wrapper == sc as usize;
    if wrapper == 0 {
        return on_present(sc, false);
    }
    let now = GetTickCount64();
    if is_wrapper {
        WRAPPER_LAST_MS.store(now.max(1), Release);
    }
    let last = WRAPPER_LAST_MS.load(Acquire);
    let draws = should_draw(DrawInputs {
        policy: policy(),
        this_is_wrapper: is_wrapper,
        wrapper_hooked: true,
        wrapper_idle_ms: (last != 0).then(|| now.saturating_sub(last)),
    });
    if !draws {
        let n = NATIVE_SKIPPED.fetch_add(1, Relaxed) + 1;
        if n == 1 || n % 6000 == 0 {
            log(&format!(
                "dxgi: overlay target: native swapchain {sc:#x?} draws nothing, the wrapper swapchain {wrapper:#x?} does (native presents passed through: {n})"
            ));
        }
        return false;
    }
    on_present(sc, is_wrapper)
}

/// Everything done before the real Present: counters, first-call log, then the overlay (when a mode is set).
/// Returns true if this swapchain was selected as the active draw target.
unsafe fn on_present(sc: *mut c_void, is_wrapper: bool) -> bool {
    let now = GetTickCount64();
    let tid = GetCurrentThreadId();
    let ev = STATS.record(tid, now);
    if ev.first {
        let q = REGISTRY.queue_of(sc as usize);
        let desc = match get_desc(sc) {
            Some(d) => format!("{}x{} format {} buffers {} swap_effect {} flags {:#x} hwnd {:#x}", d.width, d.height, d.format, d.buffer_count, d.swap_effect, d.flags, d.hwnd),
            None => "GetDesc failed".to_string(),
        };
        log(&format!(
            "present: first call tid {tid} swapchain {sc:#x?} queue {} registered={} {desc}",
            q.map_or("none".to_string(), |q| format!("{q:#x}")),
            q.is_some()
        ));
    }
    if let Some(r) = ev.report {
        log(&format!(
            "present: {} calls, {:.1}/s over the last {} ms, thread switches {} (last window {}), this tid {tid}, skipped busy {}, ignored other swapchains {}, overlay errors {}",
            r.calls,
            r.rate(),
            r.window_ms,
            r.switches_total,
            r.switches_window,
            SKIPPED_BUSY.load(Relaxed),
            IGNORED.load(Relaxed),
            STRIKES.total_errors()
        ));
    }
    let role = if is_wrapper { REGISTRY.take_over(sc as usize, now) } else { REGISTRY.decide(sc as usize, now) };
    let generation = match role {
        Role::Draw { generation } => {
            generation
        }
        Role::Ignore => {
            // `Registry::decide` already moves the drawn swapchain to the one presenting once the old one has been
            // silent for STALE_MS; the only extra here is to say when a swapchain was never registered at all.
            if REGISTRY.queue_of(sc as usize).is_none() && !LOGGED_UNREGISTERED.swap(true, Relaxed) {
                log(&format!(
                    "present: swapchain {sc:#x?} was not created through our hooks; no queue known, nothing drawn on it"
                ));
            }
            if IGNORED.fetch_add(1, Relaxed) == 0 {
                log(&format!("present: swapchain {sc:#x?} is not the registered one; passed through untouched"));
            }
            return false;
        }
    };
    // Another thread is inside the overlay: frame generation presents its generated frames from a pacer thread while
    // the real frame is still being drawn on. Skipping went out as frames with no menu (a flicker with dynamic frame
    // generation, Fluxer 12-17), so wait a little (bounded: a resize holding the lock costs at most this, never a hang).
    let held = BUSY.try_lock().or_else(|| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(BUSY_WAIT_MS);
        loop {
            std::thread::yield_now();
            if let Some(h) = BUSY.try_lock() {
                break Some(h);
            }
            if std::time::Instant::now() >= until {
                break None;
            }
        }
    });
    let Some(held) = held else {
        SKIPPED_BUSY.fetch_add(1, Relaxed);
        return true;
    };
    let Some(st) = state(&held) else { return true };
    if ev.report.is_some() && st.used {
        let s = st.overlay.stats();
        log(&format!(
            "present: overlay drawn {}, waited for the GPU {}, shown without the menu (GPU behind) {}, uploads deferred {}",
            s.drawn, s.ring_waits, s.skipped_ring_busy, s.skipped_upload_busy
        ));
    }

    if st.seen_gen != generation {
        if st.used {
            let overlay = &mut st.overlay;
            let _ = guard::guarded(|| overlay.reset());
            st.used = false;
        }
        st.seen_gen = generation;
        st.reported = (0, 0);
        log(&format!("present: swapchain {sc:#x?} is now the one drawn on (generation {generation})"));
    }
    if st.reported == (0, 0) {
        if let Some(d) = get_desc(sc) {
            st.reader.report_target(d.width, d.height);
            st.reported = (d.width, d.height);
        }
    }

    if LOGGED_TARGET.swap(sc as usize, Relaxed) != sc as usize {
        log(&format!(
            "dxgi: overlay target: drawing on the {} swapchain {sc:#x?} (overlay_before_fg = {}, wrapper swapchain {}); the menu is drawn {} frame generation",
            if is_wrapper { "WRAPPER" } else { "native" },
            policy().name(),
            match WRAPPER_SC.load(Relaxed) {
                0 => "none seen".to_string(),
                w => format!("{w:#x}"),
            },
            if is_wrapper { "BEFORE" } else { "after any" }
        ));
    }
    st.overlay.set_unwrap(if is_wrapper { WRAPPER_UNWRAP.load(Acquire) } else { 0 });
    let mode = current_mode();
    let queue = REGISTRY.queue_of(sc as usize).unwrap_or(0) as *mut c_void;
    let canvas = matches!(mode, Mode::Canvas);
    if matches!(mode, Mode::Off) || (canvas && !st.reader.visible()) {
        return true; // observing only, or the studio is closed
    }
    let State { overlay, reader, .. } = st;
    let result = {
        let frame = if canvas { reader.acquire() } else { None };
        guard::guarded(|| overlay.present(sc, queue, frame.as_ref(), mode))
    };
    st.used = true;
    // the overlay dropped a frame it could not use (busy upload buffer, no texture yet, size mismatch): ask for everything again
    if st.overlay.take_full_request() {
        st.reader.request_full();
    }
    match result {
        Ok(Ok(())) => STRIKES.on_ok(),
        failure => {
            let what = match failure {
                Ok(Err(e)) => format!("{e} / {e:?}"),
                Err(fault) => format!("fault in the overlay: {fault:?}"),
                Ok(Ok(())) => unreachable!(),
            };
            let act = STRIKES.on_error(now);
            if act.log {
                log(&format!("present: Overlay::present failed: {what} (error {} so far)", STRIKES.total_errors()));
            }
            if act.disable {
                log("present: three overlay errors in a row: drawing is off (mode Off), still observing");
                let overlay = &mut st.overlay;
                let _ = guard::guarded(|| overlay.reset());
                st.used = false;
            }
        }
    }
    if let Some(size) = st.overlay.backbuffer_size() {
        if size != st.reported {
            st.reader.report_target(size.0, size.1);
            st.reported = size;
        }
    }
    true
}

// ---- ResizeBuffers ----
/// Before a real ResizeBuffers on the drawn swapchain: waits (bounded) for the overlay to be free, lets it drop
/// its references to the back buffers, and returns the guard so the overlay stays out of the way until the
/// resize is over. `None` = nothing to do (not the drawn swapchain) or the lock stayed busy.
unsafe fn resize_enter(sc: *mut c_void, what: &str) -> Option<Held<'static>> {
    if REGISTRY.primary() != sc as usize {
        return None;
    }
    let Some(held) = BUSY.lock_spin(2000, sleep_1ms) else {
        log(&format!("{what}: overlay busy for 2 s; resizing without before_resize (risk: buffers still referenced)"));
        return None;
    };
    let st = state(&held)?;
    if st.used {
        let overlay = &mut st.overlay;
        let full = guard::guarded(|| overlay.before_resize());
        if RESIZES_LOGGED.fetch_add(1, Relaxed) < 20 {
            log(&format!("{what}: swapchain {sc:#x?} before_resize -> {full:?}"));
        }
        if matches!(full, Ok(true)) {
            st.reader.request_full();
        }
    }
    Some(held)
}

/// After the real ResizeBuffers: report the new backbuffer size.
unsafe fn resize_leave(sc: *mut c_void, hr: HRESULT, held: &Held<'static>, what: &str) {
    let Some(st) = state(held) else { return };
    if hr < 0 {
        log(&format!("{what}: swapchain {sc:#x?} failed hr={hr:#x}"));
        return;
    }
    if let Some(d) = get_desc(sc) {
        st.reader.report_target(d.width, d.height);
        st.reported = (d.width, d.height);
        if RESIZES_LOGGED.load(Relaxed) < 20 {
            log(&format!("{what}: swapchain {sc:#x?} now {}x{} format {}", d.width, d.height, d.format));
        }
    }
}

unsafe extern "system" fn hk_resize(this: *mut c_void, count: u32, w: u32, h: u32, fmt: u32, flags: u32) -> HRESULT {
    let again = reentered(&IN_RESIZE_OBJ, this);
    let orig = chain_target(&SWAPCHAINS, vtable_of(this), S_RESIZE, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: ResizeFn = std::mem::transmute(orig);
    if again {
        return f(this, count, w, h, fmt, flags);
    }
    let _mark = Mark::set(&IN_RESIZE_OBJ, this);
    if UNINSTALLED.load(Relaxed) || IN_RESIZE.replace(true) {
        return f(this, count, w, h, fmt, flags);
    }
    let held = catch_unwind(AssertUnwindSafe(|| resize_enter(this, "resize"))).unwrap_or(None);
    let hr = f(this, count, w, h, fmt, flags);
    if let Some(held) = held {
        let _ = catch_unwind(AssertUnwindSafe(|| resize_leave(this, hr, &held, "resize")));
    }
    IN_RESIZE.set(false);
    hr
}

unsafe extern "system" fn hk_resize1(
    this: *mut c_void,
    count: u32,
    w: u32,
    h: u32,
    fmt: u32,
    flags: u32,
    node_mask: *const u32,
    queues: *const *mut c_void,
) -> HRESULT {
    let again = reentered(&IN_RESIZE_OBJ, this);
    let orig = chain_target(&SWAPCHAINS, vtable_of(this), S_RESIZE1, again);
    if orig == 0 {
        return DXGI_ERROR_INVALID_CALL;
    }
    let f: Resize1Fn = std::mem::transmute(orig);
    if again {
        return f(this, count, w, h, fmt, flags, node_mask, queues);
    }
    let _mark = Mark::set(&IN_RESIZE_OBJ, this);
    if UNINSTALLED.load(Relaxed) || IN_RESIZE.replace(true) {
        return f(this, count, w, h, fmt, flags, node_mask, queues);
    }
    let held = catch_unwind(AssertUnwindSafe(|| resize_enter(this, "resize1"))).unwrap_or(None);
    let hr = f(this, count, w, h, fmt, flags, node_mask, queues);
    if let Some(held) = held {
        let _ = catch_unwind(AssertUnwindSafe(|| resize_leave(this, hr, &held, "resize1")));
    }
    IN_RESIZE.set(false);
    hr
}

// ---- slot repair ----
/// Puts our hook back in any factory / swapchain slot another overlay replaced without chaining to us, and chains
/// to that overlay's hook so both run. Swapchain slots are left alone while presents still reach us (the other
/// overlay chains through us already).
unsafe fn repair_table(table: &'static Table, what: &str, slots: &[usize; 4], ours_of: fn(usize) -> usize, chained: bool) {
    for e in table.iter() {
        let vt = e.vtable.load(Acquire);
        if vt == 0 {
            continue;
        }
        for kind in 0..4 {
            let orig = e.orig[kind].load(Acquire);
            if orig == 0 {
                continue;
            }
            let addr = vt + slots[kind] * 8;
            let cur = *(addr as *const usize);
            if cur == ours_of(kind) || cur == 0 {
                continue;
            }
            if chained {
                if !LOGGED_CHAINED.swap(true, Relaxed) {
                    log(&format!(
                        "dxgi: {what} slot {kind} now {cur:#x} ({}), but calls still reach our hooks (chained); left as is",
                        owner_name(cur)
                    ));
                }
                continue;
            }
            let n = e.rehooks[kind].load(Relaxed);
            if n >= MAX_REHOOKS {
                continue;
            }
            e.rehooks[kind].store(n + 1, Relaxed);
            if cur != orig {
                e.orig[kind].store(cur, Release); // stored before the slot changes, as in `hook_kind`
            }
            let ok = write_word(addr, ours_of(kind));
            log(&format!(
                "dxgi: {what} slot {kind} (vtable {vt:#x}) was replaced by {cur:#x} ({}); re-hooked={ok}, chaining to it ({}/{MAX_REHOOKS})",
                owner_name(cur),
                n + 1
            ));
        }
    }
}

/// One pass, about once a second from the maintenance thread: log when no swapchain was seen 20 s after install,
/// repair slots another overlay overwrote.
unsafe fn maintain() {
    if UNINSTALLED.load(Relaxed) {
        return;
    }
    let ticks = MAINTAIN_TICKS.fetch_add(1, Relaxed) + 1;
    if ticks == 20 && REGISTRY.primary() == 0 && !LOGGED_NO_SWAPCHAIN.swap(true, Relaxed) {
        log("dxgi: no swapchain seen 20 s after install (the game or another overlay created it outside our factory hooks)");
    }
    let Some(_lock) = INSTALL_LOCK.try_lock() else { return };
    let hits = PRESENT_HITS.load(Relaxed);
    let reaching = hits != LAST_PRESENT_HITS.swap(hits, Relaxed);
    repair_table(&FACTORIES, "factory", &FACTORY_SLOTS, factory_ours, false);
    repair_table(&SWAPCHAINS, "swapchain", &SWAPCHAIN_SLOTS, swapchain_ours, reaching);
}

// ---- install / uninstall ----
#[derive(Debug, Default, Clone)]
pub struct InstallReport {
    /// What the host's import of `CreateDXGIFactory1` / `2` pointed at before the patch (the next in chain).
    pub iat_create1: Option<usize>,
    pub iat_create2: Option<usize>,
    /// File names of the modules owning those old values (Menyoo's proxy shows up as its own dxgi.dll).
    pub iat_owners: Vec<String>,
    /// A throwaway factory was created and hooked at install time (covers a factory made before the patch).
    pub probe_factory_hooked: bool,
}

/// Patches the host's import `dxgi.dll!name` to `ours`, storing the old value in `store` before the write.
unsafe fn patch_import(base: usize, name: &str, ours: usize, store: &AtomicUsize) -> Option<usize> {
    let slot_addr = iat::import_slot(base, "dxgi.dll", name)?;
    let cur = *(slot_addr as *const usize);
    if cur == ours {
        return None;
    }
    store.store(cur, Release); // a call through the slot right after the write must find the original
    let old = iat::patch(base, "dxgi.dll", name, ours)?;
    store.store(old, Release);
    Some(old)
}

/// Installs the hooks (call from the worker thread, never from DllMain). `mode` is the starting mode (`Off` =
/// observe and log only), `reader` the receiving end of the canvas publication.
pub fn install(mode: Mode, reader: Reader) -> Result<InstallReport, String> {
    if !INSTALL_ONCE.first() {
        return Err("the DXGI hooks are already installed".into());
    }
    // SAFETY: runs on the worker thread before any of our hooks exists; see each block.
    unsafe {
        MODE.store(mode.to_words());
        let cfg_value = crate::wears_logic::parse_value(&crate::read_render_cfg(), "overlay_before_fg");
        let (pol, understood) = OverlayBeforeFg::parse(cfg_value.as_deref());
        POLICY.store(
            match pol {
                OverlayBeforeFg::Auto => 0,
                OverlayBeforeFg::On => 1,
                OverlayBeforeFg::Off => 2,
            },
            Relaxed,
        );
        log(&format!(
            "dxgi: overlay_before_fg = {}{} (auto: the menu is drawn from the frame-generation wrapper swapchain, before frame generation, when one exists; off: always the native swapchain)",
            pol.name(),
            if understood { "" } else { " (value not understood, using auto)" }
        ));
        STRIKES.reset();
        // Written once, before the first hook can run (`StateCell`).
        *STATE.0.get() = Some(State { overlay: Overlay::new(), reader, seen_gen: u32::MAX, used: false, reported: (0, 0) });

        let mut rep = InstallReport::default();
        let base = iat::host_base();
        rep.iat_create1 = patch_import(base, "CreateDXGIFactory1", hk_create_factory1 as *const () as usize, &ORIG_CF1);
        rep.iat_create2 = patch_import(base, "CreateDXGIFactory2", hk_create_factory2 as *const () as usize, &ORIG_CF2);
        for (name, old) in [("CreateDXGIFactory1", rep.iat_create1), ("CreateDXGIFactory2", rep.iat_create2)] {
            match old {
                Some(o) => {
                    let owner = owner_name(o);
                    log(&format!("dxgi: host import dxgi.dll!{name} patched; old value {o:#x} owned by {owner} (the next in chain)"));
                    rep.iat_owners.push(owner);
                }
                None => log(&format!("dxgi: host import dxgi.dll!{name} not patched (not imported, or already ours)")),
            }
        }

        // The vtable is shared by every factory of the class: one factory made now also catches the factory
        // the host created before our patch, so its later CreateSwapChain* calls come through our hooks.
        let mut create1 = ORIG_CF1.load(Acquire);
        if create1 == 0 {
            let name: Vec<u16> = "dxgi.dll\0".encode_utf16().collect();
            let m = GetModuleHandleW(name.as_ptr());
            if !m.is_null() {
                if let Some(p) = GetProcAddress(m, b"CreateDXGIFactory1\0".as_ptr()) {
                    create1 = p as usize;
                    ORIG_CF1.store(create1, Release);
                }
            }
        }
        if create1 != 0 {
            let f: CreateFactory1Fn = std::mem::transmute(create1);
            let mut obj: *mut c_void = std::ptr::null_mut();
            match guard::guarded(|| f(&IID_FACTORY1, &mut obj)) {
                Ok(hr) if hr >= 0 && !obj.is_null() => {
                    hook_factory(obj, "install probe");
                    release(obj);
                    rep.probe_factory_hooked = true;
                }
                other => log(&format!("dxgi: probe factory not made: {other:?}")),
            }
        }

        // The DLL pins itself in `start`; pin again here so the thunks above can never be unloaded.
        let mut pinned: HMODULE = std::ptr::null_mut();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            hk_present as *const () as usize as *const u16,
            &mut pinned,
        );

        if rep.iat_create1.is_none() && rep.iat_create2.is_none() && !rep.probe_factory_hooked {
            return Err("neither the host's dxgi imports could be patched nor a probe factory hooked".into());
        }
        // Slot repair runs on its own thread (a once-a-second pass), so no other file needs to call it.
        let spawned = std::thread::Builder::new().name("dxgi-maintain".into()).spawn(|| {
            while !UNINSTALLED.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let _ = catch_unwind(AssertUnwindSafe(|| maintain()));
            }
        });
        if let Err(e) = spawned {
            log(&format!("dxgi: maintenance thread not started ({e}); slots will not be repaired"));
        }
        log(&format!(
            "dxgi: installed (mode {:?}); orders in the chain: game -> ours -> whoever was there before; a tool that hooks later runs before us",
            current_mode()
        ));
        Ok(rep)
    }
}

/// Puts back every vtable entry and import slot that still holds our pointer (one another tool hooked on top
/// of ours stays; our hook then simply passes through), releases the overlay. The DLL stays loaded. Never call
/// from DllMain.
pub fn uninstall() {
    if UNINSTALLED.swap(true, AcqRel) {
        return;
    }
    // SAFETY: restoring words this module wrote; each is compared with our pointer first.
    unsafe {
        let base = iat::host_base();
        for (name, ours, orig) in [
            ("CreateDXGIFactory1", hk_create_factory1 as *const () as usize, ORIG_CF1.load(Acquire)),
            ("CreateDXGIFactory2", hk_create_factory2 as *const () as usize, ORIG_CF2.load(Acquire)),
        ] {
            if let Some(slot_addr) = iat::import_slot(base, "dxgi.dll", name) {
                if orig != 0 && *(slot_addr as *const usize) == ours {
                    iat::patch(base, "dxgi.dll", name, orig);
                } else {
                    log(&format!("dxgi: uninstall: import {name} no longer ours; left as is"));
                }
            }
        }
        let _lock = INSTALL_LOCK.lock_spin(2000, sleep_1ms);
        for (table, slots, ours_of) in [
            (&FACTORIES, &FACTORY_SLOTS, factory_ours as fn(usize) -> usize),
            (&SWAPCHAINS, &SWAPCHAIN_SLOTS, swapchain_ours as fn(usize) -> usize),
        ] {
            for e in table.iter() {
                let vt = e.vtable.load(Acquire);
                if vt == 0 {
                    continue;
                }
                for kind in 0..4 {
                    let orig = e.orig[kind].load(Acquire);
                    let addr = vt + slots[kind] * 8;
                    if orig != 0 && *(addr as *const usize) == ours_of(kind) {
                        write_word(addr, orig);
                    }
                }
            }
        }
        // Calls already inside a hook finish on their own; the overlay is released once none is in it.
        match BUSY.lock_spin(2000, sleep_1ms) {
            Some(held) => {
                if let Some(st) = state(&held) {
                    if st.used {
                        let overlay = &mut st.overlay;
                        let _ = guard::guarded(|| overlay.release());
                        st.used = false;
                    }
                }
            }
            None => log("dxgi: uninstall: overlay still busy after 2 s; not released"),
        }
        let mut pinned: HMODULE = std::ptr::null_mut();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            hk_present as *const () as usize as *const u16,
            &mut pinned,
        );
    }
    log("dxgi: uninstalled");
}
