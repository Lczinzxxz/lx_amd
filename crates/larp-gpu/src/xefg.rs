//! Intel XeSS frame generation (`LARP_XESS_FG=<2..4>`, the multiplier: 2x to 4x, within what the card offers) from
//! Intel's `libxess_fg.dll` and `libxell.dll` in `LARP_XESS_PATH`. Unlike [`crate::dlssfg`], whose own pacer shows
//! the frames it generates, XeSS FG is a swap chain: Intel's proxy is made in place of ours ([`swap_chain`]) and
//! generates and paces the frames itself at each present. It needs Intel's latency library (XeLL) beside it, whose
//! markers carry each frame's present id.
//!
//! Each frame's inputs are the ones the upscaler's dispatch gives frame generation ([`crate::dlssfg::dispatched`]:
//! our copies of its depth and motion vectors, its jitter and motion-vector scale, the camera), tagged on the list
//! that copies the frame into the back buffer ([`tag`]), with the picture before the title's interface planes as the
//! HUD-less picture: the interface is kept out of the generated frames. Works with any upscaler of the layer's (FSR,
//! XeSS, DLSS), not with the title's own (no dispatch of ours gives the inputs).
//!
//! Ported from MrEikka/jaxe (GPL-3.0, via Larp AMD and Clancy), `crates/jaxe-gpu/src/xefg.rs`. While its swap chain presents,
//! the LX internal generators ([`crate::dlssfg`]) stay off.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

type Handle = *mut c_void;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RV_ONLY_NOW: u32 = 1;
const UI_MODE_BACKBUFFER_HUDLESS: u32 = 4;
const LOG_WARNING: u32 = 2;

/// LARP_XESS_FG_UNLOCK gate: when on AND OptiScaler is beside larp.exe with a
/// known PE export, let XeFG's [`live`] pick a 2x multiplier without
/// LARP_XESS_FG and without DLSS-FG's own count. Default off. Bytes only:
/// reads at most 1 MiB of the candidate file, loads nothing, hooks nothing,
/// never touches libxess_fg.dll, libxell.dll, or OptiScaler.dll itself.
mod unlock {
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    const ENV: &str = "LARP_XESS_FG_UNLOCK";

    /// Names OptiScaler ships under beside larp.exe (proxy + ASI + plugin).
    const NAMES: &[&str] = &[
        "OptiScaler.dll", "dxgi.dll", "d3d12.dll", "winmm.dll",
        "version.dll", "dbghelp.dll", "wininet.dll", "winhttp.dll",
    ];

    /// Any one of these PE exports is enough to call the proxy wired.
    const WANTED: &[&[u8]] = &[
        b"D3D12CreateDevice",
        b"CreateDXGIFactory1",
        b"CreateDXGIFactory",
    ];

    fn env_on(get: &dyn Fn(&str) -> Option<String>) -> bool {
        matches!(
            get(ENV).as_deref().map(str::trim),
            Some("1" | "true" | "TRUE" | "on" | "ON" | "yes" | "YES"),
        )
    }

    fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
        let b = bytes.get(at..at.checked_add(2)?)?;
        Some(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
        let b = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// RVA-to-file-offset mapper backed by the section table.
    fn rva_to_file(bytes: &[u8], nt: usize, sections: usize, optional: usize, rva: u32) -> Option<usize> {
        let table = nt.checked_add(24)?.checked_add(optional)?;
        (0..sections).find_map(|n| {
            let at = table.checked_add(n.checked_mul(40)?)?;
            let vsize = u32_at(bytes, at.checked_add(8)?)?;
            let va = u32_at(bytes, at.checked_add(12)?)?;
            let raw = u32_at(bytes, at.checked_add(20)?)?;
            if rva >= va && rva < va.saturating_add(vsize.max(1)) {
                Some((raw as usize).saturating_add((rva - va) as usize))
            } else {
                None
            }
        })
    }

    /// Returns true when the PE export table of `bytes` carries any name in
    /// `wanted`. Bounded: scans at most 4096 names.
    fn exports_any(bytes: &[u8], wanted: &[&[u8]]) -> bool {
        if u16_at(bytes, 0) != Some(0x5A4D) { return false; }
        let Some(nt) = u32_at(bytes, 0x3C).map(|v| v as usize) else { return false; };
        if u32_at(bytes, nt) != Some(0x0000_4550) { return false; }
        let sections = u16_at(bytes, nt.wrapping_add(6)).unwrap_or(0) as usize;
        let optional = u16_at(bytes, nt.wrapping_add(20)).unwrap_or(0) as usize;
        if optional < 96 { return false; }
        let Some(magic) = u16_at(bytes, nt.wrapping_add(24)) else { return false; };
        let export_dir_at = match magic {
            0x10B => nt.wrapping_add(24).wrapping_add(96),
            0x20B => nt.wrapping_add(24).wrapping_add(112),
            _ => return false,
        };
        let Some(rva) = u32_at(bytes, export_dir_at) else { return false; };
        let Some(size) = u32_at(bytes, export_dir_at.wrapping_add(4)) else { return false; };
        if rva == 0 || size == 0 { return false; }
        let Some(dir) = rva_to_file(bytes, nt, sections, optional, rva) else { return false; };
        let count = u32_at(bytes, dir.wrapping_add(24)).unwrap_or(0) as usize;
        let Some(names_rva) = u32_at(bytes, dir.wrapping_add(32)) else { return false; };
        let Some(names) = rva_to_file(bytes, nt, sections, optional, names_rva) else { return false; };
        for i in 0..count.min(4096) {
            let Some(name_rva) = u32_at(bytes, names.wrapping_add(i.wrapping_mul(4))) else { break; };
            let Some(name_off) = rva_to_file(bytes, nt, sections, optional, name_rva) else { continue; };
            let slice = bytes.get(name_off..bytes.len().min(name_off.saturating_add(128))).unwrap_or(&[]);
            let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let name = &slice[..end];
            if wanted.iter().any(|w| *w == name) {
                return true;
            }
        }
        false
    }

    fn product_name_optiscaler(bytes: &[u8]) -> bool {
        let needle: Vec<u8> = "OptiScaler".encode_utf16().chain([0])
            .flat_map(u16::to_le_bytes).collect();
        bytes.windows(needle.len()).any(|w| w == needle)
    }

    fn optiscaler_with_export(bytes: &[u8]) -> bool {
        product_name_optiscaler(bytes) && exports_any(bytes, WANTED)
    }

    pub(crate) fn decide(
        env_get: &dyn Fn(&str) -> Option<String>,
        bin: Option<&Path>,
        read: &dyn Fn(&Path) -> Option<Vec<u8>>,
    ) -> bool {
        if !env_on(env_get) {
            return false;
        }
        let Some(bin) = bin else {
            tracing::warn!("LARP_XESS_FG_UNLOCK on; exe folder unknown; off");
            return false;
        };
        for name in NAMES {
            let path: PathBuf = bin.join(name);
            let Some(raw) = read(&path) else { continue; };
            let slice: &[u8] = &raw[..raw.len().min(1 << 20)];
            if optiscaler_with_export(slice) {
                tracing::info!(path = %path.display(),
                    "LARP_XESS_FG_UNLOCK on, OptiScaler export present; XeFG unlocked");
                return true;
            }
        }
        tracing::warn!(
            "LARP_XESS_FG_UNLOCK on, no OptiScaler with a known export beside larp.exe; off",
        );
        false
    }

    pub(crate) fn unlocked() -> bool {
        static CELL: OnceLock<bool> = OnceLock::new();
        *CELL.get_or_init(|| {
            let bin = std::env::current_exe().ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf));
            decide(
                &|k| std::env::var(k).ok(),
                bin.as_deref(),
                &|p| std::fs::read(p).ok(),
            )
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn pe_with_export(name: &str) -> Vec<u8> {
            let mut pe = vec![0u8; 0x600];
            pe[..2].copy_from_slice(b"MZ");
            pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            pe[0x80..0x84].copy_from_slice(b"PE\0\0");
            pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
            pe[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes());
            pe[0x98..0x9A].copy_from_slice(&0x10Bu16.to_le_bytes());
            pe[0xF8..0xFC].copy_from_slice(&0x1000u32.to_le_bytes());
            pe[0xFC..0x100].copy_from_slice(&128u32.to_le_bytes());
            let st = 0x188;
            pe[st..st + 8].copy_from_slice(b".edata\0\0");
            pe[st + 8..st + 12].copy_from_slice(&512u32.to_le_bytes());
            pe[st + 12..st + 16].copy_from_slice(&0x1000u32.to_le_bytes());
            pe[st + 16..st + 20].copy_from_slice(&512u32.to_le_bytes());
            pe[st + 20..st + 24].copy_from_slice(&0x400u32.to_le_bytes());
            pe[0x400 + 24..0x400 + 28].copy_from_slice(&1u32.to_le_bytes());
            pe[0x400 + 32..0x400 + 36].copy_from_slice(&0x1028u32.to_le_bytes());
            pe[0x428..0x42C].copy_from_slice(&0x1040u32.to_le_bytes());
            let bytes = name.as_bytes();
            pe[0x440..0x440 + bytes.len()].copy_from_slice(bytes);
            pe[0x440 + bytes.len()] = 0;
            for u in "OptiScaler".encode_utf16().chain([0]) {
                pe.extend_from_slice(&u.to_le_bytes());
            }
            pe
        }

        #[test]
        fn default_is_off() {
            let env = |_: &str| None;
            assert!(!decide(&env, None, &|_| None));
            let bin = PathBuf::from("Larp");
            assert!(!decide(&env, Some(&bin), &|_| Some(pe_with_export("D3D12CreateDevice"))));
        }

        #[test]
        fn env_on_without_optiscaler_is_off() {
            let env = |k: &str| (k == ENV).then(|| "1".to_owned());
            let bin = PathBuf::from("Larp");
            assert!(!decide(&env, Some(&bin), &|_| None));
        }

        #[test]
        fn env_on_with_optiscaler_and_wanted_export_unlocks() {
            let bytes = pe_with_export("D3D12CreateDevice");
            assert!(exports_any(&bytes, WANTED));
            assert!(product_name_optiscaler(&bytes));
            assert!(optiscaler_with_export(&bytes));
            let env = |k: &str| (k == ENV).then(|| "1".to_owned());
            let bin = PathBuf::from("Larp");
            assert!(decide(&env, Some(&bin),
                &|p| p.ends_with("OptiScaler.dll").then(|| bytes.clone())));
            let alt = pe_with_export("CreateDXGIFactory1");
            assert!(decide(&env, Some(&bin),
                &|p| p.ends_with("dxgi.dll").then(|| alt.clone())));
        }

        #[test]
        fn env_on_with_unknown_export_is_off() {
            let bytes = pe_with_export("SomeStrangerExport");
            assert!(!exports_any(&bytes, WANTED));
            assert!(!optiscaler_with_export(&bytes));
            let env = |k: &str| (k == ENV).then(|| "1".to_owned());
            let bin = PathBuf::from("Larp");
            assert!(!decide(&env, Some(&bin),
                &|p| p.ends_with("OptiScaler.dll").then(|| bytes.clone())));
        }

        #[test]
        fn env_on_with_wanted_export_but_no_optiscaler_product_name_is_off() {
            let full = pe_with_export("D3D12CreateDevice");
            let head = full[..0x600].to_vec();
            assert!(exports_any(&head, WANTED));
            assert!(!product_name_optiscaler(&head));
            assert!(!optiscaler_with_export(&head));
        }

        #[test]
        fn env_trim_and_true_values() {
            for v in ["1", "true", "on", "yes", " 1 ", "TRUE"] {
                let env = move |k: &str| (k == ENV).then(|| v.to_owned());
                assert!(env_on(&env), "{v:?}");
            }
            for v in ["", "0", "false", "off", "no", "maybe"] {
                let env = move |k: &str| (k == ENV).then(|| v.to_owned());
                assert!(!env_on(&env), "{v:?}");
            }
        }
    }
}

const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    destroy: unsafe extern "C" fn(Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const InitParams) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_destroy: unsafe extern "C" fn(Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();

/// XeSS picked as the frame generator in the settings (F10 or `settings.ini`'s `frame_generator = xess`).
static PICKED: AtomicBool = AtomicBool::new(false);
/// The multiplier as it stood when the swap chain was made: fixed for the run from then on.
static FROZEN: OnceLock<u32> = OnceLock::new();

/// Picks XeSS (or another generator) as the frame generator, from the settings.
pub(crate) fn pick(on: bool) {
    PICKED.store(on, Relaxed);
}

/// XeSS is picked in the settings.
pub(crate) fn picked() -> bool {
    PICKED.load(Relaxed)
}

/// The multiplier asked for now: `LARP_XESS_FG` (2 to 4), else, with XeSS picked in the settings, the frame
/// generation setting's (2x to 4x); anything else: off.
fn live() -> u32 {
    static ENV: OnceLock<u32> = OnceLock::new();
    let env = *ENV.get_or_init(|| std::env::var("LARP_XESS_FG").ok().and_then(|v| v.trim().trim_end_matches(['x', 'X']).parse().ok()).filter(|n| (2..=4).contains(n)).unwrap_or(0));
    if env > 0 {
        return env;
    }
    match crate::dlssfg::asked_count() {
        n if n > 0 && picked() => (n + 1).clamp(2, 4),
        _ if picked() && unlock::unlocked() => 2,
        _ => 0,
    }
}

/// The multiplier of this run (fixed once the swap chain is made; 0: off).
fn asked() -> u32 {
    FROZEN.get().copied().unwrap_or_else(live)
}

/// XeSS frame generation is asked for in this run (the upscaler dispatch then gathers its inputs).
pub(crate) fn on() -> bool {
    asked() > 0
}

fn generation_wanted(multiplier: u32, explicit: Option<u32>) -> bool {
    multiplier > 1 && explicit != Some(0)
}

fn wanted_now() -> bool {
    generation_wanted(asked(), crate::dlssfg::explicit_asked_count())
}

/// Intel's swap chain presents in this run (made at the swap chain's creation).
pub(crate) fn presents() -> bool {
    MULTIPLIER.load(Relaxed) > 1
}

/// Intel's swap chain could not be made in this run: the layer's own generators take over.
static FAILED: AtomicBool = AtomicBool::new(false);

/// XeSS FG holds this run's frame generation: asked for, and its swap chain has not failed.
pub(crate) fn takes_over() -> bool {
    on() && !FAILED.load(Relaxed)
}

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

static MULTIPLIER: AtomicU32 = AtomicU32::new(0);

/// Distinguish an actual generated present from initialization or fallback.
pub(crate) fn status() -> Option<String> {
    if !on() {
        return None;
    }
    if !wanted_now() {
        return Some(format!("Intel XeSS · {}", larp_core::i18n::text("menu.choice.off")));
    }
    let each = SHOWN_EACH.load(Relaxed);
    let multiplier = MULTIPLIER.load(Relaxed);
    Some(if each > 1 {
        format!("Intel XeSS {each}×")
    } else if multiplier > 1 {
        format!("Intel XeSS {multiplier}× · aguardando")
    } else {
        "Intel XeSS · indisponível nesta sessão".into()
    })
}

// (Each export goes to the field of its signature: the field names the type.)
#[allow(clippy::missing_transmute_annotations)]
fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    let dir = std::env::var_os("LARP_XESS_PATH")
        .map(std::path::PathBuf::from).filter(|p| p.is_absolute()).ok_or("LARP_XESS_PATH must be absolute")?;
    let open = |name: &str| -> Result<_, String> {
        use std::os::windows::ffi::OsStrExt as _;
        let path = dir.join(name);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: an absolute, terminated path. Dependencies resolve beside it or in System32.
        let module = unsafe {
            LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
        };
        if module.is_null() { Err(format!("{}: {}", path.display(), std::io::Error::last_os_error())) } else { Ok(module) }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    let find = |m, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export of the field's signature.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut v = Version::default();
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: room for the answer.
    if unsafe { get_version(&mut v) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        destroy: f!(fg, c"xefgSwapChainDestroy"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_destroy: f!(xell, c"xellDestroyContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
    })
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    id: u32,
    flags: u32,
    enabled: bool,
    tagged: bool,
    valid_inputs: u8,
    last_camera_position: Option<[f32; 3]>,
    tagged_camera_position: Option<[f32; 3]>,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    meter: Meter,
}

/// What a log line every 5 s says of the presents through Intel's swap chain: the times between them, the pictures
/// shown, XeLL's waits, and the frames generation paused for (no inputs, or switched off and on again).
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused; XeLL waited {:.1} ms a present, longest {:.1}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                self.sleep_ms / f64::from(self.presents.max(1)),
                self.sleep_longest_ms,
            );
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        let api = api().expect("XeSS contexts require a loaded SDK");
        // SAFETY: the proxy is released before its contexts are destroyed.
        unsafe {
            (api.destroy)(self.fg);
            (api.xell_destroy)(self.xell);
        }
    }
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

pub(crate) fn release_swap_chain() {
    if on() {
        *held() = None;
        SHOWN_EACH.store(0, Relaxed);
        MULTIPLIER.store(0, Relaxed);
    }
}

pub(crate) fn before_resize() {
    if on() && let Some(r) = held().as_mut() {
        set_enabled(api().expect("XeSS contexts require a loaded SDK"), r, false);
    }
}

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one, when XeSS FG is asked for; `None` (asked for or
/// not) leaves the plain one to the caller. Depth inverted, motion vectors at render size without jitter: the
/// title's (1.0.2.1); a frame of another kind is presented without generation.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if *FROZEN.get_or_init(live) == 0 || FAILED.load(Relaxed) {
        return None;
    }
    let made = make_swap_chain(factory, device, queue, hwnd, desc);
    if made.is_none() {
        FAILED.store(true, Relaxed);
    }
    made
}

fn make_swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    let api = api()?;
    let mut xell = null_mut();
    // SAFETY: the host device and room for the handle.
    if unsafe { (api.xell_create)(device.as_raw(), &mut xell) } != SUCCESS || xell.is_null() {
        tracing::warn!("XeSS frame generation: XeLL could not be made; presenting without it");
        return None;
    }
    // SAFETY: a made XeLL context. Latency reduction on (`bLowLatencyMode`, bit 0): Intel's swap chain generates
    // nothing while it is off ("Frame generation will be disabled if XeLL is not initialized and enabled",
    // xess_fg_developer_guide); each frame id is first given to `xellSleep` ([`sleep`]).
    let latency = unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) };
    if latency != SUCCESS {
        // SAFETY: no frame generation context owns this XeLL context.
        unsafe { (api.xell_destroy)(xell) };
        tracing::warn!(latency, "XeSS frame generation: XeLL could not be enabled; presenting without it");
        return None;
    }
    let mut fg = null_mut();
    // SAFETY: the host device and room for the handle.
    let made = unsafe { (api.create)(device.as_raw(), &mut fg) };
    if made != SUCCESS || fg.is_null() {
        unsafe { (api.xell_destroy)(xell) };
        tracing::warn!(made, "XeSS frame generation: not supported on this device; presenting without it");
        return None;
    }
    let flags = INIT_INVERTED_DEPTH;
    let running = Running {
        fg, xell, id: 0, flags, enabled: false, tagged: false, last_camera_position: None,
        tagged_camera_position: None, valid_inputs: 0, slept: None, meter: Meter::new(),
    };
    let mut props = Properties::default();
    // SAFETY: before initialization, the SDK returns the supported interpolation count.
    let result = unsafe { (api.properties)(fg, &mut props) };
    let Some(interpolated) = (result == SUCCESS).then(|| interpolations(asked(), props.max_supported_interpolations)).flatten() else {
        tracing::warn!(result, max = props.max_supported_interpolations, "XeSS frame generation: no supported interpolation");
        return None;
    };
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        // Reserve GPU memory only for the multiplier selected at launch.
        max_interpolated_frames: interpolated,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: UI_MODE_BACKBUFFER_HUDLESS,
    };
    let mut chain = null_mut();
    // SAFETY: live handles; the description, factory and queue outlive the call.
    let code = unsafe {
        (api.set_logging)(fg, LOG_WARNING, log, null_mut());
        let latency = (api.set_latency)(fg, xell);
        if latency == SUCCESS {
            let code = (api.init_from_desc)(fg, hwnd, desc, null(), queue.as_raw(), factory.as_raw(), &params);
            if code == SUCCESS { (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut chain) } else { code }
        } else {
            latency
        }
    };
    if code != SUCCESS || chain.is_null() {
        tracing::warn!(code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        return None;
    }
    // SAFETY: the SDK returns a reference to IDXGISwapChain4.
    let chain: IDXGISwapChain3 = unsafe { IDXGISwapChain4::from_raw(chain) }.cast().ok()?;
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        asked = asked(),
        most = props.max_supported_interpolations.saturating_add(1),
        multiplier = interpolated + 1,
        "XeSS frame generation: its swap chain presents"
    );
    *held() = Some(running);
    SHOWN_EACH.store(0, Relaxed);
    MULTIPLIER.store(interpolated + 1, Relaxed);
    Some(chain)
}

fn interpolations(multiplier: u32, supported: u32) -> Option<u32> {
    ((2..=4).contains(&multiplier) && supported > 0).then(|| (multiplier - 1).min(supported))
}

fn camera_teleported(previous: [f32; 3], current: [f32; 3]) -> bool {
    // Detect a world-space discontinuity independently of camera rotation.
    const DISTANCE: f32 = 128.0;
    let x = current[0] - previous[0];
    let y = current[1] - previous[1];
    let z = current[2] - previous[2];
    x * x + y * y + z * z >= DISTANCE * DISTANCE
}

#[cfg(test)]
mod tests {
    use super::{camera_teleported, interpolations};

    #[test]
    fn xess_resets_history_across_world_space_jumps() {
        let previous = [4000.0, -2000.0, 10.0];
        assert!(!camera_teleported(previous, previous));
        assert!(!camera_teleported(previous, [4072.0, -1940.0, 11.0]));
        assert!(camera_teleported(previous, [4096.0, -1904.0, 10.0]));
        assert!(camera_teleported(previous, [4000.0, -2000.0, 138.0]));
    }

    #[test]
    fn xess_respects_device_limits() {
        assert_eq!(interpolations(4, 1), Some(1));
        assert_eq!(interpolations(3, 3), Some(2));
        assert_eq!(interpolations(4, 3), Some(3));
        assert_eq!(interpolations(2, 0), None);
        assert_eq!(interpolations(0, 3), None);
    }
}

fn steady_resume() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| larp_core::switch::asked("LARP_XESS_FG_STEADY").unwrap_or(true))
}

fn register_valid_input(streak: &mut u8, active: bool) -> bool {
    *streak = streak.saturating_add(1);
    active || *streak >= 2
}

#[test]
fn xefg_needs_two_valid_inputs_after_a_pause() {
    let mut streak = 0;
    assert!(!register_valid_input(&mut streak, false));
    assert!(register_valid_input(&mut streak, false));
    assert!(register_valid_input(&mut 0, true));
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Tags the frame about to be presented, on `list` (the one that copies it into the back buffer): its depth and
/// motion vectors, `hudless` (the picture before the interface planes, in `hudless_state`, `size`) and constants.
/// Without inputs (no dispatch of the layer's upscaler this frame) generation pauses.
/// The caller retains the tagged resources until this list finishes on the GPU.
#[must_use]
pub(crate) fn tag(
    list: &ID3D12GraphicsCommandList,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
) -> Option<[ID3D12Resource; 2]> {
    if !presents() {
        return None;
    }
    let mut running = held();
    let r = running.as_mut()?;
    let api = api()?;
    let id = r.id;
    sleep(api, r);
    // SAFETY: a live XeLL context; markers of the frame's id.
    unsafe {
        for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
            (api.xell_marker)(r.xell, id, marker);
        }
    }
    r.tagged = false;
    r.tagged_camera_position = None;
    let Some(input) = crate::dlssfg::take_for_xefg() else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        return None;
    };
    if !wanted_now() {
        set_enabled(api, r, false);
        return None;
    }
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(made = r.flags, frame = want, "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)");
        }
        set_enabled(api, r, false);
        return None;
    }
    let was_enabled = r.enabled;
    let steady = steady_resume();
    if steady {
        if !register_valid_input(&mut r.valid_inputs, was_enabled) {
            return None;
        }
        // The Intel runtime accepts tags after generation has been enabled.
        set_enabled(api, r, true);
    }
    let tag = |kind: u32, res: &ID3D12Resource, size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    let (view, projection) = input.camera.map_or((IDENTITY, IDENTITY), |(v, p)| (flat(v), flat(p)));
    let teleported = r.last_camera_position.zip(input.camera_position)
        .is_some_and(|(previous, current)| camera_teleported(previous, current));
    let constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || !was_enabled || teleported),
        frame_render_time: 0.0,
    };
    let raw = list.as_raw();
    // SAFETY: a live context and an open list; the resources live until the list has run (the frame's copies are
    // kept by the next frame's dispatch only after this present).
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag(RES_DEPTH, &input.depth, input.vectors_size, rest));
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code == SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    if code != SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        set_enabled(api, r, false);
        // Earlier tags can already have recorded commands in the list.
        return Some([input.depth, input.vectors]);
    }
    if teleported {
        tracing::info!("XeSS frame generation: reset history after a world-space camera jump");
    }
    r.tagged_camera_position = input.camera_position;
    r.tagged = true;
    set_enabled(api, r, true);
    Some([input.depth, input.vectors])
}

/// XeLL's wait before the frame of `r.id`, once per id: the first XeLL call with a new id while latency reduction is on.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) {
        let started = std::time::Instant::now();
        // SAFETY: a live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) {
    if !on {
        r.valid_inputs = 0;
        r.last_camera_position = None;
        r.tagged_camera_position = None;
    }
    if r.enabled != on {
        // SAFETY: a live context.
        unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        r.enabled = on;
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
}

/// Right before the present call: the frame's id handed to the swap chain.
pub(crate) fn before_present() {
    if !presents() { return; }
    let mut running = held();
    // Not running: nothing to load (the loader's "not loaded" line is for a run that asked).
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    // A present without the normal tagging path still honors an explicit Off.
    if !wanted_now() {
        r.tagged = false;
        set_enabled(api, r, false);
    }
    // SAFETY: live contexts.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END);
        (api.set_present_id)(r.fg, r.id);
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START);
    }
}

/// Right after the present call: what the present showed.
pub(crate) fn after_present(result: windows::core::HRESULT) {
    if !presents() { return; }
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and room for the answer.
    let queried = unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END);
        (api.last_status)(r.fg, &mut status)
    };
    r.id = r.id.wrapping_add(1);
    let tagged_camera_position = r.tagged_camera_position.take();
    if result.0 != 0 || queried != SUCCESS {
        SHOWN_EACH.store(0, Relaxed);
        return;
    }
    r.meter.presented(status.frames_presented);
    // The next frame starts here on the presenting thread: XeLL's wait for it.
    sleep(api, r);
    if r.enabled && status.frame_gen_result < 0 {
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 20 {
            tracing::warn!(result = status.frame_gen_result, "XeSS frame generation: generating failed; paused for this frame");
        }
        set_enabled(api, r, false);
        return;
    }
    if let Some(position) = tagged_camera_position {
        r.last_camera_position = Some(position);
    }
    if r.tagged && status.frames_presented > 1 {
        crate::overlay::perf::presented_generated(status.frames_presented - 1);
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    } else {
        SHOWN_EACH.store(0, Relaxed);
    }
}

#[cfg(test)]
#[test]
fn xefg_live_off_overrides_the_startup_multiplier() {
    assert!(generation_wanted(2, None));
    assert!(generation_wanted(4, Some(1)));
    assert!(!generation_wanted(2, Some(0)));
    assert!(!generation_wanted(0, Some(3)));
}
