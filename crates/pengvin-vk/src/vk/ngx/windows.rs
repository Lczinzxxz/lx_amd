//! The Windows NGX adapter uses the SDK's C entry points and MSVC ABI.

use std::ffi::{c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use super::{CORE, NgxParams};
use crate::vk::dlssg::symbol;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, reserved: *mut c_void, flags: u32) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

pub(super) fn folder() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|why| why.to_string())?;
    let root = executable.parent().ok_or("no LX AMD executable directory")?;
    Ok(root.join("deps").join("lx-ngx"))
}

pub(super) fn open() -> Result<(*mut c_void, PathBuf), String> {
    const DLL_LOAD_DIR_AND_SYSTEM32: u32 = 0x100 | 0x800;
    let path = folder()?.join(CORE);
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the absolute UTF-16 path is NUL terminated. Dependencies resolve
    // beside the bridge or in Windows' system directory.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), DLL_LOAD_DIR_AND_SYSTEM32) };
    if module.is_null() {
        return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
    }
    // SAFETY: the checked symbol is the version function exported by the bridge.
    let version = unsafe { symbol::<unsafe extern "C" fn() -> u32>(module, c"LxNgxAbi").map(|version| version()) };
    if !matches!(version, Ok(1)) {
        unsafe { FreeLibrary(module) };
        return Err(format!("{}: incompatible LX AMD NGX adapter", path.display()));
    }
    Ok((module, path))
}

type Set<T> = unsafe extern "C" fn(*mut NgxParams, *const c_char, T);
type Get<T> = unsafe extern "C" fn(*const NgxParams, *const c_char, *mut T) -> u32;

pub(super) struct Parameters {
    pub set_f32: Set<f32>,
    pub set_u32: Set<u32>,
    pub set_i32: Set<i32>,
    pub set_ptr: Set<*const c_void>,
    pub get_u64: Get<u64>,
    pub get_u32: Get<u32>,
    pub get_i32: Get<i32>,
    pub get_ptr: Get<*mut c_void>,
}

impl Parameters {
    // SAFETY: lib must be the loaded version-1 LX AMD NGX adapter.
    pub(super) unsafe fn load(lib: *mut c_void) -> Result<Self, String> {
        unsafe {
            Ok(Self {
                set_f32: symbol(lib, c"NVSDK_NGX_Parameter_SetF")?,
                set_u32: symbol(lib, c"NVSDK_NGX_Parameter_SetUI")?,
                set_i32: symbol(lib, c"NVSDK_NGX_Parameter_SetI")?,
                set_ptr: symbol(lib, c"NVSDK_NGX_Parameter_SetVoidPointer")?,
                get_u64: symbol(lib, c"NVSDK_NGX_Parameter_GetULL")?,
                get_u32: symbol(lib, c"NVSDK_NGX_Parameter_GetUI")?,
                get_i32: symbol(lib, c"NVSDK_NGX_Parameter_GetI")?,
                get_ptr: symbol(lib, c"NVSDK_NGX_Parameter_GetVoidPointer")?,
            })
        }
    }
}
