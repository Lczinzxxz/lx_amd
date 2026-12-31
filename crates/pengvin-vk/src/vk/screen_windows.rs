//! Windows: the refresh rate of the screen the window is on. Presents there tell nothing about the screen
//! (no `VK_EXT_present_timing`), and frame generation keeps its frames a refresh apart.

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;

static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

#[repr(C)]
struct MonitorInfo {
    size: u32,
    monitor: [i32; 4],
    work: [i32; 4],
    flags: u32,
    device: [u16; 32],
}

/// `DEVMODEW`, of which only the refresh is read.
#[repr(C)]
struct Mode {
    device: [u16; 32],
    versions: [u16; 2],
    size: u16,
    extra: u16,
    before: [u8; 184 - 72],
    refresh: u32,
    after: [u8; 220 - 188],
}

const _: () = assert!(std::mem::size_of::<Mode>() == 220 && std::mem::offset_of!(Mode, refresh) == 184);

#[link(name = "user32")]
unsafe extern "system" {
    fn MonitorFromWindow(window: *mut c_void, flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    fn EnumDisplaySettingsW(device: *const u16, mode: u32, out: *mut Mode) -> i32;
}

pub(super) fn window(window: *mut c_void) {
    WINDOW.store(window, Ordering::Relaxed);
}

/// The period of the screen the window is on, for the whole number of Hz Windows gives.
pub(super) fn refresh_period() -> Option<Duration> {
    // (Test) `PENGVIN_TEST_REFRESH=<Hz>`: paced as for such a screen, for hidden flights.
    static ASKED: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let asked = *ASKED.get_or_init(|| std::env::var("PENGVIN_TEST_REFRESH").ok()?.trim().parse().ok());
    if let Some(hz) = asked.filter(|hz| *hz > 1) {
        return Some(Duration::from_nanos(1_000_000_000 / u64::from(hz)));
    }
    const NEAREST: u32 = 2;
    const CURRENT: u32 = u32::MAX;
    let window = WINDOW.load(Ordering::Relaxed);
    if window.is_null() {
        return None;
    }
    // SAFETY: plain structures of the sizes they say, filled by the calls; a window that is gone gives no monitor.
    let hz = unsafe {
        let mut info: MonitorInfo = std::mem::zeroed();
        info.size = std::mem::size_of::<MonitorInfo>() as u32;
        let mut mode: Mode = std::mem::zeroed();
        mode.size = std::mem::size_of::<Mode>() as u16;
        if GetMonitorInfoW(MonitorFromWindow(window, NEAREST), &mut info) == 0
            || EnumDisplaySettingsW(info.device.as_ptr(), CURRENT, &mut mode) == 0
        {
            return None;
        }
        mode.refresh
    };
    // 0 and 1 stand for "the hardware's default".
    (hz > 1).then(|| Duration::from_nanos(1_000_000_000 / u64::from(hz)))
}

/// As `shown::refresh_now`: Windows does not say whether a screen's refresh is variable.
pub(super) fn refresh_now() -> Option<super::shown::Refresh> {
    refresh_period().map(|period| super::shown::Refresh { period, variable: false })
}
