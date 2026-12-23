//! The window procedure owns the stationary pointer hidden by an Auto-mode
//! controller gesture. Mouse input and opening Settings give it back.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{PtInRect, ScreenToClient};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

use super::ControlsMode;

const HIDE_REQUEST: u32 = wm::WM_APP + 0x50;
const SETTINGS_OPENED: u32 = wm::WM_APP + 0x51;

type Position = (i32, i32);

#[derive(Default)]
struct CursorState {
    hidden_at: Option<(usize, Position)>,
}

impl CursorState {
    fn refresh(&mut self, window: usize, requested: Position, client_at: Option<Position>) -> bool {
        if client_at != Some(requested) {
            return false;
        }
        self.hidden_at = Some((window, requested));
        true
    }

    fn owns(&self, window: usize) -> bool {
        self.hidden_at.is_some_and(|(owner, _)| owner == window)
    }

    fn still_at(&mut self, window: usize, client_at: Option<Position>) -> bool {
        if !self.owns(window) {
            return false;
        }
        if self.hidden_at == client_at.map(|point| (window, point)) {
            return true;
        }
        self.clear(window);
        false
    }

    fn clear(&mut self, window: usize) -> bool {
        if !self.owns(window) {
            return false;
        }
        self.hidden_at = None;
        true
    }
}

thread_local! {
    static CURSOR: RefCell<CursorState> = const { RefCell::new(CursorState { hidden_at: None }) };
}

fn hide_allowed(mode: ControlsMode, mnk_enabled: bool, menu_open: bool, captured: bool) -> bool {
    mode == ControlsMode::Auto && mnk_enabled && !menu_open && !captured
}

fn may_hide() -> bool {
    hide_allowed(
        super::controls_mode(),
        super::mnk_enabled(),
        crate::settings::is_open(),
        super::mouse_captured(),
    )
}

fn position() -> Option<POINT> {
    let mut point = POINT::default();
    // SAFETY: valid output buffer.
    (unsafe { wm::GetCursorPos(&mut point) } != 0).then_some(point)
}

fn foreground(hwnd: HWND) -> bool {
    // SAFETY: a plain foreground query.
    !hwnd.is_null() && unsafe { wm::GetForegroundWindow() == hwnd }
}

fn target() -> Option<HWND> {
    let hwnd = super::RAW_WINDOW.load(std::sync::atomic::Ordering::Relaxed);
    foreground(hwnd).then_some(hwnd)
}

/// The client under the pointer, which may be a child of the game window.
fn client_at(hwnd: HWND) -> Option<(HWND, Position)> {
    if !foreground(hwnd) {
        return None;
    }
    let screen = position()?;
    let mut point = screen;
    let mut rect = RECT::default();
    // SAFETY: these queries use window handles and writable stack values.
    unsafe {
        let under = wm::WindowFromPoint(screen);
        if under.is_null() || (under != hwnd && wm::IsChild(hwnd, under) == 0) {
            return None;
        }
        (wm::GetClientRect(under, &mut rect) != 0
            && ScreenToClient(under, &mut point) != 0
            && PtInRect(&rect, point) != 0)
            .then_some((under, (screen.x, screen.y)))
    }
}

pub(crate) fn on_controller_gesture() {
    if may_hide()
        && let Some(hwnd) = target()
        && let Some(point) = position()
    {
        // SAFETY: this only posts coordinates; the window procedure rechecks them.
        unsafe { wm::PostMessageW(hwnd, HIDE_REQUEST, point.x as usize, point.y as isize) };
    }
}

pub(crate) fn on_settings_opened() {
    if super::controls_mode() == ControlsMode::Auto
        && let Some(hwnd) = target()
    {
        // SAFETY: the window thread handles any capture release and cursor restore.
        unsafe { wm::PostMessageW(hwnd, SETTINGS_OPENED, 0, 0) };
    }
}

/// Restore the client fallback if the pointer is still hidden. The native
/// window procedure can supply its own cursor on the next hit test.
fn restore_client_cursor(hwnd: HWND) {
    if super::mouse_captured() {
        return;
    }
    let Some((under, _)) = client_at(hwnd) else { return };
    // SAFETY: the query uses the client under the pointer. The class and
    // system cursors are borrowed handles.
    unsafe {
        if wm::GetCursor().is_null() {
            let class = wm::GetClassLongPtrW(under, wm::GCLP_HCURSOR) as wm::HCURSOR;
            let cursor = if class.is_null() {
                wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW)
            } else {
                class
            };
            if !cursor.is_null() {
                wm::SetCursor(cursor);
            }
        }
    }
}

fn hide_cursor() {
    // SAFETY: the game window's own procedure supplies its client cursor.
    unsafe { wm::SetCursor(std::ptr::null_mut()) };
}

pub(super) fn handle(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> bool {
    let window = hwnd as usize;
    let clear = || CURSOR.with_borrow_mut(|state| state.clear(window));
    match message {
        HIDE_REQUEST => {
            if may_hide() && target() == Some(hwnd) {
                let current = client_at(hwnd).map(|(_, point)| point);
                if CURSOR.with_borrow_mut(|state| state.refresh(window, (wparam as i32, lparam as i32), current)) {
                    hide_cursor();
                }
            }
            return true;
        }
        SETTINGS_OPENED => {
            if super::controls_mode() == ControlsMode::Auto && crate::settings::is_open() && target() == Some(hwnd) {
                clear();
                super::release_for_ui(hwnd, "settings opened");
                restore_client_cursor(hwnd);
            }
            return true;
        }
        _ => {}
    }

    if !CURSOR.with_borrow(|state| state.owns(window)) {
        return false;
    }
    match message {
        wm::WM_SETCURSOR | wm::WM_MOUSEMOVE => {
            let client = message != wm::WM_SETCURSOR || lparam as u16 == wm::HTCLIENT as u16;
            let current = if client && may_hide() { client_at(hwnd).map(|(_, point)| point) } else { None };
            if CURSOR.with_borrow_mut(|state| state.still_at(window, current)) {
                if message == wm::WM_SETCURSOR {
                    hide_cursor();
                    return true;
                }
            } else if client {
                restore_client_cursor(hwnd);
            }
        }
        wm::WM_LBUTTONDOWN
        | wm::WM_RBUTTONDOWN
        | wm::WM_MBUTTONDOWN
        | wm::WM_XBUTTONDOWN
        | wm::WM_MOUSEWHEEL
        | wm::WM_MOUSEHWHEEL => {
            if clear() {
                restore_client_cursor(hwnd);
            }
        }
        wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN => {
            clear();
        }
        wm::WM_ACTIVATE | wm::WM_ACTIVATEAPP if wparam & 0xffff == 0 => {
            clear();
        }
        wm::WM_SIZE if wparam == wm::SIZE_MINIMIZED as usize => {
            clear();
        }
        wm::WM_KILLFOCUS | wm::WM_CANCELMODE | wm::WM_DESTROY | wm::WM_NCDESTROY => {
            clear();
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gestures_only_hide_in_uncaptured_auto_with_mouse_enabled() {
        assert!(hide_allowed(ControlsMode::Auto, true, false, false));
        assert!(!hide_allowed(ControlsMode::Mnk, true, false, false));
        assert!(!hide_allowed(ControlsMode::Pad, true, false, false));
        assert!(!hide_allowed(ControlsMode::Auto, false, false, false));
        assert!(!hide_allowed(ControlsMode::Auto, true, true, false));
        assert!(!hide_allowed(ControlsMode::Auto, true, false, true));
    }

    #[test]
    fn stale_or_non_client_refresh_does_not_hide() {
        let mut state = CursorState::default();
        let at = (-150, 20);
        assert!(!state.refresh(1, at, Some((-149, 20))));
        assert!(!state.refresh(1, at, None));
        assert!(!state.owns(1));
    }

    #[test]
    fn stationary_hits_stay_hidden_until_the_pointer_moves() {
        let mut state = CursorState::default();
        let at = (-150, 20);
        assert!(state.refresh(1, at, Some(at)));
        assert!(state.still_at(1, Some(at)));
        assert!(state.still_at(1, Some(at)));
        assert!(!state.still_at(1, Some((-149, 20))));
        assert!(!state.still_at(1, Some(at)));
    }

    #[test]
    fn keyboard_shortcuts_release_the_anchor_without_consuming_f5_or_f10() {
        let window = 0x1001;
        let at = (150, -20);
        for (message, key) in [(wm::WM_KEYDOWN, 0x74), (wm::WM_SYSKEYDOWN, 0x79)] {
            assert!(CURSOR.with_borrow_mut(|state| state.refresh(window, at, Some(at))));
            assert!(!handle(window as HWND, message, key, 0));
            assert!(!CURSOR.with_borrow(|state| state.owns(window)));
        }
    }

    #[test]
    fn leaving_the_client_or_releasing_the_owner_requires_a_new_gesture() {
        let mut state = CursorState::default();
        let at = (150, -20);
        assert!(state.refresh(1, at, Some(at)));
        assert!(!state.still_at(2, Some(at)));
        assert!(!state.clear(2));
        assert!(state.still_at(1, Some(at)));
        assert!(!state.still_at(1, None));
        assert!(!state.still_at(1, Some(at)));
        assert!(state.refresh(1, at, Some(at)));
        assert!(state.clear(1));
        assert!(!state.clear(1));
        assert!(!state.still_at(1, Some(at)));
    }
}
