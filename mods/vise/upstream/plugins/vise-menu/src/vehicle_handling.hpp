#pragma once

#include <vise.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string_view>

namespace vise_menu {

// ---------------------------------------------------------------------------
// VI 1.0.2.1 Vehicle Handling, Drift & Stance Tuning Model
// ---------------------------------------------------------------------------
// Combines verified 1.0.2.1 native controls:
//   - VEHICLE::SET_VEHICLE_REDUCE_GRIP (0x119635536CC86D8E -> CVehicleECS_C0C+0xFC bit 5)
//   - VEHICLE::SET_VEHICLE_CHEAT_POWER_INCREASE (0xAD41E5E73182066B -> CVehicleECS_C0C+0xB8, 0.0f = stock additive torque bonus)
//   - VEHICLE::MODIFY_VEHICLE_TOP_SPEED (0x8B353295CA526C73 -> CVehicleECS_C01+0x460 [-99..100])
//   - VEHICLE::SET_VEHICLE_BRAKE (0xA1F1DEE0AEDBD5CF -> CVehicleECS_C0C brake input modifier)
//   - VEHICLE::TRY_GET_VEHICLE_CONTROL_INPUT_VALUE (0x2FB102F52A8CC950)
//   - VEHICLE::GET_VEHICLE_ESTIMATED_MAX_SPEED (0x6EAD60F401AD0CBB)
// with per-instance 1.0.2.1 CVehicleECS_C32 (0x0515D910) / CWheel suspension
// height, camber bind-basis rotation, and track-width controls (never mutates
// shared CHandlingData or model archetypes; verified against 1.0.2.1 static RE
// and MIT VI-Stance layout findings).

inline constexpr float kMinPowerMult         = 0.50f;
inline constexpr float kMaxPowerMult         = 5.00f;
inline constexpr float kStockPowerMult       = 1.00f;

inline constexpr float kMinTopSpeedBoostPct  = -50.0f;
inline constexpr float kMaxTopSpeedBoostPct  = 100.0f;
inline constexpr float kStockTopSpeedBoost   = 0.0f;

inline constexpr float kMinBrakeStrength     = 0.50f;
inline constexpr float kMaxBrakeStrength     = 3.00f;
inline constexpr float kStockBrakeStrength   = 1.00f;

inline constexpr float kMinBrakeBias         = -1.00f; // -1.0 = Rear / Drift bias
inline constexpr float kMaxBrakeBias         =  1.00f; // +1.0 = Front bias
inline constexpr float kStockBrakeBias       =  0.00f;

inline constexpr int   kMinSuspensionMm      = -120;   // -120 mm slammed
inline constexpr int   kMaxSuspensionMm      =  120;   // +120 mm lifted
inline constexpr int   kStockSuspensionMm    =    0;

inline constexpr float kMinCamberDeg         = -15.0f; // Negative = top tilted inward
inline constexpr float kMaxCamberDeg         =   8.0f;
inline constexpr float kStockCamberDeg       =   0.0f;

inline constexpr int   kMinTrackWidthMm      = -120;   // Total axle track delta (mm)
inline constexpr int   kMaxTrackWidthMm      =  200;
inline constexpr int   kStockTrackWidthMm    =    0;

// Verified 1.0.2.1 vehicle control input hashes (docs/re-deep/vehicles-driving-traffic-1.0.2.1.md).
inline constexpr uint32_t kVehicleInputSteering  = 0x74D5E091u;
inline constexpr uint32_t kVehicleInputThrottle  = 0xEA0151DCu;
inline constexpr uint32_t kVehicleInputBrake     = 0x0E83633Cu;
inline constexpr uint32_t kVehicleInputHandbrake = 0x281E61A5u;

// Verified 1.0.2.1 eHierarchyId wheel indices for 4-wheel vehicles
// (docs/re-deep/vehicle-physics-controls-1.0.2.1.md section 3.1).
inline constexpr std::array<uint32_t, 4> kFourWheelHierarchyIds = {
    30u, // VEH_WHEEL_LF (front-left)
    31u, // VEH_WHEEL_RF (front-right)
    32u, // VEH_WHEEL_LR (rear-left)
    33u, // VEH_WHEEL_RR (rear-right)
};

struct VehicleHandlingTuning {
    bool  drift_mode          = false;
    float power_mult          = kStockPowerMult;
    float top_speed_boost_pct = kStockTopSpeedBoost;
    float brake_strength      = kStockBrakeStrength;
    float brake_bias          = kStockBrakeBias;
    int   front_height_mm     = kStockSuspensionMm;
    int   rear_height_mm      = kStockSuspensionMm;
    float front_camber_deg    = kStockCamberDeg;
    float rear_camber_deg     = kStockCamberDeg;
    int   front_track_mm      = kStockTrackWidthMm;
    int   rear_track_mm       = kStockTrackWidthMm;
};

[[nodiscard]] inline VehicleHandlingTuning sanitize_vehicle_handling_tuning(
    VehicleHandlingTuning t) noexcept {
    t.power_mult = std::isfinite(t.power_mult)
        ? std::clamp(t.power_mult, kMinPowerMult, kMaxPowerMult)
        : kStockPowerMult;
    t.top_speed_boost_pct = std::isfinite(t.top_speed_boost_pct)
        ? std::clamp(t.top_speed_boost_pct, kMinTopSpeedBoostPct, kMaxTopSpeedBoostPct)
        : kStockTopSpeedBoost;
    t.brake_strength = std::isfinite(t.brake_strength)
        ? std::clamp(t.brake_strength, kMinBrakeStrength, kMaxBrakeStrength)
        : kStockBrakeStrength;
    t.brake_bias = std::isfinite(t.brake_bias)
        ? std::clamp(t.brake_bias, kMinBrakeBias, kMaxBrakeBias)
        : kStockBrakeBias;
    t.front_height_mm = std::clamp(t.front_height_mm, kMinSuspensionMm, kMaxSuspensionMm);
    t.rear_height_mm  = std::clamp(t.rear_height_mm,  kMinSuspensionMm, kMaxSuspensionMm);
    t.front_camber_deg = std::isfinite(t.front_camber_deg)
        ? std::clamp(t.front_camber_deg, kMinCamberDeg, kMaxCamberDeg)
        : kStockCamberDeg;
    t.rear_camber_deg = std::isfinite(t.rear_camber_deg)
        ? std::clamp(t.rear_camber_deg, kMinCamberDeg, kMaxCamberDeg)
        : kStockCamberDeg;
    t.front_track_mm = std::clamp(t.front_track_mm, kMinTrackWidthMm, kMaxTrackWidthMm);
    t.rear_track_mm  = std::clamp(t.rear_track_mm,  kMinTrackWidthMm, kMaxTrackWidthMm);
    return t;
}

[[nodiscard]] inline bool handling_tuning_has_stance(const VehicleHandlingTuning& raw) noexcept {
    const VehicleHandlingTuning t = sanitize_vehicle_handling_tuning(raw);
    return t.front_height_mm != 0 || t.rear_height_mm != 0 ||
           std::fabs(t.front_camber_deg) >= 0.05f || std::fabs(t.rear_camber_deg) >= 0.05f ||
           t.front_track_mm != 0 || t.rear_track_mm != 0;
}

[[nodiscard]] inline bool handling_tuning_is_stock(const VehicleHandlingTuning& raw) noexcept {
    const VehicleHandlingTuning t = sanitize_vehicle_handling_tuning(raw);
    return !t.drift_mode &&
           std::fabs(t.power_mult - kStockPowerMult) < 0.01f &&
           std::fabs(t.top_speed_boost_pct - kStockTopSpeedBoost) < 0.1f &&
           std::fabs(t.brake_strength - kStockBrakeStrength) < 0.01f &&
           std::fabs(t.brake_bias - kStockBrakeBias) < 0.01f &&
           !handling_tuning_has_stance(t);
}

struct VehicleHandlingPreset {
    const char* name;
    const char* description;
    const char* badge;
    VehicleHandlingTuning tuning;
};

inline constexpr std::array<VehicleHandlingPreset, 6> kVehicleHandlingPresets = {{
    {
        "Stock",
        "Restores factory grip, power, top speed, brakes, ride height, camber, and track width.",
        "STOCK",
        VehicleHandlingTuning{false, 1.00f, 0.0f, 1.00f, 0.00f, 0, 0, 0.0f, 0.0f, 0, 0}
    },
    {
        "Street Drift",
        "Low-grip drift tires, +50% torque, rear brake bias, lowered stance, and negative front camber.",
        "DRIFT",
        VehicleHandlingTuning{true, 1.50f, 20.0f, 1.25f, -0.50f, -40, -35, -6.0f, -3.0f, 60, 40}
    },
    {
        "Slammed Stance",
        "Slammed -95 mm drop, aggressive negative camber (-10/-12 deg), and wide flush track.",
        "STANCE",
        VehicleHandlingTuning{false, 1.00f, 0.0f, 1.00f, 0.00f, -95, -95, -10.0f, -12.0f, 80, 100}
    },
    {
        "Track Grip",
        "High-power circuit setup: 1.75x power, +45% top speed, strong front-biased brakes, subtle stance.",
        "TRACK",
        VehicleHandlingTuning{false, 1.75f, 45.0f, 1.80f, 0.25f, -30, -25, -2.5f, -1.5f, 40, 40}
    },
    {
        "Drag Rocket",
        "Maximum launch power (3.5x), +100% top speed ceiling, crouched rear suspension, wide rear track.",
        "DRAG",
        VehicleHandlingTuning{false, 3.50f, 100.0f, 2.00f, 0.20f, 15, -30, 0.0f, 0.0f, 0, 80}
    },
    {
        "Lifted Off-Road",
        "High clearance (+90 mm lift), wide +100 mm track stance, and 1.4x low-end torque.",
        "LIFT",
        VehicleHandlingTuning{false, 1.40f, 15.0f, 1.30f, 0.00f, 90, 90, 0.0f, 0.0f, 100, 100}
    },
}};

// ---------------------------------------------------------------------------
// Portable Wheel-Rig Geometry Math & Safe Save/Restore State Machine
// ---------------------------------------------------------------------------
// Three 16-byte padded basis rows (12 floats = 48 bytes) directly preceding the
// per-wheel slot-0 translation vector at (wheel + 0xC60 + slot * 0x90).
struct WheelBasisMatrix {
    std::array<float, 12> m{};
};

[[nodiscard]] inline bool wheel_basis_valid(const WheelBasisMatrix& b) noexcept {
    for (float v : b.m) {
        if (!std::isfinite(v) || std::fabs(v) > 5.0f) {
            return false;
        }
    }
    for (std::size_t row = 0u; row < 3u; ++row) {
        const float x = b.m[row * 4u + 0u];
        const float y = b.m[row * 4u + 1u];
        const float z = b.m[row * 4u + 2u];
        const float len2 = x * x + y * y + z * z;
        if (len2 < 0.0625f || len2 > 16.0f) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline bool wheel_basis_approx_equal(
    const WheelBasisMatrix& a, const WheelBasisMatrix& b, float eps = 1e-4f) noexcept {
    for (std::size_t i = 0u; i < a.m.size(); ++i) {
        if (std::fabs(a.m[i] - b.m[i]) > eps) {
            return false;
        }
    }
    return true;
}

// Rotates a wheel's captured stock basis about vehicle-local longitudinal Y axis
// with mirrored left/right sign while preserving row lengths and column-3 padding.
// Always computed from stock_basis so repeated updates never drift or compound.
[[nodiscard]] inline WheelBasisMatrix compute_camber_basis(
    const WheelBasisMatrix& stock_basis, bool is_left_wheel, float camber_deg) noexcept {
    const float clamped = std::isfinite(camber_deg)
        ? std::clamp(camber_deg, kMinCamberDeg, kMaxCamberDeg)
        : 0.0f;
    if (std::fabs(clamped) < 0.01f) {
        return stock_basis;
    }
    constexpr float kDegToRad = 3.14159265358979323846f / 180.0f;
    const float rad = clamped * (is_left_wheel ? -1.0f : 1.0f) * kDegToRad;
    const float c = std::cos(rad);
    const float s = std::sin(rad);

    WheelBasisMatrix out = stock_basis;
    for (std::size_t row = 0u; row < 3u; ++row) {
        const std::size_t base = row * 4u;
        const float rx = stock_basis.m[base + 0u];
        const float rz = stock_basis.m[base + 2u];
        out.m[base + 0u] = c * rx + s * rz;
        out.m[base + 2u] = -s * rx + c * rz;
    }
    return out;
}

[[nodiscard]] inline float compute_suspension_target(float stock_height, int delta_mm) noexcept {
    const int clamped_mm = std::clamp(delta_mm, kMinSuspensionMm, kMaxSuspensionMm);
    const float base = std::isfinite(stock_height) ? std::clamp(stock_height, -1.0f, 1.0f) : 0.0f;
    return std::clamp(base + static_cast<float>(clamped_mm) * 0.001f, -1.0f, 1.0f);
}

[[nodiscard]] inline float compute_track_offset_m(bool is_left_wheel, int total_track_mm) noexcept {
    const int clamped_mm = std::clamp(total_track_mm, kMinTrackWidthMm, kMaxTrackWidthMm);
    return (is_left_wheel ? -1.0f : 1.0f) * (static_cast<float>(clamped_mm) * 0.0005f);
}

[[nodiscard]] inline float compute_track_target_x(
    float current_x, float stock_x, float prev_offset_m, float next_offset_m) noexcept {
    const float effective_prev = (std::fabs(current_x - stock_x) < 1e-5f) ? 0.0f : prev_offset_m;
    return current_x + (next_offset_m - effective_prev);
}

// Per-wheel captured baseline + applied state for safe revert-to-stock.
struct StanceWheelRecord {
    std::uintptr_t wheel_addr = 0u;
    std::uintptr_t runtime_addr = 0u;
    std::uintptr_t info_addr = 0u;
    std::uintptr_t root_x_addr = 0u;
    std::uintptr_t basis_addr = 0u;
    bool is_left = false;
    bool is_front = false;

    float stock_height = 0.0f;
    float applied_height = 0.0f;
    float stock_x = 0.0f;
    float applied_track_offset_m = 0.0f;
    WheelBasisMatrix stock_basis{};
    WheelBasisMatrix applied_basis{};
};

struct ObservedFourWheelVehicle {
    std::uintptr_t vehicle_addr = 0u;
    std::uintptr_t c32_addr = 0u;
    std::uint64_t  model_hash = 0u;
    std::uint32_t  wheel_count = 0u;
    bool           native_lowered_mode = false;
    std::array<StanceWheelRecord, 4> wheels{};
};

// Mockable low-level memory/engine ops so unit tests can exercise the complete
// bind -> apply -> update -> native-reset recovery -> restore-to-stock lifecycle.
struct StanceBackendOps {
    void* ctx = nullptr;
    bool (*is_supported)(void* ctx, const char** out_reason) noexcept = nullptr;
    bool (*observe_vehicle)(void* ctx, vise::NativeHandle veh, ObservedFourWheelVehicle& out) noexcept = nullptr;
    bool (*read_f32)(void* ctx, std::uintptr_t addr, float& out) noexcept = nullptr;
    bool (*write_f32)(void* ctx, std::uintptr_t addr, float val) noexcept = nullptr;
    bool (*read_basis)(void* ctx, std::uintptr_t addr, WheelBasisMatrix& out) noexcept = nullptr;
    bool (*write_basis)(void* ctx, std::uintptr_t addr, const WheelBasisMatrix& val) noexcept = nullptr;
    bool (*set_wheel_height)(void* ctx, std::uintptr_t wheel, std::uintptr_t runtime, float height) noexcept = nullptr;
    bool (*mark_wheel_rig_dirty)(void* ctx, std::uintptr_t wheel) noexcept = nullptr;
};

enum class StanceApplyResult : int {
    Applied = 0,
    NoChange = 1,
    Unsupported = 2,
    NotFourWheel = 3,
    NativeLoweredYield = 4,
    VerificationFailed = 5,
    WriteFailed = 6,
};

[[nodiscard]] constexpr const char* stance_apply_result_label(StanceApplyResult r) noexcept {
    switch (r) {
        case StanceApplyResult::Applied:            return "Applied";
        case StanceApplyResult::NoChange:           return "Synced";
        case StanceApplyResult::Unsupported:        return "Unsupported Build";
        case StanceApplyResult::NotFourWheel:       return "4-Wheel Vehicles Only";
        case StanceApplyResult::NativeLoweredYield: return "Native Lowered Mode Active";
        case StanceApplyResult::VerificationFailed: return "Wheel State Changed";
        case StanceApplyResult::WriteFailed:        return "Write Failed";
        default:                                    return "Unknown";
    }
}

// Tracks one active vehicle's captured stock wheel baselines and applies /
// restores suspension height, camber, and track width cleanly without
// compounding offsets or mutating shared model data.
class VehicleStanceController {
public:
    [[nodiscard]] bool has_binding() const noexcept { return bound_; }
    [[nodiscard]] vise::NativeHandle bound_handle() const noexcept { return bound_handle_; }
    [[nodiscard]] std::uintptr_t bound_vehicle_addr() const noexcept { return bound_vehicle_addr_; }
    [[nodiscard]] const std::array<StanceWheelRecord, 4>& bound_wheels() const noexcept { return wheels_; }
    [[nodiscard]] bool has_active_modifications() const noexcept { return modified_; }

    void clear_binding() noexcept {
        bound_ = false;
        modified_ = false;
        bound_handle_ = {};
        bound_vehicle_addr_ = 0u;
        bound_c32_addr_ = 0u;
        bound_model_hash_ = 0u;
        wheels_ = {};
    }

    // Applies `tuning` to `veh` (binding stock baselines on first touch).
    // If `veh` differs from the previously bound vehicle, callers should
    // restore the previous vehicle first (or clear_binding()) as desired.
    [[nodiscard]] StanceApplyResult apply(vise::NativeHandle veh,
                                          const VehicleHandlingTuning& raw_tuning,
                                          const StanceBackendOps& ops) noexcept {
        const VehicleHandlingTuning tuning = sanitize_vehicle_handling_tuning(raw_tuning);
        // Fast path: when no vehicle is bound and no stance offsets are active,
        // avoid invoking backend probes (VirtualQuery / wheel-rig scans) completely.
        if (!bound_ && !handling_tuning_has_stance(tuning)) {
            return StanceApplyResult::NoChange;
        }
        if (!ops.is_supported || !ops.observe_vehicle || !ops.read_f32 || !ops.write_f32 ||
            !ops.read_basis || !ops.write_basis || !ops.set_wheel_height || !ops.mark_wheel_rig_dirty) {
            return StanceApplyResult::Unsupported;
        }
        const char* why = nullptr;
        if (!ops.is_supported(ops.ctx, &why)) {
            return StanceApplyResult::Unsupported;
        }

        ObservedFourWheelVehicle obs{};
        if (!ops.observe_vehicle(ops.ctx, veh, obs) || obs.vehicle_addr == 0u ||
            obs.c32_addr == 0u || obs.wheel_count != 4u) {
            return StanceApplyResult::NotFourWheel;
        }
        if (obs.native_lowered_mode) {
            return StanceApplyResult::NativeLoweredYield;
        }

        // Verify unique runtime pointers and valid bases across all 4 wheels.
        for (std::size_t i = 0u; i < 4u; ++i) {
            const auto& w = obs.wheels[i];
            if (w.wheel_addr == 0u || w.runtime_addr == 0u || w.root_x_addr == 0u ||
                w.basis_addr == 0u || !std::isfinite(w.stock_height) ||
                std::fabs(w.stock_height) > 1.0f || !std::isfinite(w.stock_x) ||
                std::fabs(w.stock_x) > 5.0f || !wheel_basis_valid(w.stock_basis)) {
                return StanceApplyResult::VerificationFailed;
            }
            for (std::size_t j = 0u; j < i; ++j) {
                if (obs.wheels[j].runtime_addr == w.runtime_addr ||
                    obs.wheels[j].wheel_addr == w.wheel_addr) {
                    return StanceApplyResult::VerificationFailed;
                }
            }
        }

        const bool same_vehicle = bound_ &&
            bound_handle_.lo == veh.lo && bound_handle_.hi == veh.hi &&
            bound_vehicle_addr_ == obs.vehicle_addr &&
            bound_c32_addr_ == obs.c32_addr &&
            bound_model_hash_ == obs.model_hash;

        if (!same_vehicle) {
            // Fresh binding: capture stock wheel baselines before any writes.
            if (!handling_tuning_has_stance(tuning)) {
                return StanceApplyResult::NoChange;
            }
            bound_ = true;
            modified_ = false;
            bound_handle_ = veh;
            bound_vehicle_addr_ = obs.vehicle_addr;
            bound_c32_addr_ = obs.c32_addr;
            bound_model_hash_ = obs.model_hash;
            wheels_ = obs.wheels;
            for (std::size_t i = 0u; i < 4u; ++i) {
                wheels_[i].applied_height = wheels_[i].stock_height;
                wheels_[i].applied_track_offset_m = 0.0f;
                wheels_[i].applied_basis = wheels_[i].stock_basis;
            }
        } else {
            // Verify wheel pointers/runtimes still belong to the bound instance.
            for (std::size_t i = 0u; i < 4u; ++i) {
                if (obs.wheels[i].wheel_addr != wheels_[i].wheel_addr ||
                    obs.wheels[i].runtime_addr != wheels_[i].runtime_addr ||
                    obs.wheels[i].root_x_addr != wheels_[i].root_x_addr ||
                    obs.wheels[i].basis_addr != wheels_[i].basis_addr) {
                    return StanceApplyResult::VerificationFailed;
                }
            }
        }

        // Compute and pre-validate all 4 wheel targets before issuing any write.
        std::array<float, 4> target_height{};
        std::array<float, 4> current_height{};
        std::array<float, 4> target_track_offset{};
        std::array<float, 4> target_x{};
        std::array<float, 4> current_x{};
        std::array<WheelBasisMatrix, 4> target_basis{};
        std::array<WheelBasisMatrix, 4> current_basis{};

        for (std::size_t i = 0u; i < 4u; ++i) {
            const auto& w = wheels_[i];
            const int h_mm = w.is_front ? tuning.front_height_mm : tuning.rear_height_mm;
            const float c_deg = w.is_front ? tuning.front_camber_deg : tuning.rear_camber_deg;
            const int t_mm = w.is_front ? tuning.front_track_mm : tuning.rear_track_mm;

            if (!ops.read_f32(ops.ctx, w.runtime_addr + 0x48u, current_height[i]) ||
                !std::isfinite(current_height[i]) ||
                !ops.read_f32(ops.ctx, w.root_x_addr, current_x[i]) ||
                !std::isfinite(current_x[i]) ||
                !ops.read_basis(ops.ctx, w.basis_addr, current_basis[i]) ||
                !wheel_basis_valid(current_basis[i])) {
                return StanceApplyResult::VerificationFailed;
            }

            // Refuse to overwrite an unrelated external height or basis override.
            const bool height_known =
                std::fabs(current_height[i] - w.applied_height) <= 1e-3f ||
                std::fabs(current_height[i] - w.stock_height) <= 1e-3f;
            const bool basis_known =
                wheel_basis_approx_equal(current_basis[i], w.applied_basis, 1e-3f) ||
                wheel_basis_approx_equal(current_basis[i], w.stock_basis, 1e-3f);
            if (!height_known || !basis_known) {
                return StanceApplyResult::VerificationFailed;
            }

            target_height[i] = compute_suspension_target(w.stock_height, h_mm);
            target_track_offset[i] = compute_track_offset_m(w.is_left, t_mm);
            target_x[i] = compute_track_target_x(
                current_x[i], w.stock_x, w.applied_track_offset_m, target_track_offset[i]);
            target_basis[i] = compute_camber_basis(w.stock_basis, w.is_left, c_deg);

            if (!std::isfinite(target_x[i]) || std::fabs(target_x[i]) > 5.0f ||
                !std::isfinite(target_height[i]) || std::fabs(target_height[i]) > 1.0f ||
                !wheel_basis_valid(target_basis[i])) {
                return StanceApplyResult::VerificationFailed;
            }
        }

        bool any_written = false;
        for (std::size_t i = 0u; i < 4u; ++i) {
            auto& w = wheels_[i];
            bool rig_touched = false;

            if (std::fabs(current_x[i] - target_x[i]) > 1e-5f) {
                if (!ops.write_f32(ops.ctx, w.root_x_addr, target_x[i])) {
                    return StanceApplyResult::WriteFailed;
                }
                w.applied_track_offset_m = target_track_offset[i];
                rig_touched = true;
                any_written = true;
            } else {
                w.applied_track_offset_m = target_track_offset[i];
            }

            if (!wheel_basis_approx_equal(current_basis[i], target_basis[i], 1e-5f)) {
                if (!ops.write_basis(ops.ctx, w.basis_addr, target_basis[i])) {
                    return StanceApplyResult::WriteFailed;
                }
                w.applied_basis = target_basis[i];
                rig_touched = true;
                any_written = true;
            } else {
                w.applied_basis = target_basis[i];
            }

            if (rig_touched) {
                if (!ops.mark_wheel_rig_dirty(ops.ctx, w.wheel_addr)) {
                    return StanceApplyResult::WriteFailed;
                }
            }

            if (std::fabs(current_height[i] - target_height[i]) > 1e-5f) {
                if (!ops.set_wheel_height(ops.ctx, w.wheel_addr, w.runtime_addr, target_height[i])) {
                    return StanceApplyResult::WriteFailed;
                }
                w.applied_height = target_height[i];
                any_written = true;
            } else {
                w.applied_height = target_height[i];
            }
        }

        modified_ = handling_tuning_has_stance(tuning);
        return any_written ? StanceApplyResult::Applied : StanceApplyResult::NoChange;
    }

    // Restores captured stock height, camber basis, and track width on the bound vehicle.
    [[nodiscard]] StanceApplyResult restore_stock(const StanceBackendOps& ops) noexcept {
        if (!bound_) {
            return StanceApplyResult::NoChange;
        }
        const VehicleHandlingTuning stock{};
        const StanceApplyResult res = apply(bound_handle_, stock, ops);
        if (res == StanceApplyResult::Applied || res == StanceApplyResult::NoChange) {
            clear_binding();
        }
        return res;
    }

private:
    bool bound_ = false;
    bool modified_ = false;
    vise::NativeHandle bound_handle_{};
    std::uintptr_t bound_vehicle_addr_ = 0u;
    std::uintptr_t bound_c32_addr_ = 0u;
    std::uint64_t  bound_model_hash_ = 0u;
    std::array<StanceWheelRecord, 4> wheels_{};
};

// ---------------------------------------------------------------------------
// Additive Torque Bonus & Reverse-Suspend Math (1.0.2.1 Binary-Verified)
// ---------------------------------------------------------------------------
// In game_scarlett_master.exe 1.0.2.1 (0x14004A04E):
//   motor[+0xBC] = max(cheatPowerBonus + topSpeedPct * 0.01f, 0.0f)
//   torqueMult   = (1.0f + motor[+0xBC]) * max(1.0f - damage, 0.0f)
// SET_VEHICLE_CHEAT_POWER_INCREASE takes a 0.0f-based additive delta (NOT 1.0f-based),
// and MODIFY_VEHICLE_TOP_SPEED(+pct) already contributes +pct * 0.01f engine torque.
[[nodiscard]] inline float compute_cheat_power_bonus(
    float target_power_mult, float top_speed_boost_pct) noexcept {
    const float safe_mult = std::isfinite(target_power_mult)
        ? std::clamp(target_power_mult, kMinPowerMult, kMaxPowerMult)
        : kStockPowerMult;
    const float safe_pct = std::isfinite(top_speed_boost_pct)
        ? std::clamp(top_speed_boost_pct, kMinTopSpeedBoostPct, kMaxTopSpeedBoostPct)
        : kStockTopSpeedBoost;
    const float desired_bonus = safe_mult - 1.0f;
    const float top_speed_bonus = std::max(0.0f, safe_pct * 0.01f);
    if (safe_mult >= 1.0f) {
        return std::max(0.0f, desired_bonus - top_speed_bonus);
    }
    return std::clamp(desired_bonus - top_speed_bonus, -0.99f, 4.0f);
}

// Hysteresis state machine that temporarily suspends top-speed / power boosts
// while reversing so MODIFY_VEHICLE_TOP_SPEED's final-drive scaling and extra
// torque do not cause runaway reverse gear speed or harsh reverse engagement.
[[nodiscard]] inline bool step_reverse_handling_suspend(
    bool currently_suspended,
    float forward_speed_mps,
    float throttle_input,
    float brake_input) noexcept {
    const float fwd = std::isfinite(forward_speed_mps) ? forward_speed_mps : 0.0f;
    const float thr = std::isfinite(throttle_input) ? throttle_input : 0.0f;
    const float brk = std::isfinite(brake_input) ? brake_input : 0.0f;
    if (!currently_suspended) {
        return fwd < -0.25f || (fwd < 0.6f && (thr < -0.05f || brk > 0.15f));
    }
    if (fwd > 0.75f || (fwd >= -0.15f && thr > 0.10f && brk < 0.05f)) {
        return false;
    }
    return true;
}

// ---------------------------------------------------------------------------
// Brake Assist Math (Pure Helper for Deterministic Unit Testing)
// ---------------------------------------------------------------------------
struct BrakeAssistOutput {
    bool  active = false;
    float brake_native_amount = 0.0f; // Passed to VEHICLE::SET_VEHICLE_BRAKE
    float speed_scale_factor = 1.0f;  // Applied to entity velocity when brake_strength > 1.0
    bool  pulse_handbrake = false;    // Rear-bias drift entry pulse when brake_bias < -0.35
};

[[nodiscard]] inline BrakeAssistOutput compute_brake_assist(
    float brake_input,
    float throttle_input,
    float forward_speed_mps,
    float brake_strength,
    float brake_bias,
    double dt_sec) noexcept {
    BrakeAssistOutput out{};
    const float safe_strength = std::isfinite(brake_strength)
        ? std::clamp(brake_strength, kMinBrakeStrength, kMaxBrakeStrength)
        : kStockBrakeStrength;
    const float safe_bias = std::isfinite(brake_bias)
        ? std::clamp(brake_bias, kMinBrakeBias, kMaxBrakeBias)
        : kStockBrakeBias;
    if (!std::isfinite(forward_speed_mps) || forward_speed_mps < 1.5f) {
        return out;
    }
    const float safe_speed = forward_speed_mps;
    const float clamped_dt = std::isfinite(dt_sec)
        ? static_cast<float>(std::clamp(dt_sec, 0.0, 0.1))
        : 0.0f;

    // On 1.0.2.1 pads, brake trigger reports either positive brake input or negative throttle.
    const float raw_brake = std::max(
        std::isfinite(brake_input) ? std::max(0.0f, brake_input) : 0.0f,
        std::isfinite(throttle_input) ? std::max(0.0f, -throttle_input) : 0.0f);
    const float pedal = std::clamp(raw_brake, 0.0f, 1.0f);

    if (pedal < 0.08f) {
        return out;
    }

    const bool has_custom_brake =
        std::fabs(safe_strength - kStockBrakeStrength) >= 0.02f ||
        std::fabs(safe_bias - kStockBrakeBias) >= 0.05f;
    if (!has_custom_brake) {
        return out;
    }

    out.active = true;
    // Front bias increases stopping authority slightly; rear bias favors rotation/drift initiation.
    const float bias_stop_mult = 1.0f + safe_bias * 0.15f;
    out.brake_native_amount = std::clamp(pedal * safe_strength * bias_stop_mult, 0.0f, 3.0f);

    if (safe_strength > 1.02f && clamped_dt > 0.0f) {
        // Extra smooth deceleration proportional to (brake_strength - 1.0).
        const float extra_decel_rate = (safe_strength - 1.0f) * bias_stop_mult * pedal * 2.2f;
        out.speed_scale_factor = std::clamp(std::exp(-extra_decel_rate * clamped_dt), 0.72f, 1.0f);
    }

    if (safe_bias <= -0.35f && pedal >= 0.45f && safe_speed >= 8.0f) {
        out.pulse_handbrake = true;
    }
    return out;
}

// ---------------------------------------------------------------------------
// Per-Tick Vehicle Handling & Stance Dirty Tracking (Portable Pure State)
// ---------------------------------------------------------------------------
// Computes effective handling values (merging Handling & Stance sliders with
// the legacy Top Speed Multiplier) and tracks what was last applied to the
// active vehicle so steady-state driving ticks incur zero redundant VEHICLE::
// native calls, zero stance backend probes, and zero VirtualQuery overhead.
struct EffectiveVehicleHandling {
    bool  active              = false;
    bool  drift_mode          = false;
    float power_mult          = kStockPowerMult;
    float top_speed_boost_pct = kStockTopSpeedBoost;
    float cheat_power_bonus   = 0.0f;
    bool  has_brake_assist    = false;
    bool  has_stance          = false;
    VehicleHandlingTuning tuning{};
};

[[nodiscard]] inline EffectiveVehicleHandling compute_effective_vehicle_handling(
    const VehicleHandlingTuning& raw_tuning, float top_speed_mult) noexcept {
    EffectiveVehicleHandling out{};
    out.tuning = sanitize_vehicle_handling_tuning(raw_tuning);
    const bool handling_active = !handling_tuning_is_stock(out.tuning);
    const bool legacy_top_speed = std::isfinite(top_speed_mult) && top_speed_mult > 1.01f;
    out.active = handling_active || legacy_top_speed;
    out.drift_mode = out.tuning.drift_mode;
    if (legacy_top_speed) {
        const float clamped_mult = std::clamp(top_speed_mult, 1.0f, kMaxPowerMult);
        const float legacy_pct = std::clamp((top_speed_mult - 1.0f) * 100.0f, -99.0f, kMaxTopSpeedBoostPct);
        out.power_mult = std::max(out.tuning.power_mult, clamped_mult);
        out.top_speed_boost_pct = std::max(out.tuning.top_speed_boost_pct, legacy_pct);
    } else {
        out.power_mult = out.tuning.power_mult;
        out.top_speed_boost_pct = out.tuning.top_speed_boost_pct;
    }
    out.cheat_power_bonus = compute_cheat_power_bonus(out.power_mult, out.top_speed_boost_pct);
    out.has_brake_assist =
        std::fabs(out.tuning.brake_strength - kStockBrakeStrength) >= 0.02f ||
        std::fabs(out.tuning.brake_bias - kStockBrakeBias) >= 0.05f;
    out.has_stance = handling_tuning_has_stance(out.tuning);
    return out;
}

struct VehicleHandlingTickTracker {
    static constexpr double kStanceResyncIntervalSec = 1.0;

    vise::NativeHandle applied_veh{};
    bool  base_applied              = false;
    bool  applied_drift_mode        = false;
    bool  reverse_suspended         = false;
    float applied_cheat_power_bonus = 0.0f;
    float applied_top_speed_pct     = kStockTopSpeedBoost;

    vise::NativeHandle stance_veh{};
    bool  stance_synced            = false;
    bool  stance_unsupported       = false;
    int   applied_front_height_mm  = 0;
    int   applied_rear_height_mm   = 0;
    float applied_front_camber_deg = 0.0f;
    float applied_rear_camber_deg  = 0.0f;
    int   applied_front_track_mm   = 0;
    int   applied_rear_track_mm    = 0;
    double stance_resync_accum_sec = 0.0;

    void reset() noexcept {
        *this = {};
    }

    void clear_vehicle(vise::NativeHandle veh) noexcept {
        if (applied_veh.lo == veh.lo && applied_veh.hi == veh.hi) {
            applied_veh = {};
            base_applied = false;
            reverse_suspended = false;
            applied_cheat_power_bonus = 0.0f;
            applied_top_speed_pct = kStockTopSpeedBoost;
        }
        if (stance_veh.lo == veh.lo && stance_veh.hi == veh.hi) {
            stance_veh = {};
            stance_synced = false;
            stance_unsupported = false;
            stance_resync_accum_sec = 0.0;
        }
    }

    void invalidate_on_vehicle_exit() noexcept {
        base_applied = false;
        reverse_suspended = false;
        stance_synced = false;
        stance_resync_accum_sec = 0.0;
    }

    void clear_stance() noexcept {
        stance_veh = {};
        stance_synced = false;
        stance_unsupported = false;
        stance_resync_accum_sec = 0.0;
    }

    [[nodiscard]] bool needs_base_apply(vise::NativeHandle veh,
                                        const EffectiveVehicleHandling& eff,
                                        bool force_apply = false,
                                        bool want_reverse_suspended = false) const noexcept {
        if (!veh.valid() || !eff.active) {
            return false;
        }
        if (force_apply || !base_applied ||
            applied_veh.lo != veh.lo || applied_veh.hi != veh.hi) {
            return true;
        }
        const float want_top_pct = want_reverse_suspended ? 0.0f : eff.top_speed_boost_pct;
        const float want_bonus   = want_reverse_suspended ? 0.0f : eff.cheat_power_bonus;
        return applied_drift_mode != eff.drift_mode ||
               reverse_suspended != want_reverse_suspended ||
               std::fabs(applied_cheat_power_bonus - want_bonus) > 1e-4f ||
               std::fabs(applied_top_speed_pct - want_top_pct) > 1e-3f;
    }

    void record_base_applied(vise::NativeHandle veh,
                             const EffectiveVehicleHandling& eff,
                             bool applied_reverse_suspended = false) noexcept {
        applied_veh = veh;
        base_applied = true;
        applied_drift_mode = eff.drift_mode;
        reverse_suspended = applied_reverse_suspended;
        applied_cheat_power_bonus = applied_reverse_suspended ? 0.0f : eff.cheat_power_bonus;
        applied_top_speed_pct = applied_reverse_suspended ? 0.0f : eff.top_speed_boost_pct;
    }

    [[nodiscard]] bool stance_values_changed(vise::NativeHandle veh,
                                             const VehicleHandlingTuning& t) const noexcept {
        if (!stance_synced || stance_veh.lo != veh.lo || stance_veh.hi != veh.hi) {
            return true;
        }
        return applied_front_height_mm != t.front_height_mm ||
               applied_rear_height_mm != t.rear_height_mm ||
               std::fabs(applied_front_camber_deg - t.front_camber_deg) > 1e-3f ||
               std::fabs(applied_rear_camber_deg - t.rear_camber_deg) > 1e-3f ||
               applied_front_track_mm != t.front_track_mm ||
               applied_rear_track_mm != t.rear_track_mm;
    }

    [[nodiscard]] bool should_apply_stance(vise::NativeHandle veh,
                                           const EffectiveVehicleHandling& eff,
                                           double dt,
                                           bool explicit_request) noexcept {
        if (!veh.valid() || !eff.has_stance) {
            stance_resync_accum_sec = 0.0;
            return false;
        }
        const bool veh_changed = (stance_veh.lo != veh.lo || stance_veh.hi != veh.hi);
        if (veh_changed) {
            stance_unsupported = false;
            stance_synced = false;
            stance_resync_accum_sec = 0.0;
        }
        if (explicit_request) {
            stance_unsupported = false;
            stance_resync_accum_sec = 0.0;
            return true;
        }
        if (stance_values_changed(veh, eff.tuning)) {
            if (stance_unsupported && !veh_changed) {
                return false;
            }
            stance_resync_accum_sec = 0.0;
            return true;
        }
        if (stance_unsupported) {
            return false;
        }
        stance_resync_accum_sec += std::clamp(dt, 0.0, 0.25);
        if (stance_resync_accum_sec >= kStanceResyncIntervalSec) {
            stance_resync_accum_sec = 0.0;
            return true;
        }
        return false;
    }

    void record_stance_result(vise::NativeHandle veh,
                              const VehicleHandlingTuning& t,
                              StanceApplyResult res) noexcept {
        stance_veh = veh;
        stance_resync_accum_sec = 0.0;
        if (res == StanceApplyResult::Unsupported) {
            stance_unsupported = true;
            stance_synced = false;
            return;
        }
        stance_unsupported = false;
        if (res == StanceApplyResult::Applied || res == StanceApplyResult::NoChange) {
            stance_synced = true;
            applied_front_height_mm = t.front_height_mm;
            applied_rear_height_mm = t.rear_height_mm;
            applied_front_camber_deg = t.front_camber_deg;
            applied_rear_camber_deg = t.rear_camber_deg;
            applied_front_track_mm = t.front_track_mm;
            applied_rear_track_mm = t.rear_track_mm;
        }
    }
};

// ---------------------------------------------------------------------------
// Scarlett 1.0.2.1 Runtime Backend (implemented in vehicle_handling.cpp)
// ---------------------------------------------------------------------------
namespace scarlett {

// Returns the live 1.0.2.1 Scarlett wheel-stance backend (offline-safe:
// is_supported() returns false cleanly when game_scarlett_master.exe 1.0.2.1 is not mapped).
[[nodiscard]] StanceBackendOps vehicle_stance_backend_ops() noexcept;

[[nodiscard]] bool vehicle_stance_supported() noexcept;

} // namespace scarlett

} // namespace vise_menu
