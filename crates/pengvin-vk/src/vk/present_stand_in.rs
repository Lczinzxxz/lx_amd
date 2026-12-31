//! RivaTuner can draw through DXGI or, where it saw the Vulkan device being made, through a hook on
//! `vkQueuePresentKHR`. On the frame generation's present queue the second way makes ten fences, sends no work and
//! waits for the first without end (28 Dec: traced in the driver; with the processor busy most starts hung, as its
//! hook on `vkCreateDevice` is in place in time then). Every present of ours ends in DXGI, where its drawing works. So
//! its jump at the start of our present function is taken back before the first picture, and whoever asks the loader
//! for the function later gets a stand-in. Other layers' presents stay in the way they are.
use super::ffi::*;
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use pengvin_linux::winapi as w;

type Lookup = unsafe extern "system" fn(VkDevice, *const c_char) -> *const c_void;

static REAL: AtomicUsize = AtomicUsize::new(0);
static LOOKUP: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn present(queue: VkQueue, info: *const VkPresentInfoKHR) -> VkResult {
    // SAFETY: `REAL` holds the device's own function before this one can be found.
    let real = unsafe { std::mem::transmute::<usize, PFN_vkQueuePresentKHR>(REAL.load(Ordering::Acquire)) };
    unsafe { real(queue, info) }
}

unsafe extern "system" fn lookup(device: VkDevice, name: *const c_char) -> *const c_void {
    // SAFETY: `LOOKUP` holds the table's own entry before this one stands in it; the name is the caller's.
    let found = unsafe { std::mem::transmute::<usize, Lookup>(LOOKUP.load(Ordering::Acquire))(device, name) };
    if found as usize == REAL.load(Ordering::Acquire) && !name.is_null() && unsafe { CStr::from_ptr(name) } == c"vkQueuePresentKHR" {
        return present as *const c_void;
    }
    found
}

/// The module an address lies in: its base and file.
fn module(at: usize) -> Option<(usize, std::path::PathBuf)> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, at: *const u16, out: *mut w::HMODULE) -> i32;
    }
    /// By address, and without holding it.
    const FLAGS: u32 = 4 | 2;
    let mut base: w::HMODULE = std::ptr::null_mut();
    let mut name = [0u16; 1024];
    // SAFETY: an address asked about, not read; the buffer's own length.
    let len = unsafe {
        if GetModuleHandleExW(FLAGS, at as *const u16, &mut base) == 0 {
            return None;
        }
        w::GetModuleFileNameW(base, name.as_mut_ptr(), name.len() as u32) as usize
    };
    (len > 0 && len < name.len()).then(|| (base as usize, std::ffi::OsString::from_wide(&name[..len]).into()))
}

/// Where the jumps at an address lead.
///
/// # Safety
/// `at` is code of a loaded module.
unsafe fn target(mut at: usize) -> usize {
    for _ in 0..4 {
        // SAFETY: the start of a function, or where a jump there leads.
        let code = unsafe { std::ptr::read_unaligned(at as *const [u8; 7]) };
        let offset = |from: usize| i32::from_le_bytes(code[from..from + 4].try_into().unwrap()) as isize;
        at = match code {
            [0xe9, ..] => at.wrapping_add_signed(5 + offset(1)),
            [0xff, 0x25, ..] => unsafe { std::ptr::read_unaligned(at.wrapping_add_signed(6 + offset(2)) as *const usize) },
            [0x48, 0xff, 0x25, ..] => unsafe { std::ptr::read_unaligned(at.wrapping_add_signed(7 + offset(3)) as *const usize) },
            _ => break,
        };
    }
    at
}

/// The first bytes of a function as they are in its module's file.
fn on_disk(base: usize, file: &std::path::Path, at: usize) -> Option<[u8; 5]> {
    let data = std::fs::read(file).ok()?;
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?) as usize);
    let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?) as usize);
    let (rva, pe) = (at - base, u32_at(0x3c)?);
    let sections = pe + 24 + u16_at(pe + 20)?;
    (0..u16_at(pe + 6)?).find_map(|i| {
        let head = sections + 40 * i;
        let (start, size, raw) = (u32_at(head + 12)?, u32_at(head + 16)?, u32_at(head + 20)?);
        let from = raw + rva.checked_sub(start).filter(|&inside| inside + 5 <= size)?;
        data.get(from..from + 5)?.try_into().ok()
    })
}

/// Takes RivaTuner's jump out of our present function. Only while no present runs: before the first picture of a
/// swapchain.
pub(super) fn free() {
    let at = REAL.load(Ordering::Acquire);
    // SAFETY: the present function's first byte.
    if at == 0 || unsafe { *(at as *const u8) } != 0xe9 {
        return;
    }
    // SAFETY: as above.
    let to = module(unsafe { target(at) }).map(|(_, file)| file.file_name().unwrap_or_default().to_ascii_lowercase());
    if to.as_deref() != Some(std::ffi::OsStr::new("rtsshooks64.dll")) {
        return;
    }
    let own = module(at).and_then(|(base, file)| on_disk(base, &file, at)).filter(|own| own[0] != 0xe9);
    let done = own.is_some_and(|own| {
        let mut old = 0;
        // SAFETY: five bytes of the function's start, made writable for the moment; nobody runs them now.
        unsafe {
            if w::VirtualProtect(at as _, 5, w::PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                return false;
            }
            std::ptr::copy_nonoverlapping(own.as_ptr(), at as *mut u8, 5);
            w::VirtualProtect(at as _, 5, old, &mut old);
            w::FlushInstructionCache(w::GetCurrentProcess(), at as _, 5);
        }
        true
    });
    tracing::info!(done, "presents: RivaTuner's hook on the Vulkan present taken out; it draws on the DXGI one");
}

/// # Safety
/// `device` is a live device of the Vulkan loader's, and `own` the function the loader gave for it.
pub(super) unsafe fn install(device: VkDevice, own: Option<PFN_vkQueuePresentKHR>) {
    /// `DEVICE_DISP_TABLE_MAGIC_NUMBER`: the table's first word, before `vkGetDeviceProcAddr`.
    const MAGIC: usize = 0x10AD_ED04_0410_ADED;
    /// The loader's table has about 700 entries; the present stands behind Vulkan 1.4's own.
    const ENTRIES: usize = 600;
    let Some(own) = own else { return };
    if std::env::var_os("PENGVIN_NO_PRESENT_STAND_IN").is_some() {
        return;
    }
    let own = own as usize;
    REAL.store(own, Ordering::Release);
    free();
    // SAFETY: a device's first word points to the loader's table of its functions, which is the loader's own heap memory.
    let table = unsafe { *(device as *const *mut usize) };
    let first = unsafe { *table };
    let entry = (2..ENTRIES).map(|at| unsafe { table.add(at) }).find(|entry| unsafe { **entry } == own);
    let Some(entry) = entry.filter(|_| first == MAGIC) else {
        tracing::warn!(first = format_args!("{first:#x}"), "presents: the loader's table is not as known; no stand-in for other programs");
        return;
    };
    unsafe {
        LOOKUP.store(*table.add(1), Ordering::Release);
        AtomicUsize::from_ptr(entry).store(present as *const () as usize, Ordering::Release);
        AtomicUsize::from_ptr(table.add(1)).store(lookup as *const () as usize, Ordering::Release);
    }
    tracing::info!("presents: other programs that look for the present function find a stand-in");
}
