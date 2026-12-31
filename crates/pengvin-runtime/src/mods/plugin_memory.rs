//! Windows: a mod's library with a hook library of its own (MinHook and the like) looks for free memory within a jump's
//! reach of the title's code by itself. By then the title and we have filled it, except for what
//! `pengvin_linux::mem::kept_near` keeps, which Windows calls taken. So the libraries of the mods folder see that part as
//! free and get it when they ask. After ReVISE's `plugins.cpp` (GPL-3.0).
//!
//! The same libraries see the title in the list of loaded modules, as under loaders that load it as a library; we map it
//! ourselves, so Windows does not list it and they would wait for it for ever. After ReVISE's `title_module.rs`
//! (J5stln, GPL-3.0).

use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pengvin_linux::{mem, winapi as w};

/// Where mods' libraries are loaded from, in small letters.
static FOLDERS: OnceLock<Vec<Vec<u16>>> = OnceLock::new();

const PAGE: usize = 0x1000;
const LOADED: u32 = 1;

#[repr(C)]
struct UnicodeString {
    bytes: u16,
    room: u16,
    text: *const u16,
}

/// `LDR_DLL_LOADED_NOTIFICATION_DATA`.
#[repr(C)]
struct Loaded {
    flags: u32,
    path: *const UnicodeString,
    name: *const UnicodeString,
    base: *mut c_void,
    size: u32,
}

type Notify = unsafe extern "system" fn(u32, *const Loaded, *mut c_void);
type Register = unsafe extern "system" fn(u32, Notify, *mut c_void, *mut *mut c_void) -> i32;

fn small(text: impl Iterator<Item = u16>) -> Vec<u16> {
    text.map(|c| match c {
        0x41..=0x5a => c + 32,
        0x2f => 0x5c,
        _ => c,
    })
    .collect()
}

/// Watches for libraries loaded from `folder` on.
pub(super) fn watch(folder: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned());
    let folders = [folder, PathBuf::from(std::env::temp_dir())]
        .iter()
        .map(|folder| {
            let mut text = small(folder.as_os_str().encode_wide());
            if text.last() != Some(&0x5c) {
                text.push(0x5c);
            }
            text
        })
        .collect();
    if FOLDERS.set(folders).is_err() {
        return;
    }
    // SAFETY: ntdll is in every process; the call has this signature, and `on_library` lives as long as the program.
    let answer = unsafe {
        let ntdll = w::GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        let at = w::GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) as *const c_void;
        (!at.is_null()).then(|| {
            let mut cookie = std::ptr::null_mut();
            std::mem::transmute::<*const c_void, Register>(at)(0, on_library, std::ptr::null_mut(), &mut cookie)
        })
    };
    if answer.is_none_or(|status| status < 0) {
        tracing::warn!(?answer, "mods: Windows does not tell when a library loads: mods' own hooks find no memory near the title");
    }
}

/// Called by Windows once a library's imports are in place and before its own code runs.
unsafe extern "system" fn on_library(reason: u32, library: *const Loaded, _: *mut c_void) {
    if reason != LOADED || library.is_null() {
        return;
    }
    // SAFETY: Windows lends the notice and its texts for the call.
    let (path, base) = unsafe {
        let library = &*library;
        let path = &*library.path;
        (small(std::slice::from_raw_parts(path.text, path.bytes as usize / 2).iter().copied()), library.base as usize)
    };
    let path = path.strip_prefix(&[0x5c, 0x5c, 0x3f, 0x5c]).unwrap_or(&path);
    if !FOLDERS.get().is_some_and(|folders| folders.iter().any(|folder| path.starts_with(folder))) {
        return;
    }
    // SAFETY: a library just mapped whole at `base`, whose code does not run yet.
    let both = unsafe {
        [
            replace_import(base, c"VirtualAlloc", alloc as *const () as usize),
            replace_import(base, c"VirtualQuery", query as *const () as usize),
        ]
    };
    for (names, ours) in [
        ([c"K32EnumProcessModules", c"EnumProcessModules"], listed as *const () as usize),
        ([c"K32GetModuleBaseNameW", c"GetModuleBaseNameW"], base_name as *const () as usize),
        ([c"K32GetModuleInformation", c"GetModuleInformation"], information as *const () as usize),
        ([c"GetModuleFileNameW"; 2], file_name as *const () as usize),
    ] {
        for name in names {
            // SAFETY: as above; each stands for a call of its own form.
            unsafe { replace_import(base, name, ours) };
        }
    }
    let name = String::from_utf16_lossy(path.rsplit(|&c| c == 0x5c).next().unwrap_or_default());
    super::installers::library_in(&name);
    if both == [true; 2] {
        tracing::info!(library = %name, "mods: may place hooks of its own near the title");
    }
}

/// Puts `ours` in the place of the import `name`; whether the library has it.
unsafe fn replace_import(base: usize, name: &CStr, ours: usize) -> bool {
    // SAFETY: the caller's: the headers and tables of a mapped library.
    unsafe {
        let long = |at: usize| ((base + at) as *const u32).read_unaligned() as usize;
        let pe = long(0x3c);
        // PE32+: the import directory's address and size.
        let (table, bytes) = (long(pe + 0x90), long(pe + 0x94));
        if table == 0 || bytes == 0 {
            return false;
        }
        let mut found = false;
        for row in (table..).step_by(20) {
            let (names, library, slots) = (long(row), long(row + 12), long(row + 16));
            if library == 0 {
                break;
            }
            if names == 0 {
                continue;
            }
            for i in 0.. {
                let import = ((base + names) as *const u64).add(i).read();
                if import == 0 {
                    break;
                }
                if import >> 63 != 0 || CStr::from_ptr((base + import as usize + 2) as *const _) != name {
                    continue;
                }
                let slot = ((base + slots) as *mut usize).add(i);
                let mut before = 0;
                if w::VirtualProtect(slot.cast(), size_of::<usize>(), w::PAGE_READWRITE, &mut before) != 0 {
                    slot.write(ours);
                    w::VirtualProtect(slot.cast(), size_of::<usize>(), before, &mut before);
                    found = true;
                }
            }
        }
        found
    }
}

unsafe extern "system" fn query(at: *const c_void, out: *mut w::MEMORY_BASIC_INFORMATION, bytes: usize) -> usize {
    // SAFETY: passed on as it came.
    let got = unsafe { w::VirtualQuery(at, out, bytes) };
    if got < size_of::<w::MEMORY_BASIC_INFORMATION>() {
        return got;
    }
    // SAFETY: Windows just filled it.
    let info = unsafe { &mut *out };
    if info.State == w::MEM_RESERVE && let Some(kept) = mem::kept_near(at as usize) {
        let page = at as usize & !(PAGE - 1);
        *info = w::MEMORY_BASIC_INFORMATION {
            BaseAddress: page as *mut c_void,
            RegionSize: kept.end - page,
            State: w::MEM_FREE,
            Protect: w::PAGE_NOACCESS,
            ..Default::default()
        };
    } else if info.State == w::MEM_COMMIT
        && at as usize >= TITLE
        && title().is_some_and(|(size, _)| at as usize - TITLE < size as usize)
    {
        // Mapped by us and not by Windows: mods tell the running title from a copy of it by this.
        info.Type = w::MEM_IMAGE;
        info.AllocationBase = TITLE as *mut c_void;
    }
    got
}

unsafe extern "system" fn alloc(at: *mut c_void, bytes: usize, kind: u32, protect: u32) -> *mut c_void {
    // SAFETY: passed on as it came.
    let got = unsafe { w::VirtualAlloc(at, bytes, kind, protect) };
    if !got.is_null() || at.is_null() || kind & w::MEM_RESERVE == 0 {
        return got;
    }
    // SAFETY: only this thread's last error is read and put back; the allocation is the caller's own, asked once more.
    unsafe {
        let error = w::GetLastError();
        if mem::kept_near(at as usize).is_some() && mem::give_near(at as usize, bytes) {
            // Another thread may be faster: the mod then looks further, as anywhere on Windows.
            return w::VirtualAlloc(at, bytes, kind, protect);
        }
        w::SetLastError(error);
    }
    got
}

/// The title is built for this address and lies there.
const TITLE: usize = 0x1_4000_0000;
/// It is far larger than any library.
const TITLE_LEAST: u32 = 64 << 20;
/// The name that mods look for.
const TITLE_NAME: &str = "larp-image-b99f876b74d4a77f.dll";

#[repr(C)]
struct ModuleInfo {
    base: *mut c_void,
    size: u32,
    entry: *mut c_void,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32EnumProcessModules(process: *mut c_void, out: *mut usize, size: u32, needed: *mut u32) -> i32;
    fn K32GetModuleBaseNameW(process: *mut c_void, module: *mut c_void, out: *mut u16, size: u32) -> u32;
    fn K32GetModuleInformation(process: *mut c_void, module: *mut c_void, out: *mut ModuleInfo, size: u32) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, out: *mut u16, size: u32) -> u32;
}

/// The title's size and entry point, once it is mapped.
fn title() -> Option<(u32, usize)> {
    const READ: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80;
    let mut info = w::MEMORY_BASIC_INFORMATION::default();
    // SAFETY: any address may be asked for; the first page is only read once Windows says that it can be.
    unsafe {
        if w::VirtualQuery(TITLE as *const c_void, &mut info, size_of_val(&info)) == 0
            || info.State != w::MEM_COMMIT
            || info.Protect & READ == 0
            || info.Protect & 0x100 != 0
        {
            return None;
        }
        let long = |at: usize| ((TITLE + at) as *const u32).read_unaligned();
        let pe = long(0x3c) as usize;
        if long(0) & 0xffff != 0x5a4d || pe >= 0xe00 || long(pe) != 0x4550 {
            return None;
        }
        let size = long(pe + 24 + 56);
        (size >= TITLE_LEAST).then(|| (size, TITLE + long(pe + 24 + 16) as usize))
    }
}

/// Where the title is mapped, and its size.
pub(super) fn title_at() -> Option<(usize, usize)> {
    title().map(|(size, _)| (TITLE, size as usize))
}

/// Puts the title after the `needed` bytes of modules in `list`, if there is room; how many bytes all take.
fn with_title(list: &mut [usize], needed: u32) -> u32 {
    if let Some(slot) = list.get_mut(needed as usize / size_of::<usize>()) {
        *slot = TITLE;
    }
    needed + size_of::<usize>() as u32
}

unsafe extern "system" fn listed(process: *mut c_void, out: *mut usize, size: u32, needed: *mut u32) -> i32 {
    // SAFETY: passed on as it came; Windows took `size` bytes at `out` and wrote `needed`.
    unsafe {
        let ok = K32EnumProcessModules(process, out, size, needed);
        if ok != 0 && !needed.is_null() && title().is_some() {
            let list = if out.is_null() { &mut [][..] } else { std::slice::from_raw_parts_mut(out, size as usize / size_of::<usize>()) };
            *needed = with_title(list, *needed);
        }
        ok
    }
}

/// # Safety
/// `size` characters at `out`, or null.
unsafe fn title_name(out: *mut u16, size: u32) -> u32 {
    if out.is_null() || size == 0 {
        return 0;
    }
    let mut count = 0;
    for c in TITLE_NAME.encode_utf16().take(size as usize - 1) {
        // SAFETY: less than `size`, one kept for the end.
        unsafe { out.add(count).write(c) };
        count += 1;
    }
    // SAFETY: at most `size - 1`.
    unsafe { out.add(count).write(0) };
    count as u32
}

unsafe extern "system" fn base_name(process: *mut c_void, module: *mut c_void, out: *mut u16, size: u32) -> u32 {
    // SAFETY: passed on as it came.
    unsafe {
        if module as usize == TITLE && title().is_some() { title_name(out, size) } else { K32GetModuleBaseNameW(process, module, out, size) }
    }
}

unsafe extern "system" fn file_name(module: *mut c_void, out: *mut u16, size: u32) -> u32 {
    // SAFETY: passed on as it came.
    unsafe {
        if module as usize == TITLE && title().is_some() { title_name(out, size) } else { GetModuleFileNameW(module, out, size) }
    }
}

unsafe extern "system" fn information(process: *mut c_void, module: *mut c_void, out: *mut ModuleInfo, size: u32) -> i32 {
    // SAFETY: passed on as it came; written only where the caller says there is room.
    unsafe {
        if module as usize == TITLE
            && !out.is_null()
            && size as usize >= size_of::<ModuleInfo>()
            && let Some((image, entry)) = title()
        {
            out.write(ModuleInfo { base: module, size: image, entry: entry as *mut c_void });
            return 1;
        }
        K32GetModuleInformation(process, module, out, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_stands_last_in_the_list_if_it_fits() {
        let mut list = [1, 2, 0, 0];
        assert_eq!(with_title(&mut list, 16), 24);
        assert_eq!(list, [1, 2, TITLE, 0]);
        let mut full = [1, 2];
        assert_eq!((with_title(&mut full, 16), full), (24, [1, 2]));
        let mut name = [7u16; 5];
        assert_eq!(unsafe { title_name(name.as_mut_ptr(), 5) }, 4);
        assert_eq!(name, [108, 97, 114, 112, 0]);
        assert_eq!(title(), None);
    }

    #[test]
    fn a_kept_place_looks_free_and_is_given() {
        mem::hold(1 << 33..1 << 34).unwrap();
        let image = 0x1_4000_0000usize;
        let at = image - 0x1_0000;
        let mut info = w::MEMORY_BASIC_INFORMATION::default();
        let ask = |at: usize, info: &mut w::MEMORY_BASIC_INFORMATION| unsafe { query(at as *const c_void, info, size_of_val(info)) };
        ask(at, &mut info);
        assert_eq!((info.State, info.RegionSize), (w::MEM_FREE, 0x1_0000));
        // As MinHook does it.
        let block = unsafe { alloc(at as *mut c_void, 0x1000, w::MEM_RESERVE | w::MEM_COMMIT, 0x40) };
        assert_eq!(block as usize, at);
        unsafe { block.cast::<u8>().write(0xc3) };
        ask(at, &mut info);
        assert_eq!(info.State, w::MEM_COMMIT);
        // The next one below it, and one of ours from the other end.
        ask(at - 1, &mut info);
        assert_eq!(info.State, w::MEM_FREE);
        assert!(!unsafe { alloc((at - 0x1_0000) as *mut c_void, 0x1000, w::MEM_RESERVE | w::MEM_COMMIT, 0x40) }.is_null());
        assert_eq!(mem::kept_near(image - (32 << 20)).unwrap().end, at - 0x1_0000);
    }
}
