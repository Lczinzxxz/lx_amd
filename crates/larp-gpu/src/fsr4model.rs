//! `LARP_FSR4_MODEL=lite`: runs FSR 4's smaller INT8 model ("Lite"). Off unless set.
//! Adapted from Clancy v2.0.0 (`fsr4model.rs`, GPL), Lite only.
//!
//! AMD's 4.1.2 upscaler library has one provider class per FSR 4 model and takes the
//! first whose `IsSupported` (third table slot) says yes. The slot of each is replaced
//! in the loaded image (the file is untouched) to say yes for Lite alone, and only if
//! all four tables are found in a 4.1.2 library.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

const LIBRARY: &str = "amd_fidelityfx_upscaler_dx12.dll";
const NAMES: [&[u8]; 4] = [
    b".?AVffxProvider_FSR4@@",
    b".?AVffxProvider_FSR4_Int8@@",
    b".?AVffxProvider_FSR4_Int8_Navi2@@",
    b".?AVffxProvider_FSR4Lite_Int8@@",
];
const LITE: usize = 3;

static ARMED: AtomicBool = AtomicBool::new(false);
static ORIGINAL: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

type IsSupported = unsafe extern "C" fn(*const c_void, *mut c_void) -> bool;

unsafe extern "C" fn is_supported<const M: usize>(provider: *const c_void, device: *mut c_void) -> bool {
    if ARMED.load(Relaxed) {
        return M == LITE;
    }
    let original = ORIGINAL[M].load(Relaxed);
    // SAFETY: the library's own check, stored before the slot was replaced.
    original != 0 && unsafe { std::mem::transmute::<usize, IsSupported>(original)(provider, device) }
}

const HOOKS: [IsSupported; 4] = [is_supported::<0>, is_supported::<1>, is_supported::<2>, is_supported::<3>];

/// Whether Lite is forced now.
pub(crate) fn armed() -> bool {
    ARMED.load(Relaxed)
}

/// Gives the choice up: every check answers as the library did.
pub(crate) fn disarm() {
    ARMED.store(false, Relaxed);
}

/// Called once the AMD runtime has loaded the upscaler library.
pub(crate) fn install() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let asked = std::env::var("LARP_FSR4_MODEL").unwrap_or_default();
        match asked.trim().to_ascii_lowercase().as_str() {
            "lite" => {}
            "" | "auto" => return,
            _ => {
                tracing::warn!(value = %asked, "LARP_FSR4_MODEL ignored: only lite or auto");
                return;
            }
        }
        if !crate::host::host().is_some_and(|h| h.is_amd()) {
            tracing::warn!("FSR 4 Lite: not applied, the card is not AMD");
            return;
        }
        match patch() {
            Ok(path) => {
                ARMED.store(true, Relaxed);
                tracing::info!(library = %path, "FSR 4 Lite: forced");
            }
            Err(why) => tracing::warn!("FSR 4 Lite: not applied: {why}"),
        }
    });
}

fn patch() -> Result<String, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    let wide: Vec<u16> = LIBRARY.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
    if module == 0 {
        return Err(format!("{LIBRARY} is not loaded"));
    }
    let mut buffer = vec![0u16; 1024];
    // SAFETY: a loaded module and a buffer of the length given.
    let n = unsafe { GetModuleFileNameW(module as _, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&buffer[..n.min(buffer.len())]);
    if file_version(&path) != Some((4, 1, 2)) {
        return Err(format!("{path} is not version 4.1.2"));
    }
    let sections = sections(module).ok_or("headers not read")?;
    let data: Vec<(u32, &[u8])> = sections
        .iter()
        .filter(|s| !s.2 && s.1 > 0 && readable(module + s.0 as usize, s.1 as usize))
        // SAFETY: the whole section is committed and readable, checked by `readable`.
        .map(|&(rva, size, _)| (rva, unsafe { std::slice::from_raw_parts((module + rva as usize) as *const u8, size as usize) }))
        .collect();
    let in_code = |rva: usize| {
        sections.iter().any(|&(start, size, exec)| exec && rva >= start as usize && rva < start as usize + size as usize)
    };
    let mut tables = [0usize; 4];
    for (i, name) in NAMES.iter().enumerate() {
        let descriptor = unique(data.iter().map(|&(rva, d)| type_descriptor(d, rva, name)));
        let locator = descriptor.and_then(|t| unique(data.iter().map(|&(rva, d)| object_locator(d, rva, t))));
        let table = locator.and_then(|l| unique(data.iter().map(|&(rva, d)| table(d, rva, module as u64, l))));
        let Some(table) = table else { return Err(format!("provider {i} was not found")) };
        tables[i] = module + table as usize;
        for slot in 0..3 {
            // SAFETY: a table inside a readable section.
            let target = unsafe { (tables[i] as *const usize).add(slot).read() };
            if !target.checked_sub(module).is_some_and(in_code) {
                return Err(format!("provider {i} slot {slot} is not code"));
            }
        }
    }
    for (i, &address) in tables.iter().enumerate() {
        let slot = (address as *mut usize).wrapping_add(2);
        // SAFETY: checked above.
        ORIGINAL[i].store(unsafe { slot.read() }, Relaxed);
        write_slot(slot, HOOKS[i] as usize)?;
    }
    Ok(path)
}

fn write_slot(slot: *mut usize, value: usize) -> Result<(), String> {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let mut old = 0u32;
    // SAFETY: one aligned slot of a table in the mapped image.
    if unsafe { VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old) } == 0 {
        return Err("VirtualProtect refused".to_owned());
    }
    // SAFETY: now writable.
    unsafe { (*slot.cast::<AtomicUsize>()).store(value, Relaxed) };
    let mut back = 0u32;
    // SAFETY: protection put back.
    unsafe { VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut back) };
    Ok(())
}

fn readable(start: usize, size: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
    };
    let mut at = start;
    while at < start + size {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query of this process's memory into stack storage.
        if unsafe { VirtualQuery(at as *const c_void, &mut info, size_of_val(&info)) } == 0
            || info.State != MEM_COMMIT
            || info.Protect & (PAGE_GUARD | PAGE_NOACCESS) != 0
        {
            return false;
        }
        at = info.BaseAddress as usize + info.RegionSize;
    }
    true
}

/// (offset from the base, size, executable) of each section.
fn sections(base: usize) -> Option<Vec<(u32, u32, bool)>> {
    // SAFETY: a loaded module's headers are mapped readable.
    unsafe {
        let header = base as *const u8;
        if header.cast::<u16>().read_unaligned() != 0x5A4D {
            return None;
        }
        let nt = header.add(header.add(0x3C).cast::<u32>().read_unaligned() as usize);
        if nt.cast::<u32>().read_unaligned() != 0x4550 {
            return None;
        }
        let count = nt.add(6).cast::<u16>().read_unaligned() as usize;
        let table = nt.add(24 + nt.add(20).cast::<u16>().read_unaligned() as usize);
        Some(
            (0..count)
                .map(|i| {
                    let s = table.add(i * 40);
                    (
                        s.add(12).cast::<u32>().read_unaligned(),
                        s.add(8).cast::<u32>().read_unaligned(),
                        s.add(36).cast::<u32>().read_unaligned() & 0x2000_0000 != 0,
                    )
                })
                .collect(),
        )
    }
}

fn file_version(path: &str) -> Option<(u16, u16, u16)> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated path.
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: a buffer of the size asked for.
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let mut info: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let root = [u16::from(b'\\'), 0];
    // SAFETY: the version data read above.
    if unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) } == 0
        || info.is_null()
        || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
    {
        return None;
    }
    // SAFETY: inside `data`, length checked.
    let fixed = unsafe { info.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    Some(((fixed.dwFileVersionMS >> 16) as u16, fixed.dwFileVersionMS as u16, (fixed.dwFileVersionLS >> 16) as u16))
}

fn unique(found: impl Iterator<Item = Option<u32>>) -> Option<u32> {
    let mut found = found.flatten();
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The type descriptor holding `name` (16 bytes before it, 8-aligned).
fn type_descriptor(data: &[u8], data_rva: u32, name: &[u8]) -> Option<u32> {
    unique((16..data.len().saturating_sub(name.len())).map(|at| {
        let rva = data_rva + (at - 16) as u32;
        (data[at..].starts_with(name) && data[at + name.len()] == 0 && rva % 8 == 0).then_some(rva)
    }))
}

/// The primary table's complete object locator for that descriptor.
fn object_locator(data: &[u8], data_rva: u32, descriptor: u32) -> Option<u32> {
    unique((0..data.len().saturating_sub(23)).step_by(4).map(|at| {
        let rva = data_rva + at as u32;
        (u32_at(data, at) == Some(1)
            && u32_at(data, at + 4) == Some(0)
            && u32_at(data, at + 12) == Some(descriptor)
            && u32_at(data, at + 20) == Some(rva))
        .then_some(rva)
    }))
}

/// The table that follows the pointer to that locator.
fn table(data: &[u8], data_rva: u32, base: u64, locator: u32) -> Option<u32> {
    let want = (base + u64::from(locator)).to_le_bytes();
    let start = (8 - data_rva as usize % 8) % 8;
    unique(
        (start..data.len().saturating_sub(7))
            .step_by(8)
            .map(|at| (data[at..at + 8] == want).then_some(data_rva + at as u32 + 8)),
    )
}
