//! Windows' own DLLs, not files of the same name beside the program: ReShade and mod loaders come as `dxgi.dll`,
//! `opengl32.dll` or `winmm.dll`, meant for the game's folder. Loaded into the launcher, they sit between it and the
//! card's driver. The ones the program is linked against are delay-loaded (`build.rs`), and Windows takes a DLL that is
//! loaded already before it looks beside the program: so the right one is loaded first, from System32.

use std::ffi::c_void;
use std::sync::OnceLock;

/// Linked against: always loaded here. As in `build.rs`.
const LINKED: [&str; 4] = ["dxgi.dll", "opengl32.dll", "winmm.dll", "dwrite.dll"];
/// Loaded by name later on, by the driver or Windows: only where a file beside the program would be taken instead.
const LATER: [&str; 9] =
    ["d3d9.dll", "d3d10.dll", "d3d11.dll", "d3d12.dll", "dinput8.dll", "version.dll", "wininet.dll", "winhttp.dll", "dsound.dll"];

static PASSED_OVER: OnceLock<Vec<&'static str>> = OnceLock::new();

unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
}
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

/// ReShade joins every Vulkan program it was told of: it belongs in the title, not in the launcher or where shaders
/// are made. Its own setting for that, taken back in the title, which has the launcher's environment.
fn reshade_in_the_title_only() {
    const OFF: &str = "DISABLE_VK_LAYER_reshade_1";
    const OURS: &str = "PENGVIN_RESHADE_OFF";
    // SAFETY: nothing else of the program runs yet.
    unsafe {
        if !super::maps_the_title() {
            if std::env::var_os(OFF).is_none() {
                std::env::set_var(OFF, "1");
                std::env::set_var(OURS, "1");
            }
        } else if std::env::var_os(OURS).is_some() {
            std::env::remove_var(OFF);
            std::env::remove_var(OURS);
        }
    }
}

/// Before anything else of the program runs.
pub fn load() {
    reshade_in_the_title_only();
    let folder = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let beside = |name: &str| folder.as_ref().is_some_and(|folder| folder.join(name).exists());
    let mut over = Vec::new();
    for name in LINKED.into_iter().chain(LATER) {
        let there = beside(name);
        if there {
            over.push(name);
        }
        if there || LINKED.contains(&name) {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            // SAFETY: a terminated name; the module stays loaded. One that is missing is looked for again where it is used.
            unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        }
    }
    let _ = PASSED_OVER.set(over);
}

/// For the log, once there is one.
pub fn say() {
    if let Some(over) = PASSED_OVER.get().filter(|over| !over.is_empty()) {
        tracing::warn!(files = ?over, "files beside WingVIn have the names of Windows' own; Windows' own are used, these are not loaded");
    }
}
