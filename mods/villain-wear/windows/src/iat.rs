//! Import-table patching of the host exe (shared by the DXGI hooks and the input hooks). Never called under
//! the loader lock: the worker thread does it after the game is found.

use std::sync::atomic::{AtomicBool, Ordering::*};

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

/// The address of the import-table entry of `dll!name` in the module at `base`; `None` if the module has no
/// such import (checked with plain reads of the exe's own headers).
pub fn import_slot(base: usize, dll: &str, name: &str) -> Option<usize> {
    let rd32 = |a: usize| unsafe { std::ptr::read_unaligned(a as *const u32) } as usize;
    let rd64 = |a: usize| unsafe { std::ptr::read_unaligned(a as *const u64) };
    let cstr = |a: usize| unsafe { std::ffi::CStr::from_ptr(a as *const std::ffi::c_char) }.to_string_lossy().into_owned();
    let pe = base + rd32(base + 0x3c);
    let imports = rd32(pe + 24 + 112 + 8);
    if imports == 0 {
        return None;
    }
    let mut d = base + imports;
    loop {
        let (names, dll_name, iat) = (rd32(d), rd32(d + 12), rd32(d + 16));
        if dll_name == 0 {
            return None;
        }
        if cstr(base + dll_name).eq_ignore_ascii_case(dll) {
            let lookup = if names != 0 { names } else { iat };
            let mut i = 0;
            loop {
                let entry = rd64(base + lookup + i * 8);
                if entry == 0 {
                    break;
                }
                if entry >> 63 == 0 && cstr(base + entry as usize + 2) == name {
                    return Some(base + iat + i * 8);
                }
                i += 1;
            }
        }
        d += 20;
    }
}

/// The base address of the module that draws and reads the input: the host exe, or the engine's library when the exe is
/// the title itself.
pub fn host_base() -> usize {
    let engine: Vec<u16> = "hustler_game.dll\0".encode_utf16().collect();
    // SAFETY: a NUL-terminated name; a null one asks for the calling process's exe.
    unsafe {
        let library = GetModuleHandleW(engine.as_ptr());
        (if library.is_null() { GetModuleHandleW(std::ptr::null()) } else { library }) as usize
    }
}

/// Points the host's import of `dll!name` at `ours` and returns what it pointed at before (the function to
/// chain to). Refuses (returns `None`) if the import is missing or already points at `ours`.
pub fn patch(base: usize, dll: &str, name: &str, ours: usize) -> Option<usize> {
    let slot = import_slot(base, dll, name)?;
    // SAFETY: `slot` is inside the exe's own import table.
    let old = unsafe { std::ptr::read_volatile(slot as *const usize) };
    if old == ours || old == 0 {
        return None;
    }
    let mut prot = 0;
    // SAFETY: changing protection of one pointer-sized entry and writing it back.
    unsafe {
        if VirtualProtect(slot as _, 8, PAGE_READWRITE, &mut prot) == 0 {
            return None;
        }
        std::ptr::write_volatile(slot as *mut usize, ours);
        VirtualProtect(slot as _, 8, prot, &mut prot);
    }
    Some(old)
}

/// A one-shot guard for installers.
pub struct Once(AtomicBool);
impl Once {
    pub const fn new() -> Once {
        Once(AtomicBool::new(false))
    }
    /// True the first time only.
    pub fn first(&self) -> bool {
        !self.0.swap(true, AcqRel)
    }
}
