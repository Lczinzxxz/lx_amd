//! The launcher's window opens where it was left (WingVIn's own; PengVIn leaves it to the desktop).
//!
//! To take it out: delete this file, and in `gui/mod.rs` the lines that name `window_place`.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use super::slint::winit_030::WinitWindowAccessor;
use super::slint::{ComponentHandle, PhysicalPosition, PhysicalSize, Timer, TimerMode, Weak};

/// Left, top, width, height in pixels, and whether it filled the screen.
type Place = (i32, i32, u32, u32, bool);

/// The least of the title bar that must be on a screen, so that the window can be taken hold of.
const REACH: i32 = 100;

fn file() -> PathBuf {
    pengvin_core::paths::config_home().join("launcher-window.txt")
}

fn read(text: &str) -> Option<Place> {
    let mut parts = text.split_whitespace();
    let place = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()? == "1");
    (place.2 >= 320 && place.3 >= 240).then_some(place)
}

/// Whether enough of the window's top edge is on a screen that is there now.
fn reachable((x, y, w, ..): Place) -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MonitorFromRect(rect: *const [i32; 4], flags: u32) -> *mut std::ffi::c_void;
    }
    let held = [x + REACH, y + 8, x + (w as i32 - REACH).max(REACH + 1), y + 40];
    // SAFETY: a RECT (left, top, right, bottom); 0 asks for null where no screen touches it.
    !unsafe { MonitorFromRect(&held, 0) }.is_null()
}

thread_local! {
    static NOTES: Timer = Timer::default();
}

/// Puts the window where it was left, and notes from then on where it is.
pub(super) fn follow<T: ComponentHandle + 'static>(ui: &T) {
    let old = std::fs::read_to_string(file()).ok().and_then(|text| read(&text));
    // Before the window is made: it opens there at once.
    if let Some(place) = old.filter(|&place| reachable(place)) {
        let window = ui.window();
        window.set_position(PhysicalPosition::new(place.0, place.1));
        window.set_size(PhysicalSize::new(place.2, place.3));
        window.set_maximized(place.4);
    }
    let (ui, last) = (ui.as_weak(), Cell::new(old));
    NOTES.with(|timer| timer.start(TimerMode::Repeated, Duration::from_millis(500), move || note(&ui, &last)));
}

fn note<T: ComponentHandle>(ui: &Weak<T>, last: &Cell<Option<Place>>) {
    let Some(ui) = ui.upgrade() else { return };
    let now = ui.window().with_winit_window(|window| {
        if window.is_minimized() == Some(true) || window.is_visible() == Some(false) {
            return None;
        }
        // Filling the screen, it keeps the place it goes back to.
        if let (true, Some((x, y, w, h, _))) = (window.is_maximized(), last.get()) {
            return Some((x, y, w, h, true));
        }
        let (at, size) = (window.outer_position().ok()?, window.inner_size());
        Some((at.x, at.y, size.width, size.height, window.is_maximized()))
    });
    let Some(Some(place)) = now else { return };
    if last.replace(Some(place)) != Some(place) {
        let _ = std::fs::write(file(), format!("{} {} {} {} {}\n", place.0, place.1, place.2, place.3, u8::from(place.4)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_left_on_a_screen_that_is_gone_is_not_put_there() {
        assert!(reachable((0, 0, 1200, 800, false)));
        assert!(!reachable((-30_000, 100, 1200, 800, false)) && !reachable((100, 30_000, 1200, 800, false)));
        assert_eq!(read("-5 6 1200 800 1"), Some((-5, 6, 1200, 800, true)));
        assert_eq!(read("5 6 0 0 0"), None);
    }
}
