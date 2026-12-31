//! The Windows side of the platform interface. Shared modules (../src) call `crate::platform::*`; the PengVIn build
//! has the same functions in src/platform.rs.


/// This thread may run game code. The Windows build is loaded by the title's own process and calls in only from the
/// title's threads, so every thread qualifies.
pub(crate) fn on_game_thread() -> bool {
    true
}

/// Host toast hook (Linux PengVIn ABI v1.0; no-op on standalone Windows DLL).
pub(crate) fn host_toast(_msg: &str, _duration_ms: u32) {}

/// Where shipped asset folders are looked for, in order: beside the DLL, then its `villain-wear-assets` folder.
pub(crate) fn asset_roots() -> Vec<std::path::PathBuf> {
    let Some(assets) = crate::beside("villain-wear-assets") else { return Vec::new() };
    let dll_dir = assets.parent().map(std::path::Path::to_path_buf);
    dll_dir.into_iter().chain(std::iter::once(assets)).collect()
}


/// The texture override (`tex_native`): fur-mask zone colours, mask eyes and stamps and add-on BC7 patches, drawn by
/// swapping the player's materials onto recoloured copies of the title's textures. Lead eye colours are `iris`'s
/// (`tex_stub` keeps the eye entry points as no-ops), so `draws_eyes` is false.
pub(crate) mod tex {
    use crate::tex_stub::{self as stub, EyeScope, Lead};

    pub(crate) fn enabled() -> bool {
        crate::tex_native::enabled()
    }
    /// The texture override draws the leads' eye colours itself (PengVIn): false here, `iris` does it.
    pub(crate) fn draws_eyes() -> bool {
        false
    }
    pub(crate) fn set_enabled(on: bool) {
        crate::tex_native::set_enabled(on);
    }
    /// Script-thread tick of the texture backend.
    pub(crate) fn tick() {
        crate::tex_native::tick();
    }
    /// `scope`: 0 = Lead, 1 = Global.
    pub(crate) fn set_eye_scope(scope: u8) {
        stub::set_eye_scope(if scope == 1 { EyeScope::Global } else { EyeScope::Lead });
    }
    /// `lead`: 0 = Lucia, 1 = Jason.
    pub(crate) fn set_eye_colour(lead: u8, rgb: Option<[u8; 3]>) -> bool {
        stub::set_eye_colour(if lead == 1 { Lead::Jason } else { Lead::Lucia }, rgb)
    }
    pub(crate) fn set_player_eye(rgb: Option<[u8; 3]>) -> bool {
        stub::set_player_eye(rgb)
    }
    pub(crate) fn private_eye_texture() -> u64 {
        stub::private_eye_texture()
    }
    /// The DLL's own texture drawer colours every zone.
    pub(crate) fn draws_nose_ears() -> bool {
        true
    }
    pub(crate) fn set_mask_colours_styled(name_hash: u64, zones: [Option<[u8; 3]>; crate::mask_texture::ZONES], eye: Option<[u8; 3]>, style: u8) -> bool {
        crate::tex_native::set_mask_colours_styled(name_hash, zones, eye, style)
    }
    pub(crate) fn register_custom_bc7(name_hash: u64, v_min: f32, v_max: f32, patch: crate::addon_host::Bc7PatchFn, user_data: usize) {
        // the same C signature on both sides of the add-on ABI
        let patch: crate::tex_pure::blocks::CustomBc7PatchFn = unsafe { std::mem::transmute(patch) };
        crate::tex_native::register_custom_bc7(name_hash, v_min, v_max, patch, user_data);
    }
    pub(crate) fn bump_custom_bc7(name_hash: u64) -> bool {
        crate::tex_native::bump_custom_bc7(name_hash)
    }
}

/// The native iris patch (`iris_native`): eye colours on Windows.
pub(crate) mod iris {
    /// Script-thread tick of the iris backend.
    pub(crate) fn tick() {
        crate::iris_native::tick();
    }

    pub(crate) fn available() -> bool {
        crate::iris_native::available()
    }
    pub(crate) fn set_want(model: u64, rgb: Option<[u8; 3]>, is_preview: bool) {
        crate::iris_native::set_want(model, rgb, is_preview);
    }
}

/// Discovers and loads Windows drop-in Villain Wear extension DLLs (e.g. `nsfwear.dll` beside
/// `winmm.dll` or in `NSFWear/nsfwear.dll`) exporting `villain_wear_addon_v1`.
pub(crate) fn discover_addons(data_dir: &std::path::Path) {
    use std::path::PathBuf;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    let mut candidates: Vec<PathBuf> = vec![
        data_dir.join("nsfwear.dll"),
        data_dir.join("NSFWear").join("nsfwear.dll"),
    ];
    if let Ok(entries) = std::fs::read_dir(data_dir.join("villain-wear-addons")) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
                candidates.push(p);
            }
        }
    }
    for dll_path in candidates {
        if !dll_path.is_file() {
            continue;
        }
        let wide: Vec<u16> = dll_path.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = unsafe { LoadLibraryW(wide.as_ptr()) };
        if h.is_null() {
            crate::log(&format!("addon_host: LoadLibraryW failed for {}", dll_path.display()));
            continue;
        }
        let sym = unsafe { GetProcAddress(h, b"villain_wear_addon_v1\0".as_ptr()) };
        let Some(sym) = sym else {
            crate::log(&format!(
                "addon_host: {} does not export villain_wear_addon_v1",
                dll_path.display()
            ));
            continue;
        };
        let init_fn: crate::addon_host::WearAddonInitFn = unsafe { std::mem::transmute(sym) };
        let dir = dll_path.parent().unwrap_or(data_dir).to_path_buf();
        crate::log(&format!("addon_host: loaded {}", dll_path.display()));
        crate::addon_host::register_addon(dir, init_fn);
    }
}


/// An export of the module holding `addr` (an add-on's init function), or None when it has no such export.
pub(crate) fn sibling_symbol(addr: usize, name: &std::ffi::CStr) -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
        GetProcAddress,
    };
    let mut m = std::ptr::null_mut();
    // SAFETY: FROM_ADDRESS reads the module list only; the add-on stays loaded for the process lifetime.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            addr as *const u16,
            &mut m,
        )
    };
    if found == 0 {
        return None;
    }
    unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize)
}

/// A log line for the platform's own log: none on Windows (`villain-wear.log` only).
pub(crate) fn host_log(_line: &str) {}

/// A head blob's vertex words were rewritten in place (face_mesh): VODKA's GPU copy needs the range handed to its
/// renderer (`face_refresh`). False = renderer not ready yet, write again later.
pub(crate) fn mesh_written(mem: usize, len: usize) -> bool {
    crate::face_refresh::mesh_written(mem, len)
}

/// Working set of this process in bytes.
pub(crate) fn rss_bytes() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the pseudo handle of this process and a correctly sized counters block.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (ok != 0).then_some(c.WorkingSetSize as u64)
}

/// CPU time (user + kernel, all threads) this process has used, in microseconds.
pub(crate) fn cpu_time_us() -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut create, mut exit, mut kernel, mut user) = (z, z, z, z);
    // SAFETY: the pseudo handle of this process and four FILETIME out-parameters.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut create, &mut exit, &mut kernel, &mut user) };
    let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)) / 10; // 100 ns units
    (ok != 0).then(|| t(kernel) + t(user))
}

/// Puts `text` on the Windows clipboard as CF_UNICODETEXT. False = the clipboard was busy or an allocation failed.
pub(crate) fn set_clipboard_text(text: &str) -> bool {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    // SAFETY: the block is GlobalAlloc'd for `bytes`, filled while locked, and either handed to the clipboard (which
    // owns it after a successful SetClipboardData) or freed here; the clipboard is closed on every path that opened it.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        let mut ok = false;
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if !mem.is_null() {
            let dst = GlobalLock(mem).cast::<u16>();
            if dst.is_null() {
                GlobalFree(mem);
            } else {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                GlobalUnlock(mem);
                EmptyClipboard();
                if SetClipboardData(CF_UNICODETEXT, mem).is_null() {
                    GlobalFree(mem);
                } else {
                    ok = true;
                }
            }
        }
        CloseClipboard();
        ok
    }
}
