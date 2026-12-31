#pragma once

#include <vise.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>

namespace vise_menu {

inline constexpr double kMaxCarrySmoothDt = 0.1;
inline constexpr float  kCarrySmoothRate  = 18.0f;

[[nodiscard]] inline bool is_finite_vec3(vise::Vec3 v) noexcept {
    return std::isfinite(v.x) && std::isfinite(v.y) && std::isfinite(v.z);
}

[[nodiscard]] inline double sanitize_carry_dt(double dt) noexcept {
    return std::isfinite(dt) ? std::clamp(dt, 0.0, kMaxCarrySmoothDt) : 0.0;
}

// Advances smoothed carry hold position toward target_pos using sanitized dt.
// Returns true iff hold_pos is finite and safe to pass to SET_ENTITY_COORDS_NO_OFFSET.
[[nodiscard]] inline bool step_carry_hold_position(vise::Vec3& hold_pos,
                                                   bool& has_pos,
                                                   vise::Vec3 target_pos,
                                                   double dt) noexcept {
    if (!is_finite_vec3(target_pos)) {
        return false;
    }
    const double safe_dt = sanitize_carry_dt(dt);
    const float clamped_dt = static_cast<float>(safe_dt);
    if (!has_pos || !is_finite_vec3(hold_pos) || clamped_dt <= 0.0f) {
        hold_pos = target_pos;
        has_pos = true;
        return is_finite_vec3(hold_pos);
    }
    const float alpha = 1.0f - std::exp(-kCarrySmoothRate * clamped_dt);
    if (!std::isfinite(alpha)) {
        hold_pos = target_pos;
        has_pos = true;
        return is_finite_vec3(hold_pos);
    }
    const vise::Vec3 next_pos{
        hold_pos.x + (target_pos.x - hold_pos.x) * alpha,
        hold_pos.y + (target_pos.y - hold_pos.y) * alpha,
        hold_pos.z + (target_pos.z - hold_pos.z) * alpha,
    };
    if (!is_finite_vec3(next_pos)) {
        hold_pos = target_pos;
        has_pos = true;
        return is_finite_vec3(hold_pos);
    }
    hold_pos = next_pos;
    has_pos = true;
    return true;
}

// What to do with the ped PLAYER::_CHANGE_PLAYER_TO_PED just swapped away from.
// The story protagonist is parked so a later restore can bring them back.
// Every other replaced player ped is a temporary morph and must be deleted.
enum class ReplacedPedAction : std::uint8_t {
    None = 0,
    ParkStoryProtagonist,
    DeleteMorphedPed,
};

[[nodiscard]] inline ReplacedPedAction classify_replaced_player_ped(
    bool old_valid,
    bool same_as_new_player,
    bool is_preserved_story) noexcept {
    if (!old_valid || same_as_new_player) {
        return ReplacedPedAction::None;
    }
    if (is_preserved_story) {
        return ReplacedPedAction::ParkStoryProtagonist;
    }
    return ReplacedPedAction::DeleteMorphedPed;
}

// Cold script-task token scans walk up to 200k records. One script tick may
// only consume this many 64-record batches; the cursor resumes next tick.
inline constexpr std::uint32_t kScriptTokenScanBatchesPerCall = 24u;

struct TokenCacheEntry {
    std::uintptr_t prog = 0u;
    std::uintptr_t tab = 0u;
    std::uint32_t  range_count = 0u;
    std::uint64_t  hash = 0u;
    std::uint32_t  token = 0u;
};

template <std::size_t Capacity = 16u>
class ScriptTaskTokenCache {
public:
    static_assert(Capacity > 0u, "ScriptTaskTokenCache capacity must be positive");

    [[nodiscard]] std::uint32_t lookup(std::uintptr_t prog,
                                       std::uintptr_t tab,
                                       std::uint32_t range_count,
                                       std::uint64_t type_hash) const noexcept {
        if (prog == 0u || tab == 0u || range_count == 0u || type_hash == 0u) {
            return 0u;
        }
        for (const auto& c : entries_) {
            if (c.prog == prog &&
                c.tab == tab &&
                c.range_count == range_count &&
                c.hash == type_hash &&
                c.token != 0u) {
                return c.token;
            }
        }
        return 0u;
    }

    void insert(std::uintptr_t prog,
                std::uintptr_t tab,
                std::uint32_t range_count,
                std::uint64_t type_hash,
                std::uint32_t token) noexcept {
        if (prog == 0u || tab == 0u || range_count == 0u || type_hash == 0u || token == 0u) {
            return;
        }
        for (auto& c : entries_) {
            if (c.prog == prog && c.hash == type_hash) {
                c = TokenCacheEntry{prog, tab, range_count, type_hash, token};
                return;
            }
        }
        entries_[next_slot_] = TokenCacheEntry{prog, tab, range_count, type_hash, token};
        next_slot_ = (next_slot_ + 1u) % entries_.size();
    }

    void clear() noexcept {
        entries_.fill(TokenCacheEntry{});
        next_slot_ = 0u;
    }

private:
    std::array<TokenCacheEntry, Capacity> entries_{};
    std::size_t next_slot_ = 0u;
};

} // namespace vise_menu
