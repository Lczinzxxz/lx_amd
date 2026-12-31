#pragma once

#include <cmath>

// Portable rules for "Sprint Indoors" and "No Restricted Areas".
// The trainer applies only published 1.0.2.1 natives; this header never names an RVA.
namespace vise_menu::movement {

// PED::SET_PED_MAX_MOVE_BLEND_RATIO sprint cap (walk 1, run 2, sprint 3).
inline constexpr float kSprintBlendRatio = 3.0f;

// How often PLAYER::_REMOVE_ALL_AMBIENT_BLOCKING_SPHERES is repeated while the row is on.
inline constexpr double kBlockingClearPeriodSec = 1.0;

enum class SprintCap {
    None,
    Apply, // interior + on foot: raise the move-blend cap to sprint
    Clear, // left the interior, entered a vehicle, or the row went off
};

[[nodiscard]] inline SprintCap sprint_indoors(bool enabled, bool on_foot, bool interior_valid,
                                              bool cap_held) noexcept {
    if (enabled && on_foot && interior_valid) {
        return SprintCap::Apply;
    }
    if (cap_held) {
        return SprintCap::Clear;
    }
    return SprintCap::None;
}

// `seconds_since_clear` is large (or non-finite) when a clear has not happened yet.
[[nodiscard]] inline bool clear_blocking_spheres(bool enabled, double seconds_since_clear) noexcept {
    if (!enabled) {
        return false;
    }
    if (!std::isfinite(seconds_since_clear)) {
        return true;
    }
    return seconds_since_clear >= kBlockingClearPeriodSec;
}

} // namespace vise_menu::movement
