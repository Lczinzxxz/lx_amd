#pragma once

// Portable decisions for the World Chaos menu. No game calls: the trainer
// applies natives only when one of these plans says the feature is on, or a
// one-shot restore is still owed. Defaults are all off.

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>

namespace vise_menu::chaos_logic {

inline constexpr double kSweepIntervalSec = 0.75;
inline constexpr double kMaxTickStepSec = 0.25;
inline constexpr int kMaxDriversPerSweep = 8;
inline constexpr int kMaxWeaponPedsPerSweep = 6;
// VI_GIVE_ITEM_TO_PED_ASYNC's count argument is item quantity (copies), NOT reserve ammo.
inline constexpr int kChaosGiveItemCount = 1;
inline constexpr int kNearbyReadCap = 24;
inline constexpr int kMaxTracked = 32;

inline constexpr float kSpeedMin = 1.0f;
inline constexpr float kSpeedMax = 3.0f;
inline constexpr float kSpeedOffEpsilon = 0.001f;
inline constexpr float kCalmCruiseMps = 12.0f;
inline constexpr float kBaseCruiseMps = 15.0f;
inline constexpr float kRageCruiseMps = 32.0f;
inline constexpr float kMaxCruiseMps = 45.0f;
inline constexpr float kCalmAggressiveness = 0.5f;
inline constexpr float kCalmAbility = 0.5f;
inline constexpr float kRageRating = 1.0f;

// Default ambient wander mask from the 1.0.2.1 drive-style bits:
// 0 stop-for-cars, 1 stop-for-peds, 7 stop-at-lights, 14, 20 change-lanes.
inline constexpr uint32_t kDefaultDriveStyle = 0x00104083u;
// Same mask with the three stop bits cleared, plus bit 9 (into oncoming
// traffic) and bit 19 (short-cut links).
inline constexpr uint32_t kAggressiveDriveStyle = 0x00184200u;

inline constexpr int kCombatAbilityProfessional = 2;
inline constexpr int kCombatAbilityPoor = 0;
inline constexpr int kAttrAlwaysFight = 7;
inline constexpr uint32_t kStoryPopulation = 7u;

inline constexpr int kCopScaleMax = 3;
inline constexpr int kWantedFloorMax = 6;

enum TouchFlag : uint8_t {
    TouchDriver = 1u,
    TouchCombat = 2u,
    TouchGranted = 4u,
    TouchArmed = 8u,
    TouchAmbush = 16u,
    TouchChase = 32u,
    TouchAmmoPending = 64u,
};

// Max ticks to wait for async weapon delivery + reserve/clip ammo top-up per chaos-armed ped.
inline constexpr uint8_t kMaxAmmoPendingTicks = 90u;
// CPedECS_C20+0x3B1 bit 0 for WEAPON::SET_PED_DROPS_WEAPONS_WHEN_DEAD(ped, 1, blockWhenDead).
inline constexpr int32_t kDropFlagBlockWhenDead = 1;

// Verified 1.0.2.1 relationship groups and the empty-hands weapon key.
inline constexpr uint32_t kRelPlayer = 0x6F0783F5u;
inline constexpr uint32_t kRelCop = 0xA49E591Cu;
inline constexpr uint32_t kRelMilitary = 0xAD7B8C13u;
inline constexpr uint32_t kRelLaw = 0x11CA4541u;
inline constexpr uint32_t kRelCompanion = 0x880E50D5u;
inline constexpr uint32_t kRelNone = 0x252FF97Du;
inline constexpr uint32_t kUnarmedWeapon = 0xA2719263u;

// Verified 1.0.2.1 ePedScriptConfigFlags used while a long arm is in hand.
inline constexpr int32_t kFlagOpenDoorArmIk = 13;
inline constexpr int32_t kFlagAllowEntryInterrupt = 44;

inline constexpr int kAttrAlwaysFlee = 8;
inline constexpr int kAttrFleeInVehicle = 65;

inline constexpr int kSpeedPresetCount = 4;
inline constexpr int kAmbushMax = 3;
inline constexpr int kDispatchMax = 4;
inline constexpr int kAmbushCombatMs = 12000;

// WEAPON::GET_BEST_PED_WEAPON, WEAPON::_IS_WEAPON_A_LONGARM,
// PED::IS_PED_HUMAN, PED::IS_PED_IN_COMBAT,
// TASK::TASK_COMBAT_PED, PLAYER::SET_DISPATCH_COPS_FOR_PLAYER.
// NOTE: 0x74A4D9418BADF123 (misidentified upstream as PED::SET_PED_ENABLE_WEAPON_BLOCKING)
// writes byte [CPedECS_C4B + 0x15FC] which forces bullet flag bit 0x1 (blank shots) when true;
// NEVER call it.
inline constexpr uint64_t kGetBestPedWeapon = 0x7477751D7B7C1671ULL;
inline constexpr uint64_t kIsWeaponLongarm = 0xDCA728E5A6798C28ULL;
inline constexpr uint64_t kIsPedHuman = 0x566D8862467FF9E2ULL;
inline constexpr uint64_t kIsPedInCombat = 0x9959D871B7A60E03ULL;
inline constexpr uint64_t kTaskCombatPed = 0xF8453B7B0E991B7BULL;
inline constexpr uint64_t kSetDispatchCops = 0x7042B9CCAD69C9ECULL;

struct Config {
    bool rage_drivers = false;
    bool rage_when_damaged = false;
    bool random_weapons = false;
    bool arm_nearby = false;
    float traffic_speed_mult = 1.0f;
    int gang_ambush = 0;
    bool longarm_bypass = false;
    int wanted_floor = 0;
    int starting_wanted = 0;
    int cop_scale = 0;
    int dispatch_rate = 0;
};

struct TouchSlot {
    uint64_t lo = 0u;
    uint64_t hi = 0u;
    uint8_t flags = 0u;
    uint32_t weapon_key = 0u;
    uint8_t ammo_retries = 0u;
    bool ammo_requested = false;
    bool clip_requested = false;
};

struct WantedMemory {
    bool latched = false;
    int remembered = 0;
    int forced = 0;
};

enum class WantedOp { None, Set };

struct WantedDecision {
    WantedOp op = WantedOp::None;
    int level = 0;
};

struct DriverTune {
    float aggressiveness = kCalmAggressiveness;
    float ability = kCalmAbility;
    float cruise_mps = kCalmCruiseMps;
    uint32_t style = kDefaultDriveStyle;
    bool surge = false;
};

struct CopScalePlan {
    bool apply = false;
    float difficulty = 0.0f;
    bool chase = false;
    bool response_flag = false;
    bool force_max = false;
};

struct DamagedRagePlan {
    bool apply = false;
    bool suppress_flee = false;
    DriverTune tune{};
};

struct DispatchPlan {
    bool apply = false;
    bool disable = false;
    float difficulty = 0.0f;
    bool chase = false;
    bool response_flag = false;
    bool force_max = false;
    bool dispatch = false;
    bool cops = false;
};

struct LongArmPlan {
    bool apply = false;
    bool open_door_ik = false;
    bool allow_entry_interrupt = false;
};

enum class AmmoTopUpStage : uint8_t {
    WaitForWeapon,
    CompleteNoAmmo,
    RequestReserve,
    WaitForReserve,
    SetClip,
    CompleteLoaded,
};

struct AmbushPlan {
    bool apply = false;
    int batch = 0;
    double interval_sec = 0.0;
    int combat_ms = 0;
};

struct ChaosWeapon {
    uint32_t key;
    int ammo;
};

// Guns and melee from the verified 1.0.2.1 weapon catalog. Launchers,
// thrown explosives, and tools are left out.
inline constexpr std::array<ChaosWeapon, 24> kChaosWeapons = {{
    {0x63701876u, 120}, {0x29EB8AE0u, 120}, {0xB46F4EFEu, 150}, {0x362C337Eu, 120},
    {0x5875B5DCu, 120}, {0x9FCAD864u, 120}, {0xA0F6D6A7u, 120}, {0x7F0243FEu, 120},
    {0x78F78BADu, 250}, {0x5EA6E528u, 250}, {0x3B209582u, 250}, {0x42A2194Au, 250},
    {0x9B877501u, 250}, {0x73C0E6BDu, 80},  {0xF238661Cu, 80},  {0x2E40179Cu, 80},
    {0xE33BF980u, 80},  {0xD20C3144u, 240}, {0x298D4E30u, 240}, {0xA13BCF8Eu, 240},
    {0x4969611Cu, 1},   {0xED6E6008u, 1},   {0x29E48687u, 1},   {0x3DEF9F33u, 1},
}};

inline constexpr std::array<const char*, 9> kSpeedToasts = {{
    "Traffic speed 1.00x", "Traffic speed 1.25x", "Traffic speed 1.50x",
    "Traffic speed 1.75x", "Traffic speed 2.00x", "Traffic speed 2.25x",
    "Traffic speed 2.50x", "Traffic speed 2.75x", "Traffic speed 3.00x",
}};

inline constexpr std::array<const char*, 7> kWantedToasts = {{
    "Wanted floor off",   "Wanted floor 1 star",  "Wanted floor 2 stars",
    "Wanted floor 3 stars", "Wanted floor 4 stars", "Wanted floor 5 stars",
    "Wanted floor 6 stars",
}};

inline constexpr std::array<const char*, 4> kCopToasts = {{
    "Cop response off", "Cop response steady", "Cop response heavy", "Cop response maximum",
}};

inline constexpr std::array<float, 3> kCopDifficulty = {{0.35f, 0.70f, 1.0f}};

inline constexpr std::array<float, kSpeedPresetCount> kSpeedPresets = {{1.0f, 1.5f, 2.0f, 2.5f}};

inline constexpr std::array<const char*, kSpeedPresetCount> kSpeedPresetLabels = {{
    "Normal (1.0x)", "Fast (1.5x)", "Reckless (2.0x)", "Highway Chaos (2.5x)",
}};

inline constexpr std::array<const char*, 4> kAmbushLabels = {{
    "Off", "Low", "Medium", "High",
}};

inline constexpr std::array<const char*, 4> kAmbushToasts = {{
    "Gang ambush off", "Gang ambush low", "Gang ambush medium", "Gang ambush high",
}};

inline constexpr std::array<double, 4> kAmbushIntervalSec = {{0.0, 6.0, 3.0, 1.5}};
inline constexpr std::array<int, 4> kAmbushBatch = {{0, 1, 2, 4}};

inline constexpr std::array<const char*, 7> kStartWantedLabels = {{
    "Off", "1 Star", "2 Stars", "3 Stars", "4 Stars", "5 Stars", "6 Stars",
}};

inline constexpr std::array<const char*, 7> kStartWantedToasts = {{
    "Starting wanted off",   "Starting wanted 1 star",  "Starting wanted 2 stars",
    "Starting wanted 3 stars", "Starting wanted 4 stars", "Starting wanted 5 stars",
    "Starting wanted 6 stars",
}};

inline constexpr std::array<const char*, 5> kDispatchLabels = {{
    "Normal", "Fast", "Instant", "Slow", "Disabled",
}};

inline constexpr std::array<const char*, 5> kDispatchToasts = {{
    "Dispatch rate normal", "Dispatch rate fast", "Dispatch rate instant",
    "Dispatch rate slow", "Dispatch rate disabled",
}};

class SweepTimer {
public:
    [[nodiscard]] bool step(bool active, double dt) noexcept {
        if (!active) {
            accum_ = 0.0;
            return false;
        }
        if (!(dt > 0.0)) {
            return false;
        }
        accum_ += (dt < kMaxTickStepSec) ? dt : kMaxTickStepSec;
        if (accum_ < kSweepIntervalSec) {
            return false;
        }
        accum_ = 0.0;
        return true;
    }

    void reset() noexcept { accum_ = 0.0; }

private:
    double accum_ = 0.0;
};

// Same step cap as SweepTimer, with a caller-supplied interval so gang
// ambushes stay sparse. Inactive or a non-positive interval does no work.
class IntervalTimer {
public:
    [[nodiscard]] bool step(bool active, double interval, double dt) noexcept {
        if (!active || !(interval > 0.0) || !std::isfinite(interval)) {
            accum_ = 0.0;
            return false;
        }
        if (!(dt > 0.0) || !std::isfinite(dt)) {
            return false;
        }
        accum_ += (dt < kMaxTickStepSec) ? dt : kMaxTickStepSec;
        if (accum_ < interval) {
            return false;
        }
        accum_ = 0.0;
        return true;
    }

    void reset() noexcept { accum_ = 0.0; }

private:
    double accum_ = 0.0;
};

struct Runtime {
    SweepTimer sweep{};
    SweepTimer cop_sweep{};
    bool sweep_armed = false;
    bool drive_armed = false;
    bool weapons_armed = false;
    bool cop_armed = false;
    int applied_cop_scale = 0;
    int last_incident = -1;
    bool chase_forced = false;
    bool response_forced = false;
    bool force_max_sent = false;
    bool dispatch_armed = false;
    int applied_dispatch = 0;
    int dispatch_incident = -1;
    bool dispatch_chase = false;
    bool dispatch_response = false;
    bool dispatch_force = false;
    bool arm_armed = false;
    bool ambush_armed = false;
    bool longarm_applied = false;
    uint64_t longarm_ped_lo = 0u;
    uint64_t longarm_ped_hi = 0u;
    bool saved_door_ik = false;
    bool saved_entry_interrupt = false;
    WantedMemory wanted{};
    SweepTimer dispatch_sweep{};
    IntervalTimer ambush_timer{};
    std::array<TouchSlot, kMaxTracked> touches{};

    [[nodiscard]] bool has_longarm_ped() const noexcept {
        return longarm_ped_lo != 0u || longarm_ped_hi != 0u;
    }

    [[nodiscard]] bool longarm_needs_swap_restore(uint64_t lo, uint64_t hi) const noexcept {
        return longarm_applied && has_longarm_ped() &&
               (longarm_ped_lo != lo || longarm_ped_hi != hi);
    }

    void record_longarm(uint64_t lo, uint64_t hi, bool door_ik, bool entry_interrupt) noexcept {
        longarm_applied = true;
        longarm_ped_lo = lo;
        longarm_ped_hi = hi;
        saved_door_ik = door_ik;
        saved_entry_interrupt = entry_interrupt;
    }

    void clear_longarm() noexcept {
        longarm_applied = false;
        longarm_ped_lo = 0u;
        longarm_ped_hi = 0u;
        saved_door_ik = false;
        saved_entry_interrupt = false;
    }

    [[nodiscard]] bool any_touch(uint8_t mask) const noexcept {
        for (const TouchSlot& slot : touches) {
            if ((slot.flags & mask) != 0u) {
                return true;
            }
        }
        return false;
    }

    [[nodiscard]] TouchSlot* find(uint64_t lo, uint64_t hi) noexcept {
        for (TouchSlot& slot : touches) {
            if (slot.flags != 0u && slot.lo == lo && slot.hi == hi) {
                return &slot;
            }
        }
        return nullptr;
    }

    [[nodiscard]] bool note(uint64_t lo, uint64_t hi, uint8_t flag) noexcept {
        if ((lo == 0u && hi == 0u) || flag == 0u) {
            return false;
        }
        if (TouchSlot* slot = find(lo, hi)) {
            slot->flags = static_cast<uint8_t>(slot->flags | flag);
            return true;
        }
        for (TouchSlot& slot : touches) {
            if (slot.flags == 0u) {
                slot = {};
                slot.lo = lo;
                slot.hi = hi;
                slot.flags = flag;
                return true;
            }
        }
        return false;
    }

    [[nodiscard]] bool arm_ammo_pending(uint64_t lo, uint64_t hi, uint32_t weapon_key,
                                        bool ammo_requested = false,
                                        bool clip_requested = false) noexcept {
        if (weapon_key == 0u || !note(lo, hi, TouchAmmoPending)) {
            return false;
        }
        if (TouchSlot* slot = find(lo, hi)) {
            slot->weapon_key = weapon_key;
            slot->ammo_retries = kMaxAmmoPendingTicks;
            slot->ammo_requested = ammo_requested;
            slot->clip_requested = clip_requested;
            return true;
        }
        return false;
    }

    void finish_ammo_pending(TouchSlot& slot) noexcept {
        slot.flags = static_cast<uint8_t>(slot.flags & static_cast<uint8_t>(~TouchAmmoPending));
        slot.weapon_key = 0u;
        slot.ammo_retries = 0u;
        slot.ammo_requested = false;
        slot.clip_requested = false;
        if (slot.flags == 0u) {
            slot = {};
        }
    }

    [[nodiscard]] bool step_ammo_pending_retry(TouchSlot& slot) noexcept {
        if ((slot.flags & TouchAmmoPending) == 0u) {
            return false;
        }
        if (slot.ammo_retries > 1u) {
            --slot.ammo_retries;
            return true;
        }
        finish_ammo_pending(slot);
        return false;
    }

    void clear_mask(uint8_t mask) noexcept {
        constexpr uint8_t kWeaponTouchMask =
            static_cast<uint8_t>(TouchCombat | TouchGranted | TouchArmed);
        const bool clears_weapon = (mask & kWeaponTouchMask) != 0u;
        for (TouchSlot& slot : touches) {
            slot.flags = static_cast<uint8_t>(slot.flags & static_cast<uint8_t>(~mask));
            if (clears_weapon && (slot.flags & kWeaponTouchMask) == 0u) {
                slot.flags = static_cast<uint8_t>(
                    slot.flags & static_cast<uint8_t>(~TouchAmmoPending));
                slot.weapon_key = 0u;
                slot.ammo_retries = 0u;
                slot.ammo_requested = false;
                slot.clip_requested = false;
            }
            if (slot.flags == 0u) {
                slot = {};
            }
        }
    }

    [[nodiscard]] bool busy() const noexcept {
        return wanted.latched || cop_armed || dispatch_armed || drive_armed || weapons_armed ||
               arm_armed || ambush_armed || longarm_applied || sweep_armed || any_touch(0xFFu);
    }

    void reset() noexcept { *this = {}; }
};

[[nodiscard]] inline float sanitize_speed(float mult) noexcept {
    if (!std::isfinite(mult)) {
        return kSpeedMin;
    }
    return std::clamp(mult, kSpeedMin, kSpeedMax);
}

[[nodiscard]] inline bool speed_active(float mult) noexcept {
    return sanitize_speed(mult) > (kSpeedMin + kSpeedOffEpsilon);
}

[[nodiscard]] inline int clamp_speed_preset(int preset) noexcept {
    return std::clamp(preset, 0, kSpeedPresetCount - 1);
}

[[nodiscard]] inline float speed_preset_value(int preset) noexcept {
    return kSpeedPresets[static_cast<std::size_t>(clamp_speed_preset(preset))];
}

[[nodiscard]] inline const char* speed_preset_label(int preset) noexcept {
    return kSpeedPresetLabels[static_cast<std::size_t>(clamp_speed_preset(preset))];
}

[[nodiscard]] inline int speed_preset_index(float mult) noexcept {
    const float snapped = sanitize_speed(mult);
    for (int i = 0; i < kSpeedPresetCount; ++i) {
        if (std::fabs(snapped - kSpeedPresets[static_cast<std::size_t>(i)]) <= kSpeedOffEpsilon) {
            return i;
        }
    }
    return 0;
}

[[nodiscard]] inline int clamp_ambush(int rate) noexcept {
    return std::clamp(rate, 0, kAmbushMax);
}

[[nodiscard]] inline int clamp_dispatch(int rate) noexcept {
    return std::clamp(rate, 0, kDispatchMax);
}

[[nodiscard]] inline Config sanitize(Config cfg) noexcept {
    cfg.traffic_speed_mult = sanitize_speed(cfg.traffic_speed_mult);
    cfg.gang_ambush = clamp_ambush(cfg.gang_ambush);
    cfg.wanted_floor = std::clamp(cfg.wanted_floor, 0, kWantedFloorMax);
    cfg.starting_wanted = std::clamp(cfg.starting_wanted, 0, kWantedFloorMax);
    cfg.cop_scale = std::clamp(cfg.cop_scale, 0, kCopScaleMax);
    cfg.dispatch_rate = clamp_dispatch(cfg.dispatch_rate);
    return cfg;
}

[[nodiscard]] inline bool is_idle(const Config& cfg) noexcept {
    const Config clean = sanitize(cfg);
    return !clean.rage_drivers && !clean.rage_when_damaged && !clean.random_weapons &&
           !clean.arm_nearby && !speed_active(clean.traffic_speed_mult) && clean.gang_ambush <= 0 &&
           !clean.longarm_bypass && clean.wanted_floor <= 0 && clean.starting_wanted <= 0 &&
           clean.cop_scale <= 0 && clean.dispatch_rate <= 0;
}

[[nodiscard]] inline bool wants_drive_scan(const Config& cfg) noexcept {
    const Config clean = sanitize(cfg);
    return clean.rage_drivers || clean.rage_when_damaged || speed_active(clean.traffic_speed_mult);
}

[[nodiscard]] inline bool wants_weapon_scan(const Config& cfg) noexcept {
    return sanitize(cfg).random_weapons;
}

[[nodiscard]] inline bool wants_arm_scan(const Config& cfg) noexcept {
    return sanitize(cfg).arm_nearby;
}

[[nodiscard]] inline bool wants_ambush(const Config& cfg) noexcept {
    return sanitize(cfg).gang_ambush > 0;
}

[[nodiscard]] inline bool wants_longarm(const Config& cfg) noexcept {
    return sanitize(cfg).longarm_bypass;
}

[[nodiscard]] inline bool wants_starting_wanted(const Config& cfg) noexcept {
    return sanitize(cfg).starting_wanted > 0;
}

[[nodiscard]] inline bool wants_dispatch(const Config& cfg) noexcept {
    return sanitize(cfg).dispatch_rate > 0;
}

[[nodiscard]] inline int active_feature_count(const Config& cfg) noexcept {
    const Config clean = sanitize(cfg);
    int count = 0;
    if (clean.rage_drivers) {
        ++count;
    }
    if (clean.rage_when_damaged) {
        ++count;
    }
    if (clean.random_weapons) {
        ++count;
    }
    if (clean.arm_nearby) {
        ++count;
    }
    if (speed_active(clean.traffic_speed_mult)) {
        ++count;
    }
    if (clean.gang_ambush > 0) {
        ++count;
    }
    if (clean.longarm_bypass) {
        ++count;
    }
    if (clean.wanted_floor > 0) {
        ++count;
    }
    if (clean.starting_wanted > 0) {
        ++count;
    }
    if (clean.cop_scale > 0) {
        ++count;
    }
    if (clean.dispatch_rate > 0) {
        ++count;
    }
    return count;
}

// How many chaos subsystems still owe a native this tick. Zero when every
// control is at its default and nothing previously touched still needs a restore.
[[nodiscard]] inline int native_work_units(const Config& cfg, const Runtime& rt) noexcept {
    if (is_idle(cfg) && !rt.busy()) {
        return 0;
    }
    const Config clean = sanitize(cfg);
    int count = 0;
    if (clean.rage_drivers || clean.rage_when_damaged || speed_active(clean.traffic_speed_mult) ||
        rt.drive_armed) {
        ++count;
    }
    if (clean.random_weapons || rt.weapons_armed) {
        ++count;
    }
    if (clean.arm_nearby || rt.arm_armed) {
        ++count;
    }
    if (clean.gang_ambush > 0 || rt.ambush_armed) {
        ++count;
    }
    if (clean.longarm_bypass || rt.longarm_applied) {
        ++count;
    }
    if (clean.wanted_floor > 0 || rt.wanted.latched) {
        ++count;
    }
    if (clean.starting_wanted > 0) {
        ++count;
    }
    if (clean.cop_scale > 0 || rt.cop_armed) {
        ++count;
    }
    if (clean.dispatch_rate > 0 || rt.dispatch_armed) {
        ++count;
    }
    if (rt.sweep_armed || rt.any_touch(0xFFu)) {
        ++count;
    }
    return count;
}

[[nodiscard]] inline const char* speed_toast(float mult) noexcept {
    const float snapped = sanitize_speed(mult);
    int idx = static_cast<int>(std::lround((static_cast<double>(snapped) - 1.0) / 0.25));
    idx = std::clamp(idx, 0, static_cast<int>(kSpeedToasts.size()) - 1);
    return kSpeedToasts[static_cast<std::size_t>(idx)];
}

[[nodiscard]] inline const char* wanted_toast(int floor) noexcept {
    const int clamped = std::clamp(floor, 0, kWantedFloorMax);
    return kWantedToasts[static_cast<std::size_t>(clamped)];
}

[[nodiscard]] inline const char* cop_toast(int scale) noexcept {
    const int clamped = std::clamp(scale, 0, kCopScaleMax);
    return kCopToasts[static_cast<std::size_t>(clamped)];
}

[[nodiscard]] inline const char* ambush_label(int rate) noexcept {
    return kAmbushLabels[static_cast<std::size_t>(clamp_ambush(rate))];
}

[[nodiscard]] inline const char* ambush_toast(int rate) noexcept {
    return kAmbushToasts[static_cast<std::size_t>(clamp_ambush(rate))];
}

[[nodiscard]] inline const char* start_wanted_label(int floor) noexcept {
    const int clamped = std::clamp(floor, 0, kWantedFloorMax);
    return kStartWantedLabels[static_cast<std::size_t>(clamped)];
}

[[nodiscard]] inline const char* start_wanted_toast(int floor) noexcept {
    const int clamped = std::clamp(floor, 0, kWantedFloorMax);
    return kStartWantedToasts[static_cast<std::size_t>(clamped)];
}

[[nodiscard]] inline const char* dispatch_label(int rate) noexcept {
    return kDispatchLabels[static_cast<std::size_t>(clamp_dispatch(rate))];
}

[[nodiscard]] inline const char* dispatch_toast(int rate) noexcept {
    return kDispatchToasts[static_cast<std::size_t>(clamp_dispatch(rate))];
}

[[nodiscard]] inline WantedDecision decide_wanted(int floor, bool never_wanted, bool ped_alive,
                                                   int current, WantedMemory& mem) noexcept {
    floor = std::clamp(floor, 0, kWantedFloorMax);
    current = std::clamp(current, 0, kWantedFloorMax);
    WantedDecision decision{};
    if (never_wanted || !ped_alive) {
        if (mem.latched && (never_wanted || floor <= 0)) {
            mem = {};
        }
        return decision;
    }
    if (floor <= 0) {
        if (mem.latched && current == mem.forced) {
            decision.op = WantedOp::Set;
            decision.level = std::clamp(mem.remembered, 0, kWantedFloorMax);
        }
        mem = {};
        return decision;
    }
    if (current < floor) {
        if (!mem.latched) {
            mem.remembered = current;
            mem.latched = true;
        }
        mem.forced = floor;
        decision.op = WantedOp::Set;
        decision.level = floor;
    }
    return decision;
}

[[nodiscard]] inline DriverTune tune_driver(bool rage, bool damaged, float speed_mult) noexcept {
    const float mult = sanitize_speed(speed_mult);
    const bool fast = speed_active(mult);
    DriverTune tune{};
    tune.ability = rage ? kRageRating : kCalmAbility;
    if (rage) {
        tune.aggressiveness = kRageRating;
    } else if (fast) {
        tune.aggressiveness = std::clamp((mult - 1.0f) * 0.5f, 0.0f, 1.0f);
    }
    float cruise = kBaseCruiseMps * (fast ? mult : 1.0f);
    if (rage) {
        cruise = std::max(cruise, kRageCruiseMps);
    }
    tune.cruise_mps = std::clamp(cruise, kCalmCruiseMps, kMaxCruiseMps);
    tune.style = rage ? kAggressiveDriveStyle : kDefaultDriveStyle;
    tune.surge = rage && damaged;
    return tune;
}

[[nodiscard]] inline DriverTune calm_driver() noexcept {
    return {};
}

[[nodiscard]] inline CopScalePlan plan_cop_scale(int scale) noexcept {
    CopScalePlan plan{};
    const int clamped = std::clamp(scale, 0, kCopScaleMax);
    if (clamped <= 0) {
        return plan;
    }
    plan.apply = true;
    plan.difficulty = kCopDifficulty[static_cast<std::size_t>(clamped - 1)];
    plan.chase = clamped >= 2;
    plan.response_flag = clamped >= 3;
    plan.force_max = clamped >= 3;
    return plan;
}

[[nodiscard]] inline bool skip_ambient_driver(bool is_player, bool dead, uint32_t population,
                                              bool player_vehicle) noexcept {
    return is_player || dead || population == kStoryPopulation || player_vehicle;
}

[[nodiscard]] inline bool skip_ambient_ped(bool is_player, bool dead, uint32_t population,
                                           bool in_vehicle) noexcept {
    return is_player || dead || population == kStoryPopulation || in_vehicle;
}

[[nodiscard]] inline const ChaosWeapon& pick_weapon(uint64_t handle_lo) noexcept {
    const std::size_t index = static_cast<std::size_t>(handle_lo % kChaosWeapons.size());
    return kChaosWeapons[index];
}

[[nodiscard]] inline int chaos_weapon_fallback_ammo(uint32_t weapon_key) noexcept {
    for (const ChaosWeapon& weapon : kChaosWeapons) {
        if (weapon.key == weapon_key) {
            return weapon.ammo;
        }
    }
    return 120;
}

[[nodiscard]] inline AmmoTopUpStage decide_ammo_top_up(
    bool owned, uint32_t ammo_type, int32_t reserve, int32_t target_reserve,
    bool ammo_requested, bool has_guid, int32_t clip_max, int32_t clip_loaded) noexcept {
    if (!owned) {
        return AmmoTopUpStage::WaitForWeapon;
    }
    if (ammo_type == 0u) {
        return AmmoTopUpStage::CompleteNoAmmo;
    }
    if (reserve <= 0 || (reserve < target_reserve && !ammo_requested)) {
        return ammo_requested ? AmmoTopUpStage::WaitForReserve : AmmoTopUpStage::RequestReserve;
    }
    if (clip_max <= 0) {
        return AmmoTopUpStage::CompleteLoaded;
    }
    const int32_t want_clip = std::min(clip_max, reserve);
    if (has_guid && clip_loaded >= want_clip) {
        return AmmoTopUpStage::CompleteLoaded;
    }
    return AmmoTopUpStage::SetClip;
}

[[nodiscard]] inline bool damaged_vehicle(int health, int max_health) noexcept {
    return max_health > 0 && health < max_health;
}

// Minimum starting stars. A clean player (0) stays clean. The first star, or
// any wanted level still under the floor, jumps to the floor. A higher level
// is left alone so later crimes can keep climbing.
[[nodiscard]] inline WantedDecision decide_starting_wanted(int floor, int current) noexcept {
    floor = std::clamp(floor, 0, kWantedFloorMax);
    current = std::clamp(current, 0, kWantedFloorMax);
    WantedDecision decision{};
    if (floor <= 0 || current <= 0 || current >= floor) {
        return decision;
    }
    decision.op = WantedOp::Set;
    decision.level = floor;
    return decision;
}

[[nodiscard]] inline DamagedRagePlan plan_damaged_rage(bool enabled, bool damaged,
                                                       float speed_mult) noexcept {
    DamagedRagePlan plan{};
    if (!enabled || !damaged) {
        return plan;
    }
    plan.apply = true;
    plan.suppress_flee = true;
    plan.tune = tune_driver(true, true, speed_mult);
    return plan;
}

[[nodiscard]] inline bool weapon_is_unarmed(uint32_t weapon) noexcept {
    return weapon == 0u || weapon == kUnarmedWeapon;
}

// Skip peds that already received a weapon from chaos sweeps or already carry a firearm.
[[nodiscard]] inline bool chaos_ped_already_armed(uint8_t touch_flags, uint32_t best_weapon) noexcept {
    return ((touch_flags & static_cast<uint8_t>(TouchGranted | TouchArmed)) != 0u) ||
           !weapon_is_unarmed(best_weapon);
}

[[nodiscard]] inline AmbushPlan plan_ambush(int rate) noexcept {
    AmbushPlan plan{};
    const int clamped = clamp_ambush(rate);
    if (clamped <= 0) {
        return plan;
    }
    plan.apply = true;
    plan.batch = kAmbushBatch[static_cast<std::size_t>(clamped)];
    plan.interval_sec = kAmbushIntervalSec[static_cast<std::size_t>(clamped)];
    plan.combat_ms = kAmbushCombatMs;
    return plan;
}

[[nodiscard]] inline bool ambush_candidate(bool is_player, bool dead, uint32_t population,
                                           uint32_t relation, uint32_t player_relation,
                                           bool in_combat, bool armed) noexcept {
    if (is_player || dead || population == kStoryPopulation) {
        return false;
    }
    if (relation == kRelPlayer || relation == kRelCompanion) {
        return false;
    }
    if (player_relation != 0u && relation == player_relation) {
        return false;
    }
    if (relation == kRelCop || relation == kRelMilitary || relation == kRelLaw) {
        return true;
    }
    if (in_combat) {
        return true;
    }
    return armed && relation != 0u && relation != kRelNone;
}

[[nodiscard]] inline DispatchPlan plan_dispatch(int rate) noexcept {
    DispatchPlan plan{};
    switch (clamp_dispatch(rate)) {
        case 1: // Fast
            plan.apply = true;
            plan.difficulty = 0.75f;
            plan.chase = true;
            plan.dispatch = true;
            plan.cops = true;
            break;
        case 2: // Instant
            plan.apply = true;
            plan.difficulty = 1.0f;
            plan.chase = true;
            plan.response_flag = true;
            plan.force_max = true;
            plan.dispatch = true;
            plan.cops = true;
            break;
        case 3: // Slow
            plan.apply = true;
            plan.difficulty = 0.20f;
            plan.dispatch = true;
            plan.cops = true;
            break;
        case 4: // Disabled
            plan.apply = true;
            plan.disable = true;
            break;
        default:
            break;
    }
    return plan;
}

[[nodiscard]] inline LongArmPlan plan_longarm(bool enabled, bool holding_longarm) noexcept {
    LongArmPlan plan{};
    if (!enabled || !holding_longarm) {
        return plan;
    }
    plan.apply = true;
    plan.open_door_ik = true;
    plan.allow_entry_interrupt = true;
    return plan;
}

static_assert(kAggressiveDriveStyle == 0x00184200u);
static_assert((kDefaultDriveStyle & 0x83u) == 0x83u);
static_assert((kAggressiveDriveStyle & 0x83u) == 0u);
static_assert((kAggressiveDriveStyle & 0x200u) == 0x200u);
static_assert((kAggressiveDriveStyle & 0x80000u) == 0x80000u);
static_assert(kChaosWeapons.size() == 24u);
static_assert(kChaosGiveItemCount == 1);
static_assert(kMaxAmmoPendingTicks == 90u);
static_assert(kDropFlagBlockWhenDead == 1);
static_assert(kSpeedPresets.size() == 4u);
static_assert(kAmbushBatch[1] == 1 && kAmbushBatch[3] == 4);
static_assert(kFlagOpenDoorArmIk == 13 && kFlagAllowEntryInterrupt == 44);
static_assert(kUnarmedWeapon == 0xA2719263u);
static_assert(kGetBestPedWeapon == 0x7477751D7B7C1671ULL);
static_assert(kIsWeaponLongarm == 0xDCA728E5A6798C28ULL);
static_assert(kTaskCombatPed == 0xF8453B7B0E991B7BULL);
static_assert(kSetDispatchCops == 0x7042B9CCAD69C9ECULL);

} // namespace vise_menu::chaos_logic
