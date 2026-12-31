#pragma once

#include <algorithm>
#include <array>
#include <cstdint>

namespace vise_menu::attributes {

// Verified 1.0.2.1 ePedAttribute indices used by ATTRIBUTE natives and
// PLAYER::_GET_CHARACTER_STAT_VALUE / _SET_CHARACTER_STAT_VALUE.
inline constexpr int32_t kAttrWeight = 14;
inline constexpr int32_t kAttrMuscle = 29;
inline constexpr int32_t kAttrMaxHealth = 30;
inline constexpr int32_t kAttrMaxStamina = 31;
inline constexpr int32_t kAttrMaxRank = 1000;

struct AttributeDef {
    int32_t index;
    int32_t min_rank;
    int32_t max_rank;
};

inline constexpr std::array<AttributeDef, 4> kVerifiedAttributes = {{
    {kAttrMaxHealth, 1, kAttrMaxRank},
    {kAttrMaxStamina, 1, kAttrMaxRank},
    {kAttrMuscle, 0, 100},
    {kAttrWeight, 0, 100},
}};

[[nodiscard]] constexpr const AttributeDef* find_attribute(int32_t index) noexcept {
    for (const auto& attr : kVerifiedAttributes) {
        if (attr.index == index) return &attr;
    }
    return nullptr;
}

[[nodiscard]] constexpr int32_t clamp_rank(int32_t index, int32_t rank) noexcept {
    const auto* attr = find_attribute(index);
    return attr ? std::clamp(rank, attr->min_rank, attr->max_rank) : -1;
}

} // namespace vise_menu::attributes
