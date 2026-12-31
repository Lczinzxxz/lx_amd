//! Who owns the player's input. The game owns it by default and every intercepted call passes through
//! untouched; the studio owns it only after an explicit `open`, and gives it back on `close`, on a fault, at
//! shutdown, when the game window is not in front, and when the UI stops answering (a watchdog), so a hung
//! or crashed studio can never leave the game without input.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

/// If the studio's UI has not stamped a heartbeat for this long while it owns input, the game takes it back.
pub const WATCHDOG_MS: u64 = 750;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Game,
    Studio,
}

/// An input-related call the DLL intercepts in the game's imports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    AsyncKeyState,
    KeyState,
    KeyboardState,
    RawInputMouse,
    RawInputKeyboard,
    XInputState,
    SdlGamepadButton,
    SdlGamepadAxis,
    /// `ClipCursor`; `clear` is true when the game asks to remove the clip.
    ClipCursor { clear: bool },
    SetCursorPos,
    ShowCursor,
    GetCursorPos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Call the real function.
    Pass,
    /// Do not call it; return the neutral answer (key up, no raw motion, pad at rest).
    Neutral,
    /// Do not call it; report success without doing anything (the game's cursor recentring).
    Swallow,
    /// Call the real `ClipCursor(NULL)` instead: the studio's cursor must be free to move.
    Unclip,
}

pub struct Focus {
    /// 0 = the game owns input; otherwise the studio owns it and the value is `heartbeat_ms + 1`. One word, so the
    /// watchdog's compare_exchange names the heartbeat it judged stale and cannot undo a newer `open`.
    state: AtomicU64,
    window_active: AtomicBool,
    dead: AtomicBool,
    watchdog_trips: AtomicU64,
}

impl Default for Focus {
    fn default() -> Focus {
        Focus::new()
    }
}

impl Focus {
    pub fn new() -> Focus {
        Focus { state: AtomicU64::new(0), window_active: AtomicBool::new(true), dead: AtomicBool::new(false), watchdog_trips: AtomicU64::new(0) }
    }

    /// The studio asks for input (the player pressed the open key). Refused after a fault or at shutdown.
    pub fn open(&self, now_ms: u64) -> bool {
        if self.dead.load(Acquire) {
            return false;
        }
        self.state.store(now_ms.saturating_add(1), Release);
        // a kill that raced in between must win
        if self.dead.load(Acquire) {
            self.state.store(0, Release);
            return false;
        }
        true
    }

    /// The UI is alive: call once per UI frame while the studio is open. Never reopens a closed or tripped state.
    pub fn heartbeat(&self, now_ms: u64) {
        let mut cur = self.state.load(Acquire);
        while cur != 0 {
            match self.state.compare_exchange_weak(cur, now_ms.saturating_add(1), AcqRel, Acquire) {
                Ok(_) => return,
                Err(c) => cur = c,
            }
        }
    }

    pub fn close(&self) {
        self.state.store(0, Release);
    }

    /// A fault or shutdown: the game owns input for good.
    pub fn kill(&self) {
        self.dead.store(true, Release);
        self.state.store(0, Release);
    }

    pub fn set_window_active(&self, active: bool) {
        self.window_active.store(active, Release);
    }

    pub fn watchdog_trips(&self) -> u64 {
        self.watchdog_trips.load(Relaxed)
    }

    /// Who owns input right now (applies the watchdog and the window rule).
    pub fn owner(&self, now_ms: u64) -> Owner {
        let cur = self.state.load(Acquire);
        if cur == 0 || self.dead.load(Acquire) || !self.window_active.load(Acquire) {
            return Owner::Game;
        }
        // abs_diff: a stamp far ahead of this thread's clock (other time base, wrap) also counts as silence
        if now_ms.abs_diff(cur - 1) > WATCHDOG_MS {
            // the UI went quiet: hand input back (once) and remember it. Only if nobody stamped since we looked.
            if self.state.compare_exchange(cur, 0, AcqRel, Acquire).is_ok() {
                self.watchdog_trips.fetch_add(1, Relaxed);
            }
            return Owner::Game;
        }
        Owner::Studio
    }

    /// What the hook for `call` should do. Total: with the game owning input this is always `Pass`.
    pub fn verdict(&self, call: Call, now_ms: u64) -> Verdict {
        if self.owner(now_ms) == Owner::Game {
            return Verdict::Pass;
        }
        match call {
            Call::AsyncKeyState | Call::KeyState | Call::KeyboardState | Call::RawInputMouse | Call::RawInputKeyboard | Call::XInputState | Call::SdlGamepadButton | Call::SdlGamepadAxis => Verdict::Neutral,
            Call::ClipCursor { clear: true } => Verdict::Pass,
            Call::ClipCursor { clear: false } => Verdict::Unclip,
            Call::SetCursorPos => Verdict::Swallow,
            // our own cursor is drawn in the canvas; reading the position or toggling visibility is harmless
            Call::ShowCursor | Call::GetCursorPos => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Call; 12] = [
        Call::AsyncKeyState,
        Call::KeyState,
        Call::KeyboardState,
        Call::RawInputMouse,
        Call::RawInputKeyboard,
        Call::XInputState,
        Call::SdlGamepadButton,
        Call::SdlGamepadAxis,
        Call::ClipCursor { clear: true },
        Call::ClipCursor { clear: false },
        Call::SetCursorPos,
        Call::ShowCursor,
    ];

    #[test]
    fn the_game_owns_input_by_default_and_everything_passes() {
        let f = Focus::new();
        for c in ALL.into_iter().chain([Call::GetCursorPos]) {
            assert_eq!(f.verdict(c, 123_456), Verdict::Pass, "{c:?}");
        }
    }

    #[test]
    fn once_opened_the_studio_takes_game_input_and_the_cursor_recentring() {
        let f = Focus::new();
        assert!(f.open(1000));
        assert_eq!(f.verdict(Call::AsyncKeyState, 1100), Verdict::Neutral);
        assert_eq!(f.verdict(Call::RawInputMouse, 1100), Verdict::Neutral);
        assert_eq!(f.verdict(Call::XInputState, 1100), Verdict::Neutral);
        assert_eq!(f.verdict(Call::SetCursorPos, 1100), Verdict::Swallow);
        assert_eq!(f.verdict(Call::ClipCursor { clear: false }, 1100), Verdict::Unclip);
        assert_eq!(f.verdict(Call::ClipCursor { clear: true }, 1100), Verdict::Pass);
        assert_eq!(f.verdict(Call::GetCursorPos, 1100), Verdict::Pass);
    }

    #[test]
    fn the_games_mouse_reads_are_hidden_only_while_the_studio_owns_input() {
        // owner run 38: the larp host polls Mouse1..Mouse5 with GetAsyncKeyState (mnk.rs `sample`, Mouse1 = RT) and
        // turns the camera from WM_INPUT; both must read idle while the menu is open and pass again at once on close
        let f = Focus::new();
        for c in [Call::AsyncKeyState, Call::RawInputMouse] {
            assert_eq!(f.verdict(c, 0), Verdict::Pass, "{c:?}");
        }
        assert!(f.open(100));
        for c in [Call::AsyncKeyState, Call::RawInputMouse] {
            assert_eq!(f.verdict(c, 200), Verdict::Neutral, "{c:?}");
        }
        f.close();
        for c in [Call::AsyncKeyState, Call::RawInputMouse] {
            assert_eq!(f.verdict(c, 300), Verdict::Pass, "{c:?}");
        }
    }

    #[test]
    fn closing_gives_everything_back_at_once() {
        let f = Focus::new();
        f.open(0);
        f.close();
        for c in ALL {
            assert_eq!(f.verdict(c, 10), Verdict::Pass);
        }
    }

    #[test]
    fn a_silent_ui_loses_input_after_the_watchdog_and_stays_lost() {
        let f = Focus::new();
        f.open(0);
        f.heartbeat(500);
        assert_eq!(f.owner(500 + WATCHDOG_MS), Owner::Studio);
        assert_eq!(f.owner(500 + WATCHDOG_MS + 1), Owner::Game);
        assert_eq!(f.watchdog_trips(), 1);
        // a late heartbeat does not silently take input back: the studio must open again
        f.heartbeat(5000);
        assert_eq!(f.owner(5001), Owner::Game);
        assert_eq!(f.verdict(Call::AsyncKeyState, 5001), Verdict::Pass);
        assert!(f.open(6000));
        assert_eq!(f.owner(6001), Owner::Studio);
    }

    #[test]
    fn heartbeats_keep_it_open() {
        let f = Focus::new();
        f.open(0);
        for t in (0..20_000).step_by(100) {
            f.heartbeat(t);
            assert_eq!(f.owner(t + 50), Owner::Studio);
        }
        assert_eq!(f.watchdog_trips(), 0);
    }

    #[test]
    fn a_fault_or_shutdown_is_permanent_and_an_inactive_window_passes_through() {
        let f = Focus::new();
        f.open(0);
        f.set_window_active(false);
        assert_eq!(f.verdict(Call::AsyncKeyState, 1), Verdict::Pass, "the game window is not in front");
        f.set_window_active(true);
        assert_eq!(f.verdict(Call::AsyncKeyState, 2), Verdict::Neutral);
        f.kill();
        assert_eq!(f.verdict(Call::AsyncKeyState, 3), Verdict::Pass);
        assert!(!f.open(4), "no input after a fault");
        assert_eq!(f.verdict(Call::AsyncKeyState, 5), Verdict::Pass);
    }
}
