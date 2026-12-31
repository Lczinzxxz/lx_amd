#pragma once

#include <cmath>
#include <cstdint>

// Portable rules for "Auto Drive to Waypoint". The trainer issues
// TASK::_TASK_VEHICLE_DRIVE_TO_COORD_2 (1.0.2.1, no skipped script cell) only
// when this header says so. No host calls live here.
namespace vise_menu::auto_drive {

inline constexpr float kSpeedMps = 20.0f;
// mode 0 is forward. mode 2 ORs DF_DriveInReverse inside TASK_VEHICLE_DRIVE_TO_COORD.
inline constexpr int32_t kDrivingMode = 0;
// Default TASK_VEHICLE_DRIVE_WANDER mask from eDrivingFlags (1.0.2.1):
// StopForCars, StopForPeds, StopAtLights, the 0x4000 bit, and ChangeLanes.
inline constexpr int32_t kDrivingFlags = 0x00104083;
inline constexpr float kStopRangeM = 5.0f;
inline constexpr float kStraightLineDistM = 8.0f;
inline constexpr float kRetargetDistanceM = 12.0f;

enum class Action {
    None,   // keep the task already given, or stay idle
    Issue,  // start or retarget the drive task
    Cancel, // the player left the vehicle, cleared the pin, or turned the row off
};

struct Point {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
};

[[nodiscard]] inline bool finite_point(Point p) noexcept {
    return std::isfinite(p.x) && std::isfinite(p.y) && std::isfinite(p.z);
}

// `have_issue` is true after a drive task was given and not yet cancelled.
// `same_vehicle` is false when the player changed cars since that task.
[[nodiscard]] inline Action decide(bool enabled, bool in_vehicle, bool waypoint_active, Point waypoint,
                                   bool have_issue, Point last_issued, bool same_vehicle) noexcept {
    const bool can_drive = enabled && in_vehicle && waypoint_active && finite_point(waypoint);
    if (!can_drive) {
        return have_issue ? Action::Cancel : Action::None;
    }
    if (!have_issue || !same_vehicle || !finite_point(last_issued)) {
        return Action::Issue;
    }
    const float dx = waypoint.x - last_issued.x;
    const float dy = waypoint.y - last_issued.y;
    const float dz = waypoint.z - last_issued.z;
    const float limit = kRetargetDistanceM;
    if ((dx * dx) + (dy * dy) + (dz * dz) > (limit * limit)) {
        return Action::Issue;
    }
    return Action::None;
}

} // namespace vise_menu::auto_drive
