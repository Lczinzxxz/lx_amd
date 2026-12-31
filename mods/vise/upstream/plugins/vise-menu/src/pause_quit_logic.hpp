#pragma once

#include <cmath>
#include <string_view>

// Portable rules for the opt-in "Quit Game" row in the game's pause menu. No host
// or Win32 calls here: the trainer asks this header whether the row should exist
// and whether a press is the arming press or the confirming one, then performs
// the registration and the exit itself.
namespace vise_menu::pause_quit {

// Row text shown in the pause list.
inline constexpr std::string_view kEntryLabel = "Quit Game";

// A second press on the row inside this window confirms the exit. The first
// press only arms it and shows a prompt.
inline constexpr double kConfirmWindowSec = 5.0;

// After the game window is asked to close, the process is ended directly if it is
// still running once this much time has passed.
inline constexpr double kForceExitGraceSec = 10.0;

enum class SelectOutcome {
    Armed,     // first press (or the window ran out): show the confirm prompt
    Confirmed, // second press inside the window: leave the game
};

enum class RegistrationAction {
    None,
    Register,
    Unregister,
};

// What the per-tick sync has to do so the pause list matches the setting.
// `can_register` is false when the host has no pause menu support.
[[nodiscard]] constexpr RegistrationAction registration_action(bool enabled, bool registered,
                                                              bool can_register) noexcept {
    if (registered && !enabled) {
        return RegistrationAction::Unregister;
    }
    if (!registered && enabled && can_register) {
        return RegistrationAction::Register;
    }
    return RegistrationAction::None;
}

class ConfirmGate {
public:
    // `now_sec` is any monotonic clock in seconds. A value that is not finite or
    // that went backwards never confirms: it re-arms instead.
    [[nodiscard]] SelectOutcome select(double now_sec) noexcept {
        if (armed(now_sec)) {
            armed_ = false;
            return SelectOutcome::Confirmed;
        }
        armed_ = std::isfinite(now_sec);
        armed_at_ = now_sec;
        return SelectOutcome::Armed;
    }

    [[nodiscard]] bool armed(double now_sec) const noexcept {
        if (!armed_ || !std::isfinite(now_sec)) {
            return false;
        }
        const double elapsed = now_sec - armed_at_;
        return elapsed >= 0.0 && elapsed <= kConfirmWindowSec;
    }

    void reset() noexcept { armed_ = false; }

private:
    bool armed_ = false;
    double armed_at_ = 0.0;
};

} // namespace vise_menu::pause_quit
