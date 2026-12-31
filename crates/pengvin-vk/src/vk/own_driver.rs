//! Windows' Vulkan loader takes no notice of `VK_DRIVER_FILES` in a program started with administrator rights
//! (its `loader_secure_getenv`), and opens the card maker's driver instead of ours without a word. There the driver is
//! handed to it directly, by `VK_LUNARG_direct_driver_loading`.
use super::ffi::*;
use std::ffi::{CStr, c_char, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

const INFO: u32 = 1_000_459_000;
const LIST: u32 = 1_000_459_001;
const EXCLUSIVE: u32 = 0;
const EXTENSION: &CStr = c"VK_LUNARG_direct_driver_loading";
/// Where the driver lies and the system's own folders, as the loader itself opens a driver.
const OWN_FOLDER_AND_SYSTEM: u32 = 0x100 | 0x1000;

#[repr(C)]
struct DirectInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    get_instance_proc_addr: usize,
}

#[repr(C)]
struct DirectList {
    s_type: u32,
    next: *const c_void,
    mode: u32,
    count: u32,
    drivers: *const DirectInfo,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(token: *mut c_void, class: u32, out: *mut c_void, len: u32, needed: *mut u32) -> i32;
    fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
    fn GetSidSubAuthority(sid: *mut c_void, index: u32) -> *mut u32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
}

/// The loader's own test: an integrity level above medium.
pub fn elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(|| {
        const QUERY: u32 = 8;
        const INTEGRITY_LEVEL: u32 = 25;
        const MEDIUM: u32 = 0x2000;
        let mut token = std::ptr::null_mut();
        // SAFETY: plain queries of this process' own token into buffers of the sizes given; the token is closed.
        unsafe {
            if OpenProcessToken(pengvin_linux::winapi::GetCurrentProcess().cast(), QUERY, &mut token) == 0 {
                return false;
            }
            let mut label = [0u64; 32];
            let mut needed = 0;
            let read = GetTokenInformation(token, INTEGRITY_LEVEL, label.as_mut_ptr().cast(), size_of_val(&label) as u32, &mut needed);
            pengvin_linux::winapi::CloseHandle(token.cast());
            if read == 0 {
                return false;
            }
            // TOKEN_MANDATORY_LABEL starts with the pointer to the SID, whose last part is the level.
            let sid = label[0] as *mut c_void;
            let last = u32::from(*GetSidSubAuthorityCount(sid)).saturating_sub(1);
            *GetSidSubAuthority(sid, last) > MEDIUM
        }
    })
}

/// Tests only: the driver goes in directly without administrator rights too.
fn wanted() -> bool {
    elevated() || std::env::var_os("PENGVIN_TEST_DIRECT_DRIVER").is_some()
}

/// The manifest chosen for this run: one file, never a list.
fn manifest() -> Option<PathBuf> {
    std::env::var_os("VK_DRIVER_FILES").or_else(|| std::env::var_os("VK_ICD_FILENAMES")).map(PathBuf::from).filter(|p| p.is_file())
}

fn library(manifest: &std::path::Path, text: &str) -> Option<PathBuf> {
    let after = text.split_once("\"library_path\"")?.1;
    let value = after.split_once('"')?.1.split_once('"')?.0.replace("\\\\", "\\");
    Some(manifest.parent()?.join(value))
}

/// Lets our driver wait too while an address of the title's is free ([`pengvin_linux::gap`]). After the driver is loaded;
/// one without these entries is left alone.
pub(super) fn join_gap() {
    let Some(manifest) = manifest() else { return };
    let Some(path) = std::fs::read_to_string(&manifest).ok().and_then(|text| library(&manifest, &text)) else { return };
    let name = pengvin_linux::winapi::to_wide(&std::path::absolute(&path).unwrap_or(path).to_string_lossy());
    // SAFETY: a zero-ended path, and names of the module it gave.
    let [open, close] = unsafe {
        let module = pengvin_linux::winapi::GetModuleHandleW(name.as_ptr());
        if module.is_null() {
            return;
        }
        HOME_BYTES.store(pengvin_linux::winapi::GetProcAddress(module, c"pv_home_bytes".as_ptr().cast()) as usize, Ordering::Release);
        [c"pv_gap_open", c"pv_gap_close"].map(|name| pengvin_linux::winapi::GetProcAddress(module, name.as_ptr().cast()) as usize)
    };
    if open != 0 && close != 0 {
        // SAFETY: both take and give nothing in our driver (`pv_gap.h`), which stays loaded.
        unsafe { pengvin_linux::gap::driver(open, close) };
        tracing::info!("the driver waits while an address of the title's is free");
    }
}

/// Where our driver counts its card memory (`pv_home.h`): asked for on the card, and of that outside it.
static HOME_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Bytes asked for on the card that Windows holds in the PC's memory, as our driver last saw it.
pub fn outside_card() -> Option<u64> {
    let at = HOME_BYTES.load(Ordering::Acquire);
    // SAFETY: two 64-bit figures in our driver, which stays loaded and sets them whole.
    (at != 0).then(|| unsafe { (*(at as *const [std::sync::atomic::AtomicU64; 2]))[1].load(Ordering::Relaxed) })
}

fn entry() -> Result<usize, String> {
    static ENTRY: OnceLock<Result<usize, String>> = OnceLock::new();
    ENTRY.get_or_init(|| {
        let manifest = manifest().ok_or("no driver was chosen for this run")?;
        let text = std::fs::read_to_string(&manifest).map_err(|why| format!("{}: {why}", manifest.display()))?;
        let path = library(&manifest, &text).ok_or_else(|| format!("{} names no library", manifest.display()))?;
        let path = std::path::absolute(&path).unwrap_or(path);
        let name = pengvin_linux::winapi::to_wide(&path.to_string_lossy());
        // SAFETY: a zero-ended path; the library stays open for the life of the process.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), OWN_FOLDER_AND_SYSTEM) };
        if module.is_null() {
            return Err(format!("{} does not open: {}", path.display(), std::io::Error::last_os_error()));
        }
        // SAFETY: an open module and a zero-ended name.
        let found = unsafe { pengvin_linux::winapi::GetProcAddress(module.cast(), c"vk_icdGetInstanceProcAddr".as_ptr().cast()) };
        if found.is_null() {
            return Err(format!("{} is no Vulkan driver", path.display()));
        }
        tracing::info!(driver = %path.display(), elevated = elevated(), "the driver is handed to the Vulkan loader directly");
        Ok(found as usize)
    }).clone()
}

static CREATE: AtomicUsize = AtomicUsize::new(0);

/// `vkCreateInstance` as it is to be called: the loader's own, or ours that hands it the driver.
pub(super) fn create_instance(real: PFN_vkCreateInstance) -> PFN_vkCreateInstance {
    if !wanted() || manifest().is_none() {
        return real;
    }
    CREATE.store(real as usize, Ordering::Release);
    with_driver
}

unsafe extern "system" fn with_driver(info: *const VkInstanceCreateInfo, allocator: *const c_void, out: *mut VkInstance) -> VkResult {
    // SAFETY: stored by `create_instance` before this function was handed out.
    let real: PFN_vkCreateInstance = unsafe { std::mem::transmute(CREATE.load(Ordering::Acquire)) };
    let entry = match entry() {
        Ok(entry) => entry,
        Err(why) => {
            tracing::error!(why, "the driver cannot be handed to the Vulkan loader");
            // SAFETY: the caller's arguments.
            return unsafe { real(info, allocator, out) };
        }
    };
    // SAFETY: a valid create info by the call's contract; what is chained here lives across the call.
    unsafe {
        let asked = &*info;
        let mut names: Vec<*const c_char> = match asked.enabledExtensionCount {
            0 => Vec::new(),
            n => std::slice::from_raw_parts(asked.ppEnabledExtensionNames, n as usize).to_vec(),
        };
        names.push(EXTENSION.as_ptr());
        let driver = DirectInfo { s_type: INFO, next: std::ptr::null(), flags: 0, get_instance_proc_addr: entry };
        let list = DirectList { s_type: LIST, next: asked.pNext.cast(), mode: EXCLUSIVE, count: 1, drivers: &driver };
        let ours = VkInstanceCreateInfo {
            sType: asked.sType,
            pNext: (&raw const list).cast(),
            flags: asked.flags,
            pApplicationInfo: asked.pApplicationInfo,
            enabledLayerCount: asked.enabledLayerCount,
            ppEnabledLayerNames: asked.ppEnabledLayerNames,
            enabledExtensionCount: names.len() as u32,
            ppEnabledExtensionNames: names.as_ptr(),
        };
        let made = real(&ours, allocator, out);
        if made != VK_SUCCESS {
            tracing::error!(made, "the Vulkan loader does not take the driver directly");
            return real(info, allocator, out);
        }
        made
    }
}

/// What the player is told when our driver is not the one in use.
pub fn not_loaded() -> &'static str {
    if elevated() {
        "WingVIn's graphics driver didn't load. Start WingVIn without administrator rights."
    } else {
        "WingVIn's graphics driver didn't load. Update your AMD driver and restart the PC."
    }
}

/// The same where the driver was tried and failed: what it said is in that file. An old AMD driver is only one of the reasons.
pub fn not_started() -> &'static str {
    if elevated() { not_loaded() } else { "WingVIn's graphics driver couldn't start. The reason is in logs\\driver-check.txt." }
}

/// Why the card that was found is not on the driver chosen for this run: on AMD's own the picture is broken and slow.
pub(super) fn wrong_driver(vendor: u32, name: &str) -> Option<String> {
    let chosen = manifest()?;
    let ours = chosen.file_name()?.to_string_lossy().starts_with("radeon_icd");
    (ours && vendor == pengvin_core::gpu::AMD && !name.contains("RADV")).then(|| not_loaded().to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_manifest_names_its_library() {
        let at = std::path::Path::new(r"C:\w\share\vulkan\icd.d\radeon_icd.x86_64.json");
        let text = r#"{"ICD":{"api_version":"1.4","library_path":"..\\..\\..\\bin\\vulkan_radeon.dll"}}"#;
        assert_eq!(super::library(at, text).unwrap(), std::path::Path::new(r"C:\w\share\vulkan\icd.d\..\..\..\bin\vulkan_radeon.dll"));
        assert!(super::library(at, "{}").is_none());
        assert!(!super::elevated(), "the tests run without administrator rights");
    }
}
