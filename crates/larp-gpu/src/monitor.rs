//! Optional placement of the initial game windows on a named Windows display.

use std::sync::OnceLock;

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW,
    GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, HSTRING};

#[derive(Debug, PartialEq, Eq)]
struct Monitor {
    name: String,
    work: [i32; 4],
    primary: bool,
}

fn pick<'a>(monitors: &'a [Monitor], key: &str) -> Option<&'a Monitor> {
    let key = key.trim();
    monitors.iter().find(|monitor| monitor.name.eq_ignore_ascii_case(key)).or_else(|| {
        let index: usize = key.parse().ok()?;
        monitors.get(index.checked_sub(1)?)
    })
}

fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(hmonitor: HMONITOR, _: HDC, _: *mut RECT, context: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the layout starts with MONITORINFO; cbSize selects the extended form.
        if unsafe { GetMonitorInfoW(hmonitor, (&raw mut info).cast::<MONITORINFO>()) }.as_bool() {
            let RECT { left, top, right, bottom } = info.monitorInfo.rcWork;
            let length = info.szDevice.iter().position(|&ch| ch == 0).unwrap_or(info.szDevice.len());
            if length != 0 && right > left && bottom > top {
                let name = String::from_utf16_lossy(&info.szDevice[..length]);
                // SAFETY: synchronous enumeration borrows the caller's list.
                let all = unsafe { &mut *(context.0 as *mut Vec<Monitor>) };
                let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
                all.push(Monitor { name, work: [left, top, right, bottom], primary });
            }
        }
        BOOL(1)
    }

    let mut all = Vec::<Monitor>::new();
    let context = LPARAM((&raw mut all) as isize);
    // SAFETY: callback and the output pointer stay valid through enumeration.
    let read = unsafe { EnumDisplayMonitors(None, None, Some(each), context) };
    if !read.as_bool() {
        all.clear();
    }
    all
}

/// Work rectangle in virtual desktop coordinates, when a launch explicitly
/// selects a screen. The default preserves the existing Windows placement.
pub fn selected_monitor_work_area() -> Option<[i32; 4]> {
    static CHOSEN: OnceLock<Option<[i32; 4]>> = OnceLock::new();
    *CHOSEN.get_or_init(|| {
        let name = monitor_request()?;
        let key = name.trim();
        if names_primary(key) {
            return None;
        }
        let monitors = monitors();
        if let Some(monitor) = pick(&monitors, key) {
            tracing::info!(device = %monitor.name, "launch monitor selected");
            Some(monitor.work)
        } else {
            tracing::warn!(asked = key, "launch monitor unavailable");
            None
        }
    })
}

fn monitor_request() -> Option<String> {
    std::env::var("LARP_MONITOR").or_else(|_| std::env::var("CLANCY_MONITOR")).ok()
}

fn names_primary(key: &str) -> bool {
    key.is_empty() || key.eq_ignore_ascii_case("primary") || key == "0"
}

fn output_monitor<'a>(devices: &'a [Monitor], requested: Option<&str>) -> Option<&'a Monitor> {
    requested.map(str::trim)
        .filter(|key| !names_primary(key))
        .and_then(|key| pick(devices, key))
        .or_else(|| devices.iter().find(|monitor| monitor.primary))
}

/// The selected display's active pixel size. EnumDisplaySettings returns
/// physical pixels even if the launcher's UI uses a different DPI scale.
pub fn selected_monitor_pixel_size() -> Option<(u32, u32)> {
    let devices = monitors();
    let request = monitor_request();
    let display = output_monitor(&devices, request.as_deref())?;
    let name = HSTRING::from(&display.name);
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: null-terminated device name from the active displays, and
    // initialized DEVMODEW output with the declared size and no extra bytes.
    let read = unsafe { EnumDisplaySettingsW(&name, ENUM_CURRENT_SETTINGS, &mut mode) };
    read.as_bool().then_some((mode.dmPelsWidth, mode.dmPelsHeight))
}

#[cfg(test)]
#[test]
fn launch_monitor_matches_name_or_one_based_number_and_keeps_negative_coordinates() {
    let devices = [
        Monitor { name: "DISPLAY1".into(), work: [0,0,1920,1040], primary: true },
        Monitor { name: "DISPLAY2".into(), work: [-2560,-90,0,1310], primary: false },
    ];
    assert_eq!(pick(&devices, "display2").map(|m| m.work), Some([-2560,-90,0,1310]));
    assert_eq!(pick(&devices, " 2 ").map(|m| m.work), Some([-2560,-90,0,1310]));
    assert_eq!(pick(&devices, "0"), None);
    assert_eq!(pick(&devices, "03"), None);
    assert_eq!(pick(&devices, "missing"), None);
    assert_eq!(output_monitor(&devices, Some("DISPLAY2")), Some(&devices[1]));
    assert_eq!(output_monitor(&devices, None), Some(&devices[0]));
    assert_eq!(output_monitor(&devices, Some("missing")), Some(&devices[0]));
}

#[cfg(test)]
#[test]
#[ignore = "requires an interactive Windows desktop with an active display"]
fn monitor_pixel_mode_comes_from_the_live_display() {
    let (width, height) = selected_monitor_pixel_size().expect("active Windows display mode");
    assert!(width > 0 && height > 0);
    println!("{width}x{height}");
}
