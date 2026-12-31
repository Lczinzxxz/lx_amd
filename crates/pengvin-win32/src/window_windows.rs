//! Native Win32 `HWND` windowing, `WM_INPUT` Raw Input mouse/keyboard, borderless fullscreen,
//! and DisplayConfig HDR luminance queries for Windows x86-64.

#![allow(non_snake_case, dead_code)]

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};

use pengvin_core::console_overlay;
use pengvin_probe::Mutex;

use crate::wayland::Luminance;
use crate::x11::Pointer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeWindow {
    Win32 {
        hwnd: *mut c_void,
        hinstance: *mut c_void,
    },
}

// SAFETY: HWND and HINSTANCE are process-wide OS window handles.
unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MONITORINFO {
    pub cbSize: u32,
    pub rcMonitor: RECT,
    pub rcWork: RECT,
    pub dwFlags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WNDCLASSEXW {
    cbSize: u32,
    style: u32,
    lpfnWndProc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: *mut c_void,
    hIcon: *mut c_void,
    hCursor: *mut c_void,
    hbrBackground: *mut c_void,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
    hIconSm: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct MSG {
    hwnd: *mut c_void,
    message: u32,
    wParam: usize,
    lParam: isize,
    time: u32,
    pt: POINT,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RAWINPUTDEVICE {
    usUsagePage: u16,
    usUsage: u16,
    dwFlags: u32,
    hwndTarget: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RAWINPUTHEADER {
    dwType: u32,
    dwSize: u32,
    hDevice: *mut c_void,
    wParam: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RAWMOUSE {
    usFlags: u16,
    _pad: u16,
    ulButtons: u32,
    ulRawButtons: u32,
    lLastX: i32,
    lLastY: i32,
    ulExtraInformation: u32,
}

const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_ACTIVATE: u32 = 0x0006;
const WM_TIMER: u32 = 0x0113;
const WM_CLOSE: u32 = 0x0010;
const WM_INPUT: u32 = 0x00FF;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_XBUTTONDOWN: u32 = 0x020B;
const WM_XBUTTONUP: u32 = 0x020C;

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const GWL_STYLE: i32 = -16;
const SWP_FRAMECHANGED: u32 = 0x0020;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOOWNERZORDER: u32 = 0x0200;
const SW_SHOW: i32 = 5;
const SW_SHOWNOACTIVATE: i32 = 4;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const MONITOR_DEFAULTTONEAREST: u32 = 2;
const RID_INPUT: u32 = 0x1000_0003;
const RIM_TYPEMOUSE: u32 = 0;
const MOUSE_MOVE_ABSOLUTE: u16 = 0x01;

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
    fn CreateWindowExA(
        ex_style: u32, class: *const u8, name: *const u8, style: u32,
        x: i32, y: i32, width: i32, height: i32,
        parent: usize, menu: usize, instance: usize, param: *mut c_void,
    ) -> usize;
    fn CreateWindowExW(
        dwExStyle: u32,
        lpClassName: *const u16,
        lpWindowName: *const u16,
        dwStyle: u32,
        X: i32,
        Y: i32,
        nWidth: i32,
        nHeight: i32,
        hWndParent: *mut c_void,
        hMenu: *mut c_void,
        hInstance: *mut c_void,
        lpParam: *mut c_void,
    ) -> *mut c_void;
    fn DestroyWindow(hWnd: *mut c_void) -> i32;
    fn DefWindowProcW(hWnd: *mut c_void, Msg: u32, wParam: usize, lParam: isize) -> isize;
    fn ShowWindow(hWnd: *mut c_void, nCmdShow: i32) -> i32;
    fn GetMessageW(lpMsg: *mut MSG, hWnd: *mut c_void, wMsgFilterMin: u32, wMsgFilterMax: u32) -> i32;
    fn TranslateMessage(lpMsg: *const MSG) -> i32;
    fn DispatchMessageW(lpMsg: *const MSG) -> isize;
    fn GetClientRect(hWnd: *mut c_void, lpRect: *mut RECT) -> i32;
    fn GetWindowRect(hWnd: *mut c_void, lpRect: *mut RECT) -> i32;
    fn ClientToScreen(hWnd: *mut c_void, lpPoint: *mut POINT) -> i32;
    fn GetSystemMetrics(nIndex: i32) -> i32;
    fn GetWindowLongPtrW(hWnd: *mut c_void, nIndex: i32) -> isize;
    fn SetWindowLongPtrW(hWnd: *mut c_void, nIndex: i32, dwNewLong: isize) -> isize;
    fn SetWindowPos(hWnd: *mut c_void, hWndInsertAfter: *mut c_void, X: i32, Y: i32, cx: i32, cy: i32, uFlags: u32) -> i32;
    fn MonitorFromWindow(hWnd: *mut c_void, dwFlags: u32) -> *mut c_void;
    fn GetMonitorInfoW(hMonitor: *mut c_void, lpmi: *mut MONITORINFO) -> i32;
    fn RegisterRawInputDevices(pRawInputDevices: *const RAWINPUTDEVICE, uiNumDevices: u32, cbSize: u32) -> i32;
    fn GetRawInputData(hRawInput: isize, uiCommand: u32, pData: *mut c_void, pcbSize: *mut u32, cbSizeHeader: u32) -> u32;
    fn GetCursorPos(lpPoint: *mut POINT) -> i32;
    fn ScreenToClient(hWnd: *mut c_void, lpPoint: *mut POINT) -> i32;
    fn SetCursorPos(X: i32, Y: i32) -> i32;
    fn ShowCursor(bShow: i32) -> i32;
    fn ClipCursor(lpRect: *const RECT) -> i32;
    fn GetClipCursor(lpRect: *mut RECT) -> i32;
    fn SetTimer(hWnd: *mut c_void, id: usize, ms: u32, call: Option<unsafe extern "system" fn(*mut c_void, u32, usize, u32)>) -> usize;
    fn GetAsyncKeyState(vKey: i32) -> i16;
    fn GetForegroundWindow() -> *mut c_void;
    fn SetForegroundWindow(hWnd: *mut c_void) -> i32;
    fn BringWindowToTop(hWnd: *mut c_void) -> i32;
    fn AllowSetForegroundWindow(dwProcessId: u32) -> i32;
    fn AttachThreadInput(idAttach: u32, idAttachTo: u32, fAttach: i32) -> i32;
    fn PostQuitMessage(nExitCode: i32);
    fn GetKeyState(nVirtKey: i32) -> i16;
    fn PeekMessageW(lpMsg: *mut MSG, hWnd: *mut c_void, first: u32, last: u32, remove: u32) -> i32;
    fn GetMessageTime() -> i32;
    fn GetWindowThreadProcessId(hWnd: *mut c_void, lpdwProcessId: *mut u32) -> u32;
    fn GetKeyboardLayout(idThread: u32) -> *mut c_void;
    fn MapVirtualKeyExW(uCode: u32, uMapType: u32, dwhkl: *mut c_void) -> u32;
    fn ToUnicodeEx(vk: u32, scan: u32, state: *const u8, out: *mut u16, len: i32, flags: u32, dwhkl: *mut c_void) -> i32;
    fn IsWindowVisible(hWnd: *mut c_void) -> i32;
}

static HWND: AtomicUsize = AtomicUsize::new(0);
static HINST: AtomicUsize = AtomicUsize::new(0);
static FOCUSED: AtomicBool = AtomicBool::new(false);
static FULLSCREEN: Mutex<Option<bool>> = Mutex::new(None);
// Publish the two dimensions together so a resize cannot mix two WM_SIZE messages.
static CLIENT_SIZE: AtomicU64 = AtomicU64::new((1920 << 32) | 1080);

fn remember_client_size(w: u32, h: u32) {
    if w != 0 && h != 0 {
        CLIENT_SIZE.store((u64::from(w) << 32) | u64::from(h), Ordering::Release);
    }
}
/// Held as an overlay closed: up for the title until they are let go.
static IGNORED_KEYS: Mutex<std::collections::BTreeSet<u8>> = Mutex::new(std::collections::BTreeSet::new());
static KEYS: std::sync::LazyLock<Mutex<HashSet<u8>>> = std::sync::LazyLock::new(|| Mutex::new(HashSet::new()));
static DELTA_X: AtomicI32 = AtomicI32::new(0);
static DELTA_Y: AtomicI32 = AtomicI32::new(0);
static WHEEL: AtomicI32 = AtomicI32::new(0);
static MOUSE_BTNS: AtomicUsize = AtomicUsize::new(0);
static SAVED_RECT: Mutex<Option<RECT>> = Mutex::new(None);
static SAVED_STYLE: AtomicUsize = AtomicUsize::new(0);
static POINTER_LOCKED: AtomicBool = AtomicBool::new(false);
static LAYERED_GENERATION: AtomicU64 = AtomicU64::new(1);
/// The pointer is free to be seen but kept inside the window (the weapon wheel).
static POINTER_CONFINED: AtomicBool = AtomicBool::new(false);
static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);
/// What is left of a wheel that turns in steps finer than a notch.
static WHEEL_REST: AtomicI32 = AtomicI32::new(0);
/// Where the pointer is to appear when the lock ends, in the window's own coordinates.
static POINTER_HINT: Mutex<Option<(i32, i32)>> = Mutex::new(None);

const WM_MOVE: u32 = 0x0003;
const WM_ENTERSIZEMOVE: u32 = 0x0231;
const WM_EXITSIZEMOVE: u32 = 0x0232;
/// The user moves the window or one of its edges.
static SIZING: AtomicBool = AtomicBool::new(false);
const WM_KILLFOCUS: u32 = 0x0008;
const WM_SETCURSOR: u32 = 0x0020;
const WM_SYSCOMMAND: u32 = 0x0112;
const HTCLIENT: u32 = 1;
const VK_RETURN: usize = 0x0d;
const VK_F4: usize = 0x73;
const SC_KEYMENU: usize = 0xF100;
const SC_SCREENSAVE: usize = 0xF140;
const SC_MONITORPOWER: usize = 0xF170;
const IDC_ARROW: usize = 32512;
const SW_MAXIMIZE: i32 = 3;

#[link(name = "user32")]
unsafe extern "system" {
    fn SetCursor(hCursor: *mut c_void) -> *mut c_void;
    fn LoadCursorW(hInstance: *mut c_void, lpCursorName: usize) -> *mut c_void;
    fn LoadImageW(hInst: *mut c_void, name: *const u16, kind: u32, cx: i32, cy: i32, fuLoad: u32) -> *mut c_void;
    fn PostMessageW(hWnd: *mut c_void, Msg: u32, wParam: usize, lParam: isize) -> i32;
    fn AdjustWindowRectEx(lpRect: *mut RECT, dwStyle: u32, bMenu: i32, dwExStyle: u32) -> i32;
    fn SetProcessDpiAwarenessContext(value: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}

/// (Test, `PENGVIN_TEST_BACKGROUND=1`) The window lies beside all screens, takes no focus, pointer or keys, and has no place in
/// the taskbar; the title believes it is in front. For flights while the PC is used, whatever its screens are.
fn background() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PENGVIN_TEST_BACKGROUND").is_some());
    *ON
}

/// Window sizes and positions in real pixels, whatever scale the desktop is set to: without it
/// Windows draws the window at a lower size and stretches it.
fn dpi_aware() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: PER_MONITOR_AWARE_V2; refused, and nothing changes, where a manifest said so already.
    ONCE.call_once(|| unsafe {
        SetProcessDpiAwarenessContext(-4);
    });
}

/// The player let the mouse go with the key for it: it may leave a full screen too.
static POINTER_LET_GO: AtomicBool = AtomicBool::new(false);

pub fn let_pointer_go(go: bool) {
    if POINTER_LET_GO.swap(go, Ordering::AcqRel) != go {
        update_clip();
    }
}

/// "Keep Mouse in Window": off, only what needs the mouse itself holds it (the camera, the weapon wheel).
static KEEPS_POINTER: AtomicBool = AtomicBool::new(true);
/// The pointer is confined for a menu, which works as well when it may leave.
static OVER_MENU: AtomicBool = AtomicBool::new(false);

pub fn keep_pointer(keep: bool) {
    if KEEPS_POINTER.swap(keep, Ordering::AcqRel) != keep {
        update_clip();
    }
}

/// [`set_pointer_confined`] for a menu of the title's or its map.
pub fn set_pointer_over_menu(over: bool) -> bool {
    OVER_MENU.store(over, Ordering::Release);
    set_pointer_confined(over)
}

/// Whether the pointer is to stay in the window. In full screen always: between play and a menu, and in the photo
/// mode, it is neither locked nor confined for a moment or longer, and it left for the next screen then.
fn holds_pointer() -> bool {
    let keeps = KEEPS_POINTER.load(Ordering::Acquire);
    POINTER_LOCKED.load(Ordering::Acquire)
        || POINTER_CONFINED.load(Ordering::Acquire) && (keeps || !OVER_MENU.load(Ordering::Acquire))
        || keeps && fullscreen() == Some(true) && !POINTER_LET_GO.load(Ordering::Acquire)
}

/// In a menu the pointer may reach the title bar and the edges of a window too, to move and size it; it stays in the window.
fn reaches_frame() -> bool {
    OVER_MENU.load(Ordering::Acquire) && !POINTER_LOCKED.load(Ordering::Acquire) && fullscreen() == Some(false)
}

/// Keeps the pointer in the window while [`holds_pointer`] says so and the window has the focus.
/// Windows drops the clip on its own at every change of focus, so it is set again from there.
fn update_clip() -> bool {
    let hwnd = HWND.load(Ordering::Acquire) as *mut c_void;
    let wanted = holds_pointer();
    // SAFETY: our own window and local structs.
    unsafe {
        if !wanted || hwnd.is_null() || !FOCUSED.load(Ordering::Acquire) {
            ClipCursor(std::ptr::null());
            return !wanted || !hwnd.is_null();
        }
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc) == 0 {
            return false;
        }
        let mut tl = POINT { x: rc.left, y: rc.top };
        let mut br = POINT { x: rc.right, y: rc.bottom };
        ClientToScreen(hwnd, &mut tl);
        ClientToScreen(hwnd, &mut br);
        // An edge or the title bar is held: a pointer kept inside would take the edge along, and the window shrinks at
        // once. The click that gives the window the focus comes before Windows says so. The timer looks again.
        let mut at = POINT { x: 0, y: 0 };
        let outside = GetCursorPos(&mut at) != 0 && !(tl.x..br.x).contains(&at.x) | !(tl.y..br.y).contains(&at.y);
        let button = [1, 2].into_iter().any(|button| GetAsyncKeyState(button) < 0);
        if SIZING.load(Ordering::Acquire) || outside && button {
            ClipCursor(std::ptr::null());
            return true;
        }
        let mut clip = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
        let mut frame = RECT::default();
        if reaches_frame() && GetWindowRect(hwnd, &mut frame) != 0 {
            clip = frame;
        }
        ClipCursor(&clip) != 0
    }
}

/// So often the window looks whether its hold on the pointer is still there.
const CLIP_CHECK_MS: u32 = 200;
const CLIP_TIMER: usize = 0x5056;

/// Another program (an overlay, a tool of the screens) can undo the clip while the window keeps the focus, and tells
/// nobody: the pointer then leaves for the next screen.
fn keep_clip() {
    if !FOCUSED.load(Ordering::Acquire) || !holds_pointer() {
        return;
    }
    let hwnd = HWND.load(Ordering::Acquire) as *mut c_void;
    let (mut now, mut window) = (RECT::default(), RECT::default());
    // SAFETY: our own window and local structs.
    let free = unsafe {
        GetClipCursor(&mut now) != 0
            && (if reaches_frame() { GetWindowRect(hwnd, &mut window) } else { GetClientRect(hwnd, &mut window) }) != 0
            && (now.right - now.left > window.right - window.left || now.bottom - now.top > window.bottom - window.top)
    };
    if free {
        update_clip();
    }
}

/// No key or button stays held once the window loses the focus: the release goes elsewhere.
fn release_input() {
    KEYS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    IGNORED_KEYS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    MOUSE_BTNS.store(0, Ordering::Relaxed);
    DELTA_X.store(0, Ordering::Relaxed);
    DELTA_Y.store(0, Ordering::Relaxed);
}

/// The keys held now stay up for the title until they are let go: they closed what was drawn over it.
fn ignore_held_keys() {
    let held = KEYS.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
    *IGNORED_KEYS.lock().unwrap_or_else(|e| e.into_inner()) = held;
}

/// Whether the title must not see `vk`: something drawn over it has the key, or was closed with it.
fn kept_from_title(vk: u8) -> bool {
    console_overlay::captures(vk) || kept_by_a_mod(vk) || {
        // Windows' own Shift, Ctrl and Alt stand for the left and the right one.
        let ignored = IGNORED_KEYS.lock().unwrap_or_else(|e| e.into_inner());
        match vk {
            0x10..=0x12 => (0..2).any(|side| ignored.contains(&(0xA0 + (vk - 0x10) * 2 + side))),
            _ => ignored.contains(&vk),
        }
    }
}

static MODS_KEEP_KEYS: AtomicBool = AtomicBool::new(false);

/// From now on a mod that needs no loader is in: it keeps keys from the title by standing in our own import of
/// `GetAsyncKeyState` (DriveHUD does while its menu is open).
pub fn ask_mods_for_keys() {
    MODS_KEEP_KEYS.store(true, Ordering::Release);
}

/// Whether such a mod keeps `vk`: Windows says that it is down, the import says that it is not.
fn kept_by_a_mod(vk: u8) -> bool {
    type Ask = unsafe extern "system" fn(i32) -> i16;
    static WINDOWS_OWN: std::sync::OnceLock<Option<Ask>> = std::sync::OnceLock::new();
    if !MODS_KEEP_KEYS.load(Ordering::Acquire) {
        return false;
    }
    let own = WINDOWS_OWN.get_or_init(|| {
        // SAFETY: user32 is loaded for good; the function has this signature.
        unsafe {
            let user32 = pengvin_linux::winapi::GetModuleHandleA(c"user32.dll".as_ptr().cast());
            let at = pengvin_linux::winapi::GetProcAddress(user32, c"GetAsyncKeyState".as_ptr().cast()) as *const c_void;
            (!at.is_null()).then(|| std::mem::transmute::<*const c_void, Ask>(at))
        }
    });
    let Some(own) = own else { return false };
    // SAFETY: plain queries.
    unsafe {
        // Letters and signs are told by their place here; Windows has the layout's key there.
        let there = match vk {
            0x30..=0x39 | 0x41..=0x5A | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2 => {
                let thread = GetWindowThreadProcessId(HWND.load(Ordering::Acquire) as *mut c_void, std::ptr::null_mut());
                match MapVirtualKeyExW(crate::keys::scan_code(vk), 3, GetKeyboardLayout(thread)) {
                    0 => i32::from(vk),
                    key => key as i32,
                }
            }
            _ => i32::from(vk),
        };
        GetAsyncKeyState(there) >= 0 && own(there) < 0
    }
}

/// The key of a key message, by its place on the keyboard as on Linux: the title knows Shift, Ctrl
/// and Alt only as left or right, which Windows leaves out, and its keys lie as on a US keyboard.
fn message_key(wparam: usize, lparam: isize) -> u8 {
    let scan = (lparam >> 16) as u32 & 0xFF;
    let extended = lparam >> 24 & 1 != 0;
    crate::keys::virtual_key_scan(scan, extended).unwrap_or(match (wparam as u8, extended) {
        // A key sent by a program may come without its place.
        (0x10, _) => 0xA0,
        (0x11, false) => 0xA2,
        (0x11, true) => 0xA3,
        (0x12, false) => 0xA4,
        (0x12, true) => 0xA5,
        (vk, _) => vk,
    })
}

/// Whether this is the left Ctrl that Windows makes up in front of AltGr.
fn altgr_ctrl(wparam: usize, lparam: isize) -> bool {
    if wparam != 0x11 || lparam >> 24 & 1 != 0 {
        return false;
    }
    // SAFETY: plain queries of this thread's queue; the message stays in it.
    unsafe {
        let mut next: MSG = std::mem::zeroed();
        PeekMessageW(&mut next, std::ptr::null_mut(), WM_KEYDOWN, WM_SYSKEYUP, 0) != 0
            && matches!(next.message, WM_KEYDOWN | WM_SYSKEYDOWN)
            && next.wParam == 0x12
            && next.lParam >> 24 & 1 != 0
            && next.time == GetMessageTime() as u32
    }
}

unsafe extern "system" fn wnd_proc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        WM_ACTIVATE => {
            // The high word says the window is minimised.
            let active = (wparam & 0xFFFF) != 0 && (wparam >> 16) & 0xFFFF == 0;
            FOCUSED.store(active, Ordering::Release);
            if !active {
                release_input();
            }
            update_clip();
            // Gives the window the keyboard back after alt+tab.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TIMER if wparam == CLIP_TIMER => {
            keep_clip();
            0
        }
        WM_KILLFOCUS => {
            release_input();
            0
        }
        WM_SIZE => {
            remember_client_size(lparam as u32 & 0xffff, (lparam as u32) >> 16);
            update_clip();
            0
        }
        WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
            SIZING.store(msg == WM_ENTERSIZEMOVE, Ordering::Release);
            update_clip();
            0
        }
        WM_MOVE => {
            update_clip();
            0
        }
        WM_SETCURSOR if lparam as u32 & 0xFFFF == HTCLIENT && CURSOR_HIDDEN.load(Ordering::Acquire) => {
            // SAFETY: no cursor at all; this is the window's thread.
            unsafe { SetCursor(std::ptr::null_mut()) };
            1
        }
        // Alt and F10 would open a menu the window has not got and stall it, and a pad alone does
        // not keep the screen saver off.
        WM_SYSCOMMAND if matches!(wparam & 0xFFF0, SC_KEYMENU | SC_SCREENSAVE | SC_MONITORPOWER) => 0,
        // Alt+F4 closes, as everywhere.
        WM_SYSKEYDOWN if wparam == VK_F4 => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        WM_SYSKEYDOWN if wparam == VK_RETURN && lparam & (1 << 29) != 0 => {
            // Bit 30 is set by Windows for repeats while Enter is still down.
            if lparam & (1 << 30) == 0 && let Some(current) = fullscreen() {
                set_fullscreen(!current);
            }
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if !altgr_ctrl(wparam, lparam) {
                let vk = message_key(wparam, lparam);
                let fresh = KEYS.lock().unwrap_or_else(|e| e.into_inner()).insert(vk);
                if fresh {
                    // As the Linux windows do: what is drawn over the title (its Saves window, the console) has the key first.
                    console_overlay::press(vk, || key_text(vk, KEYS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|k| matches!(k, 0xA0 | 0xA1))), ignore_held_keys);
                }
            }
            0
        }
        WM_KEYUP | WM_SYSKEYUP => {
            let vk = message_key(wparam, lparam);
            let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
            let mut ignored = IGNORED_KEYS.lock().unwrap_or_else(|e| e.into_inner());
            keys.remove(&vk);
            ignored.remove(&vk);
            // With both Shift keys down, Windows tells of one release only.
            if matches!(vk, 0xA0 | 0xA1) {
                let other = vk ^ 1;
                // SAFETY: a plain query.
                if unsafe { GetAsyncKeyState(i32::from(other)) } >= 0 {
                    keys.remove(&other);
                    ignored.remove(&other);
                }
            }
            0
        }
        WM_LBUTTONDOWN => { MOUSE_BTNS.fetch_or(1, Ordering::Relaxed); 0 }
        WM_LBUTTONUP => { MOUSE_BTNS.fetch_and(!1, Ordering::Relaxed); 0 }
        WM_MBUTTONDOWN => { MOUSE_BTNS.fetch_or(2, Ordering::Relaxed); 0 }
        WM_MBUTTONUP => { MOUSE_BTNS.fetch_and(!2, Ordering::Relaxed); 0 }
        WM_RBUTTONDOWN => { MOUSE_BTNS.fetch_or(4, Ordering::Relaxed); 0 }
        WM_RBUTTONUP => { MOUSE_BTNS.fetch_and(!4, Ordering::Relaxed); 0 }
        WM_XBUTTONDOWN => {
            let btn = ((wparam >> 16) & 0xFFFF) as u16;
            if btn == 1 { MOUSE_BTNS.fetch_or(8, Ordering::Relaxed); }
            if btn == 2 { MOUSE_BTNS.fetch_or(16, Ordering::Relaxed); }
            1
        }
        WM_XBUTTONUP => {
            let btn = ((wparam >> 16) & 0xFFFF) as u16;
            if btn == 1 { MOUSE_BTNS.fetch_and(!8, Ordering::Relaxed); }
            if btn == 2 { MOUSE_BTNS.fetch_and(!16, Ordering::Relaxed); }
            1
        }
        WM_MOUSEWHEEL => {
            let turned = WHEEL_REST.load(Ordering::Relaxed) + i32::from((wparam >> 16) as i16);
            WHEEL_REST.store(turned % 120, Ordering::Relaxed);
            WHEEL.fetch_add(turned / 120, Ordering::Relaxed);
            0
        }
        WM_INPUT => {
            // Native high-frequency Raw Input mouse deltas (zero cursor-warp latency).
            let mut buf = [0u8; 64];
            let mut size = buf.len() as u32;
            let got = unsafe {
                GetRawInputData(
                    lparam,
                    RID_INPUT,
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            };
            if got != u32::MAX && got as usize >= size_of::<RAWINPUTHEADER>() + size_of::<RAWMOUSE>() {
                let hdr = unsafe { buf.as_ptr().cast::<RAWINPUTHEADER>().read_unaligned() };
                if hdr.dwType == RIM_TYPEMOUSE {
                    let mouse = unsafe {
                        buf.as_ptr()
                            .add(size_of::<RAWINPUTHEADER>())
                            .cast::<RAWMOUSE>()
                            .read_unaligned()
                    };
                    if (mouse.usFlags & MOUSE_MOVE_ABSOLUTE) == 0 {
                        DELTA_X.fetch_add(mouse.lLastX, Ordering::Relaxed);
                        DELTA_Y.fetch_add(mouse.lLastY, Ordering::Relaxed);
                    }
                }
            }
            // Windows frees the input's buffer there.
            // SAFETY: the message as it came.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TEST_TURN => {
            test_turn_came(wparam, lparam);
            0
        }
        WM_MOUSEMOVE => 0,
        WM_CLOSE => {
            // The window stays, as on Linux, until the title has saved and the process ends:
            // the title goes on presenting into it while it suspends.
            crate::psm::end_title("window closed");
            0
        }
        WM_DESTROY => {
            HWND.store(0, Ordering::Release);
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Lets the programs this one starts bring their window to the front. Windows allows that only to what the program in
/// front starts itself, and the game is started through others that have no window: it opened behind.
pub fn let_children_forward() {
    const ANY: u32 = u32::MAX;
    // SAFETY: no pointers; without the right itself, the call does nothing.
    unsafe { AllowSetForegroundWindow(ANY) };
}

/// Puts a new window of ours in front and gives it the keys.
fn come_forward(hwnd: *mut c_void) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: a live window of this thread; the other thread's input is let go again at once.
    unsafe {
        let front = GetForegroundWindow();
        if front == hwnd {
            return;
        }
        SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            // The right was lost on the way, by a click elsewhere while the game started.
            let (ours, theirs) = (GetCurrentThreadId(), GetWindowThreadProcessId(front, std::ptr::null_mut()));
            let joined = theirs != 0 && theirs != ours && AttachThreadInput(theirs, ours, 1) != 0;
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            if joined {
                AttachThreadInput(theirs, ours, 0);
            }
        }
        tracing::info!(in_front = GetForegroundWindow() == hwnd, "the game's window was brought to the front");
    }
}

/// Debug: `PENGVIN_TEST_TURN=<counts a second>` moves the mouse to the right that fast, a message each millisecond
/// through the window's own queue as a real mouse's, and logs how long the messages lay there.
const WM_TEST_TURN: u32 = 0x8000 + 0x51;

fn test_clock() -> std::time::Instant {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    *START
}

fn test_turn_came(sent_us: usize, counts: isize) {
    DELTA_X.fetch_add(counts as i32, Ordering::Relaxed);
    static WAITS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut waits = WAITS.lock().unwrap_or_else(|e| e.into_inner());
    waits.push((test_clock().elapsed().as_micros() as u64).saturating_sub(sent_us as u64));
    if waits.len() >= 10_000 {
        waits.sort_unstable();
        let at = |share: f64| waits[((waits.len() - 1) as f64 * share) as usize];
        let late = waits.iter().filter(|&&us| us > 4_000).count();
        tracing::info!(median_us = at(0.5), p99_us = at(0.99), p999_us = at(0.999), longest_us = at(1.0), over_4_ms = late, "test: how long 10000 mouse messages lay");
        waits.clear();
    }
}

fn start_test_turn(hwnd: usize) {
    let Some(speed) = std::env::var("PENGVIN_TEST_TURN").ok().and_then(|v| v.parse::<f64>().ok()) else { return };
    let _ = pengvin_linux::thread::spawn(pengvin_linux::thread::Class::Io, "test mouse", 0, move || {
        let _ = pengvin_linux::thread::raise_current(-15);
        let start = test_clock();
        let mut given = 0i64;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(1));
            let now = start.elapsed();
            let due = (now.as_secs_f64() * speed) as i64;
            // SAFETY: our own message to our own window.
            unsafe { PostMessageW(hwnd as *mut c_void, WM_TEST_TURN, now.as_micros() as usize, (due - given) as isize) };
            given = due;
        }
    });
}

fn ensure_window() -> Option<NativeWindow> {
    // The title and the Vulkan surface can both request the first window.
    static CREATING: Mutex<()> = Mutex::new(());
    let _creating = CREATING.lock().unwrap_or_else(|e| e.into_inner());
    let existing = HWND.load(Ordering::Acquire);
    if existing != 0 {
        return Some(NativeWindow::Win32 {
            hwnd: existing as *mut c_void,
            hinstance: HINST.load(Ordering::Acquire) as *mut c_void,
        });
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<Option<(usize, usize)>>(1);
    let _ = pengvin_linux::thread::spawn(pengvin_linux::thread::Class::Io, "win32 window", 0, move || {
        // It takes in the mouse, a few microseconds at a time: with the processor full it must not wait for its turn,
        // or the camera gets the motion in lumps (as VODKA's raw input thread).
        if std::env::var_os("PENGVIN_TEST_MOUSE_PLAIN").is_none() {
            let _ = pengvin_linux::thread::raise_current(-10);
        }
        let class_name = pengvin_linux::winapi::to_wide("WingVInWindowClass");
        let title = pengvin_linux::winapi::to_wide("LX AMD");
        // SAFETY: gets current module handle and registers Win32 window class.
        let hinst = unsafe { pengvin_linux::winapi::GetModuleHandleW(std::ptr::null()) };
        dpi_aware();
        // The screen and the PC stay awake while the window lives (ES_CONTINUOUS with the
        // display and system bits); a pad does not count as use on its own.
        unsafe { SetThreadExecutionState(0x8000_0003) };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0x0020, // CS_OWNDC
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            // The program's own icon: resource 1, at the size Windows uses for the task switcher.
            hIcon: unsafe { LoadImageW(hinst, 1 as *const u16, 1, 0, 0, 0x40) },
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: unsafe { LoadImageW(hinst, 1 as *const u16, 1, 16, 16, 0) },
        };
        unsafe { RegisterClassExW(&wc) };
        let fixed = crate::settings::settings().fixed_output;
        let fullscreen = crate::settings::settings().fullscreen;
        // The screen as it is, also a narrow or upright one: a window larger than it hangs over its edge.
        let screen = screen_size().map_or((1280, 720), |(w, h)| (w as i32, h as i32));
        // Borderless over the screen; else a window whose inside has the asked size, centred.
        let (style, x, y, w, h) = if background() {
            (WS_POPUP, -20000, -20000, 2560, 1440)
        } else if fullscreen {
            (WS_POPUP, 0, 0, screen.0, screen.1)
        } else {
            // Without an asked size it starts maximised; this is what it goes back to, and it fits the screen.
            let (w, h) = fixed.map_or((screen.0 * 3 / 4, screen.1 * 3 / 4), |(w, h)| (w as i32, h as i32));
            let mut outer = RECT { left: 0, top: 0, right: w, bottom: h };
            // SAFETY: a local rect.
            unsafe { AdjustWindowRectEx(&mut outer, WS_OVERLAPPEDWINDOW, 0, 0) };
            let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
            (WS_OVERLAPPEDWINDOW, ((screen.0 - w) / 2).max(0), ((screen.1 - h) / 2).max(0), w, h)
        };
        let show = if background() {
            SW_SHOWNOACTIVATE
        } else if !fullscreen && fixed.is_none() {
            SW_MAXIMIZE
        } else {
            SW_SHOW
        };
        let hwnd = unsafe {
            CreateWindowExW(
                if background() { WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW } else { 0 },
                class_name.as_ptr(),
                title.as_ptr(),
                if background() { style } else { style | WS_VISIBLE },
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            let _ = tx.send(None);
            return;
        }
        // Register Raw Input for low-latency relative mouse movement.
        let rid = RAWINPUTDEVICE {
            usUsagePage: 0x01, // Generic Desktop
            usUsage: 0x02,     // Mouse
            dwFlags: 0,
            hwndTarget: hwnd,
        };
        unsafe {
            RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);
            ShowWindow(hwnd, show);
            if show == SW_MAXIMIZE {
                // The first call shows it as whoever started the program asked.
                ShowWindow(hwnd, show);
            }
        }
        if !background() {
            come_forward(hwnd);
        }
        if fullscreen {
            // What `set_fullscreen(false)` goes back to.
            SAVED_STYLE.store((WS_OVERLAPPEDWINDOW | WS_VISIBLE) as usize, Ordering::Release);
            let (w, h) = (screen.0 * 3 / 4, screen.1 * 3 / 4);
            let (left, top) = ((screen.0 - w) / 2, (screen.1 - h) / 2);
            *SAVED_RECT.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(RECT { left, top, right: left + w, bottom: top + h });
        }
        // CreateWindowExW takes outer dimensions. Vulkan presents into the
        // client area. Overwriting WM_SIZE with (w, h) here forced a new
        // swapchain on every frame until the first manual resize.
        let mut rect = RECT::default();
        // SAFETY: hwnd was just created on this thread and rect is writable.
        if unsafe { GetClientRect(hwnd, &mut rect) } != 0 {
            remember_client_size(rect.right.max(0) as u32, rect.bottom.max(0) as u32);
        }
        HINST.store(hinst as usize, Ordering::Release);
        HWND.store(hwnd as usize, Ordering::Release);
        FOCUSED.store(!background(), Ordering::Release);
        *FULLSCREEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(crate::settings::settings().fullscreen);
        let _ = tx.send(Some((hwnd as usize, hinst as usize)));
        start_test_turn(hwnd as usize);
        // SAFETY: this thread's own window; the timer goes with it.
        unsafe { SetTimer(hwnd, CLIP_TIMER, CLIP_CHECK_MS, None) };

        // Sleeps until a message arrives, so input is taken up at once. WM_DESTROY posts the
        // quit that ends the loop.
        let mut msg = MSG::default();
        // SAFETY: msg is writable; 0 is WM_QUIT and -1 an error.
        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    let (h, i) = rx.recv().ok()??;
    Some(NativeWindow::Win32 {
        hwnd: h as *mut c_void,
        hinstance: i as *mut c_void,
    })
}

pub fn title_window() -> Option<NativeWindow> {
    let h = HWND.load(Ordering::Acquire);
    if h != 0 {
        Some(NativeWindow::Win32 {
            hwnd: h as *mut c_void,
            hinstance: HINST.load(Ordering::Acquire) as *mut c_void,
        })
    } else {
        ensure_window()
    }
}

pub fn with_probe_surface<R>(f: impl FnOnce(NativeWindow) -> R) -> Option<R> {
    title_window().map(f)
}

/// A monitor as DXGI tells of it.
struct Monitor {
    handle: usize,
    /// `\\\\.\\DISPLAY1`.
    device: [u16; 32],
    /// In Windows' HDR mode now.
    hdr: bool,
    min: f32,
    max: f32,
    full_frame: f32,
}

fn monitors() -> Vec<Monitor> {
    type Object = *mut *const usize;
    #[repr(C)]
    struct Iid(u32, u16, u16, [u8; 8]);
    const FACTORY1: Iid = Iid(0x770a_ae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);
    const OUTPUT6: Iid = Iid(0x0683_46e8, 0xaaec, 0x4b84, [0xad, 0xd7, 0x13, 0x7f, 0x51, 0x3f, 0x77, 0xa1]);
    /// `DXGI_OUTPUT_DESC1`.
    #[repr(C)]
    struct Desc {
        device: [u16; 32],
        place: [i32; 4],
        attached: i32,
        rotation: u32,
        monitor: usize,
        bits: u32,
        color_space: u32,
        primaries: [f32; 8],
        min: f32,
        max: f32,
        full_frame: f32,
    }
    const PQ_P2020: u32 = 12;
    // Places in the tables of the interfaces, `IUnknown`'s three first.
    const QUERY: usize = 0;
    const RELEASE: usize = 2;
    const ENUM: usize = 7;
    const GET_DESC1: usize = 27;
    #[link(name = "dxgi")]
    unsafe extern "system" {
        fn CreateDXGIFactory1(iid: *const Iid, made: *mut Object) -> i32;
    }
    /// The method `at` of `object`.
    ///
    /// # Safety
    /// `object` is a live COM object with that many methods, and `F` the type of that one.
    unsafe fn method<F: Copy>(object: Object, at: usize) -> F {
        // SAFETY: the caller's promise.
        unsafe { std::mem::transmute_copy(&*(*object).add(at)) }
    }
    type Enum = unsafe extern "system" fn(Object, u32, *mut Object) -> i32;
    type Query = unsafe extern "system" fn(Object, *const Iid, *mut Object) -> i32;
    type GetDesc = unsafe extern "system" fn(Object, *mut Desc) -> i32;
    type Release = unsafe extern "system" fn(Object) -> u32;
    let mut found = Vec::new();
    // SAFETY: DXGI's documented interfaces; `IDXGIFactory` and `IDXGIAdapter` both list what they have by their
    // eighth method; each object is released once, after its last use.
    unsafe {
        let mut factory: Object = std::ptr::null_mut();
        if CreateDXGIFactory1(&FACTORY1, &mut factory) < 0 {
            return found;
        }
        for a in 0.. {
            let mut adapter: Object = std::ptr::null_mut();
            if method::<Enum>(factory, ENUM)(factory, a, &mut adapter) < 0 {
                break;
            }
            for o in 0.. {
                let mut output: Object = std::ptr::null_mut();
                if method::<Enum>(adapter, ENUM)(adapter, o, &mut output) < 0 {
                    break;
                }
                let mut output6: Object = std::ptr::null_mut();
                if method::<Query>(output, QUERY)(output, &OUTPUT6, &mut output6) >= 0 {
                    let mut desc: Desc = std::mem::zeroed();
                    if method::<GetDesc>(output6, GET_DESC1)(output6, &mut desc) >= 0 {
                        found.push(Monitor {
                            handle: desc.monitor,
                            device: desc.device,
                            hdr: desc.color_space == PQ_P2020,
                            min: desc.min,
                            max: desc.max,
                            full_frame: desc.full_frame,
                        });
                    }
                    method::<Release>(output6, RELEASE)(output6);
                }
                method::<Release>(output, RELEASE)(output);
            }
            method::<Release>(adapter, RELEASE)(adapter);
        }
        method::<Release>(factory, RELEASE)(factory);
    }
    found
}

/// The luminance of the monitor the title's window is on, or of every monitor where that is not known, with its name.
pub fn display_luminances() -> Result<Vec<(Luminance, String)>, String> {
    const DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME: u32 = 1;
    const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
    const DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME: u32 = 2;
    const DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL: u32 = 11;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DisplayConfigDeviceInfoHeader {
        info_type: u32,
        size: u32,
        adapter_id: Luid,
        id: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigTargetDeviceName {
        header: DisplayConfigDeviceInfoHeader,
        flags: u32,
        output_technology: u32,
        edid_manufacture_id: u16,
        edid_product_code_id: u16,
        connector_instance: u32,
        monitor_friendly_device_name: [u16; 64],
        monitor_device_path: [u16; 128],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DisplayConfigSourceDeviceName {
        header: DisplayConfigDeviceInfoHeader,
        device: [u16; 32],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DisplayConfigSdrWhiteLevel {
        header: DisplayConfigDeviceInfoHeader,
        sdr_white_level: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DisplayConfigPathInfo {
        source_info: [u32; 5],
        target_adapter_id: Luid,
        target_id: u32,
        target_rest: [u32; 9],
        flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigModeInfo([u8; 64]);

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDisplayConfigBufferSizes(
            flags: u32,
            num_path_array_elements: *mut u32,
            num_mode_info_array_elements: *mut u32,
        ) -> i32;
        fn QueryDisplayConfig(
            flags: u32,
            num_path_array_elements: *mut u32,
            path_array: *mut DisplayConfigPathInfo,
            num_mode_info_array_elements: *mut u32,
            mode_info_array: *mut DisplayConfigModeInfo,
            current_topology_id: *mut u32,
        ) -> i32;
        fn DisplayConfigGetDeviceInfo(request_packet: *mut DisplayConfigDeviceInfoHeader) -> i32;
    }

    let monitors = monitors();
    let title = match HWND.load(Ordering::Acquire) {
        0 => None,
        // SAFETY: a plain query; a window that has gone has no monitor.
        hwnd => Some(unsafe { MonitorFromWindow(hwnd as *mut c_void, 0) } as usize).filter(|&monitor| monitor != 0),
    };
    let mut num_paths = 0u32;
    let mut num_modes = 0u32;
    let mut out = Vec::new();
    // SAFETY: queries active display topology and HDR metadata from user32.dll.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes) }
        == 0
        && num_paths > 0
    {
        let mut paths = vec![DisplayConfigPathInfo::default(); num_paths as usize];
        let mut modes = vec![DisplayConfigModeInfo([0u8; 64]); num_modes as usize];
        if unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            for path in &paths[..num_paths as usize] {
                let mut name_req = DisplayConfigTargetDeviceName {
                    header: DisplayConfigDeviceInfoHeader {
                        info_type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                        size: size_of::<DisplayConfigTargetDeviceName>() as u32,
                        adapter_id: path.target_adapter_id,
                        id: path.target_id,
                    },
                    flags: 0,
                    output_technology: 0,
                    edid_manufacture_id: 0,
                    edid_product_code_id: 0,
                    connector_instance: 0,
                    monitor_friendly_device_name: [0u16; 64],
                    monitor_device_path: [0u16; 128],
                };
                let label = if unsafe { DisplayConfigGetDeviceInfo(&mut name_req.header) } == 0 {
                    let end = name_req
                        .monitor_friendly_device_name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(64);
                    let s = String::from_utf16_lossy(&name_req.monitor_friendly_device_name[..end]);
                    if s.is_empty() {
                        "Windows Display".to_owned()
                    } else {
                        s
                    }
                } else {
                    "Windows Display".to_owned()
                };

                let mut source = DisplayConfigSourceDeviceName {
                    header: DisplayConfigDeviceInfoHeader {
                        info_type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                        size: size_of::<DisplayConfigSourceDeviceName>() as u32,
                        adapter_id: Luid { low_part: path.source_info[0], high_part: path.source_info[1] as i32 },
                        id: path.source_info[2],
                    },
                    device: [0; 32],
                };
                let named = unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } == 0;
                let shown = monitors.iter().find(|monitor| named && monitor.device == source.device);
                if title.is_some() && shown.map(|monitor| monitor.handle) != title && monitors.iter().any(|m| Some(m.handle) == title) {
                    continue;
                }
                let hdr_enabled = shown.is_some_and(|monitor| monitor.hdr);

                let reference_nits = if hdr_enabled {
                    let mut white = DisplayConfigSdrWhiteLevel {
                        header: DisplayConfigDeviceInfoHeader {
                            info_type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                            size: size_of::<DisplayConfigSdrWhiteLevel>() as u32,
                            adapter_id: path.target_adapter_id,
                            id: path.target_id,
                        },
                        sdr_white_level: 1000,
                    };
                    if unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0
                        && white.sdr_white_level > 0
                    {
                        (white.sdr_white_level as f32 / 1000.0) * 80.0
                    } else {
                        203.0
                    }
                } else {
                    200.0
                };
                // What the monitor says of itself (or Windows' HDR calibration did); some say nothing.
                let told = |nits: f32, least: f32| (hdr_enabled && (least..=10_000.0).contains(&nits)).then_some(nits);
                let max_nits = shown.and_then(|m| told(m.max, 100.0)).unwrap_or(if hdr_enabled { 1000.0 } else { 200.0 });
                let min_nits = shown.and_then(|m| told(m.min, 0.0)).unwrap_or(if hdr_enabled { 0.01 } else { 0.05 });
                let full_nits = shown.and_then(|m| told(m.full_frame, 50.0)).unwrap_or(reference_nits);
                out.push((
                    Luminance {
                        min: Some(min_nits),
                        max: Some(max_nits),
                        reference: Some(reference_nits),
                        target_min: Some(min_nits),
                        target_max: Some(max_nits),
                        max_cll: hdr_enabled.then_some(max_nits),
                        max_fall: hdr_enabled.then_some(full_nits),
                        // wp_color_manager_v1's number for PQ.
                        transfer: hdr_enabled.then_some(11),
                    },
                    label,
                ));
            }
        }
    }

    if out.is_empty() {
        out.push((
            Luminance {
                min: Some(0.05),
                max: Some(200.0),
                reference: Some(200.0),
                target_min: Some(0.05),
                target_max: Some(200.0),
                max_cll: None,
                max_fall: None,
                transfer: None,
            },
            "Primary Windows Display".to_owned(),
        ));
    }
    Ok(out)
}

pub fn screen_size() -> Option<(u32, u32)> {
    dpi_aware();
    // SAFETY: GetSystemMetrics takes integer indices.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (w > 0 && h > 0).then_some((w as u32, h as u32))
}

pub fn fullscreen() -> Option<bool> {
    *FULLSCREEN.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_fullscreen(fs: bool) {
    let hwnd = HWND.load(Ordering::Acquire) as *mut c_void;
    if hwnd.is_null() || background() {
        return;
    }
    let mut cur = FULLSCREEN.lock().unwrap_or_else(|e| e.into_inner());
    if *cur == Some(fs) {
        return;
    }
    *cur = Some(fs);
    drop(cur);
    // SAFETY: borderless fullscreen toggle on our own HWND.
    unsafe {
        if fs {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect);
            *SAVED_RECT.lock().unwrap_or_else(|e| e.into_inner()) = Some(rect);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            SAVED_STYLE.store(style as usize, Ordering::Release);
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as isize);
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi) != 0 {
                let r = mi.rcMonitor;
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
            }
        } else {
            let style = SAVED_STYLE.load(Ordering::Acquire);
            if style != 0 {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
            }
            if let Some(r) = *SAVED_RECT.lock().unwrap_or_else(|e| e.into_inner()) {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
            }
        }
    }
}

pub fn client_size() -> Option<(u32, u32)> {
    let size = CLIENT_SIZE.load(Ordering::Acquire);
    let (w, h) = ((size >> 32) as u32, size as u32);
    (w > 0 && h > 0).then_some((w, h))
}

pub fn size_line() -> Option<String> {
    let (w, h) = client_size()?;
    Some(format!("{w}x{h}"))
}

pub fn focused() -> bool {
    let h = HWND.load(Ordering::Acquire);
    if h == 0 {
        return false;
    }
    background() || FOCUSED.load(Ordering::Acquire) || unsafe { GetForegroundWindow() as usize } == h
}

pub fn keys_down() -> Vec<u8> {
    let held: Vec<u8> = KEYS.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
    held.into_iter().filter(|&vk| !kept_from_title(vk)).collect()
}

pub fn key_down(vk: u8) -> bool {
    win_get_async_key_state(i32::from(vk)) < 0
}

pub fn key_letter(vk: u8) -> Option<u8> {
    let text = key_text_with(vk, false, false, false);
    text.bytes().next().map(|c| c.to_ascii_lowercase()).filter(u8::is_ascii_lowercase)
}

pub fn key_text(vk: u8, shift: bool) -> Option<char> {
    let altgr = KEYS.lock().unwrap_or_else(|e| e.into_inner()).contains(&0xA5);
    key_text_with(vk, shift, altgr, altgr).chars().next()
}

/// The text `vk` types in the layout of the window's thread with these modifiers held instead of
/// the real ones (Ctrl with Alt is AltGr), keeping the layout's locks.
pub fn key_text_with(vk: u8, shift: bool, ctrl: bool, alt: bool) -> String {
    let mut state = [0u8; 256];
    for (held, key) in [(shift, 0x10), (ctrl, 0x11), (alt, 0x12)] {
        if held {
            state[key] = 0x80;
        }
    }
    // SAFETY: plain queries; `state` and `out` have the lengths the calls expect.
    unsafe {
        for key in [0x14, 0x90] {
            state[key] = GetKeyState(key as i32) as u8 & 1; // Caps Lock, Num Lock
        }
        let thread = GetWindowThreadProcessId(HWND.load(Ordering::Acquire) as *mut c_void, std::ptr::null_mut());
        let layout = GetKeyboardLayout(thread);
        // `vk` names a place on a US keyboard; the layout has its own key there. The number pad's
        // places are arrows without Num Lock, so those keep their name.
        let place = crate::keys::scan_code(vk);
        let there = if matches!(vk, 0x60..=0x6F) { 0 } else { MapVirtualKeyExW(place, 3, layout) };
        let (vk, scan) = match there {
            0 => (u32::from(vk), MapVirtualKeyExW(u32::from(vk), 0, layout)),
            key => (key, place),
        };
        let mut out = [0u16; 8];
        // Flag 4 leaves the layout's dead-key state alone.
        let n = ToUnicodeEx(vk, scan, state.as_ptr(), out.as_mut_ptr(), out.len() as i32, 4, layout);
        String::from_utf16_lossy(&out[..n.clamp(0, 8) as usize])
    }
}

/// Whether the title's window is shown, as `IsWindowVisible` answers for it.
pub fn title_shown() -> bool {
    let h = HWND.load(Ordering::Acquire);
    // SAFETY: a plain query; a stale handle answers 0.
    h != 0 && unsafe { IsWindowVisible(h as *mut c_void) != 0 }
}

/// Win32's focus, key and pointer queries are local: none blocks on a round-trip.
pub fn queries_block() -> bool {
    false
}

pub fn pointer() -> Option<Pointer> {
    let hwnd = HWND.load(Ordering::Acquire) as *mut c_void;
    if hwnd.is_null() {
        return None;
    }
    let mut pt = POINT::default();
    let mut rc = RECT::default();
    unsafe {
        if GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 || GetClientRect(hwnd, &mut rc) == 0 {
            return None;
        }
    }
    let btns = MOUSE_BTNS.load(Ordering::Relaxed);
    Some(Pointer {
        x: pt.x,
        y: pt.y,
        width: rc.right - rc.left,
        height: rc.bottom - rc.top,
        // Left, right, middle, as the other windows give them.
        buttons: [btns & 1 != 0, btns & 4 != 0, btns & 2 != 0],
        side: [btns & 8 != 0, btns & 16 != 0],
        same_screen: true,
    })
}

pub fn take_wheel() -> i32 {
    WHEEL.swap(0, Ordering::Relaxed)
}

pub fn warp_pointer(x: i32, y: i32) -> Option<(i32, i32)> {
    let hwnd = HWND.load(Ordering::Acquire) as *mut c_void;
    if hwnd.is_null() {
        return None;
    }
    let mut pt = POINT { x, y };
    unsafe {
        ClientToScreen(hwnd, &mut pt);
        SetCursorPos(pt.x, pt.y);
    }
    Some((x, y))
}

/// `ShowCursor` counts per thread and does nothing from any but the window's own, so the window
/// is told to ask for its cursor again.
pub fn hide_cursor(hidden: bool) {
    if CURSOR_HIDDEN.swap(hidden, Ordering::AcqRel) == hidden {
        return;
    }
    let hwnd = HWND.load(Ordering::Acquire) as *mut c_void;
    if !hwnd.is_null() {
        // SAFETY: our own window; the message is "mouse move over the client area".
        unsafe { PostMessageW(hwnd, WM_SETCURSOR, hwnd as usize, (HTCLIENT | (0x0200 << 16)) as isize) };
    }
}

pub fn set_pointer_locked(locked: bool) {
    if POINTER_LOCKED.swap(locked, Ordering::AcqRel) != locked {
        DELTA_X.store(0, Ordering::Relaxed);
        DELTA_Y.store(0, Ordering::Relaxed);
    }
    update_clip();
    hide_cursor(locked);
}

/// Takes effect when the lock gives way to [`set_pointer_confined`].
pub fn set_cursor_position_hint(x: f64, y: f64) -> bool {
    *POINTER_HINT.lock().unwrap_or_else(|e| e.into_inner()) = Some((x as i32, y as i32));
    true
}

/// Confined, the pointer is seen and moves inside the window: a lock ends here, as on Linux.
pub fn set_pointer_confined(confined: bool) -> bool {
    POINTER_CONFINED.store(confined, Ordering::Release);
    if confined {
        POINTER_LOCKED.store(false, Ordering::Release);
        hide_cursor(false);
    }
    let held = update_clip();
    if confined
        && held
        && let Some((x, y)) = POINTER_HINT.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        warp_pointer(x, y);
    }
    held
}

/// What [`take_pointer_delta`] would give, left where it is.
pub(crate) fn pending_pointer_delta() -> Option<[f64; 2]> {
    Some([&DELTA_X, &DELTA_Y].map(|delta| f64::from(delta.load(Ordering::Relaxed))))
}

pub fn take_pointer_delta() -> Option<(i32, i32)> {
    let dx = DELTA_X.swap(0, Ordering::Relaxed);
    let dy = DELTA_Y.swap(0, Ordering::Relaxed);
    // No motion is an answer too, as on Wayland: None means "cannot tell", and the caller then puts the
    // pointer back in the middle of the window, which took it away from the weapon wheel and the menus.
    Some((dx, dy))
}

#[derive(Clone, Debug)]
pub struct LayeredFrame {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
    pub generation: u64,
}

pub fn layered_ever_published() -> bool {
    false
}

pub fn layered_generation() -> u64 {
    LAYERED_GENERATION.load(Ordering::Acquire)
}

pub fn layered_surfaces() -> Vec<(Arc<LayeredFrame>, i32, i32)> {
    Vec::new()
}

pub fn layered_surface(_hwnd: usize) -> Option<Arc<LayeredFrame>> {
    None
}

// Win32 user32 exports used by the title PE image.

// Like the Unix host, give the title's top-level ANSI window the same
// identity as the surface. Leave child, plugin and utility windows native.
unsafe extern "win64" fn win_create_window_ex_a(
    ex_style: u32, class: *const u8, name: *const u8, style: u32,
    x: i32, y: i32, width: i32, height: i32,
    parent: usize, menu: usize, instance: usize, param: *mut c_void,
) -> usize {
    const WS_CHILD: u32 = 0x4000_0000;
    if parent == 0 && style & WS_CHILD == 0 && !name.is_null()
        // SAFETY: CreateWindowExA requires a NUL-terminated title when non-null.
        && unsafe { std::ffi::CStr::from_ptr(name.cast()) } == c"Americas"
        && let Some(NativeWindow::Win32 { hwnd, .. }) = title_window()
    {
        tracing::info!("Windows: sharing the PengVIn window with Americas");
        return hwnd as usize;
    }
    // SAFETY: pass the original arguments through to the matching user32 API.
    unsafe { CreateWindowExA(ex_style, class, name, style, x, y, width, height, parent, menu, instance, param) }
}
extern "win64" fn win_get_client_rect(_hwnd: usize, rect: *mut RECT) -> i32 {
    if rect.is_null() {
        return 0;
    }
    let (w, h) = client_size().unwrap_or((1920, 1080));
    unsafe {
        *rect = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
    }
    1
}

extern "win64" fn win_get_window_rect(hwnd: usize, rect: *mut RECT) -> i32 {
    win_get_client_rect(hwnd, rect)
}

extern "win64" fn win_get_foreground_window() -> usize {
    HWND.load(Ordering::Acquire)
}

extern "win64" fn win_get_key_state(vk: i32) -> i16 {
    win_get_async_key_state(vk)
}

/// The title always takes its window for the one in front, so keys typed into another window
/// must read as up here.
extern "win64" fn win_get_async_key_state(vk: i32) -> i16 {
    if !FOCUSED.load(Ordering::Acquire) || kept_from_title(vk as u8) {
        return 0;
    }
    // Letters, digits, signs and the number pad by their place, as the title is told of them ([`message_key`]):
    // Windows would answer for the key with that letter on it.
    if matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2) {
        let down = KEYS.lock().unwrap_or_else(|e| e.into_inner()).contains(&(vk as u8));
        return if down { i16::MIN } else { 0 };
    }
    unsafe { GetAsyncKeyState(vk) }
}

extern "win64" fn win_show_cursor(show: i32) -> i32 {
    unsafe { ShowCursor(show) }
}

pub fn resolve(_dll: &str, name: &str) -> Option<usize> {
    match name {
        "CreateWindowExA" => Some(win_create_window_ex_a as *const () as usize),
        "GetClientRect" => Some(win_get_client_rect as *const () as usize),
        "GetWindowRect" => Some(win_get_window_rect as *const () as usize),
        "GetForegroundWindow" => Some(win_get_foreground_window as *const () as usize),
        "GetKeyState" => Some(win_get_key_state as *const () as usize),
        "GetAsyncKeyState" => Some(win_get_async_key_state as *const () as usize),
        "ShowCursor" => Some(win_show_cursor as *const () as usize),
        _ => {
            // Fall back to real user32.dll for any non-intercepted window query.
            let cname = std::ffi::CString::new(name).ok()?;
            let h = unsafe { pengvin_linux::winapi::GetModuleHandleA(b"user32.dll\0".as_ptr()) };
            if h.is_null() {
                return None;
            }
            let p = unsafe { pengvin_linux::winapi::GetProcAddress(h, cname.as_ptr().cast()) };
            (!p.is_null()).then_some(p as usize)
        }
    }
}

/// The windows the title draws over its own: none is kept here, as [`layered_surfaces`] says.
pub fn visible_layer() -> Option<(Arc<pengvin_core::hud::LayeredFrame>, i32, i32)> {
    None
}

pub fn connected_to_wayland() -> Option<bool> {
    None
}

/// The desktop is always there.
pub fn connect_display() -> Result<(), String> {
    Ok(())
}

/// Only a Wayland compositor has to be told what it scales up from.
pub fn set_picture(_width: u32, _height: u32) {}

#[cfg(test)]
mod key_tests {
    use super::*;

    fn message(vk: usize, scan: isize, extended: bool) -> u8 {
        message_key(vk, 1 | scan << 16 | isize::from(extended) << 24)
    }

    #[test]
    fn modifiers_come_as_left_or_right() {
        assert_eq!(message(0x10, 0x2A, false), 0xA0);
        assert_eq!(message(0x10, 0x36, false), 0xA1);
        assert_eq!(message(0x11, 0x1D, false), 0xA2);
        assert_eq!(message(0x11, 0x1D, true), 0xA3);
        assert_eq!(message(0x12, 0x38, false), 0xA4);
        assert_eq!(message(0x12, 0x38, true), 0xA5);
        // Sent by a program, without a place.
        assert_eq!(message(0x10, 0, false), 0xA0);
        assert_eq!(message(0x25, 0, true), 0x25);
    }

    /// A French W types Z on the key where a US keyboard has W.
    #[test]
    fn keys_go_by_their_place() {
        assert_eq!(message(usize::from(b'Z'), 0x11, false), b'W');
        assert_eq!(message(0x26, 0x48, true), 0x26);
        assert_eq!(message(0x26, 0x48, false), 0x68);
        assert_eq!(message(0x90, 0x45, true), 0x90);
        assert_eq!(message(0x13, 0x45, false), 0x13);
    }

    /// Every key the title can be told of comes back from its own scan code.
    #[test]
    fn every_scan_code_finds_its_key() {
        for vk in 0x08..=0xFEu8 {
            let code = crate::keys::scan_code(vk);
            if code == 0 || matches!(vk, 0x90 | 0x13) {
                continue;
            }
            let found = crate::keys::virtual_key_scan(code & 0xFF, code & 0xE000 != 0);
            assert_eq!(found, Some(vk), "{vk:#x} at {code:#x}");
        }
    }

    /// The window's own handling, both ways.
    #[test]
    fn a_shift_is_down_and_up_again() {
        let send = |msg, vk: usize, bits: isize| unsafe { wnd_proc(std::ptr::null_mut(), msg, vk, bits) };
        send(WM_KEYDOWN, 0x10, 0x002A_0001);
        assert!(keys_down().contains(&0xA0) && !keys_down().contains(&0x10));
        send(WM_KEYDOWN, 0x10, 0x0036_0001);
        assert!(keys_down().contains(&0xA1));
        // One release only is told of.
        send(WM_KEYUP, 0x10, 0xC02A_0001u32 as i32 as isize);
        assert!(keys_down().is_empty(), "{:?}", keys_down());
    }

    #[test]
    fn letters_are_the_layouts_own() {
        println!("W types {:?}, 0xBA types {:?}, 5 types {:?}", key_text_with(b'W', false, false, false), key_text(0xBA, false), key_text(b'5', true));
        assert_eq!(key_text_with(0x65, false, false, false), "5");
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    /// Prints what this PC's monitors say; there may be none.
    #[test]
    fn monitors_are_told_of() {
        for monitor in monitors() {
            let end = monitor.device.iter().position(|&c| c == 0).unwrap_or(32);
            println!("{} hdr={} min={} max={} full={}", String::from_utf16_lossy(&monitor.device[..end]), monitor.hdr, monitor.min, monitor.max, monitor.full_frame);
            assert!(monitor.handle != 0 && end > 0);
        }
        println!("{:?}", display_luminances());
    }
}

/// The desktop is not asked whether it answers.
pub use crate::wayland::Question;

/// Of Wayland's compositor only.
pub fn has_fifo() -> bool {
    false
}
