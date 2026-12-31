#pragma once

// Portable timing for the Vehicle menu's Hazard Lights toggle. No game or host
// calls here: the trainer asks this timer each tick whether to re-apply the two
// indicator light-group overrides, and makes the native calls itself.
namespace vise_menu::hazard_logic {

// Re-apply at most twice a second.
inline constexpr double kReassertIntervalSec = 0.5;
// A long frame (pause menu, loading) counts as this much at most, so one
// hitch cannot fire several re-applies in a row.
inline constexpr double kMaxTickStepSec = 0.25;

class HazardReassertTimer {
public:
    // `active`: the toggle is on and the player is still in the vehicle the
    // hazards were switched on in. Returns true on the ticks where the
    // overrides should be applied again. An inactive tick clears the count,
    // so a later activation waits a full interval.
    [[nodiscard]] bool step(bool active, double dt) noexcept {
        if (!active) {
            accum_ = 0.0;
            return false;
        }
        if (!(dt > 0.0)) {
            return false; // zero, negative or NaN
        }
        accum_ += (dt < kMaxTickStepSec) ? dt : kMaxTickStepSec;
        if (accum_ < kReassertIntervalSec) {
            return false;
        }
        accum_ = 0.0;
        return true;
    }

    void reset() noexcept { accum_ = 0.0; }

private:
    double accum_ = 0.0;
};

} // namespace vise_menu::hazard_logic
