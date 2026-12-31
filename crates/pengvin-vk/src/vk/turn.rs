//! With vsync, Mesa's `vkQueuePresentKHR` waits for the Wayland compositor to show the frame before, for as long as it
//! takes, unless the compositor has `wp_fifo_v1`. It never shows it while the window is hidden or the desktop has
//! stopped. The same is waited for here first, with a time limit.

use pengvin_probe::Mutex;
use pengvin_win32::{wayland::Question, window::NativeWindow};
use std::time::{Duration, Instant};

use super::swapchain::{RENEW_EVERY, WITHHELD_AFTER};

struct Turn {
    shown: Question,
    missed: Option<Instant>,
}

static TURN: Mutex<Option<Turn>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Turn) -> R) -> Option<R> {
    TURN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

/// For a swapchain just made, whose first present never waits; `None` where no present does.
pub(super) fn start(window: Option<NativeWindow>) {
    let turn = window.and_then(Question::shown).map(|shown| Turn { shown, missed: None });
    *TURN.lock().unwrap_or_else(|e| e.into_inner()) = turn;
}

/// Asked right before each present. After a `false` the image is not presented, and neither is any other until the
/// swapchain is made again.
pub(super) fn taken() -> bool {
    with(|turn| {
        if turn.missed.is_none() && !turn.shown.answered(WITHHELD_AFTER) {
            turn.missed = Some(Instant::now());
        }
        if turn.missed.is_none() {
            turn.shown.ask();
        }
        turn.missed.is_none()
    })
    .unwrap_or(true)
}

pub(super) fn missed() -> bool {
    with(|turn| turn.missed.is_some()).unwrap_or(false)
}

/// Whether to make the swapchain again: the frame before was shown after all, or its answer may be lost.
pub(super) fn back(wait: Duration) -> bool {
    with(|turn| turn.missed.is_none_or(|at| at.elapsed() >= RENEW_EVERY || turn.shown.answered(wait))).unwrap_or(true)
}
