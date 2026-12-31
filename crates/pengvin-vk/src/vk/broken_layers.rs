//! Other programs' Vulkan overlays that close the game as they join it are left out of it, each by the name its own
//! manifest gives; every other overlay stays. Before the first instance: the loader reads both settings then.
use std::path::{Path, PathBuf};

/// Parts of the libraries' names. FPS Monitor's calls an address it never got while the device is made.
const BROKEN: &[&str] = &["fpsmonvk"];
/// Before Windows 11 24H2 any overlay but the recorder's goes: with them players' PCs froze as the game began, and
/// without them they played. AMD's own is not in the list below: the display driver registers it apart.
const KEPT_ON_OLDER: &[&str] = &["graphics-hook", "obs"];
const FIRST_24H2: u32 = 26100;
const AMD_SWITCH: (&str, &str) = ("DISABLE_LAYER_AMD_SWITCHABLE_GRAPHICS_1", "1");
const LAYERS: &str = r"SOFTWARE\Khronos\Vulkan\ImplicitLayers";

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(key: isize, name: *const u16, options: u32, access: u32, out: *mut isize) -> i32;
    fn RegEnumValueW(
        key: isize, index: u32, name: *mut u16, len: *mut u32, reserved: *mut u32, kind: *mut u32, data: *mut u8, size: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleExW(flags: u32, name: *const u16, out: *mut isize) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetNtVersionNumbers(major: *mut u32, minor: *mut u32, build: *mut u32);
}

fn windows_build() -> u32 {
    // Tests only, the driver heeds it too.
    if let Some(build) = std::env::var("PV_TEST_BUILD").ok().and_then(|text| text.parse().ok()) {
        return build;
    }
    let (mut major, mut minor, mut build) = (0, 0, 0);
    // SAFETY: three numbers to fill in.
    unsafe { RtlGetNtVersionNumbers(&mut major, &mut minor, &mut build) };
    build & 0xffff
}

fn manifests() -> Vec<PathBuf> {
    const USER: isize = 0x8000_0001_u32 as i32 as isize;
    const MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
    const READ: u32 = 0x20019;
    const MORE_DATA: i32 = 234;
    let path = pengvin_linux::winapi::to_wide(LAYERS);
    let mut found = Vec::new();
    for root in [MACHINE, USER] {
        let mut key = 0;
        // SAFETY: a zero-ended name; the key is only read, and closed below.
        if unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, READ, &mut key) } != 0 {
            continue;
        }
        for index in 0..256 {
            let mut name = [0u16; 1024];
            let mut len = name.len() as u32;
            let null = std::ptr::null_mut;
            // SAFETY: `len` is the buffer's own length; the value's data is not asked for.
            match unsafe { RegEnumValueW(key, index, name.as_mut_ptr(), &mut len, null(), null(), std::ptr::null_mut(), null()) } {
                0 => found.push(PathBuf::from(String::from_utf16_lossy(&name[..len as usize]))),
                MORE_DATA => {}
                _ => break,
            }
        }
        // SAFETY: opened above.
        unsafe { RegCloseKey(key) };
    }
    found
}

fn quoted(text: &str) -> Option<(&str, &str)> {
    text.split_once('"')?.1.split_once('"')
}

/// The layer's name, and the setting its maker gave to switch it off.
fn layer(manifest: &Path, text: &str, broken: &[&str], older: bool) -> Option<(String, Option<(String, String)>)> {
    let library = quoted(text.split_once("\"library_path\"")?.1)?.0;
    let file = manifest.file_name()?.to_string_lossy();
    let has = |parts: &[&str]| [library, &*file].iter().any(|name| parts.iter().any(|part| name.to_ascii_lowercase().contains(part)));
    if !has(broken) && !(older && !has(KEPT_ON_OLDER)) {
        return None;
    }
    let name = quoted(text.split_once("\"name\"")?.1)?.0.to_owned();
    let switch = text.split_once("\"disable_environment\"").and_then(|(_, after)| {
        let inside = after.split_once('{')?.1.split_once('}')?.0;
        let (key, rest) = quoted(inside)?;
        Some((key.to_owned(), quoted(rest)?.0.to_owned()))
    });
    Some((name, switch))
}

pub(super) fn leave_out() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Tests only: another overlay stands in for a broken one.
        let test = std::env::var("PENGVIN_TEST_BROKEN_LAYER").ok().map(|part| part.to_ascii_lowercase());
        let broken: Vec<&str> = BROKEN.iter().copied().chain(test.as_deref().filter(|part| !part.is_empty())).collect();
        let older = windows_build() < FIRST_24H2;
        if older {
            // SAFETY: Windows guards the environment with its own lock.
            unsafe { std::env::set_var(AMD_SWITCH.0, AMD_SWITCH.1) };
        }
        for manifest in manifests() {
            let Ok(text) = std::fs::read_to_string(&manifest) else { continue };
            let Some((name, switch)) = layer(&manifest, &text, &broken, older) else { continue };
            const OFF: &str = "VK_LOADER_LAYERS_DISABLE";
            let list = match std::env::var(OFF) {
                Ok(others) if !others.is_empty() => format!("{others},{name}"),
                _ => name.clone(),
            };
            // SAFETY: Windows guards the environment with its own lock.
            unsafe {
                std::env::set_var(OFF, list);
                // The one the loader heeds in a program with administrator rights too.
                if let Some((key, value)) = switch.filter(|(key, _)| !key.is_empty() && !key.contains('=')) {
                    std::env::set_var(key, value);
                }
            }
            tracing::warn!(name, older, "another program's overlay is left out of the game");
        }
    });
}

static RESHADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// ReShade takes its hooks out as the last instance goes, while other threads are inside them: the program then ends
/// with a fault in no module. An instance here may be a short look at the cards, so what came stays.
pub(super) fn keep_loaded() {
    const PIN: u32 = 1;
    let name = pengvin_linux::winapi::to_wide("ReShade64.dll");
    let mut module = 0;
    // SAFETY: a zero-ended name; the module is only kept from being unloaded.
    if unsafe { GetModuleHandleExW(PIN, name.as_ptr(), &mut module) } != 0 {
        RESHADE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// An image the driver made by a private call is told by the usual one too: ReShade keeps a book of the images it saw made,
/// and falls over one it does not find there. Our driver on Windows gives that very image back.
pub(super) fn tell_of_image(ctx: &super::VkContext, info: &super::ffi::VkImageCreateInfo, image: super::ffi::VkImage) {
    #[repr(C)]
    struct Made {
        kind: u32,
        next: *const std::ffi::c_void,
        image: super::ffi::VkImage,
    }
    if !RESHADE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let made = Made { kind: 0x5056_4d01, next: std::ptr::null(), image };
    let told = super::ffi::VkImageCreateInfo { pNext: (&raw const made).cast(), ..*info };
    let mut same = super::ffi::VK_NULL_HANDLE;
    // SAFETY: `made` outlives the call; the driver makes nothing new.
    let result = unsafe { (ctx.dev.create_image)(ctx.device, &told, std::ptr::null(), &mut same) };
    if result != super::ffi::VK_SUCCESS || same != image {
        tracing::warn!(result, "ReShade does not know a picture the driver made");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_broken_layer_is_named() {
        let text = r#"{"layer": {"name": "VK_LAYER_some_overlay", "library_path": ".\\fpsmonvk64.dll",
            "disable_environment": { "DISABLE_SOME_OVERLAY": "1" }}}"#;
        let at = Path::new(r"C:\overlay\layer64.json");
        let (name, switch) = layer(at, text, BROKEN, false).unwrap();
        assert_eq!(name, "VK_LAYER_some_overlay");
        assert_eq!(switch, Some(("DISABLE_SOME_OVERLAY".into(), "1".into())));
        let other = |library: &str, older| layer(at, &text.replace("fpsmonvk64", library), BROKEN, older).is_some();
        assert!(!other("RTSSVkLayer64", false));
        assert!(other("RTSSVkLayer64", true));
        assert!(!other("graphics-hook64", true));
        assert!(layer(at, "{}", BROKEN, true).is_none());
    }
}
