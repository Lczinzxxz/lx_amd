//! Windows compatibility shims for unmodified Windows VISE (`.asi`) and ViceHook (`.asi`)
//! plugins hosted inside `vise.dll`.
//!
//! Standard Windows VISE plugins expect `GetModuleHandleW(L"vise_core.dll")` to resolve `vise_core_*`
//! exports and locate `<VISE_ROOT>` via `GetModuleFileNameW`, and ViceHook plugins statically import
//! `ViceHook.dll`. Staging tiny `/NOENTRY` PE64 export-forwarder DLLs in `<data_dir>` (and built-in
//! bridge markers in `<data_dir>\plugins\`) and preloading them via `LoadLibraryW` binds all calls
//! directly into `vise.dll` through the Windows PE loader with zero API hooking.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const SHIM_VISE_CORE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/win_compat_shims/vise_core.dll"));
const SHIM_VICEHOOK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/win_compat_shims/ViceHook.dll"));
const SHIM_VISE_MENU: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/win_compat_shims/vise-menu.asi"));
const SHIM_VISE_VFS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/win_compat_shims/vise-vfs.asi"));
const SHIM_VISE_TEXTURES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/win_compat_shims/vise-textures.asi"));
const SHIM_VISE_LUAU: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/win_compat_shims/vise-luau.asi"));

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut std::ffi::c_void;
    fn FreeLibrary(h_lib_module: *mut std::ffi::c_void) -> i32;
}

/// Keeps preloaded Windows forwarder modules pinned for the duration of the VISE session.
pub struct PreloadedShims {
    handles: Vec<*mut std::ffi::c_void>,
}

// SAFETY: Win32 HMODULE handles are process-global opaque pointers freed only at shutdown.
unsafe impl Send for PreloadedShims {}
unsafe impl Sync for PreloadedShims {}

impl Drop for PreloadedShims {
    fn drop(&mut self) {
        for handle in self.handles.drain(..).rev() {
            if !handle.is_null() {
                unsafe {
                    let _ = FreeLibrary(handle);
                }
            }
        }
    }
}

fn wide_null(path: &Path) -> Vec<u16> {
    OsStr::new(path).encode_wide().chain(std::iter::once(0)).collect()
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = path.with_added_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            let _ = fs::remove_file(&tmp);
            // If another instance or the current process already mapped this DLL, keep it.
            if path.is_file() {
                Ok(())
            } else {
                Err(format!("{}: {rename_err}", path.display()))
            }
        }
    }
}

/// Returns the upstream VISE semver portion of `mod.toml`'s version (e.g. `"1.2.0-pengvin.2"` -> `"1.2.0"`).
fn upstream_version(mod_version: &str) -> &str {
    mod_version.split('-').next().filter(|s| !s.is_empty()).unwrap_or("1.2.0")
}

/// Creates the Windows VISE root layout inside `data_dir` (`plugins/` for our own forwarders only, the player's plugins
/// being in the mods folder, `vise-bundle.json`, and the export-forwarder DLLs) and preloads the core/bridge shims
/// so `GetModuleHandleW` and PE imports resolve into `vise.dll`.
pub fn prepare_and_preload(data_dir: &Path, mod_version: &str) -> Result<PreloadedShims, String> {
    let plugins_dir = data_dir.join("plugins");
    fs::create_dir_all(&plugins_dir).map_err(|e| format!("{}: {e}", plugins_dir.display()))?;

    let vise_core_path = data_dir.join("vise_core.dll");
    let vicehook_path = data_dir.join("ViceHook.dll");
    let menu_path = plugins_dir.join("vise-menu.asi");
    let vfs_path = plugins_dir.join("vise-vfs.asi");
    let textures_path = plugins_dir.join("vise-textures.asi");
    let luau_path = plugins_dir.join("vise-luau.asi");

    write_if_changed(&vise_core_path, SHIM_VISE_CORE)?;
    write_if_changed(&vicehook_path, SHIM_VICEHOOK)?;
    write_if_changed(&menu_path, SHIM_VISE_MENU)?;
    write_if_changed(&vfs_path, SHIM_VISE_VFS)?;
    write_if_changed(&textures_path, SHIM_VISE_TEXTURES)?;
    write_if_changed(&luau_path, SHIM_VISE_LUAU)?;

    let bundle_json = format!(
        "{{\n  \"version\": \"{}\",\n  \"host\": \"wingvin\"\n}}\n",
        upstream_version(mod_version)
    );
    write_if_changed(&data_dir.join("vise-bundle.json"), bundle_json.as_bytes())?;

    let mut handles = Vec::new();
    let preload: [PathBuf; 4] = [vise_core_path, vicehook_path, menu_path, vfs_path];
    for dll in preload {
        let wide = wide_null(&dll);
        let h = unsafe { LoadLibraryW(wide.as_ptr()) };
        if !h.is_null() {
            handles.push(h);
        }
    }
    Ok(PreloadedShims { handles })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pe_has_forwarder_substring(bytes: &[u8], needle: &[u8]) -> bool {
        bytes.len() > 0x100
            && &bytes[0..2] == b"MZ"
            && bytes.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn embedded_shims_are_pe64_forwarders_to_vise() {
        assert!(pe_has_forwarder_substring(SHIM_VISE_CORE, b"vise.vise_core_get_gameui_api"));
        assert!(pe_has_forwarder_substring(SHIM_VICEHOOK, b"vise.scriptRegister"));
        assert!(pe_has_forwarder_substring(SHIM_VICEHOOK, b"vise.nativeCall"));
        assert!(pe_has_forwarder_substring(SHIM_VISE_MENU, b"vise.vise_menu_get_ext_v1"));
        assert!(pe_has_forwarder_substring(SHIM_VISE_VFS, b"vise.vise_vfs_get_anim_catalog_v1"));
        assert!(pe_has_forwarder_substring(SHIM_VISE_TEXTURES, b"vise.vise_textures_plugin_init"));
        assert!(pe_has_forwarder_substring(SHIM_VISE_LUAU, b"vise.vise_luau_dev_status"));
    }

    #[test]
    fn upstream_version_strips_pengvin_suffix() {
        assert_eq!(upstream_version("1.2.0-pengvin.2"), "1.2.0");
        assert_eq!(upstream_version("1.2.0"), "1.2.0");
    }
}
