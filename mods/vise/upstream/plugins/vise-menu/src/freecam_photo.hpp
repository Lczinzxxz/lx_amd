#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>

namespace vise_menu {

inline constexpr float kFreecamPi             = 3.14159265358979323846f;
inline constexpr float kFreecamDegToRad       = kFreecamPi / 180.0f;
inline constexpr float kFreecamRadToDeg       = 180.0f / kFreecamPi;

inline constexpr float kFreecamFovMinDeg      = 20.0f;
inline constexpr float kFreecamFovMaxDeg      = 120.0f;
inline constexpr float kFreecamFovDefaultDeg  = 60.0f;

inline constexpr float kFreecamPitchLimitRad  = 1.52f; // ~87.1 deg
inline constexpr float kFreecamRollLimitDeg   = 80.0f;
inline constexpr float kFreecamRollLimitRad   = kFreecamRollLimitDeg * kFreecamDegToRad;

inline constexpr float kFreecamSpeedMultMin   = 0.25f;
inline constexpr float kFreecamSpeedMultMax   = 5.0f;
inline constexpr float kFreecamBaseSpeedMin   = 5.0f;
inline constexpr float kFreecamBaseSpeedMax   = 150.0f;

struct FreecamSpeedPresetDef {
    const char* name;
    float multiplier;
};

inline constexpr std::array<FreecamSpeedPresetDef, 4> kFreecamSpeedPresets = {{
    {"Slow",   0.35f},
    {"Normal", 1.00f},
    {"Fast",   2.25f},
    {"Turbo",  4.50f},
}};

[[nodiscard]] inline float sanitize_freecam_fov_deg(float value) noexcept {
    if (!std::isfinite(value)) {
        return kFreecamFovDefaultDeg;
    }
    return std::clamp(value, kFreecamFovMinDeg, kFreecamFovMaxDeg);
}

[[nodiscard]] inline float sanitize_freecam_roll_deg(float value) noexcept {
    if (!std::isfinite(value)) {
        return 0.0f;
    }
    return std::clamp(value, -kFreecamRollLimitDeg, kFreecamRollLimitDeg);
}

[[nodiscard]] inline float sanitize_freecam_speed_multiplier(float value) noexcept {
    if (!std::isfinite(value)) {
        return 1.0f;
    }
    return std::clamp(value, kFreecamSpeedMultMin, kFreecamSpeedMultMax);
}

[[nodiscard]] inline float freecam_speed_preset_mult(int index) noexcept {
    const std::size_t clamped = static_cast<std::size_t>(
        std::clamp(index, 0, static_cast<int>(kFreecamSpeedPresets.size()) - 1));
    return kFreecamSpeedPresets[clamped].multiplier;
}

[[nodiscard]] inline const char* freecam_speed_preset_label(int index) noexcept {
    const std::size_t clamped = static_cast<std::size_t>(
        std::clamp(index, 0, static_cast<int>(kFreecamSpeedPresets.size()) - 1));
    return kFreecamSpeedPresets[clamped].name;
}

[[nodiscard]] inline int freecam_speed_mult_to_preset_index(float mult) noexcept {
    const float clamped = sanitize_freecam_speed_multiplier(mult);
    int best_idx = 1; // Normal
    float best_diff = 999.0f;
    for (std::size_t i = 0u; i < kFreecamSpeedPresets.size(); ++i) {
        const float diff = std::fabs(clamped - kFreecamSpeedPresets[i].multiplier);
        if (diff < best_diff) {
            best_diff = diff;
            best_idx = static_cast<int>(i);
        }
    }
    return best_idx;
}

[[nodiscard]] inline float wrap_angle_rad(float rad) noexcept {
    if (!std::isfinite(rad)) {
        return 0.0f;
    }
    constexpr float kTwoPi = 2.0f * kFreecamPi;
    float wrapped = std::fmod(rad + kFreecamPi, kTwoPi);
    if (wrapped < 0.0f) {
        wrapped += kTwoPi;
    }
    return wrapped - kFreecamPi;
}

// Rescaled cubic analog stick deadzone in [-1.0, +1.0] for precise slow panning and fast traversal.
[[nodiscard]] inline float apply_stick_deadzone(float raw, float deadzone = 0.18f) noexcept {
    if (!std::isfinite(raw)) {
        return 0.0f;
    }
    const float clamped = std::clamp(raw, -1.0f, 1.0f);
    const float dz = std::clamp(deadzone, 0.0f, 0.9f);
    const float mag = std::fabs(clamped);
    if (mag <= dz) {
        return 0.0f;
    }
    const float norm = (mag - dz) / (1.0f - dz);
    const float curved = norm * (0.45f + 0.55f * norm * norm);
    return (clamped < 0.0f) ? -curved : curved;
}

struct FreecamVec3 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
};

// Computes orthonormal forward and horizontal-right vectors for RAGE rotOrder=2 (YXZ) in radians.
// In RAGE world space: yaw=0 faces +Y (north), +X is east, +Z is up; pitch>0 looks up; roll>0 tilts right.
inline void freecam_basis_from_rot_rad(FreecamVec3 rot_rad,
                                       FreecamVec3& out_forward,
                                       FreecamVec3& out_right) noexcept {
    const float pitch = std::isfinite(rot_rad.x)
        ? std::clamp(rot_rad.x, -kFreecamPitchLimitRad, kFreecamPitchLimitRad)
        : 0.0f;
    const float yaw = wrap_angle_rad(rot_rad.z);
    const float cp = std::cos(pitch);
    const float sp = std::sin(pitch);
    const float cy = std::cos(yaw);
    const float sy = std::sin(yaw);

    out_forward = {-sy * cp, cy * cp, sp};
    out_right   = {cy, sy, 0.0f};
}

struct FreecamInputState {
    float move_forward = 0.0f; // [-1..1] W/S + left stick Y
    float move_right   = 0.0f; // [-1..1] D/A + left stick X
    float move_up      = 0.0f; // [-1..1] Space/E/RT minus Ctrl/Q/LT
    float look_yaw     = 0.0f; // [-1..1] positive = turn left, negative = turn right
    float look_pitch   = 0.0f; // [-1..1] positive = pitch up, negative = pitch down
    float mouse_dx     = 0.0f; // raw horizontal pixel delta (positive = right)
    float mouse_dy     = 0.0f; // raw vertical pixel delta (positive = down)
    float roll_input   = 0.0f; // [-1..1] positive = roll clockwise (right), negative = CCW (left)
    bool reset_roll    = false;
    bool sprint        = false; // Shift: 2.5x boost
    bool slow_mod      = false; // Alt: 0.35x precision crawl
};

struct FreecamStepParams {
    float base_speed               = 30.0f;
    float speed_mult               = 1.0f;
    float look_speed_deg_per_sec   = 90.0f;
    float mouse_rad_per_px         = 0.0028f;
    float roll_speed_deg_per_sec   = 55.0f;
    float move_smoothing           = 12.0f; // exponential response rate (1/s)
    float dt_sec                   = 0.016f;
};

struct FreecamPose {
    FreecamVec3 pos{};
    FreecamVec3 rot_rad{};   // {pitch, roll, yaw} in RADIANS (1.0.2.1 SET_CAM_ROT order 2)
    FreecamVec3 velocity{};  // smoothed world-space velocity (m/s)
};

inline void step_freecam_pose(FreecamPose& pose,
                              const FreecamInputState& in,
                              const FreecamStepParams& params) noexcept {
    const float dt = std::isfinite(params.dt_sec) ? std::clamp(params.dt_sec, 0.0f, 0.1f) : 0.0f;
    if (dt <= 0.0f) {
        return;
    }

    const float look_rate = std::clamp(params.look_speed_deg_per_sec, 30.0f, 180.0f) * kFreecamDegToRad;
    const float roll_rate = std::clamp(params.roll_speed_deg_per_sec, 10.0f, 180.0f) * kFreecamDegToRad;
    const float mouse_sens = std::isfinite(params.mouse_rad_per_px)
        ? std::clamp(params.mouse_rad_per_px, 0.0005f, 0.02f)
        : 0.0028f;

    const float lyaw = std::isfinite(in.look_yaw) ? std::clamp(in.look_yaw, -1.0f, 1.0f) : 0.0f;
    const float lpitch = std::isfinite(in.look_pitch) ? std::clamp(in.look_pitch, -1.0f, 1.0f) : 0.0f;
    const float mdx = std::isfinite(in.mouse_dx) ? std::clamp(in.mouse_dx, -400.0f, 400.0f) : 0.0f;
    const float mdy = std::isfinite(in.mouse_dy) ? std::clamp(in.mouse_dy, -400.0f, 400.0f) : 0.0f;
    const float roll_in = std::isfinite(in.roll_input) ? std::clamp(in.roll_input, -1.0f, 1.0f) : 0.0f;

    pose.rot_rad.x += lpitch * look_rate * dt - mdy * mouse_sens;
    pose.rot_rad.z += lyaw * look_rate * dt - mdx * mouse_sens;
    if (in.reset_roll) {
        pose.rot_rad.y = 0.0f;
    } else if (std::fabs(roll_in) > 1e-4f) {
        pose.rot_rad.y += roll_in * roll_rate * dt;
    }

    pose.rot_rad.x = std::clamp(std::isfinite(pose.rot_rad.x) ? pose.rot_rad.x : 0.0f,
                                -kFreecamPitchLimitRad, kFreecamPitchLimitRad);
    pose.rot_rad.y = std::clamp(std::isfinite(pose.rot_rad.y) ? pose.rot_rad.y : 0.0f,
                                -kFreecamRollLimitRad, kFreecamRollLimitRad);
    pose.rot_rad.z = wrap_angle_rad(pose.rot_rad.z);

    FreecamVec3 fwd{};
    FreecamVec3 right{};
    freecam_basis_from_rot_rad(pose.rot_rad, fwd, right);

    const float mf = std::isfinite(in.move_forward) ? std::clamp(in.move_forward, -1.0f, 1.0f) : 0.0f;
    const float mr = std::isfinite(in.move_right) ? std::clamp(in.move_right, -1.0f, 1.0f) : 0.0f;
    const float mu = std::isfinite(in.move_up) ? std::clamp(in.move_up, -1.0f, 1.0f) : 0.0f;

    FreecamVec3 wish{
        fwd.x * mf + right.x * mr,
        fwd.y * mf + right.y * mr,
        fwd.z * mf + mu,
    };
    const float wish_len = std::sqrt(wish.x * wish.x + wish.y * wish.y + wish.z * wish.z);
    if (wish_len > 1.0f) {
        const float inv = 1.0f / wish_len;
        wish.x *= inv;
        wish.y *= inv;
        wish.z *= inv;
    }

    float mult = sanitize_freecam_speed_multiplier(params.speed_mult);
    if (in.sprint) {
        mult *= 2.5f;
    } else if (in.slow_mod) {
        mult *= 0.35f;
    }
    const float base = std::isfinite(params.base_speed)
        ? std::clamp(params.base_speed, kFreecamBaseSpeedMin, kFreecamBaseSpeedMax)
        : 30.0f;
    const float max_speed = base * mult;

    const FreecamVec3 target_vel{
        wish.x * max_speed,
        wish.y * max_speed,
        wish.z * max_speed,
    };

    const float smooth = std::isfinite(params.move_smoothing)
        ? std::clamp(params.move_smoothing, 1.0f, 60.0f)
        : 12.0f;
    const float alpha = 1.0f - std::exp(-smooth * dt);

    pose.velocity.x += (target_vel.x - pose.velocity.x) * alpha;
    pose.velocity.y += (target_vel.y - pose.velocity.y) * alpha;
    pose.velocity.z += (target_vel.z - pose.velocity.z) * alpha;

    if (wish_len < 1e-4f) {
        const float vmag = std::sqrt(pose.velocity.x * pose.velocity.x +
                                     pose.velocity.y * pose.velocity.y +
                                     pose.velocity.z * pose.velocity.z);
        if (vmag < 0.02f) {
            pose.velocity = {0.0f, 0.0f, 0.0f};
        }
    }

    pose.pos.x += pose.velocity.x * dt;
    pose.pos.y += pose.velocity.y * dt;
    pose.pos.z += pose.velocity.z * dt;
}

} // namespace vise_menu
