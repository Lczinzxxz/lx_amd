#pragma once

#include "natives.hpp"
#include "ped_attributes.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <optional>
#include <string>
#include <vector>

namespace vise_menu::stats {

// Verified VI Xbox Series 1.0.2.1 core stat bounds & defaults.
inline constexpr int32_t kDefaultMaxHealth           = 200;
inline constexpr int32_t kMinMaxHealth               = 100;
inline constexpr int32_t kMaxMaxHealth               = 2000;
inline constexpr float   kMinHealthRechargeMult      = 0.0f;
inline constexpr float   kMaxHealthRechargeMult      = 10.0f;
inline constexpr float   kMinHealthRechargePct       = 0.0f;
inline constexpr float   kMaxHealthRechargePct       = 1.0f;
inline constexpr float   kMinStaminaDepletionMult    = 0.0f;
inline constexpr float   kMaxStaminaDepletionMult    = 2.0f;
inline constexpr float   kMinStaminaRechargeMult     = 0.5f;
inline constexpr float   kMaxStaminaRechargeMult     = 10.0f;
inline constexpr int32_t kFocusAbilitySlot           = 0;
inline constexpr int32_t kArmourZoneCount            = 6;
inline constexpr float   kFocusChargeStep            = 100.0f;

// Verified 1.0.2.1 ePedAttribute core indices (queried/written via
// ATTRIBUTE::GET_ATTRIBUTE_RANK 0xD6FBF21F5B371DC1,
// ATTRIBUTE::SET_ATTRIBUTE_BASE_RANK 0xA2B82B1AA25ED1FD,
// ATTRIBUTE::_SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT 0x89BDC75BE9528797).
struct CoreAttributeDef {
    int32_t index;
    const char* name;
    const char* description;
};

inline constexpr std::array<CoreAttributeDef, 4> kCoreAttributes = {{
    {attributes::kAttrMaxHealth, "Max Health Rank (Attr 30)", "Live protagonist maximum health attribute rank (1-1000)."},
    {attributes::kAttrMaxStamina, "Max Stamina Rank (Attr 31)", "Live protagonist maximum stamina attribute rank (1-1000)."},
    {attributes::kAttrMuscle, "Muscle Rank (Attr 29)", "Live protagonist muscle presentation rank (0-100)."},
    {attributes::kAttrWeight, "Weight Rank (Attr 14)", "Live protagonist weight presentation rank (0-100)."},
}};

// Pure value sanitizers (NaN/Inf/range safe).
[[nodiscard]] constexpr int32_t sanitize_max_health(int32_t value) noexcept {
    return std::clamp(value, kMinMaxHealth, kMaxMaxHealth);
}

[[nodiscard]] inline float sanitize_health_recharge_mult(float value) noexcept {
    if (!std::isfinite(value)) {
        return 1.0f;
    }
    return std::clamp(value, kMinHealthRechargeMult, kMaxHealthRechargeMult);
}

[[nodiscard]] inline float sanitize_health_recharge_pct(float value) noexcept {
    if (!std::isfinite(value)) {
        return 1.0f;
    }
    return std::clamp(value, kMinHealthRechargePct, kMaxHealthRechargePct);
}

[[nodiscard]] inline float sanitize_stamina_depletion_mult(float value) noexcept {
    if (!std::isfinite(value)) {
        return 1.0f;
    }
    return std::clamp(value, kMinStaminaDepletionMult, kMaxStaminaDepletionMult);
}

[[nodiscard]] inline float sanitize_stamina_recharge_mult(float value) noexcept {
    if (!std::isfinite(value)) {
        return 1.0f;
    }
    return std::clamp(value, kMinStaminaRechargeMult, kMaxStaminaRechargeMult);
}

[[nodiscard]] inline float sanitize_focus_meter(float value) noexcept {
    if (!std::isfinite(value) || value < 0.0f) {
        return 0.0f;
    }
    return std::clamp(value, 0.0f, 100.0f);
}

struct CorePedEdits {
    vise::NativeHandle ped{};
    // Track successful Core Stats writes per ped, independently of the sampled ranks.
    std::array<std::optional<int32_t>, kCoreAttributes.size()> modified_ranks{};
    int32_t original_max_health = 0;
    int32_t last_max_health = 0;
};

struct CoreStatsState {
    int32_t max_health = kDefaultMaxHealth;
    float health_recharge_mult = 1.0f;
    float max_health_recharge_pct = 1.0f;
    float stamina_depletion_mult = 1.0f;
    float stamina_recharge_mult = 1.0f;
    bool health_boost_active = false;
    bool stamina_boost_active = false;
    bool focus_boost_active = false;
    bool infinite_breath_flag = false;
    bool modified_any = false;
    std::array<int32_t, kCoreAttributes.size()> attr_ranks = {{0, 0, 0, 0}};
    std::vector<CorePedEdits> ped_edits;
};

struct CoreStatsSnapshot {
    bool valid = false;
    int32_t health = 0;
    int32_t max_health = kDefaultMaxHealth;
    float stamina = 0.0f;
    float max_stamina = 0.0f;
    float total_armour = 0.0f;
    float breath_remaining = 0.0f;
    bool focus_enabled = false;
    bool focus_active = false;
    float focus_meter = 0.0f;
    std::array<int32_t, kCoreAttributes.size()> attr_ranks = {{0, 0, 0, 0}};
};

enum class CoreStatsPreset {
    RefillAll,
    MaxOut,
    CombatReady,
    RestoreDefaults,
};

struct CoreRefillReport {
    int32_t health = 0;
    int32_t max_health = 0;
    float total_armour = 0.0f;
    bool focus_refilled = false;
};

[[nodiscard]] inline CoreStatsSnapshot sample_core_stats(const natives::Invoker& inv,
                                                         vise::NativeHandle ped) noexcept {
    CoreStatsSnapshot snap{};
    if (!inv.ready() || !ped.valid()) {
        return snap;
    }
    snap.valid = true;
    snap.health = inv.call<int32_t>(natives::hash::GET_ENTITY_HEALTH, ped);
    const int32_t max_hp = inv.call<int32_t>(natives::hash::GET_PED_MAX_HEALTH, ped);
    snap.max_health = (max_hp > 0) ? max_hp : kDefaultMaxHealth;

    const float stam = inv.call<float>(natives::hash::GET_PED_STAMINA, ped);
    const float max_stam = inv.call<float>(natives::hash::GET_PED_MAX_STAMINA, ped);
    snap.stamina = (std::isfinite(stam) && stam > 0.0f) ? stam : 0.0f;
    snap.max_stamina = (std::isfinite(max_stam) && max_stam > 0.0f) ? max_stam : 0.0f;

    const float arm = inv.call<float>(natives::hash::GET_PED_TOTAL_ARMOUR, ped);
    snap.total_armour = (std::isfinite(arm) && arm > 0.0f) ? arm : 0.0f;

    const float breath = inv.call<float>(natives::hash::GET_PED_UNDERWATER_BREATH_REMAINING, ped);
    snap.breath_remaining = (std::isfinite(breath) && breath > 0.0f) ? breath : 0.0f;

    snap.focus_enabled = inv.call<bool>(natives::hash::IS_SPECIAL_ABILITY_ENABLED, ped, kFocusAbilitySlot);
    if (snap.focus_enabled) {
        snap.focus_active = inv.call<bool>(natives::hash::IS_SPECIAL_ABILITY_ACTIVE, ped, kFocusAbilitySlot);
        const float fm = inv.call<float>(natives::hash::GET_PLAYER_SPECIAL_ABILITY_METER, ped, kFocusAbilitySlot);
        snap.focus_meter = (std::isfinite(fm) && fm > 0.0f) ? fm : 0.0f;
    }

    for (std::size_t i = 0u; i < kCoreAttributes.size(); ++i) {
        const int32_t r = inv.call<int32_t>(natives::hash::GET_ATTRIBUTE_RANK, ped, kCoreAttributes[i].index);
        snap.attr_ranks[i] = attributes::clamp_rank(kCoreAttributes[i].index, r);
    }
    return snap;
}

// Charges Focus iteratively because 1.0.2.1 caps each individual charge delta.
inline bool refill_focus_meter(const natives::Invoker& inv, vise::NativeHandle ped) noexcept {
    if (!inv.ready() || !ped.valid()) {
        return false;
    }
    if (!inv.call<bool>(natives::hash::IS_SPECIAL_ABILITY_ENABLED, ped, kFocusAbilitySlot)) {
        return false;
    }
    float prev = inv.call<float>(natives::hash::GET_PLAYER_SPECIAL_ABILITY_METER, ped, kFocusAbilitySlot);
    if (!std::isfinite(prev)) {
        prev = 0.0f;
    }
    for (int step = 0; step < 8; ++step) {
        inv.call<void>(natives::hash::CHANGE_PED_SPECIAL_ABILITY_METER, ped, kFocusAbilitySlot,
                       kFocusChargeStep, true, false);
        const float cur = inv.call<float>(natives::hash::GET_PLAYER_SPECIAL_ABILITY_METER, ped, kFocusAbilitySlot);
        if (!std::isfinite(cur) || cur <= prev + 0.01f) {
            break;
        }
        prev = cur;
    }
    return true;
}

inline float refill_armour_zones(const natives::Invoker& inv, vise::NativeHandle ped) noexcept {
    if (!inv.ready() || !ped.valid()) {
        return 0.0f;
    }
    bool any_zone = false;
    for (int32_t zone = 0; zone < kArmourZoneCount; ++zone) {
        const float max_a = inv.call<float>(natives::hash::GET_PED_MAX_ARMOUR_BODY_PART, ped, zone);
        if (std::isfinite(max_a) && max_a > 0.0f) {
            inv.call<void>(natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART, ped, max_a, zone, false);
            any_zone = true;
        }
    }
    if (!any_zone) {
        for (int32_t zone = 0; zone < kArmourZoneCount; ++zone) {
            inv.call<void>(natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART, ped, 100.0f, zone, false);
        }
    }
    const float total = inv.call<float>(natives::hash::GET_PED_TOTAL_ARMOUR, ped);
    return (std::isfinite(total) && total > 0.0f) ? total : 0.0f;
}

inline CoreRefillReport refill_all_cores(const natives::Invoker& inv, vise::NativeHandle ped) noexcept {
    CoreRefillReport rep{};
    if (!inv.ready() || !ped.valid()) {
        return rep;
    }
    int32_t max_hp = inv.call<int32_t>(natives::hash::GET_PED_MAX_HEALTH, ped);
    if (max_hp < kDefaultMaxHealth) {
        max_hp = kDefaultMaxHealth;
    }
    inv.call<void>(natives::hash::SET_ENTITY_HEALTH, ped, max_hp, vise::NativeHandle{}, false, false);
    inv.call<void>(natives::hash::RESTORE_PED_STAMINA, ped, 1.0f);
    inv.call<void>(natives::hash::REFILL_BREATH, true, 100.0f);
    rep.total_armour = refill_armour_zones(inv, ped);
    rep.focus_refilled = refill_focus_meter(inv, ped);
    rep.health = max_hp;
    rep.max_health = max_hp;
    return rep;
}

inline CorePedEdits& ped_edits_for(CoreStatsState& state, vise::NativeHandle ped) {
    for (auto& edits : state.ped_edits) {
        if (edits.ped == ped) return edits;
    }
    return state.ped_edits.emplace_back(CorePedEdits{ped});
}

inline bool apply_max_health(const natives::Invoker& inv,
                             vise::NativeHandle ped,
                             CoreStatsState& state,
                             int32_t requested_max_hp,
                             bool also_heal = true) {
    if (!inv.ready() || !ped.valid()) {
        return false;
    }
    const int32_t clamped = sanitize_max_health(requested_max_hp);
    const int32_t original = inv.call<int32_t>(natives::hash::GET_PED_MAX_HEALTH, ped);
    if (original <= 0) return false;
    if (original != clamped) {
        vise::NativeCall call{};
        call.push_handle(ped);
        call.push_i32(clamped);
        if (!inv.call_raw(natives::hash::SET_PED_MAX_HEALTH, call)) return false;
        auto& edits = ped_edits_for(state, ped);
        if (edits.original_max_health == 0 || original != edits.last_max_health) {
            edits.original_max_health = original;
        }
        edits.last_max_health = clamped;
    }
    state.max_health = clamped;
    if (also_heal) {
        inv.call<void>(natives::hash::SET_ENTITY_HEALTH, ped, clamped, vise::NativeHandle{}, false, false);
    }
    return true;
}

inline void apply_health_recharge_tuning(const natives::Invoker& inv,
                                         vise::NativeHandle ped,
                                         float recharge_mult,
                                         float max_recharge_pct) noexcept {
    if (!inv.ready() || !ped.valid()) {
        return;
    }
    inv.call<void>(natives::hash::SET_HEALTH_RECHARGE_MULTIPLIER, ped,
                   sanitize_health_recharge_mult(recharge_mult));
    inv.call<void>(natives::hash::SET_MAX_HEALTH_RECHARGE_PERCENT, ped,
                   sanitize_health_recharge_pct(max_recharge_pct));
}

inline void apply_stamina_tuning(const natives::Invoker& inv,
                                 vise::NativeHandle ped,
                                 float depletion_mult,
                                 float recharge_mult) noexcept {
    if (!inv.ready() || !ped.valid()) {
        return;
    }
    inv.call<void>(natives::hash::SET_STAMINA_DEPLETION_MULT, ped,
                   sanitize_stamina_depletion_mult(depletion_mult));
    inv.call<void>(natives::hash::SET_STAMINA_RECHARGE_MULT, ped,
                   sanitize_stamina_recharge_mult(recharge_mult));
}

inline void apply_core_boosts(const natives::Invoker& inv,
                              vise::NativeHandle ped,
                              bool health_boost,
                              bool stamina_boost,
                              bool focus_boost) noexcept {
    if (!inv.ready() || !ped.valid()) {
        return;
    }
    inv.call<void>(natives::hash::SET_PLAYER_HEALTH_BOOST_ACTIVE, ped, health_boost, false);
    inv.call<void>(natives::hash::SET_PLAYER_STAMINA_BOOST_ACTIVE, ped, stamina_boost, false);
    inv.call<void>(natives::hash::SET_PLAYER_SPECIAL_ABILITY_BOOST_ACTIVE, ped, focus_boost, false);
}

[[nodiscard]] inline std::optional<int32_t> read_core_attribute_rank(const natives::Invoker& inv,
                                                                    vise::NativeHandle ped,
                                                                    int32_t index) noexcept {
    vise::NativeCall call{};
    call.push_handle(ped);
    call.push_i32(index);
    if (!inv.call_raw(natives::hash::GET_ATTRIBUTE_RANK, call) || call.ctx.return_count == 0u) {
        return std::nullopt;
    }
    return call.return_i32();
}

inline bool set_core_attribute_rank(const natives::Invoker& inv,
                                    vise::NativeHandle ped,
                                    CoreStatsState& state,
                                    int32_t attr_index,
                                    int32_t rank) {
    if (!inv.ready() || !ped.valid()) {
        return false;
    }
    const auto it = std::find_if(kCoreAttributes.begin(), kCoreAttributes.end(),
                                [attr_index](const auto& attr) { return attr.index == attr_index; });
    if (it == kCoreAttributes.end()) return false;
    const auto slot = static_cast<std::size_t>(it - kCoreAttributes.begin());
    const int32_t clamped = attributes::clamp_rank(attr_index, rank);
    const auto current_rank = read_core_attribute_rank(inv, ped, attr_index);
    if (!current_rank) return false;
    if (*current_rank != clamped) {
        vise::NativeCall write{};
        write.push_handle(ped);
        write.push_i32(attr_index);
        write.push_i32(clamped);
        if (!inv.call_raw(natives::hash::SET_ATTRIBUTE_BASE_RANK, write)) return false;
        ped_edits_for(state, ped).modified_ranks[slot] = clamped;
    }
    state.attr_ranks[slot] = clamped;
    return true;
}

inline void restore_core_ped_edits(const natives::Invoker& inv,
                                   vise::NativeHandle active_ped,
                                   CoreStatsState& state) noexcept {
    if (!inv.ready()) return;
    for (auto& edits : state.ped_edits) {
        if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, edits.ped)) continue;
        if (edits.original_max_health > 0) {
            const int32_t current = inv.call<int32_t>(natives::hash::GET_PED_MAX_HEALTH, edits.ped);
            if (current > 0 && current != edits.last_max_health) {
                edits.original_max_health = 0;
            } else if (current == edits.last_max_health) {
                vise::NativeCall call{};
                call.push_handle(edits.ped);
                call.push_i32(edits.original_max_health);
                if (inv.call_raw(natives::hash::SET_PED_MAX_HEALTH, call)) {
                    edits.original_max_health = 0;
                }
            }
        }
        for (std::size_t i = 0; i < kCoreAttributes.size(); ++i) {
            if (!edits.modified_ranks[i]) continue;
            const int32_t index = kCoreAttributes[i].index;
            const auto current_rank = read_core_attribute_rank(inv, edits.ped, index);
            if (!current_rank) continue;
            // Fitness edits and normal story progression can supersede a Core Stats edit.
            if (*current_rank != *edits.modified_ranks[i]) {
                edits.modified_ranks[i].reset();
                continue;
            }
            vise::NativeCall call{};
            call.push_handle(edits.ped);
            call.push_i32(index);
            if (inv.call_raw(natives::hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT, call)) {
                edits.modified_ranks[i].reset();
                if (edits.ped == active_ped) {
                    state.attr_ranks[i] = attributes::clamp_rank(index,
                        inv.call<int32_t>(natives::hash::GET_ATTRIBUTE_RANK, edits.ped, index));
                }
            }
        }
    }
    std::erase_if(state.ped_edits, [](const CorePedEdits& edits) {
        return edits.original_max_health == 0 &&
               std::none_of(edits.modified_ranks.begin(), edits.modified_ranks.end(),
                            [](const auto& modified) { return modified.has_value(); });
    });
}

inline void restore_core_stats_on_unload(const natives::Invoker& inv,
                                         vise::NativeHandle ped,
                                         CoreStatsState& state) noexcept {
    restore_core_ped_edits(inv, ped, state);
    if (!state.modified_any || !inv.ready() || !ped.valid()) {
        return;
    }
    if (state.health_boost_active) {
        inv.call<void>(natives::hash::SET_PLAYER_HEALTH_BOOST_ACTIVE, ped, false, false);
    }
    if (state.stamina_boost_active) {
        inv.call<void>(natives::hash::SET_PLAYER_STAMINA_BOOST_ACTIVE, ped, false, false);
    }
    if (state.focus_boost_active) {
        inv.call<void>(natives::hash::SET_PLAYER_SPECIAL_ABILITY_BOOST_ACTIVE, ped, false, false);
    }
    if (state.infinite_breath_flag) {
        inv.call<void>(natives::hash::PLAYER_SET_INFINITE_BREATH, static_cast<int32_t>(0), false);
    }
    if (std::fabs(state.health_recharge_mult - 1.0f) > 0.01f ||
        std::fabs(state.max_health_recharge_pct - 1.0f) > 0.01f) {
        inv.call<void>(natives::hash::RESET_HEALTH_RECHARGE_FOR_PED, ped);
    }
    if (std::fabs(state.stamina_depletion_mult - 1.0f) > 0.01f) {
        inv.call<void>(natives::hash::SET_STAMINA_DEPLETION_MULT, ped, 1.0f);
    }
    if (std::fabs(state.stamina_recharge_mult - 1.0f) > 0.01f) {
        inv.call<void>(natives::hash::SET_STAMINA_RECHARGE_MULT, ped, 1.0f);
    }
}

inline void restore_core_stats_defaults(const natives::Invoker& inv,
                                        vise::NativeHandle ped,
                                        CoreStatsState& state) noexcept {
    restore_core_stats_on_unload(inv, ped, state);
    state.max_health = kDefaultMaxHealth;
    state.health_recharge_mult = 1.0f;
    state.max_health_recharge_pct = 1.0f;
    state.stamina_depletion_mult = 1.0f;
    state.stamina_recharge_mult = 1.0f;
    state.health_boost_active = false;
    state.stamina_boost_active = false;
    state.focus_boost_active = false;
    state.infinite_breath_flag = false;
    state.modified_any = false;
}

[[nodiscard]] inline std::string format_core_summary(const CoreStatsSnapshot& snap) {
    if (!snap.valid) {
        return "Waiting for ped";
    }
    char buf[96]{};
    std::snprintf(buf, sizeof(buf), "HP %d/%d | ARM %.0f",
                  snap.health, snap.max_health, static_cast<double>(snap.total_armour));
    return buf;
}

} // namespace vise_menu::stats
