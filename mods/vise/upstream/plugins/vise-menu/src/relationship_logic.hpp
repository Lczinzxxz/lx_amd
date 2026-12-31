#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

// Pure, native-free logic for Self > Jason & Lucia Relationship: value
// clamping, the 0..100 step choices, and the ordered native plan the trainer
// runs on Apply. The trainer maps each ApplyOp to its PLAYER native.
namespace vise_menu::relationship {

inline constexpr int32_t kMinValue      = 0;
inline constexpr int32_t kMaxValue      = 100;
inline constexpr int32_t kValueStep     = 5;
inline constexpr int32_t kDefaultTarget = 50;
inline constexpr int kChoiceCount = static_cast<int>((kMaxValue - kMinValue) / kValueStep) + 1;

[[nodiscard]] constexpr int32_t clamp_value(int32_t value) noexcept {
    return std::clamp(value, kMinValue, kMaxValue);
}

// Nearest multiple of kValueStep inside [kMinValue, kMaxValue] (ties round up).
[[nodiscard]] constexpr int32_t snap_to_step(int32_t value) noexcept {
    const int32_t v = clamp_value(value) - kMinValue;
    return clamp_value(kMinValue + ((v + kValueStep / 2) / kValueStep) * kValueStep);
}

// The game reports the value as f32; non-finite reads become kMinValue.
[[nodiscard]] inline int32_t value_from_game(float raw) noexcept {
    if (!std::isfinite(raw)) {
        return kMinValue;
    }
    const float bounded = std::clamp(raw, static_cast<float>(kMinValue), static_cast<float>(kMaxValue));
    return clamp_value(static_cast<int32_t>(std::lround(bounded)));
}

[[nodiscard]] constexpr int choice_index_for_value(int32_t value) noexcept {
    return static_cast<int>((snap_to_step(value) - kMinValue) / kValueStep);
}

[[nodiscard]] constexpr int32_t value_for_choice_index(int index) noexcept {
    const int idx = std::clamp(index, 0, kChoiceCount - 1);
    return kMinValue + static_cast<int32_t>(idx) * kValueStep;
}

[[nodiscard]] inline std::vector<std::string> value_choice_labels() {
    std::vector<std::string> labels;
    labels.reserve(static_cast<std::size_t>(kChoiceCount));
    for (int i = 0; i < kChoiceCount; ++i) {
        labels.push_back(std::to_string(value_for_choice_index(i)));
    }
    return labels;
}

// Apply: widen the bounds to the full range so the game does not clamp the
// new value, set it, then clear both bounds.
enum class ApplyOp : uint8_t {
    SetLowerBound,
    SetUpperBound,
    SetValue,
    ClearLowerBound,
    ClearUpperBound,
};

struct ApplyStep {
    ApplyOp op = ApplyOp::SetValue;
    int32_t arg = 0;
};

using ApplyPlan = std::array<ApplyStep, 5>;

[[nodiscard]] constexpr ApplyPlan build_apply_plan(int32_t target) noexcept {
    return {{
        {ApplyOp::SetLowerBound, kMinValue},
        {ApplyOp::SetUpperBound, kMaxValue},
        {ApplyOp::SetValue, clamp_value(target)},
        {ApplyOp::ClearLowerBound, 0},
        {ApplyOp::ClearUpperBound, 0},
    }};
}

struct Snapshot {
    bool valid = false;
    int32_t value = 0;
    uint32_t tier = 0u;
    bool locked = false;
};

[[nodiscard]] inline std::string format_summary(const Snapshot& snap) {
    if (!snap.valid) {
        return "?";
    }
    char buf[48]{};
    std::snprintf(buf, sizeof(buf), "%d | Tier %u%s",
                  static_cast<int>(clamp_value(snap.value)),
                  static_cast<unsigned>(snap.tier),
                  snap.locked ? " | Locked" : "");
    return std::string(buf);
}

inline constexpr std::size_t kLockAccessorCodeBytes = 22u;
inline constexpr uint32_t kMaxLockFlagOffset = 0x1000u;

// Decodes the 22-byte IS_PROTAGONIST_RELATIONSHIP_LEVEL_LOCKED inner accessor:
//   48 8B 05 <disp32>        mov rax, [rip + disp32]
//   48 85 C0                 test rax, rax
//   74 07                    jz +7
//   8A 80 <off32>            mov al, [rax + off32]
//   C3                       ret
//   31 C0 C3                 xor eax, eax; ret
[[nodiscard]] inline bool decode_lock_accessor_bytes(
    const uint8_t code[kLockAccessorCodeBytes],
    uintptr_t fn_rva,
    uintptr_t& out_global_rva,
    uint32_t& out_lock_offset) noexcept {
    out_global_rva = 0u;
    out_lock_offset = 0u;
    if (code == nullptr || fn_rva == 0u) {
        return false;
    }
    if (code[0] != 0x48u || code[1] != 0x8Bu || code[2] != 0x05u) {
        return false;
    }
    if (code[7] != 0x48u || code[8] != 0x85u || code[9] != 0xC0u ||
        code[10] != 0x74u || code[11] != 0x07u ||
        code[12] != 0x8Au || code[13] != 0x80u) {
        return false;
    }
    if (code[18] != 0xC3u || code[19] != 0x31u || code[20] != 0xC0u || code[21] != 0xC3u) {
        return false;
    }
    int32_t rip_disp = 0;
    uint32_t field_off = 0u;
    std::memcpy(&rip_disp, code + 3u, sizeof(rip_disp));
    std::memcpy(&field_off, code + 14u, sizeof(field_off));
    if (field_off == 0u || field_off > kMaxLockFlagOffset) {
        return false;
    }
    const int64_t next_rip = static_cast<int64_t>(fn_rva) + 7;
    const int64_t target = next_rip + static_cast<int64_t>(rip_disp);
    if (target <= 0) {
        return false;
    }
    out_global_rva = static_cast<uintptr_t>(target);
    out_lock_offset = field_off;
    return true;
}

} // namespace vise_menu::relationship
