#pragma once

#include <vise.hpp>

namespace vise_menu::natives {
class Invoker;
}

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <utility>
#include <vector>

namespace vise_menu::sandbox {

// ---------------------------------------------------------------------------
// Sandbox Physics Toys for VI Xbox Series 1.0.2.1.
// Attribution (MIT License): ACDevkit/Kerosene (src/sandbox.cpp,
// research/sandbox/NOTES.md; Gamen0ut PR #174).
//
// Portable physics math, configuration sanitizers, and runtime tracking
// state. All world interactions happen strictly through verified 1.0.2.1
// natives inside sandbox_toys.cpp on the game script thread.
// ---------------------------------------------------------------------------

enum class AffectFilter : int {
    All          = 0, // Peds & Vehicles
    PedsOnly     = 1,
    VehiclesOnly = 2,
};

enum class TornadoMoveMode : int {
    Wander     = 0,
    Follow     = 1,
    Stationary = 2,
};

enum class LowGravScope : int {
    YourVehicle = 0,
    AllAround   = 1,
    OthersOnly  = 2,
};

inline constexpr std::array<const char*, 3> kAffectLabels = {{
    "Peds & Vehicles", "Peds Only", "Vehicles Only",
}};

inline constexpr std::array<const char*, 3> kTornadoMoveLabels = {{
    "Wander Around You", "Follow You", "Stationary",
}};

inline constexpr std::array<const char*, 3> kLowGravScopeLabels = {{
    "Your Vehicle", "All Around You", "Others Only",
}};

inline constexpr uint32_t kPtfxCoreAssetHash = 0xC27BFEA1u; // joaat32("core")
inline constexpr int kTornadoFxLevels        = 4;
inline constexpr int kMinTornadoArms         = 3;
inline constexpr int kMaxTornadoArms         = 15;
inline constexpr std::size_t kMaxFloaters    = 60u;
inline constexpr std::size_t kMaxCaught      = 60u;

// ---------------------------------------------------------------------------
// Pure sanitizers & physics math (Win32-free, NaN/Inf safe, unit-testable)
// ---------------------------------------------------------------------------

[[nodiscard]] inline float sanitize_float(float v, float lo, float hi, float fallback) noexcept {
    if (!std::isfinite(v)) {
        return fallback;
    }
    return std::clamp(v, lo, hi);
}

[[nodiscard]] inline int sanitize_int(int v, int lo, int hi) noexcept {
    return std::clamp(v, lo, hi);
}

[[nodiscard]] inline bool finite_vec(vise::Vec3 v) noexcept {
    return std::isfinite(v.x) && std::isfinite(v.y) && std::isfinite(v.z);
}

// Radial push impulse away from `center`, attenuated by 50% toward the edge of `radius`,
// with `up_share` vertical lift.
[[nodiscard]] inline vise::Vec3 compute_push_away_impulse(vise::Vec3 entity_pos,
                                                          vise::Vec3 center,
                                                          float radius,
                                                          float strength,
                                                          float up_share) noexcept {
    if (!finite_vec(entity_pos) || !finite_vec(center) ||
        !std::isfinite(radius) || !std::isfinite(strength) || !std::isfinite(up_share)) {
        return {};
    }
    const float safe_radius = std::max(radius, 0.1f);
    const float safe_strength = std::clamp(strength, 0.0f, 300.0f);
    const float safe_up = std::clamp(up_share, 0.0f, 2.0f);

    float dx = entity_pos.x - center.x;
    float dy = entity_pos.y - center.y;
    const float dz = entity_pos.z - center.z;
    const float flat = std::sqrt(dx * dx + dy * dy);
    const float dist = std::sqrt(dx * dx + dy * dy + dz * dz);
    if (flat < 0.05f) {
        dx = 0.0f;
        dy = 1.0f;
    } else {
        dx /= flat;
        dy /= flat;
    }
    const float atten = 1.0f - 0.5f * std::min(1.0f, dist / safe_radius);
    const float mag = safe_strength * atten;
    return {dx * mag, dy * mag, mag * safe_up};
}

// Spiral funnel arm count for Game Particle FX (capped to avoid saturating the game's
// per-effect particle pool: 5 arms at 10m across, x3 per +10m, clamped [3..15]).
[[nodiscard]] inline int compute_tornado_arm_count(float radius) noexcept {
    if (!std::isfinite(radius)) {
        return 5;
    }
    const float across = std::clamp(radius, 3.0f, 60.0f) * 2.0f;
    const double raw = 5.0 * std::pow(3.0, static_cast<double>(across - 10.0f) / 10.0);
    return std::clamp(static_cast<int>(std::lround(raw)), kMinTornadoArms, kMaxTornadoArms);
}

[[nodiscard]] inline float compute_tornado_level_share(int level_idx, int total_levels = kTornadoFxLevels) noexcept {
    const int n = std::max(2, total_levels);
    const int lv = std::clamp(level_idx, 0, n - 1);
    return 0.04f + 0.86f * static_cast<float>(lv) / static_cast<float>(n - 1);
}

struct TornadoSteerResult {
    vise::Vec3 velocity{};
    bool escaped = false;
    bool flung_out_top = false;
};

[[nodiscard]] inline TornadoSteerResult compute_tornado_velocity(vise::Vec3 entity_pos,
                                                                 vise::Vec3 funnel_base,
                                                                 float radius,
                                                                 float height,
                                                                 float spin,
                                                                 float lift,
                                                                 vise::Vec3 funnel_move_vel) noexcept {
    TornadoSteerResult out{};
    if (!finite_vec(entity_pos) || !finite_vec(funnel_base) || !finite_vec(funnel_move_vel)) {
        out.escaped = true;
        return out;
    }
    const float safe_r = std::max(radius, 1.0f);
    const float safe_h = std::max(height, 1.0f);
    const float safe_spin = sanitize_float(spin, 0.0f, 120.0f, 25.0f);
    const float safe_lift = sanitize_float(lift, 0.0f, 80.0f, 12.0f);

    float rx = entity_pos.x - funnel_base.x;
    float ry = entity_pos.y - funnel_base.y;
    float l = std::sqrt(rx * rx + ry * ry);
    if (l < 0.3f) {
        rx = 1.0f;
        ry = 0.0f;
        l = 1.0f;
    } else {
        rx /= l;
        ry /= l;
    }
    const float h = entity_pos.z - funnel_base.z;
    if (l > safe_r * 1.6f || h > safe_h) {
        out.escaped = true;
        if (h > safe_h) {
            out.flung_out_top = true;
            out.velocity = {rx * safe_spin * 0.8f, ry * safe_spin * 0.8f, 4.0f};
        }
        return out;
    }

    const float share = std::clamp(h / safe_h, 0.0f, 1.0f);
    const float target_ring = safe_r * (0.25f + 0.60f * share);
    const float radial = std::clamp((target_ring - l) * 1.5f, -safe_spin * 0.5f, safe_spin * 0.5f);
    out.velocity = {
        -ry * safe_spin + rx * radial + funnel_move_vel.x,
         rx * safe_spin + ry * radial + funnel_move_vel.y,
        safe_lift,
    };
    return out;
}

struct BlackHoleSteerResult {
    vise::Vec3 velocity{};
    bool in_core = false;
    bool escaped = false;
};

[[nodiscard]] inline BlackHoleSteerResult compute_black_hole_velocity(vise::Vec3 entity_pos,
                                                                      vise::Vec3 core_pos,
                                                                      float radius,
                                                                      float pull,
                                                                      float swirl,
                                                                      float core_radius) noexcept {
    BlackHoleSteerResult out{};
    if (!finite_vec(entity_pos) || !finite_vec(core_pos)) {
        out.escaped = true;
        return out;
    }
    const float safe_r = std::max(radius, 1.0f);
    const float safe_core = std::clamp(core_radius, 0.5f, safe_r * 0.5f);
    const float safe_pull = sanitize_float(pull, 0.0f, 120.0f, 20.0f);
    const float safe_swirl = sanitize_float(swirl, 0.0f, 2.0f, 0.3f);

    const float dx = core_pos.x - entity_pos.x;
    const float dy = core_pos.y - entity_pos.y;
    const float dz = core_pos.z - entity_pos.z;
    const float d = std::sqrt(dx * dx + dy * dy + dz * dz);
    if (d > safe_r * 1.3f) {
        out.escaped = true;
        return out;
    }
    if (d < safe_core) {
        out.in_core = true;
        out.velocity = {dx, dy, dz};
        return out;
    }
    const float ux = dx / d;
    const float uy = dy / d;
    const float uz = dz / d;
    const float speed = safe_pull * (0.4f + 0.6f * (1.0f - std::min(1.0f, d / safe_r))) + 2.0f;
    const float sw = speed * safe_swirl;
    out.velocity = {ux * speed - uy * sw, uy * speed + ux * sw, uz * speed};
    return out;
}

// Low-gravity cars downward mass-scaled impulse per tick:
// calibrated on 1.0.2.1 as 9.8 * (share_pct / 100) * dt.
[[nodiscard]] inline float compute_low_grav_down_impulse(int gravity_share_pct, double dt_seconds) noexcept {
    if (!std::isfinite(dt_seconds) || dt_seconds <= 0.0) {
        return 0.0f;
    }
    const int pct = std::clamp(gravity_share_pct, 0, 100);
    const double dt = std::clamp(dt_seconds, 0.0, 0.1);
    return static_cast<float>(9.8 * (static_cast<double>(pct) / 100.0) * dt);
}

// Ejector seat upward speed ramp: climbs from 40% to 100% over 0.10 s, held until 0.40 s.
[[nodiscard]] inline float compute_eject_speed_ramp(double elapsed_sec, float launch_speed) noexcept {
    if (!std::isfinite(elapsed_sec) || !std::isfinite(launch_speed) || elapsed_sec < 0.0) {
        return 0.0f;
    }
    const float safe_speed = std::clamp(launch_speed, 5.0f, 150.0f);
    const double frac = std::min(1.0, 0.4 + (elapsed_sec / 0.1) * 0.6);
    return static_cast<float>(static_cast<double>(safe_speed) * frac);
}

struct DashPlan {
    bool valid = false;
    bool stopped_by_wall = false;
    float distance = 0.0f;
    vise::Vec3 target{};
};

[[nodiscard]] inline DashPlan compute_dash_target(vise::Vec3 origin,
                                                  vise::Vec3 flat_dir,
                                                  float requested_dist,
                                                  bool hit_wall,
                                                  float wall_hit_dist) noexcept {
    DashPlan plan{};
    if (!finite_vec(origin) || !finite_vec(flat_dir) || !std::isfinite(requested_dist)) {
        return plan;
    }
    const float len = std::sqrt(flat_dir.x * flat_dir.x + flat_dir.y * flat_dir.y);
    if (len < 0.01f) {
        return plan;
    }
    const float dx = flat_dir.x / len;
    const float dy = flat_dir.y / len;
    float d = std::clamp(requested_dist, 1.0f, 60.0f);
    if (hit_wall && std::isfinite(wall_hit_dist)) {
        const float safe_wall = wall_hit_dist - 0.6f;
        if (safe_wall < d) {
            d = safe_wall;
            plan.stopped_by_wall = true;
        }
    }
    if (d < 0.5f) {
        return plan;
    }
    plan.valid = true;
    plan.distance = d;
    plan.target = {origin.x + dx * d, origin.y + dy * d, origin.z};
    return plan;
}

// Uniform-area annulus offset for Meteor Shower / Tornado wander targets.
[[nodiscard]] inline vise::Vec3 compute_ring_spawn_offset(float angle_rad,
                                                          float unit_rand_01,
                                                          float min_radius,
                                                          float max_radius) noexcept {
    const float safe_angle = std::isfinite(angle_rad) ? angle_rad : 0.0f;
    const float u = std::isfinite(unit_rand_01) ? std::clamp(unit_rand_01, 0.0f, 1.0f) : 0.0f;
    const float hi = std::max(1.0f, std::isfinite(max_radius) ? max_radius : 10.0f);
    const float lo = std::clamp(std::isfinite(min_radius) ? min_radius : 0.0f, 0.0f, std::max(0.0f, hi - 1.0f));
    const float d = lo + (hi - lo) * std::sqrt(u);
    return {std::cos(safe_angle) * d, std::sin(safe_angle) * d, 0.0f};
}

// ---------------------------------------------------------------------------
// Configuration (shared between UI and script thread under state_mutex_)
// ---------------------------------------------------------------------------

struct SandboxConfig {
    // Shockwave
    float wave_radius = 15.0f;
    float wave_strength = 40.0f;
    int wave_affect = static_cast<int>(AffectFilter::All);
    bool wave_blast = false;

    // Force Field
    bool force_field = false;
    float field_radius = 6.0f;
    float field_strength = 12.0f;
    int field_affect = static_cast<int>(AffectFilter::All);

    // Gravity Inverter
    bool gravity_inverter = false;
    float invert_radius = 30.0f;
    float invert_ceiling = 15.0f;
    float invert_lift = 6.0f;
    int invert_affect = static_cast<int>(AffectFilter::All);

    // Tornado
    bool tornado = false;
    bool tornado_fx = true;
    float tornado_radius = 18.0f;
    float tornado_height = 45.0f;
    float tornado_spin = 25.0f;
    float tornado_lift = 12.0f;
    float tornado_speed = 6.0f;
    float tornado_range = 60.0f;
    int tornado_move = static_cast<int>(TornadoMoveMode::Wander);
    int tornado_affect = static_cast<int>(AffectFilter::All);

    // Black Hole
    bool black_hole = false;
    bool black_hole_swallow = true;
    bool black_hole_fx = true;
    float hole_radius = 40.0f;
    float hole_pull = 20.0f;
    float hole_swirl = 0.30f;
    float hole_lift = 8.0f;
    float hole_core = 3.0f;
    int hole_affect = static_cast<int>(AffectFilter::All);

    // Super Punch
    bool super_punch = false;
    bool super_punch_wave = false;
    float punch_speed = 30.0f;
    float punch_up = 0.40f;

    // Ground Slam
    float slam_speed = 40.0f;
    float slam_radius = 12.0f;
    float slam_strength = 50.0f;
    bool slam_blast = false;

    // Ejector Seat
    float eject_speed = 35.0f;
    bool eject_safe_landing = true;
    bool eject_explode_vehicle = false;

    // Earthquake
    bool earthquake = false;
    bool earthquake_own_vehicle = true;
    float quake_strength = 4.0f;
    float quake_radius = 60.0f;

    // Low-Gravity Cars
    bool low_grav_cars = false;
    int low_grav_share_pct = 25;
    int low_grav_scope = static_cast<int>(LowGravScope::YourVehicle);
    float low_grav_radius = 120.0f;

    // Chain Explosions
    bool chain_explosions = false;
    float chain_radius = 8.0f;
    float chain_delay = 0.5f;

    // Meteor Shower
    bool meteor_shower = false;
    float meteor_radius = 60.0f;
    float meteor_safe_radius = 12.0f;
    float meteor_rate = 1.5f;
    float meteor_size = 1.0f;

    // Fire Trail
    bool fire_trail = false;
    float fire_spacing = 2.5f;
    float fire_lifetime = 8.0f;
    float fire_scale = 0.6f;
    int fire_max = 30;

    // Dash
    float dash_distance = 12.0f;

    // Ignition Touch
    bool ignition_touch = false;
    bool ignition_fireproof = true;
    float ignition_range = 1.5f;
    float ignition_flame_sec = 6.0f;

    // Freeze Gun & Gravity Gun (mutually exclusive)
    bool freeze_gun = false;
    bool gravity_gun = false;
    float grav_gun_lift = 4.0f;
    float grav_gun_duration = 6.0f;
};

[[nodiscard]] inline SandboxConfig sanitize_sandbox_config(SandboxConfig c) noexcept {
    c.wave_radius = sanitize_float(c.wave_radius, 3.0f, 60.0f, 15.0f);
    c.wave_strength = sanitize_float(c.wave_strength, 5.0f, 150.0f, 40.0f);
    c.wave_affect = sanitize_int(c.wave_affect, 0, 2);

    c.field_radius = sanitize_float(c.field_radius, 2.0f, 30.0f, 6.0f);
    c.field_strength = sanitize_float(c.field_strength, 2.0f, 80.0f, 12.0f);
    c.field_affect = sanitize_int(c.field_affect, 0, 2);

    c.invert_radius = sanitize_float(c.invert_radius, 5.0f, 80.0f, 30.0f);
    c.invert_ceiling = sanitize_float(c.invert_ceiling, 3.0f, 80.0f, 15.0f);
    c.invert_lift = sanitize_float(c.invert_lift, 2.0f, 30.0f, 6.0f);
    c.invert_affect = sanitize_int(c.invert_affect, 0, 2);

    c.tornado_radius = sanitize_float(c.tornado_radius, 5.0f, 50.0f, 18.0f);
    c.tornado_height = sanitize_float(c.tornado_height, 10.0f, 120.0f, 45.0f);
    c.tornado_spin = sanitize_float(c.tornado_spin, 5.0f, 80.0f, 25.0f);
    c.tornado_lift = sanitize_float(c.tornado_lift, 2.0f, 40.0f, 12.0f);
    c.tornado_speed = sanitize_float(c.tornado_speed, 0.0f, 30.0f, 6.0f);
    c.tornado_range = sanitize_float(c.tornado_range, 15.0f, 150.0f, 60.0f);
    c.tornado_move = sanitize_int(c.tornado_move, 0, 2);
    c.tornado_affect = sanitize_int(c.tornado_affect, 0, 2);

    c.hole_radius = sanitize_float(c.hole_radius, 10.0f, 100.0f, 40.0f);
    c.hole_pull = sanitize_float(c.hole_pull, 5.0f, 80.0f, 20.0f);
    c.hole_swirl = sanitize_float(c.hole_swirl, 0.0f, 1.5f, 0.30f);
    c.hole_lift = sanitize_float(c.hole_lift, 1.0f, 40.0f, 8.0f);
    c.hole_core = sanitize_float(c.hole_core, 1.5f, 15.0f, 3.0f);
    c.hole_affect = sanitize_int(c.hole_affect, 0, 2);

    c.punch_speed = sanitize_float(c.punch_speed, 10.0f, 100.0f, 30.0f);
    c.punch_up = sanitize_float(c.punch_up, 0.0f, 1.5f, 0.40f);

    c.slam_speed = sanitize_float(c.slam_speed, 15.0f, 100.0f, 40.0f);
    c.slam_radius = sanitize_float(c.slam_radius, 3.0f, 40.0f, 12.0f);
    c.slam_strength = sanitize_float(c.slam_strength, 10.0f, 150.0f, 50.0f);

    c.eject_speed = sanitize_float(c.eject_speed, 15.0f, 100.0f, 35.0f);

    c.quake_strength = sanitize_float(c.quake_strength, 1.0f, 15.0f, 4.0f);
    c.quake_radius = sanitize_float(c.quake_radius, 10.0f, 150.0f, 60.0f);

    c.low_grav_share_pct = sanitize_int(c.low_grav_share_pct, 0, 100);
    c.low_grav_scope = sanitize_int(c.low_grav_scope, 0, 2);
    c.low_grav_radius = sanitize_float(c.low_grav_radius, 20.0f, 200.0f, 120.0f);

    c.chain_radius = sanitize_float(c.chain_radius, 3.0f, 30.0f, 8.0f);
    c.chain_delay = sanitize_float(c.chain_delay, 0.1f, 3.0f, 0.5f);

    c.meteor_radius = sanitize_float(c.meteor_radius, 15.0f, 150.0f, 60.0f);
    c.meteor_safe_radius = sanitize_float(c.meteor_safe_radius, 5.0f, std::max(5.0f, c.meteor_radius - 5.0f), 12.0f);
    c.meteor_rate = sanitize_float(c.meteor_rate, 0.2f, 8.0f, 1.5f);
    c.meteor_size = sanitize_float(c.meteor_size, 0.3f, 3.0f, 1.0f);

    c.fire_spacing = sanitize_float(c.fire_spacing, 1.0f, 10.0f, 2.5f);
    c.fire_lifetime = sanitize_float(c.fire_lifetime, 2.0f, 30.0f, 8.0f);
    c.fire_scale = sanitize_float(c.fire_scale, 0.2f, 2.0f, 0.6f);
    c.fire_max = sanitize_int(c.fire_max, 5, 60);

    c.dash_distance = sanitize_float(c.dash_distance, 3.0f, 40.0f, 12.0f);

    c.ignition_range = sanitize_float(c.ignition_range, 0.8f, 5.0f, 1.5f);
    c.ignition_flame_sec = sanitize_float(c.ignition_flame_sec, 1.0f, 20.0f, 6.0f);

    c.grav_gun_lift = sanitize_float(c.grav_gun_lift, 1.0f, 20.0f, 4.0f);
    c.grav_gun_duration = sanitize_float(c.grav_gun_duration, 1.0f, 20.0f, 6.0f);
    if (c.freeze_gun && c.gravity_gun) {
        c.gravity_gun = false;
    }
    return c;
}

[[nodiscard]] constexpr int count_active_toggles(const SandboxConfig& c) noexcept {
    return static_cast<int>(c.force_field) +
           static_cast<int>(c.gravity_inverter) +
           static_cast<int>(c.tornado) +
           static_cast<int>(c.black_hole) +
           static_cast<int>(c.super_punch) +
           static_cast<int>(c.earthquake) +
           static_cast<int>(c.low_grav_cars) +
           static_cast<int>(c.chain_explosions) +
           static_cast<int>(c.meteor_shower) +
           static_cast<int>(c.fire_trail) +
           static_cast<int>(c.ignition_touch) +
           static_cast<int>(c.freeze_gun) +
           static_cast<int>(c.gravity_gun);
}

[[nodiscard]] inline std::vector<const char*> active_toggle_names(const SandboxConfig& c) {
    std::vector<const char*> names;
    names.reserve(13u);
    if (c.force_field)      names.push_back("force_field");
    if (c.gravity_inverter) names.push_back("gravity_inverter");
    if (c.tornado)          names.push_back("tornado");
    if (c.black_hole)       names.push_back("black_hole");
    if (c.super_punch)      names.push_back("super_punch");
    if (c.earthquake)       names.push_back("earthquake");
    if (c.low_grav_cars)    names.push_back("low_grav_cars");
    if (c.chain_explosions) names.push_back("chain_explosions");
    if (c.meteor_shower)    names.push_back("meteor_shower");
    if (c.fire_trail)       names.push_back("fire_trail");
    if (c.ignition_touch)   names.push_back("ignition_touch");
    if (c.freeze_gun)       names.push_back("freeze_gun");
    if (c.gravity_gun)      names.push_back("gravity_gun");
    return names;
}

// ---------------------------------------------------------------------------
// Script-thread-only runtime tracking state
// ---------------------------------------------------------------------------

struct FloaterEntry {
    vise::NativeHandle entity{};
    float base_z = 0.0f;
    double kicked_at = 0.0;
    bool is_ped = false;
};

struct CaughtEntry {
    vise::NativeHandle entity{};
    bool is_ped = false;
    double kicked_at = 0.0;
};

struct FlungEntry {
    vise::NativeHandle entity{};
    double until = 0.0;
};

struct FxEmitter {
    int32_t handle = 0;
    uint32_t fx_hash = 0u;
    float scale = 1.0f;
    std::array<float, 4> seed{};
};

struct FireSpot {
    vise::Vec3 pos{};
    double born_at = 0.0;
    int32_t fx_handle = 0;
};

struct LitPed {
    vise::NativeHandle ped{};
    double lit_at = 0.0;
    int32_t fx_handle = 0;
};

struct PunchedEntry {
    vise::NativeHandle entity{};
    vise::Vec3 dir{};
    double hit_at = 0.0;
    double kicked_at = 0.0;
    double thrown_at = 0.0;
    bool is_ped = false;
    float speed = 30.0f;
    float up_share = 0.4f;
};

struct ChainFuse {
    vise::NativeHandle vehicle{};
    double explode_at = 0.0;
};

struct GravityFloater {
    CaughtEntry caught{};
    double until = 0.0;
};

struct SandboxRuntime {
    double clock_sec = 0.0;
    uint64_t rng_state = 0x9E3779B97F4A7C15ULL;

    // Force Field
    double field_next = 0.0;

    // Gravity Inverter
    std::vector<FloaterEntry> floaters;
    double invert_next = 0.0;

    // Tornado
    vise::Vec3 tornado_pos{};
    vise::Vec3 tornado_target{};
    bool tornado_placed = false;
    double tornado_scan_next = 0.0;
    double tornado_retarget_at = 0.0;
    std::vector<CaughtEntry> tornado_caught;
    std::vector<FlungEntry> tornado_flung;
    std::vector<FxEmitter> tornado_fx;
    int tornado_fx_arms = 0;

    // Black Hole
    vise::Vec3 hole_pos{};
    bool hole_placed = false;
    int hole_swallowed = 0;
    double hole_scan_next = 0.0;
    std::vector<CaughtEntry> hole_caught;
    std::vector<FxEmitter> hole_fx;

    // Super Punch
    std::vector<PunchedEntry> punched;
    std::vector<std::pair<vise::NativeHandle, int32_t>> punch_hp;
    double last_shot_at = -10.0;

    // Ground Slam
    double slam_from = -1.0;
    double slam_safe_until = 0.0;
    double slam_armed_until = 0.0;
    bool slam_safe_invincible = false;

    // Ejector Seat
    double eject_from = -1.0;
    vise::NativeHandle eject_vehicle{};
    bool eject_safe_invincible = false;
    double eject_safe_from = 0.0;
    double eject_blow_at = 0.0;
    vise::NativeHandle eject_blow_vehicle{};

    // Earthquake
    double quake_next = 0.0;
    double quake_cam_next = 0.0;

    // Low-Gravity Cars
    std::vector<vise::NativeHandle> low_grav_vehicles;
    double low_grav_scan_next = 0.0;

    // Chain Explosions
    std::vector<vise::NativeHandle> chain_alive;
    std::vector<ChainFuse> chain_fuses;
    double chain_next = 0.0;

    // Meteor Shower
    double meteor_next = 0.0;

    // Fire Trail
    std::deque<FireSpot> fires;
    std::deque<FireSpot> fire_path;
    double fire_next = 0.0;

    // Ignition Touch
    std::vector<LitPed> lit_peds;
    double ignite_next = 0.0;

    // Freeze & Gravity Guns
    std::vector<vise::NativeHandle> frozen_entities;
    std::vector<GravityFloater> grav_gun_floaters;
    double gun_next = 0.0;

    [[nodiscard]] uint32_t next_u32() noexcept {
        uint64_t x = rng_state;
        x ^= x >> 12u;
        x ^= x << 25u;
        x ^= x >> 27u;
        rng_state = x;
        return static_cast<uint32_t>((x * 2685821657736338717ULL) >> 32u);
    }

    [[nodiscard]] float next_unit() noexcept {
        return static_cast<float>(next_u32() & 0x00FFFFFFu) / static_cast<float>(0x01000000u);
    }

    [[nodiscard]] float next_signed(float amp) noexcept {
        return (next_unit() * 2.0f - 1.0f) * amp;
    }
};

// ---------------------------------------------------------------------------
// Vehicle Cannon launch policy. Pure math lives here so the script tick never
// has to scan the vehicle pool to decide whether a shot is legal.
// ---------------------------------------------------------------------------

inline constexpr int kVehicleCannonMaxActive = 8;
inline constexpr double kVehicleCannonShotCooldownSec = 0.350;
inline constexpr float kVehicleCannonMinLaunchSpeedMps = 20.0f;
inline constexpr float kVehicleCannonMaxLaunchSpeedMps = 160.0f;
inline constexpr float kVehicleCannonLaunchSpeedMps = 70.0f;
inline constexpr float kVehicleCannonMinPitchLiftMps = 0.0f;
inline constexpr float kVehicleCannonMaxPitchLiftMps = 40.0f;
inline constexpr float kVehicleCannonUpArcMps = 8.0f;
// Vehicle Cannon resolves its shell through the async create task. It must not
// call snapshot_vehicle_pool / find_spawned_vehicle / find_nearby_vehicles.
inline constexpr bool kVehicleCannonScansVehiclePool = false;

inline constexpr std::array<uint64_t, 6> kVehicleCannonModelHashes = {{
    0x81C17FD1616D25F4ULL, // akane
    0x4892BE1F9E76DE37ULL, // banshee
    0x9132B1FA6B156C7CULL, // emerus
    0xF061C09618DF81F2ULL, // comet7
    0x96F79E5E3405B7E9ULL, // coquette4
    0x98616824B640027AULL, // thrax
}};

[[nodiscard]] inline uint64_t vehicle_cannon_model_hash(int idx) noexcept {
    const std::size_t clamped = static_cast<std::size_t>(
        std::clamp(idx, 0, static_cast<int>(kVehicleCannonModelHashes.size()) - 1));
    return kVehicleCannonModelHashes[clamped];
}

[[nodiscard]] inline float sanitize_vehicle_cannon_speed(float speed_mps) noexcept {
    return sanitize_float(speed_mps,
                          kVehicleCannonMinLaunchSpeedMps,
                          kVehicleCannonMaxLaunchSpeedMps,
                          kVehicleCannonLaunchSpeedMps);
}

[[nodiscard]] inline float sanitize_vehicle_cannon_pitch_lift(float pitch_lift_mps) noexcept {
    return sanitize_float(pitch_lift_mps,
                          kVehicleCannonMinPitchLiftMps,
                          kVehicleCannonMaxPitchLiftMps,
                          kVehicleCannonUpArcMps);
}

// How many oldest shells to delete so one new shell still fits in the cap.
[[nodiscard]] inline int cannon_slots_to_free(std::size_t active) noexcept {
    constexpr std::size_t kMax = static_cast<std::size_t>(kVehicleCannonMaxActive);
    if (active < kMax) {
        return 0;
    }
    return static_cast<int>((active - kMax) + 1u);
}

[[nodiscard]] inline bool cannon_shot_allowed(double cooldown_remaining) noexcept {
    return !(cooldown_remaining > 0.0);
}

[[nodiscard]] inline double cannon_cooldown_remaining(double current, double dt) noexcept {
    if (!(current > 0.0) || !(dt > 0.0)) {
        return current > 0.0 ? current : 0.0;
    }
    const double left = current - dt;
    return left > 0.0 ? left : 0.0;
}

[[nodiscard]] inline bool vehicle_cannon_pool_scan_per_tick() noexcept {
    return kVehicleCannonScansVehiclePool;
}

// Launch along aim direction (negative Z flattened for ped safety), scaled by
// launch_speed_mps plus pitch_lift_mps upward arc. A non-finite direction falls
// back to world +Y so a bad camera cannot NaN the velocity.
[[nodiscard]] inline vise::Vec3 compute_vehicle_cannon_velocity(
    vise::Vec3 dir,
    float launch_speed_mps = kVehicleCannonLaunchSpeedMps,
    float pitch_lift_mps = kVehicleCannonUpArcMps) noexcept {
    const float speed = sanitize_vehicle_cannon_speed(launch_speed_mps);
    const float lift = sanitize_vehicle_cannon_pitch_lift(pitch_lift_mps);
    if (!finite_vec(dir)) {
        dir = {0.0f, 1.0f, 0.0f};
    }
    if (dir.z < 0.0f) {
        dir.z = 0.0f;
    }
    const float len = std::sqrt(dir.x * dir.x + dir.y * dir.y + dir.z * dir.z);
    if (len > 1.0e-4f) {
        dir.x /= len;
        dir.y /= len;
        dir.z /= len;
    } else {
        dir = {0.0f, 1.0f, 0.0f};
    }
    return {
        dir.x * speed,
        dir.y * speed,
        dir.z * speed + lift,
    };
}

// Wake order is load-bearing. Fresh mid-air creates stay kinematic until
// SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION is cleared and collision is on.
// Forward speed is applied before velocity so the arc wins. Force is only on
// the first wake; later calls would stack acceleration. Heading is intentionally
// absent: rewriting it after velocity zeroes the body on the next physics step.
template <typename Ops>
void run_vehicle_cannon_wake(Ops&& ops, vise::Vec3 velocity, bool apply_impulse) noexcept {
    ops.set_mission_entity(true, true);
    ops.load_collision(true);
    ops.clear_freeze_waiting_on_collision(false);
    ops.enable_collision(true, true, false);
    ops.unfreeze(false);
    ops.set_dynamic(true);
    ops.set_entity_gravity(true);
    ops.set_vehicle_gravity(true);
    ops.activate_physics();
    ops.set_engine_on(true, true, false);
    float speed = 0.0f;
    if (finite_vec(velocity)) {
        speed = std::sqrt(velocity.x * velocity.x + velocity.y * velocity.y + velocity.z * velocity.z);
    }
    ops.set_forward_speed(speed, false);
    ops.set_velocity(velocity);
    if (apply_impulse) {
        ops.apply_launch_impulse(velocity);
    }
}

void wake_cannon_vehicle(const natives::Invoker& inv,
                         vise::NativeHandle veh,
                         vise::Vec3 velocity,
                         bool apply_impulse) noexcept;

} // namespace vise_menu::sandbox
