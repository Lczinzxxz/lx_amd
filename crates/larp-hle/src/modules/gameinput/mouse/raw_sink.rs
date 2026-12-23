//! Optional mouse-only queue for foreground camera capture.
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::RIDEV_INPUTSINK;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("LxRawMouseDuringCapture");
static WINDOW: OnceLock<Option<usize>> = OnceLock::new();
// Synchronize with release so no packet can write after release clears motion.
static OWNER: Mutex<Option<usize>> = Mutex::new(None);

fn owner() -> std::sync::MutexGuard<'static, Option<usize>> {
    OWNER.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| larp_core::switch::asked("LARP_RAW_MOUSE_THREAD") == Some(true))
}

pub(super) fn source() -> Option<HWND> {
    if enabled() { owner().map(|n| n as HWND) } else { None }
}

pub(super) fn start(target: HWND) -> bool {
    if !enabled() {
        return false;
    }
    let Some(window) = *WINDOW.get_or_init(start_window) else { return false };
    let window = window as HWND;
    let mut held = owner();
    // SAFETY: a plain handle validity check.
    if unsafe { wm::IsWindow(window) } == 0 || !super::set_raw_target(window, RIDEV_INPUTSINK) {
        return false;
    }
    *held = Some(target as usize);
    true
}

/// Stop serving this capture before its pointer accumulators are cleared.
pub(super) fn stop(target: HWND) -> bool {
    let mut held = owner();
    if *held != Some(target as usize) {
        return false;
    }
    *held = None;
    true
}

fn can_deliver(target: usize, foreground: usize, captured: bool, paused: bool) -> bool {
    target != 0 && target == foreground && captured && !paused
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    if msg == wm::WM_INPUT {
        let held = owner();
        if let Some(target) = *held {
            // SAFETY: plain foreground query. No mouse data is read outside
            // the focused game window or after capture is released.
            let foreground = unsafe { wm::GetForegroundWindow() } as usize;
            use std::sync::atomic::Ordering::Relaxed;
            let paused = crate::settings::is_open()
                || super::MAP_OPEN_HINT.load(Relaxed)
                || super::MAP_RELEASED.load(Relaxed)
                || super::REBIND_CAPTURING.load(Relaxed);
            if can_deliver(target, foreground, super::mouse_captured(), paused)
                && let Some((dx, dy, true)) = super::read_raw_mouse(lp)
            {
                super::record_relative_motion(dx, dy);
            }
        }
    }
    // SAFETY: standard processing and WM_INPUT cleanup for our own window.
    unsafe { wm::DefWindowProcW(hwnd, msg, wp, lp) }
}

fn start_window() -> Option<usize> {
    let (ready, result) = mpsc::sync_channel(1);
    std::thread::Builder::new().name("lx-raw-mouse".into()).spawn(move || {
        // SAFETY: this thread owns the hidden window and its message pump.
        unsafe {
            let instance = GetModuleHandleW(null());
            let window_class = wm::WNDCLASSEXW {
                cbSize: size_of::<wm::WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: CLASS,
                ..std::mem::zeroed()
            };
            if wm::RegisterClassExW(&window_class) == 0 {
                return;
            }
            let hwnd = wm::CreateWindowExW(
                0, CLASS, CLASS, wm::WS_POPUP, 0, 0, 0, 0,
                null_mut(), null_mut(), instance, null::<c_void>(),
            );
            if !hwnd.is_null() {
                if ready.send(hwnd as usize).is_ok() {
                    let mut message: wm::MSG = std::mem::zeroed();
                    while wm::GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        wm::DispatchMessageW(&message);
                    }
                }
                wm::DestroyWindow(hwnd);
            }
            wm::UnregisterClassW(CLASS, instance);
        }
    }).ok()?;
    result.recv_timeout(Duration::from_millis(500)).ok()
}

#[test]
fn routes_motion_only_for_the_active_capturing_window() {
    assert!(can_deliver(2, 2, true, false));
    assert!(!can_deliver(0, 0, true, false));
    assert!(!can_deliver(2, 3, true, false));
    assert!(!can_deliver(2, 2, false, false));
    assert!(!can_deliver(2, 2, true, true));
}
