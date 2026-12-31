#include "world_chaos_logic.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <string_view>

namespace {

int g_failures = 0;

void check(bool cond, const char* expr, int line) {
    if (!cond) {
        std::fprintf(stderr, "[FAIL] menu_portable_unit_tests.cpp:%d: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check(static_cast<bool>(expr), #expr, __LINE__)

using namespace vise_menu::chaos_logic;

void test_defaults_do_no_work() {
    const Config defaults{};
    Runtime runtime{};
    CHECK(is_idle(defaults));
    CHECK(active_feature_count(defaults) == 0);
    CHECK(native_work_units(defaults, runtime) == 0);
    CHECK(!wants_drive_scan(defaults));
    CHECK(!wants_weapon_scan(defaults));
    CHECK(!wants_arm_scan(defaults));
    CHECK(!wants_ambush(defaults));
    CHECK(!wants_longarm(defaults));
    CHECK(!wants_starting_wanted(defaults));
    CHECK(!wants_dispatch(defaults));
    CHECK(!defaults.rage_when_damaged);
    CHECK(!defaults.arm_nearby);
    CHECK(!defaults.longarm_bypass);
    CHECK(defaults.gang_ambush == 0);
    CHECK(defaults.starting_wanted == 0);
    CHECK(defaults.dispatch_rate == 0);
    CHECK(defaults.traffic_speed_mult == 1.0f);
    CHECK(!runtime.busy());

    IntervalTimer gate;
    CHECK(!gate.step(false, 6.0, 10.0));
    CHECK(!gate.step(true, 0.0, 10.0));
    CHECK(!gate.step(true, 6.0, 0.0));
    CHECK(!gate.step(true, 6.0, std::numeric_limits<double>::quiet_NaN()));
    for (int i = 0; i < 23; ++i) {
        CHECK(!gate.step(true, 6.0, 0.25));
    }
    CHECK(gate.step(true, 6.0, 0.25));
    CHECK(!gate.step(false, 6.0, 10.0));
    CHECK(!gate.step(true, 6.0, 0.25));
}

void test_each_feature_arms_work() {
    Runtime runtime{};
    Config cfg{};

    cfg.rage_when_damaged = true;
    CHECK(!is_idle(cfg));
    CHECK(wants_drive_scan(cfg));
    CHECK(!wants_weapon_scan(cfg));
    CHECK(active_feature_count(cfg) == 1);
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    cfg.arm_nearby = true;
    CHECK(wants_arm_scan(cfg));
    CHECK(!wants_drive_scan(cfg));
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    cfg.traffic_speed_mult = speed_preset_value(2);
    CHECK(speed_active(cfg.traffic_speed_mult));
    CHECK(wants_drive_scan(cfg));
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    cfg.gang_ambush = 2;
    CHECK(wants_ambush(cfg));
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    cfg.longarm_bypass = true;
    CHECK(wants_longarm(cfg));
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    cfg.starting_wanted = 3;
    CHECK(wants_starting_wanted(cfg));
    CHECK(!is_idle(cfg));
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    cfg.dispatch_rate = 1;
    CHECK(wants_dispatch(cfg));
    CHECK(native_work_units(cfg, runtime) == 1);

    cfg = {};
    CHECK(native_work_units(cfg, runtime) == 0);
    CHECK(runtime.note(1u, 2u, TouchChase));
    CHECK(runtime.busy());
    CHECK(native_work_units(cfg, runtime) > 0);
    runtime.reset();
    CHECK(native_work_units(cfg, runtime) == 0);
}

void test_presets_and_clamps() {
    Config wild{};
    wild.traffic_speed_mult = std::numeric_limits<float>::quiet_NaN();
    wild.gang_ambush = -8;
    wild.starting_wanted = 40;
    wild.dispatch_rate = 99;
    wild.wanted_floor = -3;
    wild.cop_scale = 12;
    const Config clean = sanitize(wild);
    CHECK(clean.traffic_speed_mult == 1.0f);
    CHECK(clean.gang_ambush == 0);
    CHECK(clean.starting_wanted == 6);
    CHECK(clean.dispatch_rate == kDispatchMax);
    CHECK(clean.wanted_floor == 0);
    CHECK(clean.cop_scale == kCopScaleMax);
    CHECK(is_idle(Config{}));

    CHECK(speed_preset_value(-1) == 1.0f);
    CHECK(speed_preset_value(0) == 1.0f);
    CHECK(speed_preset_value(1) == 1.5f);
    CHECK(speed_preset_value(2) == 2.0f);
    CHECK(speed_preset_value(3) == 2.5f);
    CHECK(speed_preset_value(9) == 2.5f);
    CHECK(!speed_active(speed_preset_value(0)));
    CHECK(speed_active(speed_preset_value(1)));
    CHECK(speed_preset_index(1.0f) == 0);
    CHECK(speed_preset_index(1.5f) == 1);
    CHECK(speed_preset_index(2.0f) == 2);
    CHECK(speed_preset_index(2.5f) == 3);
    CHECK(speed_preset_index(1.75f) == 0);
    CHECK(std::string_view(speed_preset_label(0)) == "Normal (1.0x)");
    CHECK(std::string_view(speed_preset_label(1)) == "Fast (1.5x)");
    CHECK(std::string_view(speed_preset_label(2)) == "Reckless (2.0x)");
    CHECK(std::string_view(speed_preset_label(3)) == "Highway Chaos (2.5x)");

    CHECK(std::string_view(ambush_label(0)) == "Off");
    CHECK(std::string_view(ambush_label(1)) == "Low");
    CHECK(std::string_view(ambush_label(2)) == "Medium");
    CHECK(std::string_view(ambush_label(3)) == "High");
    CHECK(std::string_view(ambush_toast(3)) == "Gang ambush high");
    const AmbushPlan off = plan_ambush(0);
    CHECK(!off.apply);
    CHECK(off.batch == 0);
    const AmbushPlan low = plan_ambush(1);
    CHECK(low.apply && low.batch == 1 && low.interval_sec == 6.0);
    const AmbushPlan mid = plan_ambush(2);
    CHECK(mid.batch == 2 && mid.interval_sec == 3.0);
    const AmbushPlan high = plan_ambush(9);
    CHECK(high.batch == 4 && high.interval_sec == 1.5 && high.combat_ms == kAmbushCombatMs);

    CHECK(std::string_view(dispatch_label(0)) == "Normal");
    CHECK(std::string_view(dispatch_label(1)) == "Fast");
    CHECK(std::string_view(dispatch_label(2)) == "Instant");
    CHECK(std::string_view(dispatch_label(3)) == "Slow");
    CHECK(std::string_view(dispatch_label(4)) == "Disabled");
    CHECK(std::string_view(dispatch_toast(4)) == "Dispatch rate disabled");
    const DispatchPlan normal = plan_dispatch(0);
    CHECK(!normal.apply);
    const DispatchPlan fast = plan_dispatch(1);
    CHECK(fast.apply && fast.chase && fast.dispatch && fast.cops && !fast.force_max);
    CHECK(fast.difficulty == 0.75f);
    const DispatchPlan instant = plan_dispatch(2);
    CHECK(instant.force_max && instant.response_flag && instant.difficulty == 1.0f);
    const DispatchPlan slow = plan_dispatch(3);
    CHECK(slow.apply && slow.dispatch && !slow.chase && slow.difficulty == 0.20f);
    const DispatchPlan disabled = plan_dispatch(-4);
    CHECK(!disabled.apply);
    const DispatchPlan stopped = plan_dispatch(4);
    CHECK(stopped.apply && stopped.disable && !stopped.dispatch && !stopped.cops);
    const DispatchPlan clamped = plan_dispatch(80);
    CHECK(clamped.disable);

    CHECK(std::string_view(start_wanted_label(0)) == "Off");
    CHECK(std::string_view(start_wanted_label(1)) == "1 Star");
    CHECK(std::string_view(start_wanted_label(6)) == "6 Stars");
    CHECK(std::string_view(start_wanted_toast(4)) == "Starting wanted 4 stars");
}

void test_starting_wanted_transitions() {
    const WantedDecision clean = decide_starting_wanted(4, 0);
    CHECK(clean.op == WantedOp::None);
    CHECK(clean.level == 0);

    const WantedDecision jumped = decide_starting_wanted(4, 1);
    CHECK(jumped.op == WantedOp::Set);
    CHECK(jumped.level == 4);

    const WantedDecision held = decide_starting_wanted(4, 4);
    CHECK(held.op == WantedOp::None);

    const WantedDecision higher = decide_starting_wanted(4, 6);
    CHECK(higher.op == WantedOp::None);

    const WantedDecision back_to_clean = decide_starting_wanted(4, 0);
    CHECK(back_to_clean.op == WantedOp::None);

    const WantedDecision under = decide_starting_wanted(5, 2);
    CHECK(under.op == WantedOp::Set);
    CHECK(under.level == 5);

    const WantedDecision disabled = decide_starting_wanted(0, 3);
    CHECK(disabled.op == WantedOp::None);

    const WantedDecision clamped = decide_starting_wanted(9, 1);
    CHECK(clamped.op == WantedOp::Set);
    CHECK(clamped.level == 6);

    const WantedDecision negative = decide_starting_wanted(-2, 1);
    CHECK(negative.op == WantedOp::None);
}

void test_rage_arm_and_ambush_plans() {
    const DamagedRagePlan idle = plan_damaged_rage(false, true, 2.0f);
    CHECK(!idle.apply);
    const DamagedRagePlan intact = plan_damaged_rage(true, false, 2.0f);
    CHECK(!intact.apply);
    const DamagedRagePlan hot = plan_damaged_rage(true, true, 1.0f);
    CHECK(hot.apply);
    CHECK(hot.suppress_flee);
    CHECK(hot.tune.aggressiveness == kRageRating);
    CHECK(hot.tune.style == kAggressiveDriveStyle);
    CHECK(hot.tune.cruise_mps == kRageCruiseMps);
    CHECK(hot.tune.surge);

    CHECK(weapon_is_unarmed(0u));
    CHECK(weapon_is_unarmed(kUnarmedWeapon));
    CHECK(!weapon_is_unarmed(kChaosWeapons[0].key));

    CHECK(!ambush_candidate(true, false, 1u, kRelCop, 0u, false, true));
    CHECK(!ambush_candidate(false, true, 1u, kRelCop, 0u, false, true));
    CHECK(!ambush_candidate(false, false, kStoryPopulation, kRelCop, 0u, true, true));
    CHECK(!ambush_candidate(false, false, 1u, kRelPlayer, kRelPlayer, false, true));
    CHECK(!ambush_candidate(false, false, 1u, kRelCompanion, 0u, false, true));
    CHECK(!ambush_candidate(false, false, 1u, 0xABCDu, 0xABCDu, false, true));
    CHECK(ambush_candidate(false, false, 1u, kRelCop, kRelPlayer, false, false));
    CHECK(ambush_candidate(false, false, 1u, kRelMilitary, 0u, false, false));
    CHECK(ambush_candidate(false, false, 1u, kRelLaw, 0u, false, false));
    CHECK(ambush_candidate(false, false, 1u, 0x1111u, kRelPlayer, true, false));
    CHECK(ambush_candidate(false, false, 1u, 0x2222u, kRelPlayer, false, true));
    CHECK(!ambush_candidate(false, false, 1u, 0x2222u, kRelPlayer, false, false));
    CHECK(!ambush_candidate(false, false, 1u, kRelNone, kRelPlayer, false, true));

    const LongArmPlan bypass_off = plan_longarm(false, true);
    CHECK(!bypass_off.apply);
    const LongArmPlan holstered = plan_longarm(true, false);
    CHECK(!holstered.apply);
    const LongArmPlan held = plan_longarm(true, true);
    CHECK(held.apply);
    CHECK(held.open_door_ik);
    CHECK(held.allow_entry_interrupt);

    CHECK(kGetBestPedWeapon == 0x7477751D7B7C1671ULL);
    CHECK(kIsWeaponLongarm == 0xDCA728E5A6798C28ULL);
    CHECK(kIsPedHuman == 0x566D8862467FF9E2ULL);
    CHECK(kIsPedInCombat == 0x9959D871B7A60E03ULL);
    CHECK(kTaskCombatPed == 0xF8453B7B0E991B7BULL);
    CHECK(kSetDispatchCops == 0x7042B9CCAD69C9ECULL);
    CHECK(kFlagOpenDoorArmIk == 13);
    CHECK(kFlagAllowEntryInterrupt == 44);
    CHECK(kDropFlagBlockWhenDead == 1);
    CHECK(kMaxAmmoPendingTicks == 90u);
}

void test_longarm_ped_swap_and_ammo_pending_state() {
    Runtime rt{};
    CHECK(!rt.longarm_applied);
    CHECK(!rt.has_longarm_ped());
    CHECK(!rt.longarm_needs_swap_restore(0xAAA1u, 1u));

    // Apply long-arm flags on Jason (ped A)
    rt.record_longarm(0xAAA1u, 1u, false, true);
    CHECK(rt.longarm_applied);
    CHECK(rt.has_longarm_ped());
    CHECK(rt.longarm_ped_lo == 0xAAA1u && rt.longarm_ped_hi == 1u);
    CHECK(!rt.saved_door_ik && rt.saved_entry_interrupt);
    CHECK(rt.busy());
    CHECK(!rt.longarm_needs_swap_restore(0xAAA1u, 1u));
    // Character swap Jason -> Lucia (ped B) must trigger restore on Jason first
    CHECK(rt.longarm_needs_swap_restore(0xBBB2u, 2u));
    rt.clear_longarm();
    CHECK(!rt.longarm_applied);
    CHECK(!rt.has_longarm_ped());
    CHECK(!rt.busy());

    // Ammo top-up stage state machine
    const uint32_t pistol_key = kChaosWeapons[0].key;
    const uint32_t ammo_hash = 0x12345678u;
    CHECK(chaos_weapon_fallback_ammo(pistol_key) == 120);
    CHECK(chaos_weapon_fallback_ammo(0xDEADBEEFu) == 120);
    CHECK(decide_ammo_top_up(false, ammo_hash, 0, 120, false, false, 15, 0) ==
          AmmoTopUpStage::WaitForWeapon);
    CHECK(decide_ammo_top_up(true, 0u, 0, 1, false, false, 0, 0) ==
          AmmoTopUpStage::CompleteNoAmmo);
    CHECK(decide_ammo_top_up(true, ammo_hash, 0, 120, false, true, 15, 0) ==
          AmmoTopUpStage::RequestReserve);
    CHECK(decide_ammo_top_up(true, ammo_hash, 0, 120, true, true, 15, 0) ==
          AmmoTopUpStage::WaitForReserve);
    CHECK(decide_ammo_top_up(true, ammo_hash, 30, 120, false, true, 15, 0) ==
          AmmoTopUpStage::RequestReserve);
    CHECK(decide_ammo_top_up(true, ammo_hash, 120, 120, true, true, 15, 0) ==
          AmmoTopUpStage::SetClip);
    CHECK(decide_ammo_top_up(true, ammo_hash, 120, 120, true, false, 15, 0) ==
          AmmoTopUpStage::SetClip);
    CHECK(decide_ammo_top_up(true, ammo_hash, 120, 120, true, true, 15, 15) ==
          AmmoTopUpStage::CompleteLoaded);
    CHECK(decide_ammo_top_up(true, ammo_hash, 10, 120, true, true, 15, 10) ==
          AmmoTopUpStage::CompleteLoaded);
    CHECK(decide_ammo_top_up(true, ammo_hash, 120, 120, true, true, 0, 0) ==
          AmmoTopUpStage::CompleteLoaded);

    // TouchAmmoPending lifecycle & mask interactions
    CHECK(rt.note(0x55u, 0x1u, static_cast<uint8_t>(TouchCombat | TouchGranted)));
    CHECK(rt.arm_ammo_pending(0x55u, 0x1u, pistol_key));
    CHECK(rt.any_touch(TouchAmmoPending));
    TouchSlot* slot = rt.find(0x55u, 0x1u);
    CHECK(slot != nullptr && slot->weapon_key == pistol_key);
    CHECK(slot->ammo_retries == kMaxAmmoPendingTicks);
    CHECK(!slot->ammo_requested && !slot->clip_requested);

    // Clearing an unrelated driver mask must preserve TouchAmmoPending
    CHECK(rt.note(0x55u, 0x1u, TouchDriver));
    rt.clear_mask(TouchDriver);
    CHECK(rt.any_touch(TouchAmmoPending));

    // When both Random Weapons and Arm Nearby own a ped, clearing weapons preserves TouchAmmoPending
    CHECK(rt.note(0x55u, 0x1u, TouchArmed));
    rt.clear_mask(static_cast<uint8_t>(TouchCombat | TouchGranted));
    CHECK(rt.any_touch(TouchArmed));
    CHECK(rt.any_touch(TouchAmmoPending));

    // Clearing TouchArmed when no weapon flags remain also clears TouchAmmoPending
    rt.clear_mask(TouchArmed);
    CHECK(!rt.any_touch(TouchAmmoPending));
    CHECK(rt.find(0x55u, 0x1u) == nullptr);

    // Retry countdown clears TouchAmmoPending when exhausted while keeping TouchGranted
    CHECK(rt.note(0x66u, 0x2u, TouchGranted));
    CHECK(rt.arm_ammo_pending(0x66u, 0x2u, pistol_key));
    slot = rt.find(0x66u, 0x2u);
    CHECK(slot != nullptr);
    for (uint8_t i = 1u; i < kMaxAmmoPendingTicks; ++i) {
        CHECK(rt.step_ammo_pending_retry(*slot));
    }
    CHECK(!rt.step_ammo_pending_retry(*slot));
    CHECK(!rt.any_touch(TouchAmmoPending));
    CHECK(rt.any_touch(TouchGranted));
    CHECK(slot->weapon_key == 0u && slot->ammo_retries == 0u);
}

} // namespace

int main() {
    test_defaults_do_no_work();
    test_each_feature_arms_work();
    test_presets_and_clamps();
    test_starting_wanted_transitions();
    test_rage_arm_and_ambush_plans();
    test_longarm_ped_swap_and_ammo_pending_state();
    if (g_failures != 0) {
        std::fprintf(stderr, "vise_menu_portable_unit_tests: %d failure(s)\n", g_failures);
        return EXIT_FAILURE;
    }
    std::printf("vise_menu_portable_unit_tests: PASS\n");
    return EXIT_SUCCESS;
}
