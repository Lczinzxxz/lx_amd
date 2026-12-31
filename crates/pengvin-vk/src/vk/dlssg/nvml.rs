use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

/// Whose NVML the stand-in is. Each has its own, told of the card in its own way.
pub(in crate::vk) const FRAME_GENERATION: usize = 0;
pub(in crate::vk) const SUPER_RESOLUTION: usize = 1;

static STAND_INS: [OnceLock<CString>; 2] = [const { OnceLock::new() }; 2];

#[repr(C)]
struct LinkMap {
    base: usize,
    name: *const c_char,
    dynamic: *const Dynamic,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Dynamic {
    tag: i64,
    value: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Relocation {
    offset: usize,
    kind: u32,
    symbol: u32,
    addend: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Symbol {
    name: u32,
    rest: [u8; 20],
}

const NULL: i64 = 0;
const CALLS_SIZE: i64 = 2;
const NAMES: i64 = 5;
const SYMBOLS: i64 = 6;
const CALLS: i64 = 23;
const JUMP_SLOT: u32 = 7;
const PAGE: usize = 4096;

unsafe extern "C" fn open<const WHOSE: usize>(name: *const c_char, flags: c_int) -> *mut c_void {
    let asked = if name.is_null() { c"" } else { unsafe { CStr::from_ptr(name) } };
    let stand_in = STAND_INS[WHOSE].get().filter(|_| asked == c"libnvidia-ml.so.1");
    let library = unsafe { libc::dlopen(stand_in.map_or(name, |path| path.as_ptr()), flags) };
    // The only libraries NGX opens by path are its features' (as checked copies in memory), which then ask for NVML
    // themselves.
    if !library.is_null() && asked.to_bytes().contains(&b'/') {
        let _ = unsafe { place::<WHOSE>(library) };
    }
    library
}

/// Has `library`, and what it opens itself, find the stand-in where it asks for NVML by name. Everyone else, such as
/// an overlay that shows the card's load, still finds NVIDIA's own.
pub(in crate::vk) fn answer<const WHOSE: usize>(library: *mut c_void, stand_in: &Path) -> Result<(), String> {
    let path = CString::new(stand_in.as_os_str().as_encoded_bytes()).map_err(|why| why.to_string())?;
    STAND_INS[WHOSE].get_or_init(|| path);
    unsafe { place::<WHOSE>(library) }
}

unsafe fn place<const WHOSE: usize>(library: *mut c_void) -> Result<(), String> {
    let slot = unsafe { slot(library, c"dlopen") }.ok_or("NVIDIA's library does not open NVML itself")?;
    let page = slot as usize & !(PAGE - 1);
    if unsafe { libc::mprotect(page as *mut c_void, PAGE, libc::PROT_READ | libc::PROT_WRITE) } != 0 {
        return Err(format!("the NVML stand-in: {}", std::io::Error::last_os_error()));
    }
    unsafe { slot.write(open::<WHOSE> as *const () as usize) };
    Ok(())
}

unsafe fn slot(library: *mut c_void, wanted: &CStr) -> Option<*mut usize> {
    let mut map: *const LinkMap = std::ptr::null();
    if unsafe { libc::dlinfo(library, libc::RTLD_DI_LINKMAP, (&raw mut map).cast()) } != 0 || map.is_null() {
        return None;
    }
    let map = unsafe { &*map };
    let entries = (0..).map(|at| unsafe { *map.dynamic.add(at) }).take_while(|entry| entry.tag != NULL);
    let entries: Vec<Dynamic> = entries.collect();
    let value = |tag| entries.iter().find(|entry| entry.tag == tag).map(|entry| entry.value);
    let at = |tag| value(tag).map(|at| if at < map.base { at + map.base } else { at });
    let (names, symbols, calls) = (at(NAMES)?, at(SYMBOLS)? as *const Symbol, at(CALLS)? as *const Relocation);
    let calls = unsafe { std::slice::from_raw_parts(calls, value(CALLS_SIZE)? / size_of::<Relocation>()) };
    calls
        .iter()
        .find(|call| {
            let name = unsafe { (*symbols.add(call.symbol as usize)).name } as usize;
            call.kind == JUMP_SLOT && unsafe { CStr::from_ptr((names + name) as *const c_char) } == wanted
        })
        .map(|call| (map.base + call.offset) as *mut usize)
}
