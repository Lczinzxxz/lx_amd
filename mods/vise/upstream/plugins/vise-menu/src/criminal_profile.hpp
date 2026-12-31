#pragma once

#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <string>

namespace vise_menu::criminal_profile {

// Story Criminal Profile ("temperament" in the game's natives) for Jason and Lucia on 1.0.2.1.
// Research credit (MIT): ACDevkit/Kerosene (research/temperament, src/criminal.cpp) found that the
// profile is a per-character score in [-100, +10] read and set through PLAYER:: natives keyed by
// joaat("jason") / joaat("lucia"); the band of the score is the tier, and Irredeemable is a separate
// condition (3), not a score. Pure logic only: the trainer issues the natives.

inline constexpr uint32_t kKeyJason = 0x257E5BACu; // joaat32("jason")
inline constexpr uint32_t kKeyLucia = 0x2FE5AF54u; // joaat32("lucia")

inline constexpr float kMinValue = -100.0f;
inline constexpr float kMaxValue = 10.0f;
inline constexpr int32_t kConditionNone = 0;
inline constexpr int32_t kConditionIrredeemable = 3;
// Drift smaller than this is not a change (Lock, verification).
inline constexpr float kValueTolerance = 0.5f;

// Menu order, best first. Irredeemable (last) is the condition, not a score band.
enum class Tier : int { Professional = 0, Hardened, Violent, Psycho, Irredeemable };
inline constexpr int kTierCount = 5;

inline constexpr std::array<const char*, kTierCount> kTierNames = {{
    "Professional", "Hardened", "Violent", "Psycho", "Irredeemable",
}};

// The value set for each score tier (the middle of its band; Professional sits at 0).
inline constexpr std::array<float, 4> kTierValues = {{0.0f, -26.0f, -56.0f, -85.0f}};
// _GET_STORY_CHARACTER_TEMPERAMENT_LEVEL result for each score tier.
inline constexpr std::array<int32_t, 4> kTierLevels = {{7, 5, 4, 2}};

// Character picker rows: 0 = current protagonist, 1 = Jason, 2 = Lucia.
inline constexpr std::array<const char*, 3> kCharacterChoices = {{"Current Protagonist", "Jason", "Lucia"}};

[[nodiscard]] constexpr bool is_valid_tier(int tier) noexcept {
    return tier >= 0 && tier < kTierCount;
}

[[nodiscard]] constexpr const char* tier_name(int tier) noexcept {
    return is_valid_tier(tier) ? kTierNames[static_cast<std::size_t>(tier)] : "Unknown";
}

// PersChar info hash (player_jason / player_lucia) -> temperament key; 0 when not a protagonist.
[[nodiscard]] constexpr uint32_t key_for_perschar(uint32_t perschar_hash) noexcept {
    if (perschar_hash == 0x072B3FF4u) return kKeyJason; // joaat32("player_jason")
    if (perschar_hash == 0xD058819Fu) return kKeyLucia; // joaat32("player_lucia")
    return 0u;
}

// Picker index -> key. Index 0 follows the current protagonist's PersChar hash.
[[nodiscard]] constexpr uint32_t key_for_choice(int choice, uint32_t current_perschar_hash) noexcept {
    if (choice == 1) return kKeyJason;
    if (choice == 2) return kKeyLucia;
    return key_for_perschar(current_perschar_hash);
}

[[nodiscard]] constexpr const char* name_for_key(uint32_t key) noexcept {
    if (key == kKeyJason) return "Jason";
    if (key == kKeyLucia) return "Lucia";
    return "";
}

[[nodiscard]] inline float clamp_value(float v) noexcept {
    if (!std::isfinite(v)) return 0.0f;
    return v < kMinValue ? kMinValue : (v > kMaxValue ? kMaxValue : v);
}

[[nodiscard]] constexpr float tier_value(int tier) noexcept {
    return (tier >= 0 && tier < 4) ? kTierValues[static_cast<std::size_t>(tier)] : kTierValues[3];
}

// Score band -> tier (Professional above -11, Hardened above -41, Violent above -71, else Psycho).
[[nodiscard]] inline int tier_from_value(float value) noexcept {
    if (!std::isfinite(value)) return -1;
    if (value > -11.0f) return static_cast<int>(Tier::Professional);
    if (value > -41.0f) return static_cast<int>(Tier::Hardened);
    if (value > -71.0f) return static_cast<int>(Tier::Violent);
    return static_cast<int>(Tier::Psycho);
}

// The tier the game reports: the condition first, then the level, then the score band.
[[nodiscard]] inline int tier_from_game(int32_t level, int32_t condition, float value) noexcept {
    if (condition == kConditionIrredeemable) return static_cast<int>(Tier::Irredeemable);
    for (std::size_t i = 0; i < kTierLevels.size(); ++i) {
        if (kTierLevels[i] == level) return static_cast<int>(i);
    }
    return tier_from_value(value);
}

// Whole-number delta for _ADD_STORY_CHARACTER_TEMPERAMENT_DELTA (int amount), bounded by the score range.
[[nodiscard]] inline int32_t value_delta(float current, float target) noexcept {
    const float d = clamp_value(target) - clamp_value(current);
    const float span = kMaxValue - kMinValue;
    const float bounded = d < -span ? -span : (d > span ? span : d);
    return static_cast<int32_t>(std::lround(bounded));
}

struct ApplyPlan {
    bool valid = false;
    bool set_condition = false;   // _SET_STORY_CHARACTER_TEMPERAMENT_CONDITION(key, condition) first
    int32_t condition = kConditionNone;
    int32_t delta = 0;            // _ADD_STORY_CHARACTER_TEMPERAMENT_DELTA amount (0 = skip)
    float target_value = 0.0f;    // score expected afterwards
};

// Plans a move from the character's current score/condition to a menu tier.
[[nodiscard]] inline ApplyPlan plan_apply(float current_value, int32_t current_condition, int target_tier) noexcept {
    ApplyPlan plan{};
    if (!is_valid_tier(target_tier) || !std::isfinite(current_value)) {
        return plan;
    }
    plan.valid = true;
    if (target_tier == static_cast<int>(Tier::Irredeemable)) {
        plan.set_condition = (current_condition != kConditionIrredeemable);
        plan.condition = kConditionIrredeemable;
        plan.target_value = clamp_value(current_value);
        return plan;
    }
    // Irredeemable (or any other condition) has to go before a score tier shows.
    plan.set_condition = (current_condition != kConditionNone);
    plan.condition = kConditionNone;
    plan.target_value = tier_value(target_tier);
    plan.delta = value_delta(current_value, plan.target_value);
    return plan;
}

// Lock: what to put back when the game moved the score or condition away from the locked ones.
[[nodiscard]] inline ApplyPlan plan_relock(float current_value, int32_t current_condition,
                                           float lock_value, int32_t lock_condition) noexcept {
    ApplyPlan plan{};
    if (!std::isfinite(current_value) || !std::isfinite(lock_value)) {
        return plan;
    }
    plan.valid = true;
    plan.set_condition = (current_condition != lock_condition);
    plan.condition = lock_condition;
    plan.target_value = clamp_value(lock_value);
    if (std::fabs(clamp_value(current_value) - plan.target_value) >= kValueTolerance) {
        plan.delta = value_delta(current_value, plan.target_value);
    }
    return plan;
}

[[nodiscard]] constexpr bool plan_has_work(const ApplyPlan& plan) noexcept {
    return plan.valid && (plan.set_condition || plan.delta != 0);
}

// After a delta: true when the score did not move at all (so the direct value setter should finish the job).
[[nodiscard]] inline bool delta_had_no_effect(float before, float after, float target) noexcept {
    if (!std::isfinite(before) || !std::isfinite(after) || !std::isfinite(target)) return false;
    return std::fabs(after - before) < kValueTolerance && std::fabs(after - target) >= kValueTolerance;
}

// "Hardened (-25)" for the status rows.
[[nodiscard]] inline std::string status_text(int tier, float value) {
    if (!std::isfinite(value)) return "?";
    char buf[48]{};
    std::snprintf(buf, sizeof(buf), "%s (%.0f)", tier_name(tier), static_cast<double>(value));
    return buf;
}

} // namespace vise_menu::criminal_profile
