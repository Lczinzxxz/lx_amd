#include "../../scarlett_image.hpp"
#include "addon_index.hpp"
#include "hid_gamepad.hpp"
#include "vehicle_spawn_timing.hpp"
#include "carry_spawner_logic.hpp"
#include "cash_amount_logic.hpp"
#include "criminal_profile.hpp"
#include "criminal_record_logic.hpp"
#include "explosion_catalog.hpp"
#include "first_person_controller.hpp"
#include "freecam_photo.hpp"
#include "input_nav.hpp"
#include "leonida_landmarks.hpp"
#include "loadout_presets.hpp"
#include "luau_script_manager.hpp"
#include "menu_banner.hpp"
#include "menu_chrome.hpp"
#include "menu_i18n.hpp"
#include "menu_settings.hpp"
#include "overlay_glyph_ranges.hpp"
#include "vise_version.h"
#include "object_ped_catalog.hpp"
#include "auto_drive_logic.hpp"
#include "movement_freedom_logic.hpp"
#include "pause_quit_logic.hpp"
#include "ped_catalog_data.hpp"
#include "perf_profiler.hpp"
#include "protagonist_stats.hpp"
#include "plugin_menu_registry.hpp"
#include "relationship_logic.hpp"
#include "row_key_bindings.hpp"
#include "saved_locations.hpp"
#include "scenario_catalog.hpp"
#include "scarlett_runtime.hpp"
#include "tick_poll_guards.hpp"
#include "sdl3_gamepad.hpp"
#include "title_tls_decode.hpp"
#include "training_levels.hpp"
#include "vehicle_catalog.hpp"
#include "vehicle_favorites.hpp"
#include "vehicle_handling.hpp"
#include "vehicle_hazard_logic.hpp"
#include "weapon_catalog.hpp"
#include "world_chaos_logic.hpp"
#include "animal_controls_logic.hpp"
#include "vehicle_tracker_logic.hpp"
#include "wardrobe_catalog_data.hpp"
#include "wardrobe_logic.hpp"
#include "wardrobe_random.hpp"
#include "world_poi_catalog.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <limits>
#include <sstream>
#include <string>
#include <string_view>
#include <thread>
#include <unordered_set>
#include <vector>

namespace {

int g_failures = 0;

void check(bool cond, const char* expr, int line) {
    if (!cond) {
        std::fprintf(stderr, "[FAIL] portable_logic_tests.cpp:%d: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check(static_cast<bool>(expr), #expr, __LINE__)

void test_scarlett_image_cache() {
    using namespace vise::scarlett;
    constexpr uintptr_t base = 0x140000000ull;
    constexpr uint32_t timestamp = 0x6AF783D4u;
    constexpr uint64_t patched = 188571648u;
    ImageCache cache;
    unsigned walks = 0;
    unsigned checks = 0;
    Image mapped{};
    const auto lookup = [&](uint64_t ms) {
        return cache.resolve(ms, [&] { ++walks; return mapped; },
                             [&](Image) { ++checks; return mapped.base != 0; });
    };
    cache.set_host(base, 0x0B06D000u, timestamp);
    CHECK(lookup(0).base == base);
    cache.set_host(base, patched, timestamp);
    const auto image = lookup(60000);
    CHECK(image.base == base && image.size == patched);
    CHECK(image.contains(patched - 8u, 8u));
    CHECK(!image.contains(patched - 7u, 8u));
    CHECK(!image.contains(patched));
    CHECK(walks == 0 && checks == 0);
    CHECK(checked_image(base, patched, timestamp + 1u).base == 0);
    CHECK(checked_image(base, 4096u, timestamp).base == 0);
    CHECK(checked_image(UINT64_MAX, patched, timestamp).base == 0);

    cache.set_host(0, 0, 0);
    CHECK(lookup(0).base == 0 && lookup(600000).base == 0);
    CHECK(walks == 1 && checks == 0);
    cache.set_host(base, patched, timestamp);
    CHECK(lookup(700000).base == base && walks == 1);

    cache.set_host(0, 0, 0);
    mapped = checked_image(base, patched, timestamp);
    CHECK(lookup(0).base == base && lookup(100).size == patched);
    CHECK(lookup(5000).base == base && checks == 1);
    mapped = {};
    CHECK(lookup(10000).base == 0 && lookup(20000).base == 0);
    CHECK(walks == 2 && checks == 2);
}

void test_core_attribute_writes_and_restore() {
    using namespace vise_menu;
    using namespace vise_menu::stats;
    namespace hash = natives::hash;

    struct Mock {
        std::array<int32_t, 32> ranks{};
        std::vector<std::pair<uint64_t, int32_t>> writes;
        int32_t max_health = 340;
        int32_t fail_index = -1;
        bool fail_reset = false;

        static vise_status_t invoke(void* ctx, uint64_t native, vise_native_ctx_v1* nc) {
            auto& m = *static_cast<Mock*>(ctx);
            nc->return_count = 0;
            if (native == hash::GET_ATTRIBUTE_RANK || native == hash::SET_ATTRIBUTE_BASE_RANK ||
                native == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT) {
                const int32_t index = static_cast<int32_t>(nc->args[2]);
                CHECK(attributes::find_attribute(index) != nullptr);
                if (!attributes::find_attribute(index)) return VISE_ERR_INVALID_ARG;
                if (native == hash::GET_ATTRIBUTE_RANK) {
                    nc->returns[0] = m.ranks[index];
                    nc->return_count = 1;
                } else {
                    m.writes.emplace_back(native, index);
                    if (index == m.fail_index || (m.fail_reset && native == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT)) {
                        return VISE_ERR_INTERNAL;
                    }
                    m.ranks[index] = native == hash::SET_ATTRIBUTE_BASE_RANK ? static_cast<int32_t>(nc->args[3]) : 80;
                }
            } else if (native == hash::DOES_ENTITY_EXIST || native == hash::GET_PED_MAX_HEALTH) {
                nc->returns[0] = native == hash::DOES_ENTITY_EXIST ? 1 : m.max_health;
                nc->return_count = 1;
            } else if (native == hash::SET_PED_MAX_HEALTH) {
                m.max_health = static_cast<int32_t>(nc->args[2]);
                m.writes.emplace_back(native, m.max_health);
            }
            return VISE_OK;
        }
    } mock;
    mock.ranks.fill(80);
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.query_capability = [](void*, vise_str_view_t, int32_t* out) -> vise_status_t {
        *out = 1;
        return VISE_OK;
    };
    host.invoke_native = &Mock::invoke;
    natives::Invoker inv;
    inv.bind(&host);
    const vise::NativeHandle ped{10, 20};
    CoreStatsState state{};

    restore_core_stats_defaults(inv, ped, state);
    restore_core_stats_on_unload(inv, ped, state);
    CHECK(mock.writes.empty());
    CHECK(mock.max_health == 340);

    for (int index = 0; index < 4; ++index) {
        CHECK(!set_core_attribute_rank(inv, ped, state, index, 100));
        CHECK(training::clamp_fitness_attr(index, 100) == -1);
    }
    CHECK(mock.writes.empty());
    CHECK(!set_core_attribute_rank(inv, {}, state, 30, 500));

    constexpr std::array<int32_t, 4> indices{30, 31, 29, 14};
    const auto snapshot = sample_core_stats(inv, ped);
    for (std::size_t i = 0; i < indices.size(); ++i) {
        CHECK(kCoreAttributes[i].index == indices[i]);
        CHECK(snapshot.attr_ranks[i] == 80);
        CHECK(training::clamp_fitness_attr(indices[i], 9999) == (i < 2 ? 1000 : 100));
        CHECK(set_core_attribute_rank(inv, ped, state, indices[i], 9999));
        CHECK(mock.ranks[indices[i]] == (i < 2 ? 1000 : 100));
    }
    CHECK(mock.writes.size() == 4);
    mock.writes.clear();
    restore_core_stats_defaults(inv, ped, state);
    CHECK(mock.writes.size() == 4);
    for (const auto& [native, index] : mock.writes) {
        CHECK(native == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT);
        CHECK(attributes::find_attribute(index) != nullptr);
        CHECK(mock.ranks[index] == 80);
    }
    CHECK(state.ped_edits.empty());
    mock.writes.clear();

    // No-op writes and failed native dispatches never acquire restore ownership.
    CHECK(set_core_attribute_rank(inv, ped, state, 14, 80));
    mock.fail_index = 29;
    CHECK(!set_core_attribute_rank(inv, ped, state, 29, 60));
    mock.fail_index = -1;
    CHECK(set_core_attribute_rank(inv, ped, state, 31, 250));
    mock.writes.clear();
    mock.fail_reset = true;
    restore_core_stats_defaults(inv, ped, state);
    CHECK(!state.ped_edits.empty());
    mock.fail_reset = false;
    mock.writes.clear();
    restore_core_stats_on_unload(inv, ped, state);
    CHECK(mock.writes.size() == 1);
    if (!mock.writes.empty()) {
        CHECK(mock.writes.front().first == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT);
        CHECK(mock.writes.front().second == 31);
    }
    CHECK(state.ped_edits.empty());
    mock.writes.clear();
    restore_core_stats_on_unload(inv, ped, state);
    CHECK(mock.writes.empty());

    CHECK(set_core_attribute_rank(inv, ped, state, 30, 400));
    mock.ranks[30] = 450; // A later fitness or story progression change belongs to the game.
    mock.writes.clear();
    restore_core_stats_defaults(inv, ped, state);
    CHECK(mock.writes.empty());
    CHECK(mock.ranks[30] == 450);
    CHECK(state.ped_edits.empty());

    CHECK(apply_max_health(inv, ped, state, 500));
    CHECK(apply_max_health(inv, ped, state, 600));
    restore_core_stats_defaults(inv, ped, state);
    CHECK(mock.max_health == 340);
    CHECK(state.ped_edits.empty());
    CHECK(training::reward_steps_delta(training::Skill::Focus, 0, 3) == 0);
}

struct ScopedTempDir {
    std::filesystem::path path;
    explicit ScopedTempDir(std::string_view suffix) {
        std::error_code ec;
        path = std::filesystem::temp_directory_path(ec) / ("vise_menu_portable_" + std::string(suffix));
        std::filesystem::remove_all(path, ec);
        std::filesystem::create_directories(path, ec);
    }
    ~ScopedTempDir() {
        std::error_code ec;
        std::filesystem::remove_all(path, ec);
    }
};

void test_input_nav() {
    using namespace vise_menu;

    CHECK(std::string_view(gamepad_combo_label(static_cast<int>(GamepadCombo::RbDpadLeft))) == "RB + D-Pad Left");
    CHECK(std::string_view(gamepad_combo_short_hint(static_cast<int>(GamepadCombo::RbA))) == "RB+A");

    GamepadNavPoller poller;
    const auto chord = static_cast<std::uint16_t>(kXInputRightShoulder | kXInputDpadLeft);
    const auto a1 = poller.poll(chord, /*menu_open=*/false, /*gamepad_enabled=*/true,
                                static_cast<int>(GamepadCombo::RbDpadLeft), 100);
    CHECK(a1.toggle && !a1.left);

    // Holding chord does not re-trigger or leak D-Pad Left until released.
    const auto a2 = poller.poll(chord, /*menu_open=*/true, /*gamepad_enabled=*/true,
                                static_cast<int>(GamepadCombo::RbDpadLeft), 600);
    CHECK(!a2.any());

    // Release, then test initial press + key repeat on D-Pad Down.
    CHECK(!poller.poll(0u, true, true, 0, 650).any());
    CHECK(poller.poll(kXInputDpadDown, true, true, 0, 700).down);
    CHECK(!poller.poll(kXInputDpadDown, true, true, 0, 900).down);
    CHECK(poller.poll(kXInputDpadDown, true, true, 0, 1050).down);

    // Menu closed suppresses navigation inputs.
    CHECK(!poller.poll(kXInputDpadUp, false, true, 0, 1200).any());
    CHECK(should_suppress_game_vk(0x26u, /*menu_open=*/true, /*filter_active=*/false));
    CHECK(!should_suppress_game_vk(0x26u, /*menu_open=*/false, /*filter_active=*/false));
    CHECK(should_suppress_game_vk(0xE2u, /*menu_open=*/true, /*filter_active=*/true));
    CHECK(should_suppress_game_vk(0x61u, /*menu_open=*/true, /*filter_active=*/true));

    // Printable ASCII fallback covers shifted digits ('@'), '_', and punctuation for Animation Player / search.
    CHECK(fallback_filter_char_us('2', false) == '2');
    CHECK(fallback_filter_char_us('2', true) == '@');
    CHECK(fallback_filter_char_us(0xBD, false) == '-');
    CHECK(fallback_filter_char_us(0xBD, true) == '_');
    CHECK(fallback_filter_char_us(0xBB, false) == '=');
    CHECK(fallback_filter_char_us(0xBB, true) == '+');
    CHECK(fallback_filter_char_us(0xC0, true) == '~');
    CHECK(fallback_filter_char_us(0x65, false) == '5');
}

void test_cash_adjustments() {
    using namespace vise_menu::scarlett;
    const auto near_cap = plan_cash_adjustment(CashBucket::Wallet, 999'500, 1000, false);
    CHECK(near_cap.target == kSafeWalletBalance && near_cap.native_delta == 500 && near_cap.limited);
    const auto at_cap = plan_cash_adjustment(CashBucket::Wallet, kSafeWalletBalance, INT64_MAX, false);
    CHECK(at_cap.target == kSafeWalletBalance && at_cap.native_delta == 0 && at_cap.limited);
    const auto below_zero = plan_cash_adjustment(CashBucket::Wallet, 500, INT64_MIN, false);
    CHECK(below_zero.target == 0 && below_zero.native_delta == -500 && below_zero.limited);
    const auto over_cap = plan_cash_adjustment(CashBucket::Wallet, 10'000'000, -1000, false);
    CHECK(over_cap.target == 999'000 && over_cap.native_delta == -9'001'000 && over_cap.limited);
    const auto safe_set = plan_cash_adjustment(CashBucket::Wallet, INT64_MAX, 10'000, true);
    CHECK(safe_set.target == 10'000 && safe_set.native_delta == 10'000 - kMaxCashBalance);
    const auto set_up = plan_cash_adjustment(CashBucket::Wallet, 1'000, 100'000, true);
    CHECK(set_up.native_delta == 99'000 && !set_up.limited);
    const auto bank = plan_cash_adjustment(CashBucket::Bank, 2'000'000, 1000, false);
    CHECK(bank.target == 2'001'000 && bank.native_delta == 1000 && !bank.limited);
}

void test_cash_amount_logic() {
    using namespace vise_menu::cash_logic;
    CHECK(parse_cash_amount("1500") == 1500);
    CHECK(parse_cash_amount("$1,500") == 1500);
    CHECK(parse_cash_amount("  $1,000,000 ") == 1'000'000);
    CHECK(parse_cash_amount("999,999,999") == kMaxCashAmount);
    CHECK(parse_cash_amount("$999999999") == kMaxCashAmount);
    CHECK(parse_cash_amount("1") == 1);
    CHECK(parse_cash_amount("007") == 7);
    CHECK(!parse_cash_amount(""));
    CHECK(!parse_cash_amount("$"));
    CHECK(!parse_cash_amount("   "));
    CHECK(!parse_cash_amount("0"));
    CHECK(!parse_cash_amount("$0,000"));
    CHECK(!parse_cash_amount("1,000,000,000"));
    CHECK(!parse_cash_amount("99999999999999999999999"));
    CHECK(!parse_cash_amount("-100"));
    CHECK(!parse_cash_amount("+100"));
    CHECK(!parse_cash_amount("10.50"));
    CHECK(!parse_cash_amount("1e6"));
    CHECK(!parse_cash_amount("1,00"));
    CHECK(!parse_cash_amount("1000,000"));
    CHECK(!parse_cash_amount(",100"));
    CHECK(!parse_cash_amount("100,"));
    CHECK(!parse_cash_amount("1,,000"));
    CHECK(!parse_cash_amount("$$100"));
    CHECK(!parse_cash_amount("100$"));
    CHECK(!parse_cash_amount("1 000"));
    static_assert(parse_cash_amount("$12,345").value_or(0) == 12'345);

    constexpr int64_t wallet_cap = 1'000'000;
    const auto ok = plan_cash_transfer(1, 0, 50'000, 10'000, 20'000, wallet_cap);
    CHECK(ok.verdict == CashTransferVerdict::Ok && ok.from_after == 30'000 && ok.to_after == 30'000);
    const auto exact = plan_cash_transfer(1, 0, 20'000, 980'000, 20'000, wallet_cap);
    CHECK(exact.verdict == CashTransferVerdict::Ok && exact.from_after == 0 && exact.to_after == wallet_cap);
    CHECK(plan_cash_transfer(0, 0, 100, 100, 10, wallet_cap).verdict == CashTransferVerdict::SameBucket);
    CHECK(plan_cash_transfer(1, 0, 100, 0, 0, wallet_cap).verdict == CashTransferVerdict::InvalidAmount);
    CHECK(plan_cash_transfer(1, 0, 100, 0, -5, wallet_cap).verdict == CashTransferVerdict::InvalidAmount);
    CHECK(plan_cash_transfer(1, 0, INT64_MAX, 0, kMaxCashAmount + 1, wallet_cap).verdict ==
          CashTransferVerdict::InvalidAmount);
    const auto short_funds = plan_cash_transfer(2, 1, 999, 0, 1'000, kMaxCashAmount);
    CHECK(short_funds.verdict == CashTransferVerdict::InsufficientFunds &&
          short_funds.from_after == 999 && short_funds.to_after == 0);
    CHECK(plan_cash_transfer(1, 0, 50'000, 980'001, 20'000, wallet_cap).verdict ==
          CashTransferVerdict::OverDestinationCap);
    CHECK(plan_cash_transfer(1, 0, 50'000, 2'000'000, 1, wallet_cap).verdict ==
          CashTransferVerdict::OverDestinationCap);
    CHECK(plan_cash_transfer(0, 1, 500, kMaxCashAmount, 1, kMaxCashAmount).verdict ==
          CashTransferVerdict::OverDestinationCap);
    CHECK(plan_cash_transfer(0, 2, 500, -1, 1, kMaxCashAmount).verdict ==
          CashTransferVerdict::OverDestinationCap);
    // Taking from an over-cap wallet into the bank is allowed.
    CHECK(plan_cash_transfer(0, 1, 5'000'000, 0, 4'000'000, kMaxCashAmount).verdict == CashTransferVerdict::Ok);
    CHECK(std::string_view(cash_transfer_verdict_text(CashTransferVerdict::InsufficientFunds)).find("Not enough") == 0);

    CHECK(next_cash_transfer_step(CashTransferStep::Take, 30'000) == CashTransferStep::Give);
    CHECK(next_cash_transfer_step(CashTransferStep::Take, -1) == CashTransferStep::TakeFailed);
    CHECK(next_cash_transfer_step(CashTransferStep::Take, 0) == CashTransferStep::Give);
    CHECK(next_cash_transfer_step(CashTransferStep::Give, 30'000) == CashTransferStep::Done);
    CHECK(next_cash_transfer_step(CashTransferStep::Give, -1) == CashTransferStep::Rollback);
    CHECK(next_cash_transfer_step(CashTransferStep::Rollback, 50'000) == CashTransferStep::RolledBack);
    CHECK(next_cash_transfer_step(CashTransferStep::Rollback, -1) == CashTransferStep::RollbackFailed);
    CHECK(next_cash_transfer_step(CashTransferStep::Done, -1) == CashTransferStep::Done);
    CHECK(cash_transfer_step_delta(CashTransferStep::Take, 250) == -250);
    CHECK(cash_transfer_step_delta(CashTransferStep::Give, 250) == 250);
    CHECK(cash_transfer_step_delta(CashTransferStep::Rollback, 250) == 250);
    CHECK(cash_transfer_step_delta(CashTransferStep::Done, 250) == 0);
    CHECK(cash_transfer_step_uses_source(CashTransferStep::Take));
    CHECK(!cash_transfer_step_uses_source(CashTransferStep::Give));
    CHECK(cash_transfer_step_uses_source(CashTransferStep::Rollback));
    CHECK(!cash_transfer_step_is_final(CashTransferStep::Rollback));
    CHECK(cash_transfer_step_is_final(CashTransferStep::RolledBack));
    CHECK(cash_transfer_step_is_final(CashTransferStep::TakeFailed));

    // Full walk where the give fails: take, give (-1), rollback.
    CashTransferStep step = CashTransferStep::Take;
    const int64_t results[] = {30'000, -1, 50'000};
    int calls = 0;
    int64_t source_delta = 0;
    while (!cash_transfer_step_is_final(step) && calls < 3) {
        if (cash_transfer_step_uses_source(step)) {
            source_delta += cash_transfer_step_delta(step, 20'000);
        }
        step = next_cash_transfer_step(step, results[calls++]);
    }
    CHECK(step == CashTransferStep::RolledBack && calls == 3 && source_delta == 0);
}

void test_fast_run_reset_settings() {
    using namespace vise_menu;
    CHECK(fast_run_needs_reset(1.0f, true, false));
    CHECK(fast_run_needs_reset(1.0f, false, true));
    CHECK(!fast_run_needs_reset(1.0f, false, false));
    CHECK(!fast_run_needs_reset(3.0f, true, false));
    CHECK(sanitize_fast_run_multiplier(1.005f) == 1.0f);
    CHECK(sanitize_fast_run_multiplier(3.5f) == 3.0f);
    CHECK(sanitize_fast_run_multiplier(std::numeric_limits<float>::quiet_NaN()) == 1.0f);

    ScopedTempDir tmp("fast_run");
    const auto path = tmp.path / "vise-menu-settings.json";
    MenuSettingsStore store(path);
    MenuProfileData profile{};
    profile.prefs.fast_run_mult = 3.0f;
    store.set_data(profile);
    CHECK(store.save());
    profile.prefs.fast_run_mult = 1.005f;
    profile.prefs.infinite_focus = true;
    store.set_data(profile);
    CHECK(store.save());
    MenuSettingsStore reloaded(path);
    CHECK(reloaded.load());
    CHECK(reloaded.data().prefs.fast_run_mult == 1.0f);
    CHECK(reloaded.data().prefs.infinite_focus);
    CHECK(!MenuProfileData{}.prefs.infinite_focus);
}

void test_menu_settings() {
    using namespace vise_menu;

    CHECK(is_valid_quick_hotkey_vk(0));
    CHECK(sanitize_quick_hotkey_vk(0xDEAD) == 0);
    CHECK(std::string_view(quick_hotkey_vk_label(0)) == "Off");

    MenuSettings raw_ui{};
    CHECK(raw_ui.toggle_vk == 0x2D);
    raw_ui.theme = 99;
    raw_ui.ui_scale = 5.0f;
    raw_ui.menu_opacity = -1.0f;
    raw_ui.toggle_vk = 0x1234;
    const MenuSettings clean_ui = sanitize_menu_settings(raw_ui);
    CHECK(clean_ui.theme == static_cast<int>(ThemeId::Count) - 1);
    CHECK(clean_ui.ui_scale <= 1.50f && clean_ui.menu_opacity >= 0.80f);
    CHECK(clean_ui.toggle_vk == 0x2D);

    // Minimal upgrade-preserved settings file keeps F4 (115 / 0x73) while leaving other fields default.
    MenuProfileData upgraded_f4{};
    CHECK(MenuSettingsStore::parse_json("{\n  \"version\": 1,\n  \"ui\": {\n    \"toggle_vk\": 115\n  }\n}\n", upgraded_f4));
    CHECK(upgraded_f4.ui.toggle_vk == 0x73);
    CHECK(upgraded_f4.ui.lock_game_input && MenuSettings{}.lock_game_input);
    CHECK(gamepad_suppress_mask(false, true) == 0u);
    CHECK(gamepad_suppress_mask(true, true) == 0xFFFFu);
    CHECK(gamepad_suppress_mask(true, false) == kXInputMenuSuppressMask);
    CHECK(gamepad_suppress_mask(false, false) == 0u);

    ScopedTempDir tmp("settings");
    MenuSettingsStore store(tmp.path / "vise-menu-settings.json");
    MenuProfileData prof{};
    prof.ui.lock_game_input = false;
    prof.ui.theme = static_cast<int>(ThemeId::ViceDusk);
    prof.prefs.speedometer_enabled = true;
    prof.prefs.speed_use_mph = true;
    prof.prefs.godmode = true;
    prof.bookmarks.push_back(CustomBookmark{"Vice Beach", 120.5f, -400.25f, 12.0f, 1.5f});
    store.set_data(prof);
    CHECK(store.save());

    MenuProfileData parsed{};
    CHECK(MenuSettingsStore::parse_json(store.serialize_json(), parsed));
    CHECK(!parsed.ui.lock_game_input);
    CHECK(parsed.ui.theme == static_cast<int>(ThemeId::ViceDusk));
    CHECK(parsed.prefs.speedometer_enabled && parsed.prefs.speed_use_mph && parsed.prefs.godmode);
    CHECK(parsed.bookmarks.size() == 1u && parsed.bookmarks[0].name == "Vice Beach");

    MenuSettingsStore reloaded(tmp.path / "vise-menu-settings.json");
    CHECK(reloaded.load());
    CHECK(reloaded.data().ui.theme == static_cast<int>(ThemeId::ViceDusk));
    CHECK(reloaded.data().bookmarks.size() == 1u);
}

void test_vehicle_favorites() {
    using namespace vise_menu;

    VehicleFavoritesStore store;
    CHECK(store.toggle_favorite("  Banshee  "));
    CHECK(store.is_favorite("banshee"));
    CHECK(store.top_favorite().has_value() && *store.top_favorite() == "banshee");

    store.record_recent_spawn("Banshee", "Bravado Banshee");
    store.record_recent_spawn("Sultan", "Karin Sultan");
    CHECK(store.recent_spawns().size() == 2u);
    CHECK(store.recent_spawns()[0].model == "sultan");

    VehiclePreset p{};
    p.name = "Drift Spec";
    p.model = "Banshee";
    p.top_speed_mult = 99.0f; // clamped by sanitize_vehicle_preset
    store.add_preset(p);
    CHECK(store.presets().size() == 1u);
    CHECK(store.presets()[0].top_speed_mult <= 5.0f);

    const std::string json = store.serialize_json();
    VehicleFavoritesStore loaded;
    CHECK(loaded.parse_json(json));
    CHECK(loaded.is_favorite("banshee"));
    CHECK(loaded.presets().size() == 1u && loaded.presets()[0].name == "Drift Spec");
    CHECK(loaded.recent_spawns().size() == 2u);
    CHECK(loaded.recent_spawns()[0].factory_preset == 0u);

    store.record_recent_spawn("Montagne", "Vapid Montagne");
    store.record_recent_spawn("Montagne", "Police Montagne", 0xB6213FB3u);
    store.record_recent_spawn(" MONTAGNE ", "Police Montagne", 0xB6213FB3u);
    CHECK(loaded.parse_json(store.serialize_json()));
    CHECK(loaded.recent_spawns().size() == 4u);
    CHECK(loaded.recent_spawns()[0].matches("montagne", 0xB6213FB3u));
    CHECK(loaded.recent_spawns()[1].matches("montagne", 0u));
}

void test_luau_script_manager() {
    using namespace vise_menu;

    CHECK(is_valid_luau_filename("demo_script.luau"));
    CHECK(!is_valid_luau_filename("../escape.luau"));
    CHECK(!is_valid_luau_filename("CON.luau"));
    CHECK(!is_valid_luau_filename("notes.txt"));
    CHECK(format_luau_display_name("my_cool_mod.luau") == "My Cool Mod");
    CHECK(!format_script_size(1536u).empty());

    ScopedTempDir tmp("luau");
    LuauScriptManager mgr(tmp.path);
    const auto created = mgr.create_starter_script();
    CHECK(created.ok);

    auto snap = mgr.scan();
    CHECK(snap.scripts_dir_exists && !snap.scripts_dir_rejected);
    CHECK(snap.active_count == 1u && snap.scripts.size() == 1u);

    const std::string fname = snap.scripts[0].filename;
    CHECK(mgr.disable_script(fname).ok);
    snap = mgr.scan();
    CHECK(snap.active_count == 0u && snap.disabled_count == 1u);

    CHECK(mgr.enable_script(fname).ok);
    snap = mgr.scan();
    CHECK(snap.active_count == 1u && snap.disabled_count == 0u);
}

void test_leonida_landmarks() {
    using namespace vise_menu;

    CHECK(kTeleportPresets.size() == 27u);
    CHECK(!is_within_leonida_bounds(kLeonidaMaxX + 10.0f, 0.0f));
    CHECK(std::string_view(classify_leonida_region(kLeonidaMaxX + 10.0f, 0.0f)) == "Out of Bounds");

    for (const auto& preset : kTeleportPresets) {
        CHECK(preset.name != nullptr && std::string_view(preset.name).size() > 0u);
        CHECK(std::isfinite(preset.x) && std::isfinite(preset.y) && std::isfinite(preset.fallback_z));
        CHECK(is_within_leonida_bounds(preset.x, preset.y));
        CHECK(std::string_view(classify_leonida_region(preset.x, preset.y)) != "Out of Bounds");
    }
}

void test_vehicle_catalog() {
    using namespace vise_menu;

    CHECK(kVehicleCategories.size() == 25u);
    CHECK(kVehicleCatalog.size() == 329u);
    CHECK(find_vehicle_category(kVehicleCategories[0].id) != nullptr);
    CHECK(find_vehicle_category("nonexistent_category") == nullptr);

    std::unordered_set<std::string_view> models;
    for (const auto& v : kVehicleCatalog) {
        CHECK(v.model != nullptr && v.display != nullptr);
        CHECK(find_vehicle_category(v.category) != nullptr);
        CHECK(models.insert(v.model).second);
    }
    CHECK(kVehicleVariants.size() == 80u);
    // A body must be present before a kit swap. Restore only the missing parts.
    {
        std::unordered_set<uint32_t> fitted{0xD4F4F125u, 0x88201601u, 123u};
        const auto has = [&](uint32_t part) { return fitted.contains(part); };
        unsigned int restored = 0;
        const auto repair = [&](uint32_t part) { fitted.insert(part); ++restored; };
        CHECK(apply_vehicle_kit(0x526BC3A0u, has, [&] {
            fitted.erase(0xD4F4F125u); fitted.erase(123u); return true;
        }, repair));
        CHECK(restored == 1u && fitted.size() == 2u && has(0xD4F4F125u) && !has(123u));
        bool applied = false;
        CHECK(!apply_vehicle_kit(0x691E2C3Bu, has, [&] { applied = true; return true; }, repair));
        CHECK(!applied);
        fitted = {0x5CB36189u, 0xF4594156u};
        CHECK(!apply_vehicle_kit(0x691E2C3Bu, has, [&] { fitted.clear(); return true; }, [](uint32_t) {}));
        CHECK(apply_vehicle_kit(0x07A85E2Cu, has, [&] { applied = true; return true; }, repair));
        CHECK(applied && restored == 1u);
    }
    std::unordered_set<uint32_t> presets;
    for (const auto& variant : kVehicleVariants) {
        CHECK(models.contains(variant.model));
        CHECK(find_vehicle_category(variant.category) != nullptr);
        CHECK(variant.display[0] != '\0');
        CHECK(variant.preset_hash != 0u);
        CHECK(presets.insert(variant.preset_hash).second);
        CHECK(find_vehicle_variant(variant.model, variant.preset_hash) == &variant);
    }
    CHECK(find_vehicle_variant("montagne", 0xB6213FB3u) != nullptr);
    CHECK(find_vehicle_variant("lowline", 0x25A217E7u) != nullptr);
    CHECK(find_vehicle_variant("montagne", 0x25A217E7u) == nullptr);
    CHECK(find_vehicle_variant("montagne", 0u) == nullptr);
    CHECK(!is_cross_category_vehicle_variant(*find_vehicle_variant("tempesta", 0x015C91B5u)));
    CHECK(is_cross_category_vehicle_variant(*find_vehicle_variant("montagne", 0xB6213FB3u)));
    CHECK(vehicle_category_spawn_count(*find_vehicle_category("veh_cat_super")) == 8u);
    CHECK(vehicle_category_spawn_count(*find_vehicle_category("veh_cat_emergency")) == 42u);
    CHECK(vehicle_category_spawn_count(*find_vehicle_category("veh_cat_service")) == 11u);
    CHECK(vehicle_category_spawn_count(*find_vehicle_category("veh_cat_military")) == 10u);
    const auto* first = find_catalog_vehicle_by_model(kVehicleCatalog[0].model);
    CHECK(first != nullptr && std::string_view(first->model) == kVehicleCatalog[0].model);
    CHECK(find_catalog_vehicle_by_hash(natives::model_hash64(kVehicleCatalog[0].model)) == first);

    // The game's model-name table (and vise::game::model_hash64, and Luau's vise.mm3_64) folds
    // A-Z to a-z and '\\' to '/'.
    CHECK(natives::model_hash64("a") == 0x85555565F6597889ULL);
    CHECK(natives::model_hash64("BANSHEE") == 0x4892BE1F9E76DE37ULL);
    CHECK(natives::model_hash64("props\\Crate") == natives::model_hash64("props/crate"));
    CHECK(natives::model_hash64("a_long_folder\\name_past_16") == natives::model_hash64("a_long_folder/name_past_16"));

    // resolve_vehicle_spawn_input (Vehicle Spawner "Spawn by Name / 0xHash")
    {
        VehicleSpawnInput in{};
        CHECK(!resolve_vehicle_spawn_input("", in) && in.hash == 0u && in.model.empty());
        CHECK(!resolve_vehicle_spawn_input("   ", in));
        CHECK(!resolve_vehicle_spawn_input("0x", in));
        CHECK(!resolve_vehicle_spawn_input("0x0", in));
        CHECK(!resolve_vehicle_spawn_input("0xZZZZ", in));

        CHECK(resolve_vehicle_spawn_input("  EMERUS ", in));
        CHECK(in.hash == natives::model_hash64("emerus") && in.model == "emerus" && in.display == "Progen Emerus");

        CHECK(resolve_vehicle_spawn_input("0x9132b1fa6b156c7c", in));
        CHECK(in.hash == 0x9132B1FA6B156C7CULL && in.model == "emerus" && in.display == "Progen Emerus");

        CHECK(resolve_vehicle_spawn_input("My_Custom_Car", in));
        CHECK(in.hash == natives::model_hash64("my_custom_car") && in.model == "my_custom_car" &&
              in.display == "my_custom_car");

        CHECK(resolve_vehicle_spawn_input("0X1234ABCD", in));
        CHECK(in.hash == 0x1234ABCDULL && in.model == "0x000000001234ABCD" && in.display == in.model &&
              in.factory_preset == 0u);

        // Optional :0xPresetHash and whitespace-separated 0xPresetHash (#454)
        uint32_t preset32 = 0u;
        CHECK(!parse_preset_hash32("", preset32));
        CHECK(!parse_preset_hash32("0x0", preset32));
        CHECK(!parse_preset_hash32("0x123456789", preset32));
        CHECK(!parse_preset_hash32("1AF8E89A", preset32));
        CHECK(parse_preset_hash32("  0x1af8e89a ", preset32) && preset32 == 0x1AF8E89Au);

        CHECK(resolve_vehicle_spawn_input("caracara4x4:0x1AF8E89A", in));
        CHECK(in.hash == natives::model_hash64("caracara4x4") && in.model == "caracara4x4" &&
              in.factory_preset == 0x1AF8E89Au);

        CHECK(resolve_vehicle_spawn_input("coquette4 0x5D4BA9DE", in));
        CHECK(in.model == "coquette4" && in.factory_preset == 0x5D4BA9DEu &&
              in.display == "Invetero Coquette D10 (Wrapped 1)");

        CHECK(resolve_vehicle_spawn_input("0x9132b1fa6b156c7c:0xAABBCCDD", in));
        CHECK(in.hash == 0x9132B1FA6B156C7CULL && in.model == "emerus" &&
              in.factory_preset == 0xAABBCCDDu && in.display == "Progen Emerus [0xAABBCCDD]");

        CHECK(!resolve_vehicle_spawn_input("caracara4x4:", in));
        CHECK(!resolve_vehicle_spawn_input("caracara4x4:0x0", in));
        CHECK(!resolve_vehicle_spawn_input("caracara4x4:nothex", in));
        CHECK(!resolve_vehicle_spawn_input(":0x1AF8E89A", in));

        CHECK(find_vehicle_variant_by_preset(0x5D4BA9DEu) != nullptr);
        CHECK(find_vehicle_variant_by_preset(0u) == nullptr);

        // normalize_live_vehicle_presets deduplication and deterministic sorting
        const auto norm = scarlett::normalize_live_vehicle_presets({
            {0u, 0x1111u},
            {0x22222222u, 0u},
            {0x11111111u, 0xAAAAu},
            {0x22222222u, 0xBBBBu},
            {0x11111111u, 0u},
        });
        CHECK(norm.size() == 2u);
        CHECK(norm[0].preset_hash == 0x11111111u && norm[0].make_item_hash == 0xAAAAu);
        CHECK(norm[1].preset_hash == 0x22222222u && norm[1].make_item_hash == 0xBBBBu);
    }
}

void test_explosion_catalog() {
    using namespace vise_menu;

    CHECK(kVerifiedExplosionTags.size() == 59u);
    const auto* rocket = find_explosion_tag(kExplosionTagDefault);
    CHECK(rocket != nullptr && std::string_view(rocket->enum_name) == "EXP_TAG_ROCKET");
    CHECK(find_explosion_tag_by_name("EXP_TAG_ROCKET") == rocket);
    CHECK(find_explosion_tag(999) == nullptr);
    CHECK(format_explosion_tag_label(kExplosionTagDefault) == "38: Rocket");
    CHECK(format_explosion_tag_label(999) == "999: Uncracked Tag");

    std::unordered_set<int32_t> ids;
    for (const auto& e : kVerifiedExplosionTags) {
        CHECK(e.id >= kExplosionTagMin && e.id <= kExplosionTagMax);
        CHECK(ids.insert(e.id).second);
    }
}

void test_clock_pause_route() {
    using namespace vise_menu::scarlett;

    // Offline / mock / non-1.0.2.1 host always invokes CLOCK::PAUSE_CLOCK native.
    CHECK(select_clock_pause_route(false, false, false) == ClockPauseRoute::Native);
    CHECK(select_clock_pause_route(false, true, false) == ClockPauseRoute::Native);

    // Mapped 1.0.2.1 image with verified script handler probe & non-null handler uses native safely.
    CHECK(select_clock_pause_route(true, true, true) == ClockPauseRoute::Native);

    // Mapped 1.0.2.1 image with null script handler (non-script thread or containerless script)
    // MUST bypass CLOCK::PAUSE_CLOCK (which dereferences [handler + 0x123] at +0x29974E8 without
    // a null check while holding mutex 0x14AAD44E0) and write g_clockPaused directly.
    CHECK(select_clock_pause_route(true, true, false) == ClockPauseRoute::DirectGlobalFlag);

    // Mapped 1.0.2.1 image where handler probe prologue check failed must also take the safe fallback.
    CHECK(select_clock_pause_route(true, false, false) == ClockPauseRoute::DirectGlobalFlag);
    CHECK(select_clock_pause_route(true, false, true) == ClockPauseRoute::DirectGlobalFlag);
}

void test_ped_lock_key_packing() {
    using namespace vise_menu::scarlett;

    // 1.0.2.1 0x141171280 packs tid into low 32 bits and source_hash (0x48391B87) into high 32 bits.
    CHECK(kPedScriptLockSourceHash == 0x48391B87u);
    CHECK(static_cast<int32_t>(PedLockKind::Freeze) == 0);
    CHECK(static_cast<int32_t>(PedLockKind::Collision) == 2);
    CHECK(pack_ped_lock_key(0u) == 0x48391B8700000000ull);
    CHECK(pack_ped_lock_key(0x12345678u) == 0x48391B8712345678ull);
    CHECK(pack_ped_lock_key(0xFFFFFFFFu, 0x01020304u) == 0x01020304FFFFFFFFull);
}

struct FakeCameraComponent {
    std::uint64_t vtable = 0u;
    std::uint8_t pad0[0x90]{};
    std::int32_t mode = 0;      // +0x98
    std::uint8_t pad1[0x0C]{};
    std::int32_t req = -1;      // +0xA8
};
static_assert(offsetof(FakeCameraComponent, mode) == vise_menu::scarlett::kFpModeOff);
static_assert(offsetof(FakeCameraComponent, req) == vise_menu::scarlett::kFpRequestOff);

struct FakeFpHarness {
    static constexpr std::uintptr_t kFakeBase = 0x140000000ull;

    bool verify_ok = true;
    bool arm_ok = true;
    bool fail_reads = false;
    bool fail_writes = false;
    std::uintptr_t captured_slot = 0u;

    int verify_calls = 0;
    int arm_calls = 0;
    int disarm_calls = 0;
    int read_i32_calls = 0;
    int write_i32_calls = 0;

    vise_menu::scarlett::FirstPersonControllerOps ops() noexcept {
        vise_menu::scarlett::FirstPersonControllerOps o{};
        o.ctx = this;
        o.verify_binary = [](void* ctx, std::uintptr_t* out_base, const char** out_why) noexcept -> bool {
            auto& h = *static_cast<FakeFpHarness*>(ctx);
            ++h.verify_calls;
            if (!h.verify_ok) {
                *out_why = "mock signature mismatch";
                return false;
            }
            *out_base = kFakeBase;
            *out_why = "";
            return true;
        };
        o.arm_hook = [](void* ctx, const char** out_why) noexcept -> bool {
            auto& h = *static_cast<FakeFpHarness*>(ctx);
            ++h.arm_calls;
            if (!h.arm_ok) {
                *out_why = "mock arm failed";
                return false;
            }
            return true;
        };
        o.disarm_hook = [](void* ctx) noexcept -> bool {
            auto& h = *static_cast<FakeFpHarness*>(ctx);
            ++h.disarm_calls;
            return true;
        };
        o.read_captured_component = [](void* ctx) noexcept -> std::uintptr_t {
            return static_cast<const FakeFpHarness*>(ctx)->captured_slot;
        };
        o.read_u64 = [](void* ctx, std::uintptr_t addr, std::uint64_t& out) noexcept -> bool {
            const auto& h = *static_cast<const FakeFpHarness*>(ctx);
            if (h.fail_reads || addr == 0u) {
                return false;
            }
            out = *reinterpret_cast<const std::uint64_t*>(addr);
            return true;
        };
        o.read_i32 = [](void* ctx, std::uintptr_t addr, std::int32_t& out) noexcept -> bool {
            auto& h = *static_cast<FakeFpHarness*>(ctx);
            ++h.read_i32_calls;
            if (h.fail_reads || addr == 0u) {
                return false;
            }
            out = *reinterpret_cast<const std::int32_t*>(addr);
            return true;
        };
        o.write_i32 = [](void* ctx, std::uintptr_t addr, std::int32_t val) noexcept -> bool {
            auto& h = *static_cast<FakeFpHarness*>(ctx);
            ++h.write_i32_calls;
            if (h.fail_writes || addr == 0u) {
                return false;
            }
            *reinterpret_cast<std::int32_t*>(addr) = val;
            return true;
        };
        return o;
    }
};

void test_first_person_controller() {
    using namespace vise_menu::scarlett;

    // 1. Normal acquire -> apply -> toggle off -> two-step restore (-1 via 0).
    {
        FakeFpHarness h{};
        const auto ops = h.ops();
        FakeCameraComponent comp{};
        comp.vtable = static_cast<std::uint64_t>(FakeFpHarness::kFakeBase + kFpVtableRva);
        comp.mode = kFpModeThird;
        comp.req = kFpReqNone;

        FirstPersonController ctrl{};
        CHECK(ctrl.supported(ops));
        CHECK(h.verify_calls == 1);
        CHECK(std::string_view(ctrl.status(true, false, false, ops)) == "Binding Camera...");

        // First active tick arms the hook.
        ctrl.tick(true, false, 1.0, ops);
        CHECK(ctrl.patched && h.arm_calls == 1 && ctrl.component == 0u);

        // Game thread captures the component; next tick disarms, adopts, and writes +0xA8 = 2.
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        ctrl.tick(true, false, 1.1, ops);
        CHECK(!ctrl.patched && h.disarm_calls == 1);
        CHECK(ctrl.component == reinterpret_cast<std::uintptr_t>(&comp));
        CHECK(ctrl.applied && ctrl.saved_req == kFpReqNone);
        CHECK(comp.req == kFpModeFirst);
        CHECK(std::string_view(ctrl.status(true, false, false, ops)) == "Switching...");

        comp.mode = kFpModeFirst;
        CHECK(std::string_view(ctrl.status(true, false, false, ops)) == "Active (1.0.2.1)");

        // Toggle off: put_back writes 0 (third person) and enters restoring state.
        ctrl.tick(false, false, 2.0, ops);
        CHECK(!ctrl.applied && ctrl.restoring);
        CHECK(comp.req == kFpModeThird);

        // Before engine leaves mode 2 and before 2.0s timeout, stay restoring at 0.
        ctrl.tick(false, false, 3.0, ops);
        CHECK(ctrl.restoring && comp.req == kFpModeThird);

        // Once engine transitions to third person, finish_restore restores saved_req (-1).
        comp.mode = kFpModeThird;
        ctrl.tick(false, false, 3.1, ops);
        CHECK(!ctrl.restoring && comp.req == kFpReqNone);
    }

    // 2. put_back() and finish_restore() reject recycled/mismatched vtables without writing +0xA8.
    {
        FakeFpHarness h{};
        const auto ops = h.ops();
        FakeCameraComponent comp{};
        comp.vtable = static_cast<std::uint64_t>(FakeFpHarness::kFakeBase + kFpVtableRva);
        comp.mode = kFpModeFirst;
        comp.req = kFpReqNone;

        FirstPersonController ctrl{};
        ctrl.tick(true, false, 1.0, ops);
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        ctrl.tick(true, false, 1.1, ops);
        CHECK(ctrl.applied && comp.req == kFpModeFirst);

        // Simulate UAF/object recycling: vtable no longer matches camera component.
        comp.vtable = 0xDEADBEEFCAFEBABEull;
        comp.req = kFpModeFirst;
        const int writes_before = h.write_i32_calls;
        const int reads_before = h.read_i32_calls;

        // mode() must refuse to read +0x98 from recycled object.
        CHECK(ctrl.mode(ops) == -1);
        CHECK(h.read_i32_calls == reads_before);

        // put_back() must not read or write +0xA8 and must reset stale state safely.
        ctrl.put_back(2.0, ops);
        CHECK(h.write_i32_calls == writes_before);
        CHECK(h.read_i32_calls == reads_before);
        CHECK(comp.req == kFpModeFirst);
        CHECK(ctrl.component == 0u && !ctrl.applied && !ctrl.restoring && !ctrl.faulted);
    }

    // 3. shutdown() disarms, restores saved_req == -1 (never stuck at 0), and resets state cleanly.
    {
        FakeFpHarness h{};
        const auto ops = h.ops();
        FakeCameraComponent comp{};
        comp.vtable = static_cast<std::uint64_t>(FakeFpHarness::kFakeBase + kFpVtableRva);
        comp.mode = kFpModeFirst;
        comp.req = kFpReqNone;

        FirstPersonController ctrl{};
        ctrl.tick(true, false, 1.0, ops);
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        ctrl.tick(true, false, 1.1, ops);
        CHECK(ctrl.applied && comp.req == kFpModeFirst && ctrl.saved_req == kFpReqNone);

        // Trigger periodic verify window so hook is also armed when shutdown() runs.
        h.captured_slot = 0u;
        ctrl.tick(true, false, 5.0, ops);
        CHECK(ctrl.patched);

        const int disarms_before = h.disarm_calls;
        ctrl.shutdown(ops);
        CHECK(!ctrl.patched && h.disarm_calls == disarms_before + 1);
        CHECK(comp.req == kFpReqNone); // restored directly to -1, not stuck at 0
        CHECK(ctrl.component == 0u && !ctrl.applied && !ctrl.restoring);
        CHECK(ctrl.next_verify == 0.0 && ctrl.restore_by == 0.0 && ctrl.saved_req == kFpReqNone);

        // Clean hot-reload: next active tick re-arms and re-acquires component.
        const int arms_before_reload = h.arm_calls;
        ctrl.tick(true, false, 0.5, ops);
        CHECK(ctrl.patched && h.arm_calls == arms_before_reload + 1);
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        ctrl.tick(true, false, 0.6, ops);
        CHECK(!ctrl.patched && ctrl.applied && comp.req == kFpModeFirst);

        // Case B: shutdown() while mid-restore (restoring == true, +0xA8 == 0, saved_req == -1).
        ctrl.tick(false, false, 1.0, ops);
        CHECK(!ctrl.applied && ctrl.restoring && comp.req == kFpModeThird);
        ctrl.shutdown(ops);
        CHECK(comp.req == kFpReqNone);
        CHECK(ctrl.component == 0u && !ctrl.applied && !ctrl.restoring && ctrl.next_verify == 0.0);

        // Case C: shutdown() with recycled component still disarms without touching +0xA8.
        ctrl.tick(true, false, 2.0, ops);
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        ctrl.tick(true, false, 2.1, ops);
        h.captured_slot = 0u;
        ctrl.tick(true, false, 6.0, ops); // re-arm for periodic verify
        CHECK(ctrl.patched && ctrl.applied);
        comp.vtable = 0xBAD0000012345678ull;
        const int writes_before_recycled_sd = h.write_i32_calls;
        ctrl.shutdown(ops);
        CHECK(!ctrl.patched);
        CHECK(h.write_i32_calls == writes_before_recycled_sd);
        CHECK(ctrl.component == 0u && !ctrl.applied && !ctrl.restoring);
    }

    // 4. paused == true never triggers arm() even past next_verify, and finishes restore cleanly.
    {
        FakeFpHarness h{};
        const auto ops = h.ops();
        FakeCameraComponent comp{};
        comp.vtable = static_cast<std::uint64_t>(FakeFpHarness::kFakeBase + kFpVtableRva);
        comp.mode = kFpModeFirst;
        comp.req = kFpReqNone;

        FirstPersonController ctrl{};
        ctrl.tick(true, false, 1.0, ops);
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        ctrl.tick(true, false, 1.1, ops);
        CHECK(ctrl.applied && !ctrl.patched && h.arm_calls == 1);
        CHECK(ctrl.next_verify > 4.0);

        // Pause well past next_verify (t = 10.0, 20.0, 100.0): must NEVER call arm().
        ctrl.tick(true, true, 10.0, ops);
        CHECK(h.arm_calls == 1 && !ctrl.patched && !ctrl.applied && ctrl.restoring);
        CHECK(comp.req == kFpModeThird);

        ctrl.tick(true, true, 12.5, ops); // past 2.0s restore timeout
        CHECK(h.arm_calls == 1 && !ctrl.patched && !ctrl.restoring);
        CHECK(comp.req == kFpReqNone);

        ctrl.tick(true, true, 100.0, ops);
        CHECK(h.arm_calls == 1 && !ctrl.patched);

        // Also verify paused when component == 0u never calls arm().
        ctrl.shutdown(ops);
        ctrl.tick(true, true, 200.0, ops);
        CHECK(h.arm_calls == 1 && !ctrl.patched && ctrl.component == 0u);
    }

    // 5. Write fault disables controller for session and disarms cleanly.
    {
        FakeFpHarness h{};
        const auto ops = h.ops();
        FakeCameraComponent comp{};
        comp.vtable = static_cast<std::uint64_t>(FakeFpHarness::kFakeBase + kFpVtableRva);
        comp.mode = kFpModeThird;
        comp.req = kFpReqNone;

        FirstPersonController ctrl{};
        ctrl.tick(true, false, 1.0, ops);
        h.captured_slot = reinterpret_cast<std::uintptr_t>(&comp);
        h.fail_writes = true;
        ctrl.tick(true, false, 1.1, ops);
        CHECK(ctrl.faulted && !ctrl.applied && !ctrl.patched && ctrl.component == 0u);
        CHECK(!ctrl.supported(ops));
    }

    // 6. Arm failure while component == 0 must back off instead of retrying every frame.
    {
        FakeFpHarness h{};
        h.arm_ok = false;
        const auto ops = h.ops();
        FirstPersonController ctrl{};
        ctrl.tick(true, false, 1.0, ops);
        CHECK(h.arm_calls == 1 && !ctrl.patched && ctrl.component == 0u);
        ctrl.tick(true, false, 1.016, ops);
        ctrl.tick(true, false, 10.0, ops);
        CHECK(h.arm_calls == 1);
        ctrl.tick(true, false, 1.0 + kFpVerifyRetryBackoffSec + 0.1, ops);
        CHECK(h.arm_calls == 2);
    }
}

void test_loadout_presets() {
    using namespace vise_menu;

    // Sanitization invariants
    {
        LoadoutPreset raw{};
        raw.name = "  \x01Night\x7F Run  ";
        raw.vehicle_model = "  BANSHEE  ";
        raw.plate_text = "  vice-6!@#12345  ";
        raw.fast_run_mult = 9.0f;
        raw.has_position = true;
        raw.pos_x = std::numeric_limits<float>::quiet_NaN();
        raw.pos_y = 10.0f;
        raw.pos_z = 20.0f;
        raw.heading_rad = std::numeric_limits<float>::infinity();

        const LoadoutPreset clean = sanitize_loadout_preset(raw);
        CHECK(clean.name == "Night Run");
        CHECK(clean.vehicle_model == "banshee");
        CHECK(clean.vehicle_display_name == "banshee");
        CHECK(clean.plate_text == "VICE6123");
        CHECK(clean.fast_run_mult == 3.0f);
        CHECK(!clean.has_position && clean.pos_x == 0.0f && clean.heading_rad == 0.0f);

        LoadoutPreset bad_heading{};
        bad_heading.name = "Beach";
        bad_heading.has_position = true;
        bad_heading.pos_x = 12.0f;
        bad_heading.pos_y = 34.0f;
        bad_heading.pos_z = 5.0f;
        bad_heading.heading_rad = std::numeric_limits<float>::quiet_NaN();
        bad_heading.fast_run_mult = std::numeric_limits<float>::quiet_NaN();
        const LoadoutPreset clean_h = sanitize_loadout_preset(bad_heading);
        CHECK(clean_h.has_position && clean_h.heading_rad == 0.0f && clean_h.fast_run_mult == 1.0f);
    }

    // UB regression: NaN, Infinity, >UINT32_MAX, and negative hash values must be rejected cleanly.
    {
        const std::string hostile_json = R"({
          "version": 1,
          "loadouts": [
            {
              "name": "BadNonFinite",
              "paint_primary_mod_hash": NaN,
              "paint_secondary_mod_hash": Infinity,
              "primary_weapon_hash": -1
            },
            {
              "name": "BadOutOfRange",
              "paint_primary_mod_hash": 4294967296,
              "paint_secondary_mod_hash": 1e20,
              "primary_weapon_hash": -42.5
            },
            {
              "name": "ValidBoundaries",
              "paint_primary_mod_hash": 4294967295,
              "paint_secondary_mod_hash": 0,
              "primary_weapon_hash": 3249783761
            }
          ]
        })";

        LoadoutPresetStore parsed;
        CHECK(parsed.parse_json(hostile_json));
        CHECK(parsed.size() == 3u);

        const auto p0 = parsed.find_by_name("BadNonFinite");
        CHECK(p0.has_value());
        CHECK(p0->paint_primary_mod_hash == 0u);
        CHECK(p0->paint_secondary_mod_hash == 0u);
        CHECK(p0->primary_weapon_hash == 0u);

        const auto p1 = parsed.find_by_name("BadOutOfRange");
        CHECK(p1.has_value());
        CHECK(p1->paint_primary_mod_hash == 0u);
        CHECK(p1->paint_secondary_mod_hash == 0u);
        CHECK(p1->primary_weapon_hash == 0u);

        const auto p2 = parsed.find_by_name("validboundaries");
        CHECK(p2.has_value());
        CHECK(p2->paint_primary_mod_hash == UINT32_MAX);
        CHECK(p2->paint_secondary_mod_hash == 0u);
        CHECK(p2->primary_weapon_hash == 3249783761u);

        CHECK(!parsed.parse_json(""));
        CHECK(!parsed.parse_json("{\"version\": 1}"));
        CHECK(!parsed.parse_json("{\"loadouts\": [}"));
    }

    // CRUD, case-insensitive upsert, capacity eviction, and atomic file round-trip.
    {
        LoadoutPresetStore store;
        LoadoutPreset p1{};
        p1.vehicle_model = "Banshee";
        p1.vehicle_display_name = "Bravado Banshee";
        p1.paint_primary_mod_hash = UINT32_MAX;
        p1.paint_secondary_mod_hash = 0x12345678u;
        p1.paint_preset_name = "Vice Neon";
        p1.plate_text = "leonida1";
        p1.vehicle_god_mode = true;
        p1.bulletproof_tyres = true;
        p1.infinite_nitrous = true;
        p1.god_mode = true;
        p1.never_wanted = true;
        p1.super_jump = true;
        p1.infinite_ammo = true;
        p1.no_reload = true;
        p1.fast_run_mult = 2.25f;
        p1.primary_weapon_hash = 0xAABBCCDDu;
        p1.has_position = true;
        p1.pos_x = 123.5f;
        p1.pos_y = -456.25f;
        p1.pos_z = 18.75f;
        p1.heading_rad = 1.25f;

        const LoadoutPreset auto_saved = store.upsert(p1);
        CHECK(auto_saved.name == "Bravado Banshee #1");
        CHECK(store.size() == 1u);

        // Case-insensitive update in place.
        LoadoutPreset updated = auto_saved;
        updated.name = "bravado banshee #1";
        updated.plate_text = "vise031";
        store.upsert(updated);
        CHECK(store.size() == 1u);
        CHECK(store.presets()[0].plate_text == "VISE031");

        ScopedTempDir tmp("loadouts");
        const auto file_path = tmp.path / "loadouts.json";
        CHECK(store.save_to_file(file_path));

        LoadoutPresetStore reloaded;
        CHECK(reloaded.load_from_file(file_path));
        CHECK(reloaded.size() == 1u);
        const auto& r = reloaded.presets()[0];
        CHECK(r.name == "bravado banshee #1");
        CHECK(r.vehicle_model == "banshee");
        CHECK(r.paint_primary_mod_hash == UINT32_MAX);
        CHECK(r.paint_secondary_mod_hash == 0x12345678u);
        CHECK(r.primary_weapon_hash == 0xAABBCCDDu);
        CHECK(r.plate_text == "VISE031");
        CHECK(r.vehicle_god_mode && r.bulletproof_tyres && r.infinite_nitrous);
        CHECK(r.god_mode && r.never_wanted && r.super_jump && r.infinite_ammo && r.no_reload);
        CHECK(std::fabs(r.fast_run_mult - 2.25f) < 0.02f);
        CHECK(r.has_position && std::fabs(r.pos_x - 123.5f) < 0.01f && std::fabs(r.pos_y - (-456.25f)) < 0.01f);

        // Path traversal rejected.
        CHECK(!reloaded.load_from_file(tmp.path / ".." / "loadouts.json"));

        // Removal & max-capacity eviction.
        std::string removed_name;
        CHECK(!reloaded.remove_by_index(5u, &removed_name));
        CHECK(reloaded.remove_by_index(0u, &removed_name) && removed_name == "bravado banshee #1");
        CHECK(reloaded.empty());

        for (std::size_t i = 0u; i < kMaxLoadoutPresets + 3u; ++i) {
            LoadoutPreset extra{};
            extra.name = "Slot " + std::to_string(i);
            reloaded.upsert(extra);
        }
        CHECK(reloaded.size() == kMaxLoadoutPresets);
        CHECK(!reloaded.find_by_name("Slot 0").has_value());
        CHECK(reloaded.find_by_name("Slot " + std::to_string(kMaxLoadoutPresets + 2u)).has_value());
        CHECK(reloaded.remove_by_name("slot " + std::to_string(kMaxLoadoutPresets + 2u)));
        CHECK(reloaded.size() == kMaxLoadoutPresets - 1u);
    }
}

void test_saved_locations() {
    using namespace vise_menu;

    // Sanitization & heading normalization
    {
        SavedLocation raw{};
        raw.name = "";
        raw.zone_name = "";
        raw.x = 99999.0f;
        raw.y = -99999.0f;
        raw.z = std::numeric_limits<float>::quiet_NaN();
        raw.heading_deg = -90.0f;
        const SavedLocation clean = sanitize_saved_location(raw);
        CHECK(clean.zone_name == "Leonida");
        CHECK(clean.name == "Leonida");
        CHECK(clean.x == 50000.0f && clean.y == -50000.0f && clean.z == 0.0f);
        CHECK(std::fabs(clean.heading_deg - 270.0f) < 0.01f);

        SavedLocation wrap{};
        wrap.name = "Pier";
        wrap.heading_deg = 450.0f;
        CHECK(std::fabs(sanitize_saved_location(wrap).heading_deg - 90.0f) < 0.01f);
        wrap.heading_deg = 360.0f;
        CHECK(sanitize_saved_location(wrap).heading_deg == 0.0f);
        wrap.heading_deg = std::numeric_limits<float>::infinity();
        CHECK(sanitize_saved_location(wrap).heading_deg == 0.0f);
    }

    // Store CRUD, auto-naming, non-finite rejection, capacity cap, and atomic file round-trip
    {
        SavedLocationStore store;
        SavedLocation bad{};
        bad.name = "Bad";
        bad.x = std::numeric_limits<float>::quiet_NaN();
        CHECK(!store.add_location(bad).has_value());
        CHECK(!store.add_auto_named(0.0f, std::numeric_limits<float>::infinity(), 0.0f, 0.0f, "Vice").has_value());

        const auto a1 = store.add_auto_named(100.25f, -200.5f, 15.0f, 405.0f, "Vice Beach");
        const auto a2 = store.add_auto_named(110.0f, -210.0f, 16.0f, -45.0f, "Vice Beach");
        CHECK(a1.has_value() && a1->name == "Vice Beach #1" && std::fabs(a1->heading_deg - 45.0f) < 0.01f);
        CHECK(a2.has_value() && a2->name == "Vice Beach #2" && std::fabs(a2->heading_deg - 315.0f) < 0.01f);
        CHECK(store.size() == 2u);

        ScopedTempDir tmp("saved_locations");
        const auto file_path = tmp.path / "saved_locations.json";
        CHECK(store.save_to_file(file_path));

        SavedLocationStore reloaded;
        CHECK(reloaded.load_from_file(file_path));
        CHECK(reloaded.size() == 2u);
        CHECK(reloaded.locations()[0].name == "Vice Beach #1");
        CHECK(reloaded.locations()[0].zone_name == "Vice Beach");
        CHECK(std::fabs(reloaded.locations()[0].x - 100.25f) < 0.02f);
        CHECK(std::fabs(reloaded.locations()[1].heading_deg - 315.0f) < 0.02f);

        // Removing slot #1 lets add_auto_named reuse #1.
        std::string removed;
        CHECK(!reloaded.remove_at(99u, &removed));
        CHECK(reloaded.remove_at(0u, &removed) && removed == "Vice Beach #1");
        const auto reused = reloaded.add_auto_named(1.0f, 2.0f, 3.0f, 0.0f, "Vice Beach");
        CHECK(reused.has_value() && reused->name == "Vice Beach #1");

        CHECK(reloaded.delete_last(&removed) && removed == "Vice Beach #1");
        reloaded.clear();
        CHECK(reloaded.empty() && !reloaded.delete_last());

        // Malformed JSON rejected.
        CHECK(!reloaded.parse_json("not json"));
        CHECK(!reloaded.parse_json("{\"locations\": [123]}"));

        // Capacity cap enforced.
        for (std::size_t i = 0u; i < kMaxSavedLocations; ++i) {
            CHECK(reloaded.add_auto_named(static_cast<float>(i), 0.0f, 0.0f, 0.0f, "Zone").has_value());
        }
        CHECK(reloaded.size() == kMaxSavedLocations);
        CHECK(!reloaded.add_auto_named(99.0f, 0.0f, 0.0f, 0.0f, "Zone").has_value());
    }
}

void test_object_ped_catalog() {
    using namespace vise_menu;

    // parse_model_name_or_hash64
    {
        uint64_t h = 0u;
        std::string label;
        CHECK(!parse_model_name_or_hash64("", h, label));
        CHECK(!parse_model_name_or_hash64("   \t ", h, label));
        CHECK(!parse_model_name_or_hash64("0x", h, label));
        CHECK(!parse_model_name_or_hash64("0x0", h, label));
        CHECK(!parse_model_name_or_hash64("0xZZZZ", h, label));
        CHECK(!parse_model_name_or_hash64("0x12345678901234567", h, label));

        CHECK(parse_model_name_or_hash64("0xB7431D4F0C0A634F", h, label));
        CHECK(h == 0xB7431D4F0C0A634FULL && label == "Jason (player_jason)");

        CHECK(parse_model_name_or_hash64("0x2C99CD370F6D3C78", h, label));
        CHECK(h == 0x2C99CD370F6D3C78ULL && label == "Construction Lift");

        CHECK(parse_model_name_or_hash64("  0X1234ABCD  ", h, label));
        CHECK(h == 0x1234ABCDULL && label == "0x000000001234ABCD");

        CHECK(parse_model_name_or_hash64("  player_jason  ", h, label));
        CHECK(h == natives::model_hash64("player_jason") && label == "player_jason");
    }

    // parse_hash32_or_name
    {
        uint32_t h32 = 0u;
        std::string label;
        CHECK(!parse_hash32_or_name("", h32, label));
        CHECK(!parse_hash32_or_name("   ", h32, label));
        CHECK(!parse_hash32_or_name("0x", h32, label));
        CHECK(!parse_hash32_or_name("0x0", h32, label));
        CHECK(!parse_hash32_or_name("0x123456789", h32, label));
        CHECK(!parse_hash32_or_name("0xGHIJ", h32, label));

        CHECK(parse_hash32_or_name("0x65D316E0", h32, label));
        CHECK(h32 == 0x65D316E0u && label == "0x65D316E0");

        CHECK(parse_hash32_or_name("  outfits  ", h32, label));
        CHECK(h32 == natives::joaat32("outfits") && label == "outfits");
    }

    // evaluate_human_scale_prop_aabb boundary tiers
    {
        int tier = -1;
        float score = 0.0f;

        // Invalid / non-finite / negative dimensions rejected
        CHECK(!evaluate_human_scale_prop_aabb(std::numeric_limits<float>::quiet_NaN(), 1.0f, 1.0f, true, tier, score));
        CHECK(!evaluate_human_scale_prop_aabb(1.0f, std::numeric_limits<float>::infinity(), 1.0f, true, tier, score));
        CHECK(!evaluate_human_scale_prop_aabb(-0.1f, 1.0f, 1.0f, true, tier, score));

        // Global rejection bounds (< 0.08m or > 14.0m)
        CHECK(!evaluate_human_scale_prop_aabb(0.079f, 0.05f, 0.05f, true, tier, score));
        CHECK(!evaluate_human_scale_prop_aabb(14.01f, 1.0f, 1.0f, true, tier, score));

        // CModelInfo fallback tighter bounds [0.25m, 12.0m]
        CHECK(!evaluate_human_scale_prop_aabb(0.24f, 0.20f, 0.20f, false, tier, score));
        CHECK(!evaluate_human_scale_prop_aabb(12.01f, 1.0f, 1.0f, false, tier, score));
        CHECK(evaluate_human_scale_prop_aabb(0.24f, 0.20f, 0.20f, true, tier, score) && tier == 2);
        CHECK(evaluate_human_scale_prop_aabb(12.01f, 1.0f, 1.0f, true, tier, score) && tier == 2);

        // Tier 0: sweet-spot solid human-scale props (max_dim in [0.55, 4.5], min_dim >= 0.12)
        float peak_score = 0.0f;
        CHECK(evaluate_human_scale_prop_aabb(1.4f, 1.0f, 1.0f, true, tier, peak_score));
        CHECK(tier == 0 && std::isfinite(peak_score));

        CHECK(evaluate_human_scale_prop_aabb(0.55f, 0.12f, 0.20f, false, tier, score));
        CHECK(tier == 0);

        float edge_score = 0.0f;
        CHECK(evaluate_human_scale_prop_aabb(4.5f, 0.12f, 1.0f, false, tier, edge_score));
        CHECK(tier == 0 && peak_score > edge_score);

        // Tier 1: max_dim in [0.25, 7.0] outside Tier 0
        CHECK(evaluate_human_scale_prop_aabb(1.5f, 1.0f, 0.05f, true, tier, score) && tier == 1);  // thin panel
        CHECK(evaluate_human_scale_prop_aabb(0.40f, 0.30f, 0.25f, false, tier, score) && tier == 1);
        CHECK(evaluate_human_scale_prop_aabb(7.0f, 1.5f, 1.5f, false, tier, score) && tier == 1);

        // Tier 2: accepted extremes (world [0.08, 0.25) or (7.0, 14.0]; CModelInfo (7.0, 12.0])
        CHECK(evaluate_human_scale_prop_aabb(0.08f, 0.08f, 0.08f, true, tier, score) && tier == 2);
        CHECK(evaluate_human_scale_prop_aabb(10.0f, 2.0f, 2.0f, false, tier, score) && tier == 2);
        CHECK(evaluate_human_scale_prop_aabb(14.0f, 1.0f, 1.0f, true, tier, score) && tier == 2);
    }

    // Verified static catalog invariants
    CHECK(kVerifiedPropCatalog.size() == 2u);
    CHECK(kVerifiedPedCatalog.size() == 6u);
    CHECK(kWardrobeStripTags.size() == 10u);
    CHECK(kFacialMoodPresets.size() == 10u);
    CHECK(kFacialMoodPresets[0].mood_hash == 0u);
}

void test_wardrobe_and_ped_catalog_data() {
    using namespace vise_menu;

    // ped_catalog_data invariants
    {
        using namespace vise_menu::ped_catalog;

        CHECK(kPedCategories.size() == 9u);
        CHECK(kPedCatalog.size() == 2530u);
        CHECK(find_ped_catalog_entry(0u) == nullptr);
        CHECK(std::string_view(lookup_ped_catalog_name(0u)).empty());
        CHECK(find_ped_catalog_entry(0x0102030405060708ULL) == nullptr);

        uint32_t expected_first = 0u;
        for (uint8_t cat_idx = 0u; cat_idx < static_cast<uint8_t>(kPedCategories.size()); ++cat_idx) {
            const auto& cat = kPedCategories[cat_idx];
            CHECK(cat.name != nullptr && std::string_view(cat.name).size() > 0u);
            CHECK(cat.first_index == expected_first);
            CHECK(cat.count > 0u);
            for (uint32_t i = cat.first_index; i < cat.first_index + cat.count; ++i) {
                CHECK(i < kPedCatalog.size());
                CHECK(kPedCatalog[i].category_idx == cat_idx);
            }
            expected_first += cat.count;
        }
        CHECK(expected_first == kPedCatalog.size());

        for (const auto& entry : kPedCatalog) {
            CHECK(entry.name != nullptr && std::string_view(entry.name).size() > 0u);
            CHECK(entry.model_hash64 != 0u);
            const auto* found = find_ped_catalog_entry(entry.model_hash64);
            CHECK(found != nullptr && found->model_hash64 == entry.model_hash64);
            CHECK(std::string_view(lookup_ped_catalog_name(entry.model_hash64)).size() > 0u);
        }

        // lookup_known_ped_name falls back to ped_catalog_data for non-protagonist NPCs
        CHECK(std::string_view(lookup_known_ped_name(kPedCatalog[6].model_hash64)) == kPedCatalog[6].name);
    }

    // wardrobe_catalog_data invariants
    {
        using namespace vise_menu::wardrobe_catalog;

        CHECK(kWardrobeCategories.size() == 43u);
        CHECK(kWardrobeItems.size() == 6311u);
        CHECK(find_wardrobe_item(0u) == nullptr);
        CHECK(find_wardrobe_item(0xDEADBEEFu) == nullptr);

        for (const auto& cat : kWardrobeCategories) {
            CHECK(cat.name != nullptr && std::string_view(cat.name).size() > 0u);
            CHECK(cat.group <= 1u);
        }

        bool saw_variant_item = false;
        bool saw_unnamed_item = false;
        for (const auto& item : kWardrobeItems) {
            CHECK(item.item_hash != 0u);
            CHECK(item.category_idx < kWardrobeCategories.size());
            CHECK(item.name_idx < kWardrobeStrings.size());
            CHECK(item.variant_idx < kWardrobeStrings.size());
            CHECK(item.gender <= 2u);

            const auto* found = find_wardrobe_item(item.item_hash);
            CHECK(found != nullptr && found->item_hash == item.item_hash);

            if (!saw_variant_item && item.variant_idx != 0u) {
                const std::string lbl = format_wardrobe_item_label(item);
                CHECK(!lbl.empty() && lbl.find(" (") != std::string::npos);
                saw_variant_item = true;
            }
            if (!saw_unnamed_item && item.name_idx == 0u) {
                const std::string lbl = format_wardrobe_item_label(item);
                CHECK(lbl.rfind("Item 0x", 0u) == 0u || lbl.rfind("Outfit 0x", 0u) == 0u);
                saw_unnamed_item = true;
            }
        }
        CHECK(saw_variant_item);
        CHECK(saw_unnamed_item);

        // Gender matching logic
        const WardrobeCatalogItem unisex{1u, 0u, 0u, 0u, 0u};
        const WardrobeCatalogItem male{2u, 0u, 0u, 0u, 1u};
        const WardrobeCatalogItem female{3u, 0u, 0u, 0u, 2u};
        CHECK(item_matches_gender(unisex, true, false) && item_matches_gender(unisex, false, false));
        CHECK(item_matches_gender(male, true, false) && !item_matches_gender(male, false, false));
        CHECK(item_matches_gender(male, false, true));
        CHECK(!item_matches_gender(female, true, false) && item_matches_gender(female, false, false));
        CHECK(item_matches_gender(female, true, true));
    }
}

void test_wardrobe_random_planner() {
    using namespace vise_menu::wardrobe_random;
    namespace wc = vise_menu::wardrobe_catalog;

    // Slot table: each slot maps to distinct categories that never conflict across slots.
    CHECK(kAllRandomSlotsMask == 0x7Fu);
    for (std::size_t a = 0u; a < kRandomSlotCount; ++a) {
        CHECK(random_slot_bit(a) == (1u << a));
        for (std::size_t i = 0u; i < kRandomSlots[a].cat_count; ++i) {
            const uint16_t ca = kRandomSlots[a].cats[i];
            CHECK(ca < wc::kWardrobeCategories.size());
            CHECK(random_slot_for_category(ca) == a);
            for (std::size_t b = a + 1u; b < kRandomSlotCount; ++b) {
                for (std::size_t j = 0u; j < kRandomSlots[b].cat_count; ++j) {
                    const uint16_t cb = kRandomSlots[b].cats[j];
                    CHECK(!vise_menu::wardrobe_logic::wardrobe_categories_conflict(ca, cb));
                    CHECK(!vise_menu::wardrobe_logic::wardrobe_categories_conflict(cb, ca));
                }
            }
        }
    }
    CHECK(random_slot_bit(kRandomSlotCount) == 0u);
    CHECK(!random_slot_for_category(29u).has_value()); // full-body outfits are not rolled
    CHECK(!random_slot_for_category(8u).has_value());

    // Seeded RNG is deterministic and stays in range.
    WardrobeRng r1{42u};
    WardrobeRng r2{42u};
    for (int i = 0; i < 64; ++i) {
        const uint32_t a = r1.below(7u);
        CHECK(a == r2.below(7u));
        CHECK(a < 7u);
    }
    CHECK(r1.below(0u) == 0u);

    struct MockItem {
        uint32_t item_hash;
        uint16_t category_idx;
        uint8_t gender;
    };
    const std::vector<MockItem> items{
        {0x100u, 31u, 1u}, {0x101u, 31u, 1u}, {0x102u, 31u, 2u},      // hair
        {0x200u, 17u, 0u}, {0x201u, 17u, 0u},                         // hats
        {0x300u, 0u, 1u}, {0x301u, 3u, 1u},                           // tops
        {0x400u, 10u, 1u}, {0x401u, 11u, 2u},                         // legs
        {0x500u, 15u, 1u},                                            // shoes (only one)
        {0x600u, 29u, 1u},                                            // outfit: never rolled
        {vise_menu::wardrobe_logic::kWardrobeBodyMaleItem, 31u, 1u},  // body: never rolled
    };
    auto male_only = [](const MockItem& it) noexcept { return it.gender != 2u; };
    auto none_worn = [](uint32_t) noexcept { return false; };

    // Full reroll: at most one item per slot, gender filtered, never outfits or body.
    {
        RandomLastPicks last{};
        WardrobeRng rng{7u};
        const auto picks = plan_random_outfit(items, kAllRandomSlotsMask, 0u, last, rng, male_only, none_worn);
        CHECK(picks.size() == 5u); // Hair, Hat, Top, Legs, Shoes (no glasses or jackets in the mock)
        uint32_t seen = 0u;
        for (const auto& p : picks) {
            CHECK((seen & random_slot_bit(p.slot)) == 0u);
            seen |= random_slot_bit(p.slot);
            CHECK(p.item_index < items.size() && items[p.item_index].item_hash == p.item_hash);
            CHECK(random_slot_has_category(p.slot, items[p.item_index].category_idx));
            CHECK(items[p.item_index].gender != 2u);
            CHECK(p.item_hash != 0x600u && p.item_hash != vise_menu::wardrobe_logic::kWardrobeBodyMaleItem);
            CHECK(last[p.slot] == p.item_hash);
        }
        // Shoes had one candidate and it is now the last pick: the next roll skips the slot.
        const auto again = plan_random_outfit(items, random_slot_bit(6u), 0u, last, rng, male_only, none_worn);
        CHECK(again.empty());
    }

    // Same seed, same plan.
    {
        RandomLastPicks la{};
        RandomLastPicks lb{};
        WardrobeRng ra{1234u};
        WardrobeRng rb{1234u};
        const auto pa = plan_random_outfit(items, kAllRandomSlotsMask, 0u, la, ra, male_only, none_worn);
        const auto pb = plan_random_outfit(items, kAllRandomSlotsMask, 0u, lb, rb, male_only, none_worn);
        CHECK(pa.size() == pb.size());
        for (std::size_t i = 0u; i < pa.size() && i < pb.size(); ++i) {
            CHECK(pa[i].item_hash == pb[i].item_hash && pa[i].slot == pb[i].slot);
        }
    }

    // Locks: locked slots are never rolled, even when asked for directly.
    {
        RandomLastPicks last{};
        WardrobeRng rng{99u};
        const uint32_t lock = random_slot_bit(0u) | random_slot_bit(6u); // Hair + Shoes
        const auto picks = plan_random_outfit(items, kAllRandomSlotsMask, lock, last, rng, male_only, none_worn);
        for (const auto& p : picks) {
            CHECK(p.slot != 0u && p.slot != 6u);
        }
        CHECK(last[0] == 0u && last[6] == 0u);
        CHECK(plan_random_outfit(items, random_slot_bit(0u), lock, last, rng, male_only, none_worn).empty());
    }

    // Single slot: never the worn item nor the previous pick, alternating between two hairs.
    {
        RandomLastPicks last{};
        WardrobeRng rng{5u};
        auto any_gender = [](const MockItem&) noexcept { return true; };
        auto worn_102 = [](uint32_t h) noexcept { return h == 0x102u; };
        uint32_t prev = 0u;
        for (int i = 0; i < 16; ++i) {
            const auto picks = plan_random_outfit(items, random_slot_bit(0u), 0u, last, rng, any_gender, worn_102);
            CHECK(picks.size() == 1u);
            if (!picks.empty()) {
                CHECK(picks[0].slot == 0u);
                CHECK(picks[0].item_hash == 0x100u || picks[0].item_hash == 0x101u);
                CHECK(picks[0].item_hash != prev);
                prev = picks[0].item_hash;
            }
        }
        // Only worn candidates left: nothing is picked.
        auto all_worn = [](uint32_t) noexcept { return true; };
        CHECK(plan_random_outfit(items, random_slot_bit(0u), 0u, last, rng, any_gender, all_worn).empty());
    }

    // Real catalog: both protagonists get a full roll over every slot that has items.
    for (const bool is_male : {true, false}) {
        RandomLastPicks last{};
        WardrobeRng rng{is_male ? 11u : 22u};
        auto eligible = [is_male](const wc::WardrobeCatalogItem& it) noexcept {
            return wc::item_matches_gender(it, is_male, false);
        };
        const auto picks = plan_random_outfit(wc::kWardrobeItems, kAllRandomSlotsMask, 0u, last, rng, eligible, none_worn);
        CHECK(picks.size() >= 5u);
        for (const auto& p : picks) {
            CHECK(p.item_index < wc::kWardrobeItems.size());
            const auto& it = wc::kWardrobeItems[p.item_index];
            CHECK(it.item_hash == p.item_hash);
            CHECK(random_slot_has_category(p.slot, it.category_idx));
            CHECK(wc::item_matches_gender(it, is_male, false));
        }
    }
}

void test_wardrobe_logic() {
    using namespace vise_menu;
    using namespace vise_menu::wardrobe_logic;

    // 1. Container selection: Lucia requested when only Jason exists must fail cleanly.
    struct MockContainer {
        bool is_male = true;
    };
    const std::vector<MockContainer> empty_containers{};
    CHECK(!select_wardrobe_container_index(empty_containers, 0, false).has_value());
    CHECK(!select_wardrobe_container_index(empty_containers, 1, true).has_value());
    CHECK(!select_wardrobe_container_index(empty_containers, -1, true).has_value());

    const std::vector<MockContainer> jason_only{{true}};
    CHECK(!select_wardrobe_container_index(jason_only, /*want_male=*/0, /*resolved_is_male=*/false).has_value());
    const auto jason_exact = select_wardrobe_container_index(jason_only, /*want_male=*/1, /*resolved_is_male=*/false);
    CHECK(jason_exact.has_value() && *jason_exact == 0u);
    const auto auto_fallback = select_wardrobe_container_index(jason_only, /*want_male=*/-1, /*resolved_is_male=*/false);
    CHECK(auto_fallback.has_value() && *auto_fallback == 0u);

    const std::vector<MockContainer> lucia_only{{false}};
    CHECK(!select_wardrobe_container_index(lucia_only, /*want_male=*/1, /*resolved_is_male=*/true).has_value());
    const auto lucia_exact = select_wardrobe_container_index(lucia_only, /*want_male=*/0, /*resolved_is_male=*/true);
    CHECK(lucia_exact.has_value() && *lucia_exact == 0u);

    const std::vector<MockContainer> both_protags{{true}, {false}};
    const auto pick_lucia = select_wardrobe_container_index(both_protags, /*want_male=*/0, /*resolved_is_male=*/true);
    CHECK(pick_lucia.has_value() && *pick_lucia == 1u);
    const auto pick_jason = select_wardrobe_container_index(both_protags, /*want_male=*/1, /*resolved_is_male=*/false);
    CHECK(pick_jason.has_value() && *pick_jason == 0u);
    const auto auto_lucia = select_wardrobe_container_index(both_protags, /*want_male=*/-1, /*resolved_is_male=*/false);
    CHECK(auto_lucia.has_value() && *auto_lucia == 1u);

    // 2. Layered shirt + full-body jumpsuit stripping (no unequipped==0 gate, no duplicates, body protected).
    struct MockItem {
        uint32_t item_hash = 0u;
        bool worn = false;
    };
    constexpr uint32_t kShirtHash    = 0x11110001u;
    constexpr uint32_t kJumpsuitHash = 0x11110002u;
    constexpr uint32_t kPantsHash    = 0x11110003u;
    constexpr uint32_t kHatHash      = 0x11110004u;
    constexpr uint32_t kUnwornShirt  = 0x11110005u;

    const auto lookup_cat = [](uint32_t h) noexcept -> std::optional<uint16_t> {
        switch (h) {
            case kShirtHash:    return static_cast<uint16_t>(0u);  // T-Shirts & Tops
            case kJumpsuitHash: return static_cast<uint16_t>(8u);  // Dresses & Jumpsuits (full-body)
            case kPantsHash:    return static_cast<uint16_t>(10u); // Pants
            case kHatHash:      return static_cast<uint16_t>(17u); // Hats & Caps
            case kUnwornShirt:  return static_cast<uint16_t>(1u);  // Shirts
            default:            return std::nullopt;
        }
    };

    const std::vector<MockItem> layered_items{
        {kWardrobeBodyFemaleItem, true}, // idx 0: body (must never be stripped)
        {kShirtHash,              true}, // idx 1: layered shirt
        {kJumpsuitHash,           true}, // idx 2: full-body jumpsuit
        {kPantsHash,              true}, // idx 3: pants
        {kHatHash,                true}, // idx 4: hat
        {kUnwornShirt,           false}, // idx 5: unworn shirt
    };

    const auto strip_shirt = plan_wardrobe_strip(layered_items, natives::joaat32("shirts_full"), true, lookup_cat);
    CHECK(strip_shirt.affects_full_body);
    CHECK(strip_shirt.should_clear_story_overrides);
    CHECK(strip_shirt.item_indices.size() == 2u);
    CHECK(strip_shirt.item_indices[0] == 1u && strip_shirt.item_indices[1] == 2u);

    const auto strip_pants = plan_wardrobe_strip(layered_items, natives::joaat32("pants"), true, lookup_cat);
    CHECK(strip_pants.affects_full_body);
    CHECK(strip_pants.item_indices.size() == 2u);
    CHECK(strip_pants.item_indices[0] == 2u && strip_pants.item_indices[1] == 3u);

    const auto strip_outfits = plan_wardrobe_strip(layered_items, natives::joaat32("outfits"), true, lookup_cat);
    CHECK(strip_outfits.affects_full_body);
    CHECK(strip_outfits.item_indices.size() == 1u && strip_outfits.item_indices[0] == 2u);

    const auto strip_hats = plan_wardrobe_strip(layered_items, natives::joaat32("hats"), true, lookup_cat);
    CHECK(!strip_hats.affects_full_body);
    CHECK(strip_hats.should_clear_story_overrides);
    CHECK(strip_hats.item_indices.size() == 1u && strip_hats.item_indices[0] == 4u);

    const std::vector<MockItem> body_only{{kWardrobeBodyMaleItem, true}};
    const auto strip_hat_empty = plan_wardrobe_strip(body_only, natives::joaat32("hats"), true, lookup_cat);
    CHECK(strip_hat_empty.item_indices.empty() && !strip_hat_empty.should_clear_story_overrides);
    const auto strip_outfit_empty = plan_wardrobe_strip(body_only, natives::joaat32("outfits"), true, lookup_cat);
    CHECK(strip_outfit_empty.item_indices.empty() && strip_outfit_empty.should_clear_story_overrides);
    const auto strip_outfit_noclear = plan_wardrobe_strip(body_only, natives::joaat32("outfits"), false, lookup_cat);
    CHECK(strip_outfit_noclear.item_indices.empty() && !strip_outfit_noclear.should_clear_story_overrides);

    // 3. kWardrobeStripTags category mapping coverage and invariants.
    CHECK(kWardrobeStripTags.size() == 10u);
    std::unordered_set<uint32_t> seen_tags;
    for (const auto& entry : kWardrobeStripTags) {
        CHECK(entry.tag_name != nullptr && entry.display_name != nullptr);
        CHECK(entry.tag_hash == natives::joaat32(entry.tag_name));
        CHECK(seen_tags.insert(entry.tag_hash).second);

        int matched_clothing = 0;
        for (uint16_t cat = 0u; cat <= 29u; ++cat) {
            if (wardrobe_category_matches_strip_tag(entry.tag_hash, cat)) {
                ++matched_clothing;
            }
        }
        CHECK(matched_clothing > 0);

        // Hair & body categories (31..42) must never be matched by clothing strip tags.
        for (uint16_t cat = 31u; cat <= 42u; ++cat) {
            CHECK(!wardrobe_category_matches_strip_tag(entry.tag_hash, cat));
            CHECK(!wardrobe_category_should_strip(entry.tag_hash, cat));
        }
    }

    // Every clothing category 0..29 maps to exactly one kWardrobeStripTags entry.
    for (uint16_t cat = 0u; cat <= 29u; ++cat) {
        int owners = 0;
        for (const auto& entry : kWardrobeStripTags) {
            if (wardrobe_category_matches_strip_tag(entry.tag_hash, cat)) {
                ++owners;
            }
        }
        CHECK(owners == 1);
    }

    CHECK(strip_tag_affects_full_body(natives::joaat32("outfits")));
    CHECK(strip_tag_affects_full_body(natives::joaat32("shirts_full")));
    CHECK(strip_tag_affects_full_body(natives::joaat32("pants")));
    CHECK(!strip_tag_affects_full_body(natives::joaat32("hats")));
    CHECK(!strip_tag_affects_full_body(natives::joaat32("coats")));
    CHECK(!wardrobe_category_matches_strip_tag(0u, 0u));
    CHECK(!wardrobe_category_matches_strip_tag(natives::joaat32("unknown_slot"), 8u));

    // Body-place conflict resolution & live-dressing piece list assembly.
    CHECK(wardrobe_categories_conflict(0u, 1u));   // T-Shirt vs Shirt (both kPlaceTop)
    CHECK(wardrobe_categories_conflict(0u, 6u));   // Bra replaces Top so it shows
    CHECK(!wardrobe_categories_conflict(6u, 0u));  // Top layers over Bra
    CHECK(wardrobe_categories_conflict(1u, 8u));   // Dress replaces Shirt
    CHECK(wardrobe_categories_conflict(11u, 8u));  // Dress replaces Shorts
    CHECK(!wardrobe_categories_conflict(1u, 11u)); // Shirt and Shorts coexist
    CHECK(!wardrobe_categories_conflict(1u, 31u)); // Hair never conflicts with Shirt
    CHECK(wardrobe_categories_conflict(31u, 31u)); // Hair replaces Hair
    CHECK(!wardrobe_categories_conflict(31u, 32u));// Hairstyle and Hair Color coexist

    // MetaPed category mapping: clothing populates categories, hair/hair color stays empty.
    {
        std::vector<uint32_t> shirt_cats;
        append_metaped_categories_for_wardrobe_category(1u, shirt_cats);
        CHECK(!shirt_cats.empty());
        std::vector<uint32_t> hair_cats;
        append_metaped_categories_for_wardrobe_category(31u, hair_cats);
        append_metaped_categories_for_wardrobe_category(32u, hair_cats);
        CHECK(hair_cats.empty());
    }

    // Session live-dressed list replaces conflicting pieces while preserving non-conflicting
    // worn inventory pieces and never including base body items.
    {
        struct MockInvItem { uint32_t item_hash; bool worn; };
        const std::vector<MockInvItem> inv_items = {
            {kWardrobeBodyFemaleItem, true},
            {0x1001u, true}, // worn tank top (cat 0)
            {0x1002u, true}, // worn shorts (cat 11)
            {0x1003u, true}, // worn shoes (cat 15)
            {0x1004u, false}, // unworn jacket (cat 4)
        };
        auto lookup = [](uint32_t h) -> std::optional<uint16_t> {
            switch (h) {
                case 0x1001u: return uint16_t{0u};
                case 0x1002u: return uint16_t{11u};
                case 0x1003u: return uint16_t{15u};
                case 0x1004u: return uint16_t{4u};
                case 0x2001u: return uint16_t{1u};  // Classic Fit Shirt (cat 1)
                case 0x2002u: return uint16_t{32u}; // Ash Blonde hair color (cat 32)
                case 0x2003u: return uint16_t{8u};  // Dress (cat 8)
                default: return std::nullopt;
            }
        };
        std::vector<uint32_t> session;
        // 1. Equip unowned shirt -> replaces worn tank top (0x1001), keeps shorts & shoes.
        auto p1 = build_live_dress_piece_list(inv_items, session, 0x2001u, true, lookup);
        CHECK(session.size() == 1u && session[0] == 0x2001u);
        CHECK(p1.size() == 3u);
        CHECK(std::find(p1.begin(), p1.end(), 0x2001u) != p1.end());
        CHECK(std::find(p1.begin(), p1.end(), 0x1002u) != p1.end());
        CHECK(std::find(p1.begin(), p1.end(), 0x1003u) != p1.end());
        CHECK(std::find(p1.begin(), p1.end(), 0x1001u) == p1.end());
        CHECK(std::find(p1.begin(), p1.end(), kWardrobeBodyFemaleItem) == p1.end());

        // 2. Equip unowned hair color -> keeps new shirt + shorts + shoes.
        auto p2 = build_live_dress_piece_list(inv_items, session, 0x2002u, true, lookup);
        CHECK(session.size() == 2u);
        CHECK(p2.size() == 4u);
        CHECK(std::find(p2.begin(), p2.end(), 0x2001u) != p2.end());
        CHECK(std::find(p2.begin(), p2.end(), 0x2002u) != p2.end());

        // 3. Equip dress -> replaces both new shirt and worn shorts, keeps hair color & shoes,
        //    and places the newly selected item (0x2003u) LAST so LookFillItem applies it last.
        auto p3 = build_live_dress_piece_list(inv_items, session, 0x2003u, true, lookup);
        CHECK(session.size() == 2u);
        CHECK(std::find(p3.begin(), p3.end(), 0x2003u) != p3.end());
        CHECK(!p3.empty() && p3.back() == 0x2003u);
        CHECK(std::find(p3.begin(), p3.end(), 0x2002u) != p3.end());
        CHECK(std::find(p3.begin(), p3.end(), 0x1003u) != p3.end());
        CHECK(std::find(p3.begin(), p3.end(), 0x2001u) == p3.end());
        CHECK(std::find(p3.begin(), p3.end(), 0x1002u) == p3.end());

        // 4. Cross-category cleanup helper strips conflicting OTHER categories without
        //    stripping the target item's own category (preventing topless flash on Shirt->Shirt).
        std::vector<uint32_t> shirt_other;
        append_conflicting_other_metaped_categories(1u /*Shirts*/, shirt_other);
        CHECK(std::find(shirt_other.begin(), shirt_other.end(), 0x1B3E549Cu /*shirts*/) == shirt_other.end());
        CHECK(std::find(shirt_other.begin(), shirt_other.end(), 0x3F50F104u /*tanktops*/) != shirt_other.end());
        CHECK(std::find(shirt_other.begin(), shirt_other.end(), 0xB7174333u /*tshirts*/) != shirt_other.end());

        std::vector<uint32_t> pants_other;
        append_conflicting_other_metaped_categories(10u /*Pants*/, pants_other);
        CHECK(std::find(pants_other.begin(), pants_other.end(), 0x1D4C528Au /*pants*/) == pants_other.end());
        CHECK(std::find(pants_other.begin(), pants_other.end(), 0x917311A8u /*shorts*/) != pants_other.end());
    }
}

void test_carry_smoothing_and_sanitization() {
    using namespace vise_menu;

    const double qnan = std::numeric_limits<double>::quiet_NaN();
    const double pinf = std::numeric_limits<double>::infinity();
    const double ninf = -std::numeric_limits<double>::infinity();
    const float  fnan = std::numeric_limits<float>::quiet_NaN();
    const float  finf = std::numeric_limits<float>::infinity();

    CHECK(sanitize_carry_dt(qnan) == 0.0);
    CHECK(sanitize_carry_dt(pinf) == 0.0);
    CHECK(sanitize_carry_dt(ninf) == 0.0);
    CHECK(sanitize_carry_dt(-0.5) == 0.0);
    CHECK(sanitize_carry_dt(0.0) == 0.0);
    CHECK(std::fabs(sanitize_carry_dt(0.016) - 0.016) < 1e-12);
    CHECK(std::fabs(sanitize_carry_dt(5.0) - kMaxCarrySmoothDt) < 1e-12);

    // Initial snap when has_pos is false.
    vise::Vec3 hold{0.0f, 0.0f, 0.0f};
    bool has_pos = false;
    const vise::Vec3 target1{10.0f, 20.0f, 30.0f};
    CHECK(step_carry_hold_position(hold, has_pos, target1, 0.016));
    CHECK(has_pos && is_finite_vec3(hold));
    CHECK(hold.x == 10.0f && hold.y == 20.0f && hold.z == 30.0f);

    // Smooth step with normal dt moves strictly toward target2.
    const vise::Vec3 target2{20.0f, 20.0f, 30.0f};
    CHECK(step_carry_hold_position(hold, has_pos, target2, 0.016));
    CHECK(is_finite_vec3(hold));
    CHECK(hold.x > 10.0f && hold.x < 20.0f);

    // NaN dt must not propagate NaN into hold_pos.
    const vise::Vec3 target3{42.0f, -15.0f, 7.5f};
    CHECK(step_carry_hold_position(hold, has_pos, target3, qnan));
    CHECK(is_finite_vec3(hold));
    CHECK(hold.x == 42.0f && hold.y == -15.0f && hold.z == 7.5f);

    // +Inf, -Inf, and negative dt snap cleanly without producing non-finite coords.
    const vise::Vec3 target4{1.0f, 2.0f, 3.0f};
    CHECK(step_carry_hold_position(hold, has_pos, target4, pinf));
    CHECK(is_finite_vec3(hold) && hold.x == 1.0f);
    const vise::Vec3 target5{4.0f, 5.0f, 6.0f};
    CHECK(step_carry_hold_position(hold, has_pos, target5, ninf));
    CHECK(is_finite_vec3(hold) && hold.x == 4.0f);
    const vise::Vec3 target6{7.0f, 8.0f, 9.0f};
    CHECK(step_carry_hold_position(hold, has_pos, target6, -1.0));
    CHECK(is_finite_vec3(hold) && hold.x == 7.0f);

    // Large finite dt clamps to 0.1s.
    hold = {0.0f, 0.0f, 0.0f};
    has_pos = true;
    CHECK(step_carry_hold_position(hold, has_pos, vise::Vec3{10.0f, 0.0f, 0.0f}, 5.0));
    const float expected_x = 10.0f * (1.0f - std::exp(-kCarrySmoothRate * static_cast<float>(kMaxCarrySmoothDt)));
    CHECK(is_finite_vec3(hold) && std::fabs(hold.x - expected_x) < 1e-4f);

    // Corrupted hold_pos recovers cleanly to finite target.
    hold = {fnan, finf, -finf};
    has_pos = true;
    CHECK(step_carry_hold_position(hold, has_pos, target1, 0.016));
    CHECK(is_finite_vec3(hold) && hold.x == 10.0f && hold.y == 20.0f && hold.z == 30.0f);

    // Non-finite target_pos is rejected without corrupting existing hold_pos.
    CHECK(!step_carry_hold_position(hold, has_pos, vise::Vec3{fnan, 0.0f, 0.0f}, 0.016));
    CHECK(is_finite_vec3(hold) && hold.x == 10.0f);
    CHECK(!step_carry_hold_position(hold, has_pos, vise::Vec3{0.0f, finf, 0.0f}, 0.016));
    CHECK(is_finite_vec3(hold) && hold.y == 20.0f);

    // Extreme coordinate delta that overflows float subtraction falls back cleanly.
    const float fmax = std::numeric_limits<float>::max();
    hold = {-fmax, 0.0f, 0.0f};
    has_pos = true;
    CHECK(step_carry_hold_position(hold, has_pos, vise::Vec3{fmax, 1.0f, 2.0f}, 0.016));
    CHECK(is_finite_vec3(hold) && hold.x == fmax);
}

void test_replaced_ped_action() {
    using vise_menu::ReplacedPedAction;
    using vise_menu::classify_replaced_player_ped;

    CHECK(classify_replaced_player_ped(false, false, false) == ReplacedPedAction::None);
    CHECK(classify_replaced_player_ped(false, false, true) == ReplacedPedAction::None);
    CHECK(classify_replaced_player_ped(true, true, true) == ReplacedPedAction::None);
    CHECK(classify_replaced_player_ped(true, true, false) == ReplacedPedAction::None);
    CHECK(classify_replaced_player_ped(true, false, true) == ReplacedPedAction::ParkStoryProtagonist);
    CHECK(classify_replaced_player_ped(true, false, false) == ReplacedPedAction::DeleteMorphedPed);
    CHECK(vise_menu::kScriptTokenScanBatchesPerCall >= 8u);
    CHECK(vise_menu::kScriptTokenScanBatchesPerCall <= 64u);
}

void test_script_task_token_cache() {
    using namespace vise_menu;

    ScriptTaskTokenCache<4u> cache;
    constexpr std::uintptr_t kProgA = 0x100000u;
    constexpr std::uintptr_t kProgB = 0x200000u;
    constexpr std::uintptr_t kTab1  = 0x500000u;
    constexpr std::uintptr_t kTab2  = 0x600000u;
    constexpr std::uint64_t  kHash1 = 0x1111222233334444ull;
    constexpr std::uint64_t  kHash2 = 0x5555666677778888ull;

    CHECK(cache.lookup(kProgA, kTab1, 4u, kHash1) == 0u);

    // Zero / invalid keys or token are ignored.
    cache.insert(0u, kTab1, 4u, kHash1, 10u);
    cache.insert(kProgA, 0u, 4u, kHash1, 10u);
    cache.insert(kProgA, kTab1, 0u, kHash1, 10u);
    cache.insert(kProgA, kTab1, 4u, 0u, 10u);
    cache.insert(kProgA, kTab1, 4u, kHash1, 0u);
    CHECK(cache.lookup(kProgA, kTab1, 4u, kHash1) == 0u);

    // Exact match hits.
    cache.insert(kProgA, kTab1, 4u, kHash1, 42u);
    CHECK(cache.lookup(kProgA, kTab1, 4u, kHash1) == 42u);

    // Mismatch on prog, tab, range_count, or hash must miss.
    CHECK(cache.lookup(kProgB, kTab1, 4u, kHash1) == 0u);
    CHECK(cache.lookup(kProgA, kTab2, 4u, kHash1) == 0u);
    CHECK(cache.lookup(kProgA, kTab1, 5u, kHash1) == 0u);
    CHECK(cache.lookup(kProgA, kTab1, 4u, kHash2) == 0u);

    // Reused scrProgram* address with new tab or range_count updates in place.
    cache.insert(kProgA, kTab2, 6u, kHash1, 99u);
    CHECK(cache.lookup(kProgA, kTab1, 4u, kHash1) == 0u);
    CHECK(cache.lookup(kProgA, kTab2, 6u, kHash1) == 99u);

    // Ring buffer wrap-around evicts oldest slot cleanly.
    cache.insert(kProgB, kTab1, 2u, kHash1, 101u);
    cache.insert(kProgB, kTab1, 2u, kHash2, 102u);
    cache.insert(0x300000u, kTab1, 3u, kHash1, 103u);
    cache.insert(0x400000u, kTab1, 3u, kHash1, 104u); // evicts slot 0 (kProgA, kHash1)
    CHECK(cache.lookup(kProgA, kTab2, 6u, kHash1) == 0u);
    CHECK(cache.lookup(kProgB, kTab1, 2u, kHash1) == 101u);
    CHECK(cache.lookup(0x400000u, kTab1, 3u, kHash1) == 104u);

    cache.clear();
    CHECK(cache.lookup(0x400000u, kTab1, 3u, kHash1) == 0u);
}


void test_fuzzer_ub_and_control_char_regressions() {
    using namespace vise_menu;

    // 1. MenuSettingsStore: 1e308 in ui/tuning/bookmarks must not trigger float-cast-overflow
    //    and bookmarks with non-finite/out-of-float-range coordinates must be rejected.
    {
        MenuProfileData parsed{};
        const char* repro1 =
            "{\"ui\":{\"theme\":1e308,\"width\":1e308},"
            "\"bookmarks\":[{\"name\":\"X\",\"x\":1e308,\"y\":0,\"z\":0}]}";
        CHECK(MenuSettingsStore::parse_json(repro1, parsed));
        CHECK(parsed.ui.theme >= 0 && parsed.ui.theme < static_cast<int>(ThemeId::Count));
        CHECK(std::isfinite(parsed.ui.width) && parsed.ui.width >= 0.18f && parsed.ui.width <= 0.30f);
        CHECK(parsed.bookmarks.empty());

        // Extreme positive/negative doubles across ui, tuning, and mixed bookmarks.
        MenuProfileData parsed2{};
        const char* repro1b =
            "{\"ui\":{\"theme\":-1e308,\"pos_x\":1e308,\"pos_y\":-1e308,\"ui_scale\":1e308,"
            "\"menu_opacity\":1e308,\"toggle_vk\":1e308,\"gamepad_combo\":1e308},"
            "\"tuning\":{\"fast_run_mult\":1e308,\"boost_speed\":-1e308,\"longarm_carry_limit\":1e308,"
            "\"noclip_speed\":1e308,\"freecam_speed\":1e308,\"noclip_hotkey_vk\":1e308,"
            "\"freecam_hotkey_vk\":-1e308,\"waypoint_tp_hotkey_vk\":1e308,"
            "\"heal_hotkey_vk\":1e308,\"firstperson_hotkey_vk\":1e308},"
            "\"bookmarks\":["
            "{\"name\":\"BadX\",\"x\":1e308,\"y\":0,\"z\":0},"
            "{\"name\":\"BadY\",\"x\":0,\"y\":-1e308,\"z\":0},"
            "{\"name\":\"BadZ\",\"x\":0,\"y\":0,\"z\":1e308},"
            "{\"name\":\"Valid\",\"x\":12.5,\"y\":-4.0,\"z\":3.25,\"heading_rad\":1e308}"
            "]}";
        CHECK(MenuSettingsStore::parse_json(repro1b, parsed2));
        CHECK(parsed2.bookmarks.size() == 1u);
        CHECK(parsed2.bookmarks[0].name == "Valid");
        CHECK(std::isfinite(parsed2.bookmarks[0].x) && parsed2.bookmarks[0].x == 12.5f);
        CHECK(std::isfinite(parsed2.bookmarks[0].y) && parsed2.bookmarks[0].y == -4.0f);
        CHECK(std::isfinite(parsed2.bookmarks[0].z) && parsed2.bookmarks[0].z == 3.25f);
        CHECK(std::isfinite(parsed2.bookmarks[0].heading_rad) && parsed2.bookmarks[0].heading_rad == 0.0f);
    }

    // 2. VehicleFavoritesStore: 1e308 in top_speed_mult and lights_mode must not trigger UB.
    {
        VehicleFavoritesStore store;
        const char* repro2 =
            "{\"presets\":[{\"name\":\"P\",\"model\":\"adder\",\"top_speed_mult\":1e308,\"lights_mode\":1e308}]}";
        CHECK(store.parse_json(repro2));
        CHECK(store.presets().size() == 1u);
        const auto& pr = store.presets()[0];
        CHECK(pr.name == "P");
        CHECK(pr.model == "adder");
        CHECK(std::isfinite(pr.top_speed_mult) && pr.top_speed_mult == 1.0f);
        CHECK(pr.lights_mode == 0);

        VehicleFavoritesStore reloaded;
        CHECK(reloaded.parse_json(store.serialize_json()));
        CHECK(reloaded.presets().size() == 1u);
        CHECK(reloaded.presets()[0].top_speed_mult == 1.0f);
        CHECK(reloaded.presets()[0].lights_mode == 0);
    }

    // 3. VehicleFavoritesStore: control bytes (< 0x20, e.g. NUL) in favorites/presets/recent
    //    must be stripped during parse_json so serialize_json + parse_json round-trips losslessly.
    {
        VehicleFavoritesStore store;
        const std::string repro3(
            "{\"favorites\":[\"adder\",\"ZENTORNO\",\" \x00 \"]}",
            sizeof("{\"favorites\":[\"adder\",\"ZENTORNO\",\" \x00 \"]}") - 1u);
        CHECK(store.parse_json(repro3));
        CHECK(store.favorites().size() == 2u);
        CHECK(store.favorites()[0] == "adder");
        CHECK(store.favorites()[1] == "zentorno");

        VehicleFavoritesStore reloaded;
        const std::string serialized = store.serialize_json();
        CHECK(reloaded.parse_json(serialized));
        CHECK(reloaded.favorites() == store.favorites());

        // Also verify embedded control chars in preset name/display_name and recent entries.
        const char repro3b_raw[] =
            "{\"favorites\":[\" \x01" "adder\x00 \"],"
            "\"presets\":[{\"name\":\" \x00" "P\x07 \",\"model\":\" \x02" "adder\x00 \",\"display_name\":\"\x00\"}],"
            "\"recent\":[{\"model\":\"adder\",\"display_name\":\" \x00 \x1f \"}]}";
        const std::string repro3b(repro3b_raw, sizeof(repro3b_raw) - 1u);
        VehicleFavoritesStore store2;
        CHECK(store2.parse_json(repro3b));
        CHECK(store2.favorites().size() == 1u && store2.favorites()[0] == "adder");
        CHECK(store2.presets().size() == 1u);
        CHECK(store2.presets()[0].name == "P");
        CHECK(store2.presets()[0].model == "adder");
        CHECK(store2.presets()[0].display_name == "adder");
        CHECK(store2.recent_spawns().size() == 1u);
        CHECK(store2.recent_spawns()[0].model == "adder");
        CHECK(store2.recent_spawns()[0].display_name == "adder");

        VehicleFavoritesStore reloaded2;
        CHECK(reloaded2.parse_json(store2.serialize_json()));
        CHECK(reloaded2.favorites() == store2.favorites());
        CHECK(reloaded2.presets().size() == 1u && reloaded2.presets()[0].name == "P");
        CHECK(reloaded2.recent_spawns().size() == 1u && reloaded2.recent_spawns()[0].display_name == "adder");
    }

    // 4. SavedLocationStore: 1e308 coordinates are rejected and 1e308 heading_deg defaults to 0.
    {
        SavedLocationStore store;
        const char* repro4 =
            "{\"locations\":["
            "{\"name\":\"Bad\",\"x\":1e308,\"y\":0,\"z\":0},"
            "{\"name\":\"Good\",\"x\":10.0,\"y\":20.0,\"z\":30.0,\"heading_deg\":1e308}"
            "]}";
        CHECK(store.parse_json(repro4));
        CHECK(store.size() == 1u);
        CHECK(store.locations()[0].name == "Good");
        CHECK(std::isfinite(store.locations()[0].x) && store.locations()[0].x == 10.0f);
        CHECK(std::isfinite(store.locations()[0].heading_deg) && store.locations()[0].heading_deg == 0.0f);
    }

    // 5. LoadoutPresetStore: 1e308 in float/u32/position fields must not trigger UB.
    {
        LoadoutPresetStore store;
        const char* repro5 =
            "{\"loadouts\":[{"
            "\"name\":\"Extreme\",\"vehicle_model\":\"adder\","
            "\"paint_primary_mod_hash\":1e308,\"paint_secondary_mod_hash\":-5,"
            "\"primary_weapon_hash\":1e308,\"fast_run_mult\":1e308,"
            "\"has_position\":true,\"pos_x\":1e308,\"pos_y\":0,\"pos_z\":0,\"heading_rad\":1e308"
            "}]}";
        CHECK(store.parse_json(repro5));
        CHECK(store.size() == 1u);
        const auto& lp = store.presets()[0];
        CHECK(lp.name == "Extreme");
        CHECK(lp.paint_primary_mod_hash == 0u);
        CHECK(lp.paint_secondary_mod_hash == 0u);
        CHECK(lp.primary_weapon_hash == 0u);
        CHECK(std::isfinite(lp.fast_run_mult) && lp.fast_run_mult == 1.0f);
        CHECK(!lp.has_position);
        CHECK(std::isfinite(lp.pos_x) && lp.pos_x == 0.0f);
        CHECK(std::isfinite(lp.heading_rad) && lp.heading_rad == 0.0f);
    }
}

void test_world_poi_and_scenario_catalogs_portable() {
    using namespace vise_menu;

    CHECK(kWorldPoiCategories.size() == 16u);
    CHECK(kWorldPoiCatalog.size() == 2757u);
    std::size_t poi_total = 0u;
    for (const auto& cat : kWorldPoiCategories) {
        CHECK(cat.count > 0u);
        std::size_t matched = 0u;
        for (const auto& entry : kWorldPoiCatalog) {
            if (std::string_view(entry.category) == cat.id) {
                ++matched;
                CHECK(entry.name != nullptr && entry.name[0] != '\0');
                CHECK(std::isfinite(entry.x) && std::isfinite(entry.y) && std::isfinite(entry.z));
                CHECK(is_within_leonida_bounds(entry.x, entry.y));
            }
        }
        CHECK(matched == cat.count);
        poi_total += matched;
    }
    CHECK(poi_total == kWorldPoiCatalog.size());

    CHECK(kScenarioCategories.size() == 10u);
    CHECK(kScenarioCatalog.size() == 742u);
    std::size_t scen_total = 0u;
    for (const auto& cat : kScenarioCategories) {
        CHECK(cat.count > 0u);
        std::size_t matched = 0u;
        for (const auto& entry : kScenarioCatalog) {
            if (std::string_view(entry.category) == cat.id) {
                ++matched;
                CHECK(entry.raw_name != nullptr && entry.raw_name[0] != '\0');
                CHECK(entry.display != nullptr && entry.display[0] != '\0');
                CHECK(entry.hash != 0u);
                CHECK(entry.hash == natives::joaat32(entry.raw_name));
            }
        }
        CHECK(matched == cat.count);
        scen_total += matched;
    }
    CHECK(scen_total == kScenarioCatalog.size());
}


void test_plugin_menu_registry() {
    using namespace vise_menu;

    // 1. C ABI vtable compatibility checks
    const vise_menu_ext_v1* ext = global_plugin_menu_ext_v1();
    CHECK(ext != nullptr);
    CHECK(vise_menu_ext_compatible(ext) == 1);
    CHECK(vise_menu_ext_compatible(nullptr) == 0);
    vise_menu_ext_v1 bad_size = *ext;
    bad_size.size = sizeof(vise_menu_ext_v1) - 1u;
    CHECK(vise_menu_ext_compatible(&bad_size) == 0);
    vise_menu_ext_v1 bad_major = *ext;
    bad_major.abi_major = VISE_MENU_EXT_ABI_MAJOR + 1;
    CHECK(vise_menu_ext_compatible(&bad_major) == 0);

    // 2. Native plugin submenu/action/toggle lifecycle, validation, and re-entrancy
    PluginMenuRegistry reg;
    vise_menu_ext_handle_t sub_h = 0u;
    CHECK(reg.register_submenu("", "Empty ID", "", &sub_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_submenu("!!!", "Bad ID", "", &sub_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_submenu("my_mod", "   ", "", &sub_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_submenu("my_mod", "My Mod", "Test submenu", &sub_h) == VISE_OK);
    CHECK(sub_h != 0u);

    // Non-empty invalid page_id must return VISE_ERR_INVALID_ARG, NOT silently register at root.
    vise_menu_ext_handle_t bad_item_h = 0u;
    CHECK(reg.register_action("!!!", "Bad Page Action", "", []() {}, &bad_item_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_toggle("///", "Bad Page Toggle", "", false, [](bool) {}, &bad_item_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_action("missing_page", "Missing", "", []() {}, &bad_item_h) == VISE_ERR_NOT_FOUND);
    CHECK(reg.snapshot_items("").empty());

    // Valid root item and submenu items + re-entrant callback invocation.
    int action_hits = 0;
    bool toggle_val = false;
    vise_menu_ext_handle_t root_act_h = 0u;
    vise_menu_ext_handle_t sub_act_h = 0u;
    vise_menu_ext_handle_t sub_tog_h = 0u;
    CHECK(reg.register_action("", "Root Action", "", [&]() {
        ++action_hits;
        // Re-enter registry from callback to verify no deadlock.
        CHECK(reg.submenu_count() == 1u);
    }, &root_act_h) == VISE_OK);
    CHECK(reg.register_action("my_mod", "Sub Action", "", [&]() {
        ++action_hits;
        throw std::runtime_error("swallowed");
    }, &sub_act_h) == VISE_OK);
    CHECK(reg.register_toggle("my_mod", "Sub Toggle", "", false, [&](bool v) {
        toggle_val = v;
        CHECK(reg.item_count() == 3u);
    }, &sub_tog_h) == VISE_OK);

    CHECK(reg.invoke_action(root_act_h));
    CHECK(reg.invoke_action(sub_act_h));
    CHECK(action_hits == 2);
    CHECK(reg.invoke_toggle(sub_tog_h, true));
    CHECK(toggle_val);
    CHECK(reg.set_toggle_state(sub_tog_h, false) == VISE_OK);
    CHECK(reg.set_toggle_state(sub_act_h, true) == VISE_ERR_NOT_FOUND);

    // Re-registration invalidates old handles and preserves root items.
    vise_menu_ext_handle_t replacement = 0u;
    CHECK(reg.register_submenu("my_mod", "Reloaded Mod", "", &replacement) == VISE_OK);
    CHECK(replacement != sub_h);
    CHECK(reg.unregister_submenu(sub_h) == VISE_ERR_NOT_FOUND);
    CHECK(!reg.invoke_action(sub_act_h) && !reg.invoke_toggle(sub_tog_h, true));
    CHECK(reg.snapshot_items("my_mod").empty());
    CHECK(reg.unregister_submenu(replacement) == VISE_OK);
    CHECK(reg.submenu_count() == 0u);
    CHECK(reg.item_count() == 1u);
    CHECK(reg.unregister_item(root_act_h) == VISE_OK);
    CHECK(!reg.has_any_entries());

    // 3. Luau JSON bridge sync, toggle state preservation, and command emission
    ScopedTempDir tmp("plugin_menu_reg");
    const auto menu_json = tmp.path / "custom_menu.json";
    const auto cmd_json = tmp.path / "custom_menu_cmd.json";
    reg.set_json_bridge_paths(menu_json, cmd_json);

    // Keep one native submenu to verify JSON bridge never disturbs NativePlugin entries.
    vise_menu_ext_handle_t native_h = 0u;
    CHECK(reg.register_submenu("native_mod", "Native Mod", "", &native_h) == VISE_OK);

    {
        std::ofstream ofs(menu_json, std::ios::binary | std::ios::trunc);
        ofs << R"({
            "menus": [
                {
                    "id": "luau_demo",
                    "title": "Luau Demo",
                    "items": [
                        {"id": "spawn_fx", "label": "Spawn FX", "type": "action"},
                        {"id": "turbo_mode", "label": "Turbo Mode", "type": "toggle", "value": false}
                    ]
                }
            ]
        })";
    }
    CHECK(reg.sync_json_bridge(true));
    CHECK(reg.submenu_count() == 2u);
    const auto luau_items = reg.snapshot_items("luau_demo");
    CHECK(luau_items.size() == 2u);
    CHECK(reg.invoke_toggle(luau_items[1].handle, true));
    CHECK(std::filesystem::exists(cmd_json));

    // Re-syncing preserves toggled state across reload.
    CHECK(reg.sync_json_bridge(true));
    const auto luau_items2 = reg.snapshot_items("luau_demo");
    CHECK(luau_items2.size() == 2u && luau_items2[1].toggle_state);

    // Do not report a click or change the toggle when publication failed.
    reg.set_json_bridge_paths(menu_json, tmp.path / "blocked" / "cmd.json");
    std::ofstream(tmp.path / "blocked") << "regular file";
    CHECK(!reg.invoke_action(luau_items2[0].handle));
    CHECK(!reg.invoke_toggle(luau_items2[1].handle, false));
    CHECK(reg.snapshot_items("luau_demo")[1].toggle_state);
    reg.set_json_bridge_paths(menu_json, cmd_json);
    CHECK(reg.invoke_toggle(luau_items2[1].handle, false));
    CHECK(!reg.snapshot_items("luau_demo")[1].toggle_state);

    // Removing custom_menu.json clears Luau entries while keeping NativePlugin entries.
    std::error_code ec;
    std::filesystem::remove(menu_json, ec);
    CHECK(!reg.sync_json_bridge(true));
    CHECK(reg.submenu_count() == 1u);
    CHECK(reg.find_submenu("native_mod").has_value());
    CHECK(!reg.find_submenu("luau_demo").has_value());

    // 4. C ABI trampoline round-trip on global registry (cleaned up afterward)
    global_plugin_menu_registry().clear();
    vise_menu_ext_handle_t abi_sub = 0u;
    CHECK(ext->register_submenu("abi_test", "ABI Test", "desc", &abi_sub) == VISE_OK);
    CHECK(ext->register_action("!!!", "Bad", "", [](void*) {}, nullptr, &bad_item_h) == VISE_ERR_INVALID_ARG);
    CHECK(ext->unregister_submenu(abi_sub) == VISE_OK);
    global_plugin_menu_registry().clear();
}

void test_hardening_regressions() {
    using namespace vise_menu;

    // 1. LoadoutPresetStore: extreme finite floats (FLT_MAX) must clamp and never truncate num_buf.
    {
        LoadoutPreset p{};
        p.name = "MaxFloat";
        p.vehicle_model = "adder";
        p.paint_primary_mod_hash = 0xFFFFFFFFu;
        p.paint_secondary_mod_hash = 0xFFFFFFFFu;
        p.primary_weapon_hash = 0xFFFFFFFFu;
        p.fast_run_mult = 3.0f;
        p.has_position = true;
        p.pos_x = std::numeric_limits<float>::max();
        p.pos_y = std::numeric_limits<float>::lowest();
        p.pos_z = std::numeric_limits<float>::max();
        p.heading_rad = std::numeric_limits<float>::max();

        LoadoutPresetStore store;
        const auto stored = store.upsert(p);
        CHECK(stored.pos_x == 50000.0f && stored.pos_y == -50000.0f && stored.pos_z == 50000.0f);
        CHECK(std::isfinite(stored.heading_rad) && std::fabs(stored.heading_rad) < 6.3f);

        const std::string json = store.serialize_json();
        LoadoutPresetStore reloaded;
        CHECK(reloaded.parse_json(json));
        CHECK(reloaded.size() == 1u);
        CHECK(reloaded.presets()[0].has_position);
        CHECK(reloaded.presets()[0].pos_x == 50000.0f);
        CHECK(reloaded.presets()[0].pos_y == -50000.0f);
        CHECK(reloaded.presets()[0].pos_z == 50000.0f);
    }

    // 2. MenuSettingsStore: extreme finite bookmark coords must clamp and never truncate coord_buf.
    {
        MenuSettingsStore store;
        const auto bm = store.add_bookmark(
            std::numeric_limits<float>::max(),
            std::numeric_limits<float>::lowest(),
            std::numeric_limits<float>::max(),
            std::numeric_limits<float>::lowest(),
            "Extreme");
        CHECK(bm.has_value());
        CHECK(bm->x == 50000.0f && bm->y == -50000.0f && bm->z == 50000.0f);
        CHECK(std::isfinite(bm->heading_rad) && std::fabs(bm->heading_rad) < 6.3f);

        MenuProfileData parsed{};
        CHECK(MenuSettingsStore::parse_json(store.serialize_json(), parsed));
        CHECK(parsed.bookmarks.size() == 1u);
        CHECK(parsed.bookmarks[0].x == 50000.0f);
        CHECK(parsed.bookmarks[0].y == -50000.0f);
        CHECK(parsed.bookmarks[0].z == 50000.0f);
    }

    // 3. JSON number & bool parsers reject trailing garbage, hex literals, and leading '+'.
    {
        double num = 0.0;
        CHECK(!menu_settings_detail::find_json_number("{\"x\": 123abc}", "x", num));
        CHECK(!menu_settings_detail::find_json_number("{\"x\": 0x10}", "x", num));
        CHECK(!menu_settings_detail::find_json_number("{\"x\": -0X10}", "x", num));
        CHECK(!menu_settings_detail::find_json_number("{\"x\": +5}", "x", num));
        CHECK(menu_settings_detail::find_json_number("{\"x\": -12.5}", "x", num) && num == -12.5);

        bool bval = false;
        CHECK(!menu_settings_detail::find_json_bool("{\"g\": true_garbage}", "g", bval));
        CHECK(!menu_settings_detail::find_json_bool("{\"g\": falsehood}", "g", bval));
        CHECK(menu_settings_detail::find_json_bool("{\"g\": true}", "g", bval) && bval);
        CHECK(menu_settings_detail::find_json_bool("{\"g\": false}", "g", bval) && !bval);
    }

    // 4. SavedLocationStore::add_auto_named with 80-char zone_name preserves unique #N suffixes.
    {
        SavedLocationStore store;
        const std::string long_zone(80u, 'Z');
        const auto l1 = store.add_auto_named(1.0f, 2.0f, 3.0f, 0.0f, long_zone);
        const auto l2 = store.add_auto_named(4.0f, 5.0f, 6.0f, 0.0f, long_zone);
        const auto l3 = store.add_auto_named(7.0f, 8.0f, 9.0f, 0.0f, long_zone);
        CHECK(l1.has_value() && l2.has_value() && l3.has_value());
        CHECK(l1->name.size() <= 80u && l2->name.size() <= 80u && l3->name.size() <= 80u);
        CHECK(l1->name != l2->name && l2->name != l3->name && l1->name != l3->name);
        CHECK(l1->name.ends_with(" #1") && l2->name.ends_with(" #2") && l3->name.ends_with(" #3"));
    }

    // 5. VehicleFavoritesStore::parse_json deduplicates case-insensitive preset names & caps text length.
    {
        VehicleFavoritesStore store;
        const char* dup_json =
            "{\"presets\":["
            "{\"name\":\"Drift\",\"model\":\"banshee\",\"top_speed_mult\":2.0},"
            "{\"name\":\"drift\",\"model\":\"sultan\",\"top_speed_mult\":4.0}"
            "]}";
        CHECK(store.parse_json(dup_json));
        CHECK(store.presets().size() == 1u);
        CHECK(store.presets()[0].model == "sultan");
        CHECK(store.presets()[0].top_speed_mult == 4.0f);

        const std::string huge(500u, 'A');
        CHECK(detail::sanitize_text(huge).size() == 80u);
    }

    // 6. wardrobe_logic::build_live_dress_piece_list places uncategorized target_item_hash LAST.
    {
        struct FakeInv { uint32_t item_hash; bool worn; };
        const std::vector<FakeInv> inv = {
            {0x11111111u, true}, // uncategorized target already worn in inventory
            {0x22222222u, true}, // another uncategorized worn item
        };
        std::vector<uint32_t> session;
        const auto pieces = wardrobe_logic::build_live_dress_piece_list(
            inv, session, 0x11111111u, true,
            [](uint32_t) -> std::optional<uint16_t> { return std::nullopt; });
        CHECK(pieces.size() == 2u);
        CHECK(pieces[0] == 0x22222222u);
        CHECK(pieces[1] == 0x11111111u);
    }

    // 7. FirstPersonController handles NaN/Inf timestamps without poisoning timers.
    {
        struct MockFp {
            std::uintptr_t base = 0x140000000u;
            std::uintptr_t comp = 0x200000000u;
            std::int32_t mode = scarlett::kFpModeThird;
            std::int32_t req = scarlett::kFpReqNone;
            bool hooked = false;
        } mock{};

        scarlett::FirstPersonControllerOps ops{};
        ops.ctx = &mock;
        ops.verify_binary = [](void* ctx, std::uintptr_t* out_base, const char**) noexcept {
            *out_base = static_cast<MockFp*>(ctx)->base;
            return true;
        };
        ops.arm_hook = [](void* ctx, const char**) noexcept {
            static_cast<MockFp*>(ctx)->hooked = true;
            return true;
        };
        ops.disarm_hook = [](void* ctx) noexcept {
            static_cast<MockFp*>(ctx)->hooked = false;
            return true;
        };
        ops.read_captured_component = [](void* ctx) noexcept {
            return static_cast<MockFp*>(ctx)->comp;
        };
        ops.read_u64 = [](void* ctx, std::uintptr_t addr, std::uint64_t& out) noexcept {
            auto* m = static_cast<MockFp*>(ctx);
            if (addr != m->comp) return false;
            out = static_cast<std::uint64_t>(m->base + scarlett::kFpVtableRva);
            return true;
        };
        ops.read_i32 = [](void* ctx, std::uintptr_t addr, std::int32_t& out) noexcept {
            auto* m = static_cast<MockFp*>(ctx);
            if (addr == m->comp + scarlett::kFpModeOff) { out = m->mode; return true; }
            if (addr == m->comp + scarlett::kFpRequestOff) { out = m->req; return true; }
            return false;
        };
        ops.write_i32 = [](void* ctx, std::uintptr_t addr, std::int32_t val) noexcept {
            auto* m = static_cast<MockFp*>(ctx);
            if (addr == m->comp + scarlett::kFpRequestOff) { m->req = val; return true; }
            return false;
        };

        scarlett::FirstPersonController fp{};
        const double nan = std::numeric_limits<double>::quiet_NaN();
        fp.tick(true, false, nan, ops); // arms hook
        fp.tick(true, false, nan, ops); // captures component & applies FP without poisoning next_verify
        CHECK(fp.applied);
        CHECK(std::isfinite(fp.next_verify));
        mock.mode = scarlett::kFpModeFirst;
        fp.tick(false, false, nan, ops); // disables FP with NaN timestamp; completes restore immediately
        CHECK(!fp.applied && !fp.restoring);
        CHECK(mock.req == scarlett::kFpReqNone);
        CHECK(std::isfinite(fp.restore_by));
    }

    // 8. RepeatButtonState::poll near INT64_MAX does not overflow.
    {
        RepeatButtonState btn{};
        const std::int64_t near_max = std::numeric_limits<std::int64_t>::max() - 10;
        CHECK(btn.poll(true, near_max, true));
        CHECK(btn.next_repeat_ms == std::numeric_limits<std::int64_t>::max());
        CHECK(!btn.poll(true, near_max + 5, true));
        CHECK(btn.poll(true, std::numeric_limits<std::int64_t>::max(), true));
        CHECK(btn.next_repeat_ms == std::numeric_limits<std::int64_t>::max());
    }
}

struct MenuExtCalls {
    int32_t last_int = -1;
    float last_float = -1.0f;
    int calls = 0;
};

void VISE_CALL menu_ext_on_int(void* user, int32_t value) {
    auto* c = static_cast<MenuExtCalls*>(user);
    c->last_int = value;
    ++c->calls;
}

void VISE_CALL menu_ext_on_float(void* user, float value) {
    auto* c = static_cast<MenuExtCalls*>(user);
    c->last_float = value;
    ++c->calls;
}

// Menu extension ABI 1.2: number, list and heading rows.
void test_plugin_menu_value_items() {
    using namespace vise_menu;

    const vise_menu_ext_v1* ext = global_plugin_menu_ext_v1();
    auto& reg = global_plugin_menu_registry();
    CHECK(ext->abi_minor >= 2);
    CHECK(offsetof(vise_menu_ext_v1, register_int) ==
          offsetof(vise_menu_ext_v1, is_menu_open) + sizeof(void*));
    CHECK(ext->size == sizeof(vise_menu_ext_v1));

    vise_menu_ext_handle_t page = 0, number = 0, real = 0, list = 0, header = 0, bad = 99;
    CHECK(ext->register_submenu("values", "Values", "", &page) == VISE_OK);

    MenuExtCalls calls{};
    CHECK(ext->register_int("values", "Count", "", 50, 0, 10, 2, menu_ext_on_int, &calls, &number) == VISE_OK);
    CHECK(ext->register_float("values", "Speed", "", 1.5f, 0.0f, 4.0f, 0.25f, menu_ext_on_float, &calls, &real) == VISE_OK);
    const char* const options[] = {"Slow", "Fast", "Absurd"};
    CHECK(ext->register_list("values", "Mode", "", options, 3, -4, menu_ext_on_int, &calls, &list) == VISE_OK);
    CHECK(ext->register_header("values", "Advanced", &header) == VISE_OK);
    CHECK(number != 0 && real != 0 && list != 0 && header != 0);

    auto items = reg.snapshot_items("values");
    CHECK(items.size() == 4u);
    if (items.size() == 4u) {
        CHECK(items[0].kind == ExtItemKind::Int && items[0].int_value == 10); // clamped
        CHECK(items[1].kind == ExtItemKind::Float && items[1].float_value == 1.5f);
        CHECK(items[2].kind == ExtItemKind::List && items[2].int_value == 0);
        CHECK(items[2].options.size() == 3u && items[2].options[2] == "Absurd");
        CHECK(items[3].kind == ExtItemKind::Header && items[3].label == "Advanced");
    }

    // Setters clamp and do not call back.
    CHECK(ext->set_int(number, -5) == VISE_OK);
    CHECK(ext->set_float(real, 100.0f) == VISE_OK);
    CHECK(ext->set_list_index(list, 7) == VISE_OK);
    CHECK(ext->set_float(real, std::numeric_limits<float>::quiet_NaN()) == VISE_ERR_INVALID_ARG);
    CHECK(calls.calls == 0);
    items = reg.snapshot_items("values");
    if (items.size() == 4u) {
        CHECK(items[0].int_value == 0);
        CHECK(items[1].float_value == 4.0f);
        CHECK(items[2].int_value == 2);
    }

    // A setter only takes its own kind of row.
    CHECK(ext->set_int(list, 1) == VISE_ERR_NOT_FOUND);
    CHECK(ext->set_float(number, 1.0f) == VISE_ERR_NOT_FOUND);
    CHECK(ext->set_list_index(header, 0) == VISE_ERR_NOT_FOUND);
    CHECK(ext->set_int(0, 1) == VISE_ERR_INVALID_ARG);

    // notify reaches the plugin and leaves the stored value alone.
    CHECK(reg.notify_int(number, 4));
    CHECK(calls.last_int == 4 && calls.calls == 1);
    CHECK(reg.notify_int(list, 1));
    CHECK(calls.last_int == 1);
    CHECK(reg.notify_float(real, 2.25f));
    CHECK(calls.last_float == 2.25f);
    CHECK(!reg.notify_int(real, 1) && !reg.notify_float(number, 1.0f));
    items = reg.snapshot_items("values");
    CHECK(items.size() == 4u && items[0].int_value == 0);

    // Refused arguments leave the handle at 0 and add nothing.
    const char* const holes[] = {"One", nullptr};
    const char* const blank[] = {"One", "   "};
    CHECK(ext->register_int("values", "R", "", 0, 5, 1, 1, menu_ext_on_int, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(bad == 0);
    CHECK(ext->register_int("values", "S", "", 0, 0, 1, 0, menu_ext_on_int, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_int("values", "F", "", 0, 0, 1, 1, nullptr, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_float("values", "I", "", 0.0f, 0.0f, std::numeric_limits<float>::infinity(), 1.0f,
                              menu_ext_on_float, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_list("values", "N", "", options, 0, 0, menu_ext_on_int, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_list("values", "M", "", options, 65, 0, menu_ext_on_int, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_list("values", "H", "", holes, 2, 0, menu_ext_on_int, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_list("values", "B", "", blank, 2, 0, menu_ext_on_int, &calls, &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_header("values", "", &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_header("nowhere", "X", &bad) == VISE_ERR_NOT_FOUND);
    // A page id that sanitizes to nothing is rejected, not placed on the root page.
    const size_t root_rows = reg.snapshot_items("").size();
    CHECK(ext->register_header("!!!", "X", &bad) == VISE_ERR_INVALID_ARG);
    CHECK(ext->register_info("!!!", "X", "v", &bad) == VISE_ERR_INVALID_ARG);
    CHECK(reg.snapshot_items("").size() == root_rows);
    CHECK(reg.snapshot_items("values").size() == 4u);

    CHECK(ext->unregister_item(header) == VISE_OK);
    CHECK(ext->unregister_submenu(page) == VISE_OK);
    CHECK(reg.item_count() == 0u);
    CHECK(ext->set_int(number, 1) == VISE_ERR_NOT_FOUND);
    reg.clear();
}

// Menu extension ABI 1.2: info rows and changing a row later.
void test_plugin_menu_item_updates() {
    using namespace vise_menu;

    const vise_menu_ext_v1* ext = global_plugin_menu_ext_v1();
    auto& reg = global_plugin_menu_registry();
    CHECK(offsetof(vise_menu_ext_v1, register_info) ==
          offsetof(vise_menu_ext_v1, set_list_index) + sizeof(void*));
    CHECK(ext->size == sizeof(vise_menu_ext_v1));

    vise_menu_ext_handle_t page = 0, info = 0, act = 0, num = 0, bad = 99;
    CHECK(ext->register_submenu("updates", "Updates", "", &page) == VISE_OK);
    CHECK(ext->register_info("updates", "Status", "Idle", &info) == VISE_OK);
    CHECK(ext->register_info("updates", "", "x", &bad) == VISE_ERR_INVALID_ARG);
    CHECK(bad == 0);
    CHECK(ext->register_info("nowhere", "S", "x", &bad) == VISE_ERR_NOT_FOUND);
    CHECK(ext->register_info("updates", "S", nullptr, nullptr) == VISE_ERR_INVALID_ARG);
    MenuExtCalls calls{};
    CHECK(ext->register_int("updates", "Count", "", 1, 0, 9, 1, menu_ext_on_int, &calls, &num) == VISE_OK);
    CHECK(reg.register_action("updates", "Go", "", []() {}, &act) == VISE_OK);

    auto items = reg.snapshot_items("updates");
    CHECK(items.size() == 3u);
    if (items.size() == 3u) {
        CHECK(items[0].kind == ExtItemKind::Info && items[0].info_text == "Idle");
    }

    // Info text: control characters are dropped and the text is cut at 120 bytes.
    CHECK(ext->set_info_text(info, "Running\n 3/5") == VISE_OK);
    items = reg.snapshot_items("updates");
    CHECK(!items.empty() && items[0].info_text == "Running 3/5");
    CHECK(ext->set_info_text(info, std::string(300, 'x').c_str()) == VISE_OK);
    CHECK(reg.snapshot_items("updates")[0].info_text.size() == kMaxExtInfoText);
    CHECK(ext->set_info_text(info, nullptr) == VISE_OK);
    CHECK(reg.snapshot_items("updates")[0].info_text.empty());
    CHECK(ext->set_info_text(num, "x") == VISE_ERR_NOT_FOUND);
    CHECK(ext->set_info_text(0, "x") == VISE_ERR_INVALID_ARG);

    // Label and description work on every kind of row.
    CHECK(ext->set_label(num, "Total") == VISE_OK);
    CHECK(ext->set_description(num, "How many") == VISE_OK);
    CHECK(ext->set_label(info, "Progress") == VISE_OK);
    items = reg.snapshot_items("updates");
    CHECK(items.size() == 3u && items[0].label == "Progress");
    CHECK(items.size() == 3u && items[1].label == "Total" && items[1].description == "How many");
    CHECK(items.size() == 3u && items[1].command_id == "Count"); // the id does not follow the label
    CHECK(ext->set_label(num, "   ") == VISE_ERR_INVALID_ARG);
    CHECK(ext->set_label(num, nullptr) == VISE_ERR_INVALID_ARG);
    CHECK(ext->set_label(0, "x") == VISE_ERR_INVALID_ARG);
    CHECK(ext->set_label(424242, "x") == VISE_ERR_NOT_FOUND);
    CHECK(ext->set_description(num, nullptr) == VISE_OK);
    CHECK(reg.snapshot_items("updates")[1].description.empty());

    // A hidden row leaves the page but keeps its value and handle.
    CHECK(ext->set_int(num, 7) == VISE_OK);
    CHECK(ext->set_visible(num, 0) == VISE_OK);
    items = reg.snapshot_items("updates");
    CHECK(items.size() == 2u);
    CHECK(reg.item_count() == 3u);
    CHECK(ext->set_int(num, 8) == VISE_OK); // still reachable
    CHECK(ext->set_visible(num, 5) == VISE_OK);
    items = reg.snapshot_items("updates");
    CHECK(items.size() == 3u && items[1].int_value == 8);
    CHECK(ext->set_visible(0, 1) == VISE_ERR_INVALID_ARG);
    CHECK(ext->set_visible(424242, 1) == VISE_ERR_NOT_FOUND);

    CHECK(ext->unregister_submenu(page) == VISE_OK);
    CHECK(ext->set_visible(info, 1) == VISE_ERR_NOT_FOUND);
    CHECK(ext->set_info_text(info, "x") == VISE_ERR_NOT_FOUND);
    reg.clear();
}

void test_plugin_menu_json_bridge_hardening() {
    using namespace vise_menu;

    // 1. Oversized (>256 KiB), directory (non-regular), and symlink rejection in sync_json_bridge().
    {
        ScopedTempDir tmp("plugin_menu_bridge_hardening");
        const auto menu_json = tmp.path / "custom_menu.json";
        const auto cmd_json = tmp.path / "custom_menu_cmd.json";

        PluginMenuRegistry reg;
        reg.set_json_bridge_paths(menu_json, cmd_json);

        // 1a. Oversized file (> kMaxCustomMenuJsonBytes) is rejected.
        {
            const std::string prefix = R"({"menus":[{"id":"big","title":"Big","items":[]}]})";
            std::string oversized = prefix;
            oversized.append(static_cast<std::size_t>(kMaxCustomMenuJsonBytes) + 1u - prefix.size(), ' ');
            CHECK(oversized.size() == static_cast<std::size_t>(kMaxCustomMenuJsonBytes) + 1u);
            std::ofstream ofs(menu_json, std::ios::binary | std::ios::trunc);
            ofs.write(oversized.data(), static_cast<std::streamsize>(oversized.size()));
        }
        CHECK(!reg.sync_json_bridge(true));
        CHECK(reg.submenu_count() == 0u);

        // 1b. Non-regular file (directory at menu_json path) is rejected.
        {
            const auto dir_as_file = tmp.path / "menu_dir.json";
            std::error_code ec;
            std::filesystem::create_directory(dir_as_file, ec);
            CHECK(!ec);
            reg.set_json_bridge_paths(dir_as_file, cmd_json);
            CHECK(!reg.sync_json_bridge(true));
            CHECK(reg.submenu_count() == 0u);
        }

        // 1c. Symlink at menu_json path is rejected.
        {
            const auto real_file = tmp.path / "real_menu.json";
            {
                std::ofstream ofs(real_file, std::ios::binary | std::ios::trunc);
                ofs << R"({"menus":[{"id":"real","title":"Real","items":[]}]})";
            }
            const auto link_file = tmp.path / "link_menu.json";
            std::error_code ec;
            std::filesystem::create_symlink(real_file, link_file, ec);
#ifndef _WIN32
            CHECK(!ec);
#endif
            if (!ec) {
                reg.set_json_bridge_paths(link_file, cmd_json);
                CHECK(!reg.sync_json_bridge(true));
                CHECK(reg.submenu_count() == 0u);
            }
        }
    }

    // 2. String-aware array/object scanning with braces, brackets, and escaped quotes in strings.
    {
        const std::string tricky_json = R"({
            "menus": [
                "ignore {not_an_object} [v0] \"quoted\"",
                [{"id": "nested_skip", "title": "Nested Skip"}],
                {
                    "id": "tricky_mod",
                    "title": "Spawn {Car} [v2] \"GT\"",
                    "description": "Menu {desc} with [brackets] and \"quotes\"",
                    "items": [
                        "skip {fake_item} \"quoted\"",
                        [{"label": "nested_item_skip"}],
                        {
                            "id": "boost_gt",
                            "label": "Boost {Nitro} [x2] \"Max\"",
                            "description": "Use {key} [F5] \"now\"",
                            "type": "action"
                        },
                        {
                            "id": "drift_tog",
                            "label": "Drift [Pro] \"Mode\"",
                            "type": "toggle",
                            "value": true
                        }
                    ]
                }
            ]
        })";

        std::vector<PluginMenuRegistry::ParsedJsonMenu> parsed;
        CHECK(PluginMenuRegistry::parse_custom_menu_json(tricky_json, parsed));
        CHECK(parsed.size() == 1u);
        if (parsed.size() == 1u) {
            CHECK(parsed[0].id == "tricky_mod");
            CHECK(parsed[0].title == "Spawn {Car} [v2] \"GT\"");
            CHECK(parsed[0].description == "Menu {desc} with [brackets] and \"quotes\"");
            CHECK(parsed[0].items.size() == 2u);
            if (parsed[0].items.size() == 2u) {
                CHECK(parsed[0].items[0].id == "boost_gt");
                CHECK(parsed[0].items[0].label == "Boost {Nitro} [x2] \"Max\"");
                CHECK(parsed[0].items[0].description == "Use {key} [F5] \"now\"");
                CHECK(parsed[0].items[0].kind == ExtItemKind::Action);
                CHECK(parsed[0].items[1].id == "drift_tog");
                CHECK(parsed[0].items[1].label == "Drift [Pro] \"Mode\"");
                CHECK(parsed[0].items[1].kind == ExtItemKind::Toggle);
                CHECK(parsed[0].items[1].initial_value);
            }
        }

        // Malformed arrays (unterminated string, unclosed object) must fail cleanly.
        std::vector<PluginMenuRegistry::ParsedJsonMenu> bad;
        CHECK(!PluginMenuRegistry::parse_custom_menu_json(
            R"({"menus": ["unterminated {string]})", bad));
        CHECK(!PluginMenuRegistry::parse_custom_menu_json(
            R"({"menus": [{"id":"a","title":"A","items":[{"label":"B"}]}]})" + std::string("x"), bad));
        CHECK(!PluginMenuRegistry::parse_custom_menu_json(
            R"({"menus": [{"id":"a","title":"A","items":[{"label":"unclosed"}}]})", bad));
    }

    // 3. Menu without "description" must NOT steal nested item or nested object "description".
    {
        const std::string no_menu_desc_json = R"({
            "menus": [
                {
                    "id": "no_desc_menu",
                    "title": "No Desc Menu",
                    "meta": {"description": "Nested meta description"},
                    "items": [
                        {
                            "id": "first_item",
                            "label": "First Item",
                            "description": "Item only description",
                            "type": "action"
                        }
                    ]
                }
            ]
        })";

        std::vector<PluginMenuRegistry::ParsedJsonMenu> parsed;
        CHECK(PluginMenuRegistry::parse_custom_menu_json(no_menu_desc_json, parsed));
        CHECK(parsed.size() == 1u);
        if (parsed.size() == 1u) {
            CHECK(parsed[0].id == "no_desc_menu");
            CHECK(parsed[0].description.empty());
            CHECK(parsed[0].items.size() == 1u);
            if (parsed[0].items.size() == 1u) {
                CHECK(parsed[0].items[0].description == "Item only description");
            }
        }

        ScopedTempDir tmp("plugin_menu_no_desc");
        const auto menu_json = tmp.path / "custom_menu.json";
        const auto cmd_json = tmp.path / "custom_menu_cmd.json";
        {
            std::ofstream ofs(menu_json, std::ios::binary | std::ios::trunc);
            ofs << no_menu_desc_json;
        }
        PluginMenuRegistry reg;
        reg.set_json_bridge_paths(menu_json, cmd_json);
        CHECK(reg.sync_json_bridge(true));
        const auto sub = reg.find_submenu("no_desc_menu");
        CHECK(sub.has_value());
        if (sub.has_value()) {
            CHECK(sub->description != "Item only description");
            CHECK(sub->description != "Nested meta description");
        }
        const auto items = reg.snapshot_items("no_desc_menu");
        CHECK(items.size() == 1u && items[0].description == "Item only description");
    }

    // 4. Concurrent invoke_action() / invoke_toggle() serialize seq monotonically and atomically.
    {
        ScopedTempDir tmp("plugin_menu_concurrent_cmd");
        const auto menu_json = tmp.path / "custom_menu.json";
        const auto cmd_json = tmp.path / "custom_menu_cmd.json";
        {
            std::ofstream ofs(menu_json, std::ios::binary | std::ios::trunc);
            ofs << R"({
                "menus": [
                    {
                        "id": "conc_demo",
                        "title": "Concurrency Demo",
                        "items": [
                            {"id": "act_one", "label": "Action One", "type": "action"},
                            {"id": "tog_one", "label": "Toggle One", "type": "toggle", "value": false}
                        ]
                    }
                ]
            })";
        }

        PluginMenuRegistry reg;
        reg.set_json_bridge_paths(menu_json, cmd_json);
        CHECK(reg.sync_json_bridge(true));
        const auto items = reg.snapshot_items("conc_demo");
        CHECK(items.size() == 2u);
        if (items.size() == 2u) {
            const vise_menu_ext_handle_t act_h = items[0].handle;
            const vise_menu_ext_handle_t tog_h = items[1].handle;

            constexpr int kThreads = 4;
            constexpr int kItersPerThread = 25;
            constexpr int kExpectedTotalSeq = kThreads * kItersPerThread * 2;

            std::atomic<bool> done{false};
            std::atomic<bool> reader_ok{true};
            std::atomic<int> invoke_failures{0};

            auto trim_ws = [](std::string_view sv) -> std::string_view {
                while (!sv.empty() && std::isspace(static_cast<unsigned char>(sv.front()))) {
                    sv.remove_prefix(1u);
                }
                while (!sv.empty() && std::isspace(static_cast<unsigned char>(sv.back()))) {
                    sv.remove_suffix(1u);
                }
                return sv;
            };

            std::thread reader([&]() {
                double last_seq = 0.0;
                while (!done.load(std::memory_order_acquire)) {
                    std::ifstream ifs(cmd_json, std::ios::binary);
                    if (!ifs) {
                        continue;
                    }
                    std::string content((std::istreambuf_iterator<char>(ifs)),
                                        std::istreambuf_iterator<char>());
                    const std::string_view trimmed = trim_ws(content);
                    if (trimmed.empty()) {
                        continue;
                    }
                    double seq = 0.0;
                    std::string menu_id;
                    if (!menu_settings_detail::find_json_number(trimmed, "seq", seq) ||
                        !menu_settings_detail::find_json_string(trimmed, "menu_id", menu_id) ||
                        menu_id != "conc_demo" ||
                        seq < last_seq) {
                        reader_ok.store(false, std::memory_order_release);
                        break;
                    }
                    last_seq = seq;
                }
            });

            std::vector<std::thread> workers;
            workers.reserve(static_cast<std::size_t>(kThreads));
            for (int t = 0; t < kThreads; ++t) {
                workers.emplace_back([&, t]() {
                    for (int i = 0; i < kItersPerThread; ++i) {
                        if (!reg.invoke_action(act_h)) {
                            invoke_failures.fetch_add(1, std::memory_order_relaxed);
                        }
                        if (!reg.invoke_toggle(tog_h, ((t + i) % 2) == 0)) {
                            invoke_failures.fetch_add(1, std::memory_order_relaxed);
                        }
                    }
                });
            }
            for (auto& w : workers) {
                w.join();
            }
            done.store(true, std::memory_order_release);
            reader.join();

            CHECK(invoke_failures.load() == 0);
            CHECK(reader_ok.load());

            std::ifstream ifs(cmd_json, std::ios::binary);
            CHECK(static_cast<bool>(ifs));
            const std::string final_content((std::istreambuf_iterator<char>(ifs)),
                                            std::istreambuf_iterator<char>());
            const std::string_view final_trimmed = trim_ws(final_content);
            double final_seq = 0.0;
            std::string final_menu_id;
            CHECK(menu_settings_detail::find_json_number(final_trimmed, "seq", final_seq));
            CHECK(menu_settings_detail::find_json_string(final_trimmed, "menu_id", final_menu_id));
            CHECK(final_menu_id == "conc_demo");
            CHECK(static_cast<int>(final_seq) == kExpectedTotalSeq);

            // Ensure no stray temp files were left behind after concurrent atomic writes.
            std::error_code ec;
            std::size_t leftover_tmps = 0u;
            for (const auto& entry : std::filesystem::directory_iterator(tmp.path, ec)) {
                const auto name = entry.path().filename().string();
                if (name.find(".tmp") != std::string::npos) {
                    ++leftover_tmps;
                }
            }
            CHECK(!ec && leftover_tmps == 0u);
        }
    }
}

} // namespace

void test_float_step_decimals() {
    CHECK(vise_menu::float_step_decimals(1.0f) == 0);
    CHECK(vise_menu::float_step_decimals(0.5f) == 1);
    CHECK(vise_menu::float_step_decimals(0.25f) == 2);
    CHECK(vise_menu::float_step_decimals(0.01f) == 2);
    CHECK(vise_menu::float_step_decimals(0.001f) == 3);
    // Steps below 0.001 still show every step: a 0.0001 step reads 0.0000, 0.0001, 0.0002.
    CHECK(vise_menu::float_step_decimals(0.0001f) == 4);
    CHECK(vise_menu::float_step_decimals(0.00005f) == 5);
    CHECK(vise_menu::float_step_decimals(0.000025f) == 6);
    CHECK(vise_menu::float_step_decimals(0.000001f) == 6);
    CHECK(vise_menu::float_step_decimals(0.0000001f) == 6);
    CHECK(std::string(vise_menu::float_step_format(4)) == "%.4f");
    CHECK(std::string(vise_menu::float_step_format(-1)) == "%.0f");
    CHECK(std::string(vise_menu::float_step_format(99)) == "%.6f");
}

struct FakeWheelRig {
    float height = 0.0f;
    float track_x = 0.0f;
    vise_menu::WheelBasisMatrix basis{};
    int height_writes = 0;
    int dirty_marks = 0;
};

struct FakeStanceHarness {
    bool supported = true;
    bool native_lowered = false;
    int is_supported_calls = 0;
    int observe_calls = 0;
    std::uint32_t wheel_count = 4u;
    std::uintptr_t veh_addr = 0x100000u;
    std::uintptr_t c32_addr = 0x200000u;
    std::uint64_t model_hash = 0xAABBCCDDEEFF0011ull;
    std::array<FakeWheelRig, 4> wheels{};

    FakeStanceHarness() {
        const float xs[4] = {-0.85f, 0.85f, -0.88f, 0.88f};
        for (std::size_t i = 0u; i < 4u; ++i) {
            wheels[i].height = 0.02f;
            wheels[i].track_x = xs[i];
            wheels[i].basis.m = {
                1.0f, 0.0f, 0.0f, 0.25f,
                0.0f, 1.0f, 0.0f, 0.50f,
                0.0f, 0.0f, 1.0f, 0.75f,
            };
        }
    }

    vise_menu::StanceBackendOps ops() noexcept {
        vise_menu::StanceBackendOps o{};
        o.ctx = this;
        o.is_supported = [](void* ctx, const char** why) noexcept -> bool {
            auto& h = *static_cast<FakeStanceHarness*>(ctx);
            ++h.is_supported_calls;
            if (!h.supported) {
                if (why) *why = "unsupported";
                return false;
            }
            if (why) *why = "";
            return true;
        };
        o.observe_vehicle = [](void* ctx, vise::NativeHandle, vise_menu::ObservedFourWheelVehicle& out) noexcept -> bool {
            auto& h = *static_cast<FakeStanceHarness*>(ctx);
            ++h.observe_calls;
            out = {};
            out.vehicle_addr = h.veh_addr;
            out.c32_addr = h.c32_addr;
            out.model_hash = h.model_hash;
            out.wheel_count = h.wheel_count;
            out.native_lowered_mode = h.native_lowered;
            if (h.wheel_count != 4u) return false;
            for (std::size_t i = 0u; i < 4u; ++i) {
                auto& rec = out.wheels[i];
                rec.wheel_addr = 0x300000u + i * 0x100u;
                rec.runtime_addr = reinterpret_cast<std::uintptr_t>(&h.wheels[i].height) - 0x48u;
                rec.info_addr = 0x400000u + i * 0x100u;
                rec.root_x_addr = reinterpret_cast<std::uintptr_t>(&h.wheels[i].track_x);
                rec.basis_addr = reinterpret_cast<std::uintptr_t>(&h.wheels[i].basis);
                rec.is_left = (i == 0u || i == 2u);
                rec.is_front = (i == 0u || i == 1u);
                rec.stock_height = h.wheels[i].height;
                rec.applied_height = h.wheels[i].height;
                rec.stock_x = h.wheels[i].track_x;
                rec.stock_basis = h.wheels[i].basis;
                rec.applied_basis = h.wheels[i].basis;
            }
            return true;
        };
        o.read_f32 = [](void*, std::uintptr_t addr, float& out) noexcept -> bool {
            out = *reinterpret_cast<const float*>(addr);
            return true;
        };
        o.write_f32 = [](void*, std::uintptr_t addr, float val) noexcept -> bool {
            *reinterpret_cast<float*>(addr) = val;
            return true;
        };
        o.read_basis = [](void*, std::uintptr_t addr, vise_menu::WheelBasisMatrix& out) noexcept -> bool {
            out = *reinterpret_cast<const vise_menu::WheelBasisMatrix*>(addr);
            return true;
        };
        o.write_basis = [](void*, std::uintptr_t addr, const vise_menu::WheelBasisMatrix& val) noexcept -> bool {
            *reinterpret_cast<vise_menu::WheelBasisMatrix*>(addr) = val;
            return true;
        };
        o.set_wheel_height = [](void* ctx, std::uintptr_t wheel, std::uintptr_t runtime, float height) noexcept -> bool {
            auto& h = *static_cast<FakeStanceHarness*>(ctx);
            const std::size_t idx = (wheel - 0x300000u) / 0x100u;
            if (idx >= 4u) return false;
            *reinterpret_cast<float*>(runtime + 0x48u) = height;
            ++h.wheels[idx].height_writes;
            return true;
        };
        o.mark_wheel_rig_dirty = [](void* ctx, std::uintptr_t wheel) noexcept -> bool {
            auto& h = *static_cast<FakeStanceHarness*>(ctx);
            const std::size_t idx = (wheel - 0x300000u) / 0x100u;
            if (idx >= 4u) return false;
            ++h.wheels[idx].dirty_marks;
            return true;
        };
        return o;
    }
};

void test_vehicle_handling_and_stance() {
    using namespace vise_menu;

    // 1. Clamp & NaN/Inf sanitization.
    VehicleHandlingTuning dirty{};
    dirty.power_mult = std::numeric_limits<float>::quiet_NaN();
    dirty.top_speed_boost_pct = 999.0f;
    dirty.brake_strength = -5.0f;
    dirty.brake_bias = 5.0f;
    dirty.front_height_mm = -500;
    dirty.rear_height_mm = 500;
    dirty.front_camber_deg = -45.0f;
    dirty.rear_camber_deg = std::numeric_limits<float>::infinity();
    dirty.front_track_mm = -999;
    dirty.rear_track_mm = 999;
    const VehicleHandlingTuning clean = sanitize_vehicle_handling_tuning(dirty);
    CHECK(clean.power_mult == kStockPowerMult);
    CHECK(clean.top_speed_boost_pct == kMaxTopSpeedBoostPct);
    CHECK(clean.brake_strength == kMinBrakeStrength);
    CHECK(clean.brake_bias == kMaxBrakeBias);
    CHECK(clean.front_height_mm == kMinSuspensionMm);
    CHECK(clean.rear_height_mm == kMaxSuspensionMm);
    CHECK(clean.front_camber_deg == kMinCamberDeg);
    CHECK(clean.rear_camber_deg == kStockCamberDeg);
    CHECK(clean.front_track_mm == kMinTrackWidthMm);
    CHECK(clean.rear_track_mm == kMaxTrackWidthMm);
    CHECK(!handling_tuning_is_stock(clean));
    CHECK(handling_tuning_has_stance(clean));
    CHECK(handling_tuning_is_stock(VehicleHandlingTuning{}));
    CHECK(kVehicleHandlingPresets.size() == 6u);
    CHECK(handling_tuning_is_stock(kVehicleHandlingPresets[0].tuning));

    // 2. Camber basis rotation preserves row lengths, column-3 padding, and mirrors left/right.
    WheelBasisMatrix stock_b{};
    stock_b.m = {1.0f, 0.0f, 0.0f, 0.25f, 0.0f, 1.0f, 0.0f, 0.50f, 0.0f, 0.0f, 1.0f, 0.75f};
    CHECK(wheel_basis_valid(stock_b));
    const WheelBasisMatrix left_c = compute_camber_basis(stock_b, true, -10.0f);
    const WheelBasisMatrix right_c = compute_camber_basis(stock_b, false, -10.0f);
    CHECK(wheel_basis_valid(left_c) && wheel_basis_valid(right_c));
    CHECK(left_c.m[3] == 0.25f && left_c.m[7] == 0.50f && left_c.m[11] == 0.75f);
    CHECK(std::fabs(left_c.m[2] + right_c.m[2]) < 1e-5f); // mirrored X-Z cross terms
    CHECK(wheel_basis_approx_equal(compute_camber_basis(stock_b, true, 0.0f), stock_b));

    // 3. Additive cheat power bonus, reverse-suspend hysteresis, and signed-speed brake assist math.
    {
        // Stock and non-double-stacking top-speed/power combinations.
        CHECK(std::fabs(compute_cheat_power_bonus(1.00f, 0.0f) - 0.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(1.50f, 50.0f) - 0.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(2.00f, 100.0f) - 0.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(2.50f, 100.0f) - 0.5f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(3.00f, 100.0f) - 1.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(3.50f, 100.0f) - 1.5f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(5.00f, 100.0f) - 3.0f) < 1e-5f);
        // Pure power multiplier without top-speed boost.
        CHECK(std::fabs(compute_cheat_power_bonus(2.00f, 0.0f) - 1.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(5.00f, 0.0f) - 4.0f) < 1e-5f);
        // Stock power with positive top-speed boost does not undercut gearing compensation.
        CHECK(std::fabs(compute_cheat_power_bonus(1.00f, 50.0f) - 0.0f) < 1e-5f);
        // Sub-1.0x power reduction can offset positive top-speed torque bonus.
        CHECK(std::fabs(compute_cheat_power_bonus(0.50f, 0.0f) - (-0.50f)) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(0.50f, 100.0f) - (-0.99f)) < 1e-5f);
        // Non-finite and out-of-range inputs are sanitized cleanly.
        const float nan_f = std::numeric_limits<float>::quiet_NaN();
        const float inf_f = std::numeric_limits<float>::infinity();
        CHECK(std::fabs(compute_cheat_power_bonus(nan_f, nan_f) - 0.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(inf_f, inf_f) - 0.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(-inf_f, -inf_f) - 0.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(99.0f, 500.0f) - 3.0f) < 1e-5f);
        CHECK(std::fabs(compute_cheat_power_bonus(0.10f, -200.0f) - (-0.50f)) < 1e-5f);

        // Reverse-handling suspend hysteresis.
        bool susp = false;
        susp = step_reverse_handling_suspend(susp, 0.0f, 0.0f, 0.0f);   // parked idle
        CHECK(!susp);
        susp = step_reverse_handling_suspend(susp, 18.0f, 0.8f, 0.0f);  // forward driving
        CHECK(!susp);
        susp = step_reverse_handling_suspend(susp, 15.0f, 0.0f, 1.0f);  // hard braking at high forward speed
        CHECK(!susp);
        susp = step_reverse_handling_suspend(susp, 15.0f, -1.0f, 0.0f); // pad negative throttle while fast forward
        CHECK(!susp);
        susp = step_reverse_handling_suspend(susp, 0.2f, 0.0f, 0.8f);   // stopped & holding brake/reverse -> suspend
        CHECK(susp);
        susp = step_reverse_handling_suspend(susp, -5.0f, -1.0f, 1.0f); // actively reversing -> stay suspended
        CHECK(susp);
        susp = step_reverse_handling_suspend(susp, -2.5f, 0.0f, 0.0f);  // coasting backward, brake released -> stay suspended
        CHECK(susp);
        susp = step_reverse_handling_suspend(susp, 0.0f, 0.0f, 0.0f);   // dead stop hysteresis -> stay suspended
        CHECK(susp);
        susp = step_reverse_handling_suspend(susp, 0.1f, 0.5f, 0.0f);   // accelerating forward -> resume
        CHECK(!susp);
        // Rolling backward without pedal also suspends; rolling forward > 0.75 m/s resumes.
        CHECK(step_reverse_handling_suspend(false, -0.4f, 0.0f, 0.0f));
        CHECK(!step_reverse_handling_suspend(true, 1.0f, 0.0f, 0.0f));
        // Non-finite inputs are sanitized to 0.0f cleanly.
        CHECK(!step_reverse_handling_suspend(false, nan_f, inf_f, -inf_f));
        CHECK(step_reverse_handling_suspend(true, nan_f, nan_f, nan_f));
    }

    // 3b. Brake assist math (signed forward speed; never engages while stationary or reversing).
    const BrakeAssistOutput idle_b = compute_brake_assist(0.0f, 0.0f, 20.0f, 2.0f, 0.0f, 0.016);
    CHECK(!idle_b.active && idle_b.speed_scale_factor == 1.0f);
    const BrakeAssistOutput fwd_b = compute_brake_assist(0.8f, 0.0f, 12.0f, 2.0f, 0.0f, 0.016);
    CHECK(fwd_b.active && !fwd_b.pulse_handbrake && fwd_b.brake_native_amount > 1.0f && fwd_b.speed_scale_factor < 1.0f);
    const BrakeAssistOutput rear_drift_b = compute_brake_assist(0.0f, -0.8f, 22.0f, 1.8f, -0.6f, 0.016);
    CHECK(rear_drift_b.active && rear_drift_b.pulse_handbrake && rear_drift_b.speed_scale_factor < 1.0f);
    const BrakeAssistOutput front_stop_b = compute_brake_assist(1.0f, 0.0f, 25.0f, 2.5f, 0.5f, 0.016);
    CHECK(front_stop_b.active && !front_stop_b.pulse_handbrake && front_stop_b.brake_native_amount > 2.0f);
    // Zero and negative (reversing) speeds must NEVER engage brake assist even with max strength & rear bias.
    const BrakeAssistOutput zero_spd_b = compute_brake_assist(1.0f, -1.0f, 0.0f, 3.0f, -1.0f, 0.016);
    CHECK(!zero_spd_b.active && !zero_spd_b.pulse_handbrake && zero_spd_b.speed_scale_factor == 1.0f);
    const BrakeAssistOutput rev_slow_b = compute_brake_assist(1.0f, -1.0f, -3.0f, 3.0f, -1.0f, 0.016);
    CHECK(!rev_slow_b.active && !rev_slow_b.pulse_handbrake && rev_slow_b.speed_scale_factor == 1.0f);
    const BrakeAssistOutput rev_fast_b = compute_brake_assist(1.0f, -1.0f, -15.0f, 3.0f, -1.0f, 0.016);
    CHECK(!rev_fast_b.active && !rev_fast_b.pulse_handbrake && rev_fast_b.speed_scale_factor == 1.0f);
    const BrakeAssistOutput nan_spd_b = compute_brake_assist(
        1.0f, -1.0f, std::numeric_limits<float>::quiet_NaN(), 3.0f, -1.0f, 0.016);
    CHECK(!nan_spd_b.active);

    // 4. Full VehicleStanceController bind -> apply -> no-op -> update -> external refusal -> restore-to-stock.
    FakeStanceHarness harness{};
    const auto ops = harness.ops();
    const vise::NativeHandle veh{0x1234u, 0x5678u};
    VehicleStanceController ctrl{};

    // Stock tuning or non-stance handling (power/top speed/drift only) leaves
    // vehicle unbound & untouched with ZERO backend probes (no VirtualQuery / wheel scans).
    CHECK(ctrl.apply(veh, VehicleHandlingTuning{}, ops) == StanceApplyResult::NoChange);
    CHECK(!ctrl.has_binding());
    CHECK(harness.is_supported_calls == 0 && harness.observe_calls == 0);

    VehicleHandlingTuning speed_only{};
    speed_only.drift_mode = true;
    speed_only.power_mult = 3.0f;
    speed_only.top_speed_boost_pct = 80.0f;
    CHECK(!handling_tuning_has_stance(speed_only));
    CHECK(ctrl.apply(veh, speed_only, ops) == StanceApplyResult::NoChange);
    CHECK(!ctrl.has_binding());
    CHECK(harness.is_supported_calls == 0 && harness.observe_calls == 0);

    // Apply Slammed Stance preset.
    const VehicleHandlingTuning slam = kVehicleHandlingPresets[2].tuning;
    CHECK(ctrl.apply(veh, slam, ops) == StanceApplyResult::Applied);
    CHECK(ctrl.has_binding() && ctrl.has_active_modifications());
    CHECK(std::fabs(harness.wheels[0].height - (0.02f - 0.095f)) < 1e-5f);
    CHECK(std::fabs(harness.wheels[0].track_x - (-0.85f - 0.04f)) < 1e-5f);
    CHECK(std::fabs(harness.wheels[1].track_x - (0.85f + 0.04f)) < 1e-5f);
    CHECK(harness.wheels[0].dirty_marks == 1 && harness.wheels[0].height_writes == 1);

    // Re-applying identical tuning is a clean NoChange (no compounding, no redundant writes).
    CHECK(ctrl.apply(veh, slam, ops) == StanceApplyResult::NoChange);
    CHECK(harness.wheels[0].dirty_marks == 1 && harness.wheels[0].height_writes == 1);

    // Native lowered-suspension mode yields cleanly without mutating state.
    harness.native_lowered = true;
    CHECK(ctrl.apply(veh, slam, ops) == StanceApplyResult::NativeLoweredYield);
    harness.native_lowered = false;

    // External unknown height override is refused safely.
    const float saved_h = harness.wheels[0].height;
    harness.wheels[0].height = 0.55f;
    CHECK(ctrl.apply(veh, slam, ops) == StanceApplyResult::VerificationFailed);
    harness.wheels[0].height = saved_h;

    // Switch to Street Drift preset without compounding prior offsets.
    const VehicleHandlingTuning drift = kVehicleHandlingPresets[1].tuning;
    CHECK(ctrl.apply(veh, drift, ops) == StanceApplyResult::Applied);
    CHECK(std::fabs(harness.wheels[0].height - (0.02f - 0.040f)) < 1e-5f);
    CHECK(std::fabs(harness.wheels[0].track_x - (-0.85f - 0.030f)) < 1e-5f);

    // Restore to stock recovers exact captured baseline values and clears binding.
    CHECK(ctrl.restore_stock(ops) == StanceApplyResult::Applied);
    CHECK(!ctrl.has_binding());
    CHECK(std::fabs(harness.wheels[0].height - 0.02f) < 1e-5f);
    CHECK(std::fabs(harness.wheels[0].track_x - (-0.85f)) < 1e-5f);
    CHECK(std::fabs(harness.wheels[1].track_x - 0.85f) < 1e-5f);
    CHECK(wheel_basis_approx_equal(harness.wheels[0].basis, stock_b));

    // 5. VehicleHandlingTickTracker: avoids redundant per-frame re-application and stance probes.
    {
        VehicleHandlingTickTracker tracker{};
        const vise::NativeHandle veh_a{0xAAA1u, 1u};
        const vise::NativeHandle veh_b{0xBBB2u, 2u};

        // Top speed multiplier only (no stance): applies once on entry, never re-applies in steady state.
        const EffectiveVehicleHandling eff_25x =
            compute_effective_vehicle_handling(VehicleHandlingTuning{}, 2.5f);
        CHECK(eff_25x.active && !eff_25x.has_stance && !eff_25x.has_brake_assist);
        CHECK(std::fabs(eff_25x.power_mult - 2.5f) < 1e-4f);
        CHECK(std::fabs(eff_25x.top_speed_boost_pct - 100.0f) < 1e-3f);
        CHECK(std::fabs(eff_25x.cheat_power_bonus - 0.5f) < 1e-4f);
        CHECK(tracker.needs_base_apply(veh_a, eff_25x));
        tracker.record_base_applied(veh_a, eff_25x);

        int steady_base_applies = 0;
        int steady_stance_applies = 0;
        for (int i = 0; i < 180; ++i) {
            if (tracker.needs_base_apply(veh_a, eff_25x)) ++steady_base_applies;
            if (tracker.should_apply_stance(veh_a, eff_25x, 0.016, false)) ++steady_stance_applies;
        }
        CHECK(steady_base_applies == 0);
        CHECK(steady_stance_applies == 0);

        // Reverse-suspend transition fires ONCE on enter, 0 in steady reverse,
        // ONCE on exit, and 0 in steady forward.
        CHECK(tracker.needs_base_apply(veh_a, eff_25x, false, true));
        tracker.record_base_applied(veh_a, eff_25x, true);
        CHECK(tracker.reverse_suspended);
        CHECK(std::fabs(tracker.applied_cheat_power_bonus - 0.0f) < 1e-5f);
        CHECK(std::fabs(tracker.applied_top_speed_pct - 0.0f) < 1e-5f);

        int steady_reverse_applies = 0;
        for (int i = 0; i < 120; ++i) {
            if (tracker.needs_base_apply(veh_a, eff_25x, false, true)) ++steady_reverse_applies;
        }
        CHECK(steady_reverse_applies == 0);

        CHECK(tracker.needs_base_apply(veh_a, eff_25x, false, false));
        tracker.record_base_applied(veh_a, eff_25x, false);
        CHECK(!tracker.reverse_suspended);
        CHECK(std::fabs(tracker.applied_cheat_power_bonus - 0.5f) < 1e-4f);
        CHECK(std::fabs(tracker.applied_top_speed_pct - 100.0f) < 1e-3f);

        int steady_forward_after_rev = 0;
        for (int i = 0; i < 120; ++i) {
            if (tracker.needs_base_apply(veh_a, eff_25x, false, false)) ++steady_forward_after_rev;
        }
        CHECK(steady_forward_after_rev == 0);

        // Changing multiplier or drift mode re-triggers base apply once.
        const EffectiveVehicleHandling eff_35x =
            compute_effective_vehicle_handling(VehicleHandlingTuning{}, 3.5f);
        CHECK(tracker.needs_base_apply(veh_a, eff_35x));
        tracker.record_base_applied(veh_a, eff_35x);
        CHECK(!tracker.needs_base_apply(veh_a, eff_35x));

        VehicleHandlingTuning drift_t{};
        drift_t.drift_mode = true;
        const EffectiveVehicleHandling eff_drift = compute_effective_vehicle_handling(drift_t, 3.5f);
        CHECK(tracker.needs_base_apply(veh_a, eff_drift));
        tracker.record_base_applied(veh_a, eff_drift);
        CHECK(!tracker.needs_base_apply(veh_a, eff_drift));

        // Switching vehicles triggers a one-shot apply on the new vehicle.
        CHECK(tracker.needs_base_apply(veh_b, eff_drift));
        tracker.record_base_applied(veh_b, eff_drift);
        CHECK(!tracker.needs_base_apply(veh_b, eff_drift));

        // Exiting and re-entering the same vehicle re-applies cleanly once.
        tracker.invalidate_on_vehicle_exit();
        CHECK(tracker.needs_base_apply(veh_b, eff_drift));
        tracker.record_base_applied(veh_b, eff_drift);
        CHECK(!tracker.needs_base_apply(veh_b, eff_drift));

        // Stance-enabled preset: applies on first tick, suppresses rapid polling,
        // re-applies immediately on slider edit, and backs off when backend is unsupported.
        const EffectiveVehicleHandling eff_slam =
            compute_effective_vehicle_handling(kVehicleHandlingPresets[2].tuning, 1.0f);
        CHECK(eff_slam.active && eff_slam.has_stance);
        CHECK(tracker.should_apply_stance(veh_b, eff_slam, 0.016, false));
        tracker.record_stance_result(veh_b, eff_slam.tuning, StanceApplyResult::Applied);

        // Unchanged stance does not re-probe for 0.8s (50 frames at 60 FPS).
        int early_resyncs = 0;
        for (int i = 0; i < 50; ++i) {
            if (tracker.should_apply_stance(veh_b, eff_slam, 0.016, false)) ++early_resyncs;
        }
        CHECK(early_resyncs == 0);

        // Once 1.0s elapses, exactly one drift-recovery check fires.
        int resync_fires = 0;
        for (int i = 0; i < 15; ++i) {
            if (tracker.should_apply_stance(veh_b, eff_slam, 0.016, false)) {
                ++resync_fires;
                tracker.record_stance_result(veh_b, eff_slam.tuning, StanceApplyResult::NoChange);
            }
        }
        CHECK(resync_fires == 1);

        // Editing a stance slider triggers immediately without waiting 1.0s.
        VehicleHandlingTuning slam_edit = eff_slam.tuning;
        slam_edit.front_height_mm = -70;
        const EffectiveVehicleHandling eff_slam_edit =
            compute_effective_vehicle_handling(slam_edit, 1.0f);
        CHECK(tracker.should_apply_stance(veh_b, eff_slam_edit, 0.016, false));

        // If backend reports Unsupported, polling stops completely until explicit request or vehicle switch.
        tracker.record_stance_result(veh_b, eff_slam_edit.tuning, StanceApplyResult::Unsupported);
        int unsupported_polls = 0;
        for (int i = 0; i < 180; ++i) {
            if (tracker.should_apply_stance(veh_b, eff_slam_edit, 0.016, false)) ++unsupported_polls;
        }
        CHECK(unsupported_polls == 0);
        CHECK(tracker.should_apply_stance(veh_b, eff_slam_edit, 0.016, true));
        tracker.record_stance_result(veh_b, eff_slam_edit.tuning, StanceApplyResult::Unsupported);
        CHECK(tracker.should_apply_stance(veh_a, eff_slam_edit, 0.016, false));
    }
}

void test_menu_i18n_and_settings_language() {
    using namespace vise_menu;

    // 1. Language code sanitization & UTF-8 helpers.
    CHECK(sanitize_language_code("") == "en");
    CHECK(sanitize_language_code("zh_cn") == "zh-CN");
    CHECK(sanitize_language_code("ZH") == "zh-CN");
    CHECK(sanitize_language_code("en-US") == "en");
    CHECK(sanitize_language_code("../evil") == "evil");
    CHECK(is_valid_utf8("简体中文 / English"));
    CHECK(string_contains_cjk("简体中文"));
    CHECK(!string_contains_cjk("English 123"));
    CHECK(!is_valid_utf8(std::string_view("\xC0\xAF", 2u))); // overlong UTF-8 rejected
    CHECK(!is_valid_utf8(std::string_view("\xE4\xB8", 2u))); // truncated UTF-8 rejected

    // 2. JSON parser (UTF-8 + \uXXXX + _meta.name + invalid rejection).
    std::unordered_map<std::string, std::string> parsed_map;
    std::string disp_name;
    CHECK(parse_locale_json(
        R"({"_meta":{"name":"Fran\u00e7ais"},"Self Menu":"Menu Joueur","Settings":"Param\u00e8tres"})",
        parsed_map, disp_name));
    CHECK(disp_name == "Français");
    CHECK(parsed_map["Self Menu"] == "Menu Joueur");
    CHECK(parsed_map["Settings"] == "Paramètres");
    CHECK(!parse_locale_json("{not json", parsed_map, disp_name));

    // 3. Built-in en / zh-CN + community drop-in plugins/locales/*.json overrides.
    ScopedTempDir tmp("i18n_locales");
    {
        std::ofstream fr(tmp.path / "fr.json", std::ios::binary);
        fr << R"({"_meta":{"name":"Français"},"Self Menu":"Menu Joueur","Vehicle Menu":"Menu Véhicule"})";
    }
    {
        std::ofstream zh_ov(tmp.path / "zh-CN.json", std::ios::binary);
        zh_ov << "{\"Self Menu\":\"自定义玩家菜单\"}";
    }

    MenuI18n i18n(tmp.path);
    const auto locales = i18n.available_locales();
    CHECK(locales.size() == 3u);
    CHECK(locales[0].code == "en" && locales[1].code == "zh-CN" && locales[2].code == "fr");
    CHECK(locales[1].has_override_file);

    // Built-in English fallback.
    CHECK(i18n.translate("Self Menu") == "Self Menu");
    CHECK(!i18n.active_language_needs_cjk());

    // Switch to zh-CN: override wins on overridden key, built-in covers everything else, dynamic patterns work.
    CHECK(i18n.set_language("zh-CN"));
    CHECK(i18n.active_language_needs_cjk());
    CHECK(i18n.translate("Self Menu") == "自定义玩家菜单");
    CHECK(i18n.translate("Handling & Stance") == "操控调校与姿态");
    CHECK(i18n.translate("ON") == "开");
    CHECK(i18n.translate("OFF") == "关");
    CHECK(i18n.translate("Recently Spawned Vehicles (5)") == "最近生成的载具 (5)");
    CHECK(i18n.translate("3 menus") == "3 个菜单");
    CHECK(i18n.translate("4 Presets") == "4 个预设");
    CHECK(i18n.translate("5 Weapons") == "5 件武器");
    CHECK(i18n.translate("4 + Saved (6)") == "4 个预设 + 已存 6 件");
    CHECK(i18n.translate("12.0m | HP 90") == "12.0 米 · 生命值 90");
    CHECK(i18n.translate("2319 peds") == "2319 个模型");
    CHECK(i18n.translate("On Road | 45 MPH") == "在道路上 · 45 英里/小时");
    CHECK(i18n.translate("Off Road | N/A") == "不在道路上 · 无数据");
    CHECK(i18n.translate("Damage Multiplier: 2.0x") == "伤害倍数：2.0x");
    CHECK(i18n.translate("SAVED GARAGE (3 / 256)") == "我的车库 (3 / 256)");
    CHECK(i18n.translate("STORY FLOW / CHAPTER 2") == "剧情流程 / 第 2 章");
    CHECK(i18n.translate("CHAPTER 1 / Story") == "第 1 章 / 主线");
    CHECK(i18n.translate("FLOW NODE 0x1234ABCD") == "剧情节点 0x1234ABCD");
    CHECK(i18n.translate("NPC disguise active. Restore your original protagonist before saving.") == "当前处于 NPC 伪装状态，存档前请先恢复原始主角模型。");
    CHECK(i18n.translate("prop.label.0m5") == "0.5米");
    CHECK(i18n.translate("prop.label.16M3X5M9X7M5") == "16.3×5.9×7.5米");
    CHECK(i18n.translate("prop.label.08M") == "08M");
    CHECK(i18n.translate("prop.label.US24") == "24号国道");
    CHECK(i18n.translate("prop.label.INT24") == "24号州际公路");
    CHECK(i18n.translate("2 (Default)") == "2（默认）");
    CHECK(i18n.translate("6 Saved") == "已保存 6 件");
    CHECK(i18n.translate("Loadout ready: Vice Starter Kit (4 weapons)") == "套装已就绪：罪城入门套装（4 件武器）");
    CHECK(i18n.translate("Saved weapon loadout (1 weapon)") == "已保存武器套装（1 件）");
    CHECK(i18n.translate("Off-Road (19)") == "越野车 (19)");
    CHECK(i18n.translate("Duke 1922") == "公爵1922");
    CHECK(i18n.translate("Progen Emerus") == "艾梅鲁斯");
    CHECK(i18n.translate("Acquires (or equips if owned) 'Duke 1922' via Scarlett inventory transaction.") == "获取“公爵1922”，若已拥有则直接装备。");
    CHECK(i18n.translate("My Garage") == "我的车库");
    CHECK(i18n.translate("Sandbox Toys") == "沙盒玩具");
    CHECK(i18n.translate("Training & Fitness") == "训练与健身");
    CHECK(i18n.translate("Key Bindings") == "按键绑定");
    CHECK(i18n.translate("Save Warning") == "存档警告");
    CHECK(i18n.translate("Beach & Water | prop_chair_01a | Enter to spawn.") == "海滩与水域 · prop_chair_01a · 回车生成。");
    CHECK(i18n.translate("0x1234ABCD | Spawn this factory preset. The picture shows the base model.") == "0x1234ABCD · 生成此原厂预设（预览图显示基础车型）。");
    CHECK(i18n.translate("prop.label.Pool Cue 01A") == "台球杆 01A");
    CHECK(i18n.translate("prop.label.Glass 01A") == "玻璃杯 01A");
    CHECK(i18n.translate("prop.label.Door Bunker 01A R") == "地堡门 01A（右）");
    CHECK(i18n.translate("prop.label.Door Ind 01A 16M3X5M9X7M5") == "工业门 01A 16.3×5.9×7.5米");
    CHECK(i18n.translate("prop.label.Prefab Am Sign Ramp2 E1 08M") == "预制路标匝道2 E1型 08M");
    CHECK(i18n.translate("prop.label.Flag Vice Dale County 01A") == "罪恶戴尔郡旗帜 01A");
    CHECK(i18n.translate("prop.label.Door 01A R") == "门 01A（右）");
    CHECK(i18n.translate("Untranslated Custom Mod Label") == "Untranslated Custom Mod Label");
    CHECK(string_contains_cjk(i18n.collect_active_utf8_corpus()));

    // Switch to community fr.json locale.
    CHECK(i18n.set_language("fr"));
    CHECK(i18n.translate("Self Menu") == "Menu Joueur");
    CHECK(i18n.translate("Settings") == "Settings"); // falls back cleanly to English

    // Unknown language falls back safely to en.
    CHECK(!i18n.set_language("xx-NOPE"));
    CHECK(i18n.language() == "en");

    // 4. Settings persistence round-trip for ui.language and ui.show_perf_hud.
    MenuSettingsStore store(tmp.path / "vise-menu-settings.json");
    MenuProfileData prof{};
    prof.ui.language = "zh-CN";
    prof.ui.show_perf_hud = true;
    store.set_data(prof);
    CHECK(store.save());
    MenuSettingsStore reloaded(tmp.path / "vise-menu-settings.json");
    CHECK(reloaded.load());
    CHECK(reloaded.data().ui.language == "zh-CN");
    CHECK(reloaded.data().ui.show_perf_hud);
}

void test_menu_i18n_file_size_limit() {
    ScopedTempDir tmp("i18n_size");
    const auto file = tmp.path / "ru.json";
    std::string json = "{\n";
    for (unsigned i = 0; i < 6000u; ++i) {
        json += "  \"Label " + std::to_string(i) + "\": \"Настройки пользовательского интерфейса игры\",\n";
    }
    json += "  \"Settings\": \"Настройки\"\n}\n";
    CHECK(json.size() > 512u * 1024u);
    CHECK(std::ofstream(file, std::ios::binary) << json);
    vise_menu::MenuI18n i18n(tmp.path);
    CHECK(i18n.take_load_warnings().empty());
    CHECK(i18n.set_language("ru"));
    CHECK(i18n.translate("Settings") == "Настройки");

    constexpr std::size_t limit = 4u * 1024u * 1024u;
    json.resize(limit, ' ');
    CHECK(std::ofstream(file, std::ios::binary) << json);
    i18n.refresh_locales();
    CHECK(i18n.take_load_warnings().empty());
    CHECK(i18n.translate("Settings") == "Настройки");

    CHECK(std::ofstream(file, std::ios::binary | std::ios::app) << ' ');
    i18n.refresh_locales();
    CHECK(i18n.language() == "en");
    CHECK(!i18n.set_language("ru"));
    CHECK(i18n.translate("Settings") == "Settings");
    const auto oversized = i18n.take_load_warnings();
    CHECK(oversized.size() == 1u && oversized.front().find("ru.json") != std::string::npos &&
          oversized.front().find("4194304") != std::string::npos);

    CHECK(std::ofstream(file, std::ios::binary) << "{");
    vise_menu::MenuI18n malformed(tmp.path);
    CHECK(!malformed.set_language("ru"));
    const auto invalid = malformed.take_load_warnings();
    CHECK(invalid.size() == 1u && invalid.front().find("ru.json") != std::string::npos &&
          invalid.front().find("JSON") != std::string::npos);
    CHECK(malformed.take_load_warnings().empty());
}

void test_menu_i18n_review_regressions() {
    using vise_menu::MenuI18n;

    ScopedTempDir tmp("i18n_review");
    {
        std::ofstream ko(tmp.path / "ko-KR.json", std::ios::binary);
        ko << R"json({"Settings":"Custom"})json";
    }
    {
        std::ofstream zh(tmp.path / "zh-CN.json", std::ios::binary);
        zh << R"json({
            "Self Menu": "玩家选项 job_id",
            "job_id": "任务 · job_id",
            "prop_test_bare_override_99x": "工业门 · prop_test_bare_override_99x",
            "NPC disguise active. Restore your original protagonist before saving.": "自定义"
        })json";
    }
    MenuI18n i18n(tmp.path);
    CHECK(i18n.set_language("ko-KR"));
    CHECK(i18n.active_language_needs_cjk());
    const auto corpus = i18n.collect_active_utf8_corpus();
    for (const auto* warning : {"NPC disguise active. Restore your original protagonist before saving.",
                                "Story save submitted while disguised. Restore your protagonist before saving again."}) {
        const auto text = i18n.translate_builtin(warning);
        CHECK(text != warning);
        CHECK(corpus.find(text) != std::string::npos);
    }
    CHECK(i18n.set_language("zh-CN"));

    // Exact overrides are returned verbatim; no identifier rewriting.
    CHECK(i18n.translate("Self Menu") == "玩家选项 job_id");
    CHECK(i18n.translate_in("zh-CN", "Self Menu") == "玩家选项 job_id");

    // Scoped lookups distinguish a hit from a miss that only had its model id expanded.
    std::string scoped;
    CHECK(!i18n.translate_scoped("prop.model.prop_test_bare_override_99x", scoped));
    CHECK(i18n.translate_scoped("Self Menu", scoped));
    CHECK(scoped == "玩家选项 job_id");

    // Save-safety wording cannot be replaced by a locale pack.
    CHECK(i18n.translate_builtin("NPC disguise active. Restore your original protagonist before saving.") ==
          "当前处于 NPC 伪装状态，存档前请先恢复原始主角模型。");

    // Specific notification templates win over generic prefixes.
    CHECK(i18n.translate("Law exemption for 30 s") == "执法豁免时长：30 秒");
    CHECK(i18n.translate("Law exemption for 5 min") == "执法豁免时长：5 分钟");
    CHECK(i18n.translate("Inventory rejected Zzz Gun (slots full?)") ==
          "物品栏拒绝接收：Zzz Gun（槽位可能已满）");

    // Loadout names are user text and stay untouched.
    CHECK(i18n.translate("Apply loadout 'Joe's Ride' | Vehicle: Banshee | Plate: A1 (Right/F7/X: Delete)") ==
          "应用配置“Joe's Ride” · 载具：Banshee · 车牌：A1（右方向键、F7 或 X 删除）");
    CHECK(i18n.translate("Apply loadout 'A | Plate: B' | Teleports to saved spot (Right/F7/X: Delete)") ==
          "应用配置“A | Plate: B” · 传送到保存地点（右方向键、F7 或 X 删除）");

    // Scenario descriptions keep the hash so description searches still match.
    const auto scenario = i18n.translate(
        "Plays 'carry_pickup_box_1' (0x779AF551) in place via TASK_START_SCENARIO_IN_PLACE_HASH.");
    CHECK(scenario.find("0x779AF551") != std::string::npos);
    CHECK(scenario.find("carry_pickup_box_1") != std::string::npos);

    // Untranslated scene words keep their separators.
    CHECK(i18n.translate("scene.label.Zzz Foo 1") == "Zzz Foo 1");
}

void test_menu_i18n_prefix_fallback() {
    using vise_menu::MenuI18n;

    ScopedTempDir tmp("i18n_prefix");
    const auto locales_dir = tmp.path / "plugins" / "locales";
    CHECK(!std::filesystem::exists(locales_dir));
    MenuI18n i18n(locales_dir);
    CHECK(std::filesystem::is_directory(locales_dir));
    CHECK(i18n.set_language("zh-CN"));
    CHECK(i18n.translate("BODYGUARDS (12)") == "保镖 (12)");
    CHECK(i18n.translate("FILTER: foo") == "筛选: foo");

    CHECK(std::filesystem::remove(locales_dir));
    i18n.refresh_locales();
    CHECK(std::filesystem::is_directory(locales_dir));
    {
        std::ofstream zh(locales_dir / "zh-CN.json", std::ios::binary);
        zh << R"json({
            "BODYGUARDS": "护卫",
            "BODYGUARDS (1)": "一名护卫",
            "Active": "活跃",
            "Spawned": "已生成",
            "Spawned bodyguard": "已生成护卫",
            "FILTER": "筛选",
            "FILTER: ": "过滤：",
            "Owned: '": "已拥有 '",
            "Search bodyguards": "搜索护卫",
            "FPS": "帧率",
            "FPS: ": "帧率：",
            "Time": "时间"
        })json";
        std::ofstream es(locales_dir / "es-ES.json", std::ios::binary);
        es << R"({"Active":"Activos","Spawned bodyguard":"Escolta generado"})";
        std::ofstream ru(locales_dir / "ru-RU.json", std::ios::binary);
        ru << R"({"Active":"Активно"})";
        std::ofstream ja(locales_dir / "ja-JP.json", std::ios::binary);
        ja << R"({"Active":"有効"})";
    }
    i18n.refresh_locales();
    CHECK(i18n.translate("BODYGUARDS (12)") == "护卫 (12)");
    CHECK(i18n.translate("BODYGUARDS (1)") == "一名护卫");
    CHECK(i18n.translate("Active: 3 mods") == "活跃：3 mods");
    CHECK(i18n.translate("Spawned bodyguard: John") == "已生成护卫：John");
    CHECK(i18n.translate("FILTER: foo") == "过滤：foo");
    CHECK(i18n.translate("Owned: 'AdB M350'") == "已拥有 'AdB M350'");
    CHECK(i18n.translate("Search bodyguards now") == "Search bodyguards now");
    CHECK(i18n.translate("FPS: 60") == "FPS: 60");
    CHECK(i18n.translate("FPS:60") == "FPS:60");
    CHECK(i18n.translate("FPS (60)") == "FPS (60)");
    CHECK(i18n.translate("Time:now") == "时间：now");
    CHECK(i18n.translate("Time 12") == "时间 12");
    CHECK(i18n.translate_in("ru-RU", "Active: 3 mods") == "Активно: 3 mods");
    CHECK(i18n.translate_in("ja-JP", "Active: 3 mods") == "有効：3 mods");
    CHECK(i18n.set_language("es-ES"));
    CHECK(i18n.translate("Active: 3 mods") == "Activos: 3 mods");
    CHECK(i18n.translate("Active:3 mods") == "Activos:3 mods");
    CHECK(i18n.translate("Spawned bodyguard: John") == "Escolta generado: John");

    // A file in place of the directory leaves the built-in catalog available.
    const auto blocked = tmp.path / "blocked";
    std::ofstream(blocked).close();
    i18n.set_locales_dir(blocked / "locales");
    CHECK(i18n.set_language("zh-CN"));
    CHECK(i18n.translate("BODYGUARDS (12)") == "保镖 (12)");
}

void test_upper_latin() {
    using vise_menu::to_upper_latin;
    CHECK(to_upper_latin("Settings 1.0") == "SETTINGS 1.0");
    CHECK(to_upper_latin("àáâãèéêìíòóôõùúý ăđĩũơư") == "ÀÁÂÃÈÉÊÌÍÒÓÔÕÙÚÝ ĂĐĨŨƠƯ");
    CHECK(to_upper_latin("ạảấầẩẫậắằẳẵặẹẻẽếềểễệỉịọỏốồổỗộớờởỡợụủứừửữựỳỵỷỹ") ==
          "ẠẢẤẦẨẪẬẮẰẲẴẶẸẺẼẾỀỂỄỆỈỊỌỎỐỒỔỖỘỚỜỞỠỢỤỦỨỪỬỮỰỲỴỶỸ");
    CHECK(to_upper_latin("Configuración, Übersicht, Çok ı, źdźbło, ÿ") == "CONFIGURACIÓN, ÜBERSICHT, ÇOK I, ŹDŹBŁO, Ÿ");
    CHECK(to_upper_latin("ß ÷ Меню 菜单 설정") == "ß ÷ Меню 菜单 설정");
    CHECK(to_upper_latin("a\xFF" "b\xE1") == "A\xFF" "B\xE1");
}

void test_community_locale_packs() {
    using namespace vise_menu;

#ifdef VISE_MENU_LOCALES_DIR
    const std::filesystem::path locales_dir(VISE_MENU_LOCALES_DIR);
#else
    const std::filesystem::path locales_dir("plugins/vise-menu/locales");
#endif
    CHECK(std::filesystem::is_directory(locales_dir));

    struct PackExpect {
        const char* code;
        const char* filename;
        const char* expected_name;
        bool require_cyrillic;
        bool require_cjk;
    };
    static constexpr std::array<PackExpect, 9> kPacks = {{
        {"es",    "es.json",    "Español",        false, false},
        {"pt-BR", "pt-BR.json", "Português (BR)", false, false},
        {"de",    "de.json",    "Deutsch",        false, false},
        {"fr",    "fr.json",    "Français",       false, false},
        {"ru",    "ru.json",    "Русский",        true,  false},
        {"tr",    "tr.json",    "Türkçe",         false, false},
        {"vi",    "vi.json",    "Tiếng Việt",     false, false},
        {"ko-KR", "ko-KR.json", "한국어",         false, true},
        {"zh-TW", "zh-TW.json", "繁體中文",       false, true},
    }};

    static constexpr std::array<const char*, 19> kRequiredKeys = {{
        "MAIN MENU",
        "ON",
        "OFF",
        "Self Menu",
        "Vehicle Menu",
        "Weapon Menu",
        "World & Time",
        "Settings",
        "Handling & Stance",
        "Mission Replay / Stage Launcher",
        "Animation Player",
        "Free-Cam / Photo Mode",
        "Plugin Performance",
        "Reset Peak Stats",
        "Hide HUD",
        "Teleport Player to Camera",
        "Key Bindings",
        "Local Control Pipe (Stream Deck)",
        "Control Pipe Status",
    }};

    for (const auto& pack : kPacks) {
        const auto file_path = locales_dir / pack.filename;
        CHECK(std::filesystem::is_regular_file(file_path));

        std::ifstream ifs(file_path, std::ios::binary);
        CHECK(static_cast<bool>(ifs));
        const std::string raw((std::istreambuf_iterator<char>(ifs)), std::istreambuf_iterator<char>());
        CHECK(!raw.empty());
        CHECK(is_valid_utf8(raw));

        std::unordered_map<std::string, std::string> strings;
        std::string display_name;
        CHECK(parse_locale_json(raw, strings, display_name));
        CHECK(!display_name.empty());
        CHECK(display_name == pack.expected_name);
        CHECK(strings.size() >= 100u);

        bool saw_cyrillic = false;
        bool saw_non_ascii = false;
        bool saw_cjk = false;
        for (const auto& [k, v] : strings) {
            CHECK(!k.empty() && !v.empty());
            CHECK(is_valid_utf8(k) && is_valid_utf8(v));
            std::size_t pos = 0u;
            std::uint32_t cp = 0u;
            while (decode_utf8_codepoint(v, pos, cp)) {
                if (cp >= 0x80u) {
                    saw_non_ascii = true;
                }
                if (cp >= 0x0400u && cp <= 0x04FFu) {
                    saw_cyrillic = true;
                }
                if (is_cjk_codepoint(cp)) {
                    saw_cjk = true;
                }
                // The CJK fallback fonts lack letters such as U+1EBF.
                if (std::string_view(pack.code) == "vi") {
                    CHECK(in_overlay_primary_ranges(cp));
                }
            }
        }
        CHECK(saw_non_ascii);
        if (pack.require_cyrillic) {
            CHECK(saw_cyrillic);
        }
        if (pack.require_cjk) {
            CHECK(saw_cjk);
        }
        for (const char* req : kRequiredKeys) {
            const auto it = strings.find(req);
            CHECK(it != strings.end() && !it->second.empty());
        }
    }

    // Load all 9 packs via MenuI18n and verify discovery, switching, and UTF-8 corpus.
    MenuI18n i18n(locales_dir);
    const auto avail = i18n.available_locales();
    CHECK(avail.size() >= 11u); // en, zh-CN, de, es, fr, ko-KR, pt-BR, ru, tr, vi, zh-TW
    for (const auto& pack : kPacks) {
        CHECK(i18n.set_language(pack.code));
        CHECK(i18n.language() == pack.code);
        CHECK(i18n.language_display_name(pack.code) == pack.expected_name);
        CHECK(i18n.translate("Settings") != "Settings");
        CHECK(i18n.translate("Plugin Performance") != "Plugin Performance");
        const std::string corpus = i18n.collect_active_utf8_corpus();
        CHECK(is_valid_utf8(corpus));
        CHECK(corpus.find(pack.expected_name) != std::string::npos);
        // Every pack carries non-ASCII glyphs, so the font atlas must widen its
        // range for all of them (see active_language_needs_cjk).
        CHECK(i18n.active_language_needs_cjk());
    }

    CHECK(i18n.set_language("ko-KR"));
    CHECK(i18n.translate("MAIN MENU") == "메인 메뉴");
    CHECK(i18n.translate("Apply loadout 'Night' | Vehicle: Bravado Banshee (Right/F7/X: Delete)") ==
          "장비 세트 적용 'Night' | 차량: Bravado Banshee (오른쪽/F7/X: 삭제)");
    CHECK(i18n.translate("Apply loadout 'A | Plate: B' | Plate: ABC | Paint: Red | Teleports to saved spot (Right/F7/X: Delete)") ==
          "장비 세트 적용 'A | Plate: B' | 번호판: ABC | 도색: Red | 저장한 위치로 순간이동 (오른쪽/F7/X: 삭제)");
    CHECK(i18n.translate("Apply loadout 'Joe's Ride' | Vehicle: Banshee | Plate: ABC' (Right/F7/X: Delete)") ==
          "장비 세트 적용 'Joe's Ride' | 차량: Banshee | 번호판: ABC' (오른쪽/F7/X: 삭제)");
    CHECK(i18n.translate("Apply loadout 'Night' | Plate: ABC' | Paint: Red (Right/F7/X: Delete)") ==
          "장비 세트 적용 'Night' | 번호판: ABC' | 도색: Red (오른쪽/F7/X: 삭제)");
    CHECK(i18n.translate("Apply loadout 'Night' (Right/F7/X: Delete)") ==
          "장비 세트 적용 'Night' (오른쪽/F7/X: 삭제)");
    CHECK(i18n.translate("model_id | FILTER: Banshee") == "model_id | 필터: Banshee");
    CHECK(i18n.translate("Vehicle Menu") == "차량 메뉴");
    CHECK(i18n.translate("Wardrobe") == "옷장");
    CHECK(i18n.translate("World Chaos") == "도시 대혼란");
    CHECK(i18n.translate("dog | Enter to spawn 'Dog' as bodyguard [0x01].") ==
          "dog | Enter 키로 경호원 소환: 'Dog' [0x01].");
    CHECK(i18n.translate("Enter: Play | Right/F7/X: Toggle Favorite | Key: dance") ==
          "Enter: 재생 | 오른쪽/F7/X: 즐겨찾기 전환 | 키: dance");
    CHECK(i18n.translate("Animals | Enter to morph [0x1234].") == "동물 | Enter 키로 변신 [0x1234].");
    CHECK(i18n.translate("model_id | Choose a factory preset.") == "model_id | 출고 사양을 선택합니다.");
    CHECK(i18n.translate("Vice City \u2014 (1, 2, 3) [0x1234] via safe ground-sweep teleport.") ==
          "바이스 시티 (1, 2, 3) [0x1234] 안전한 지면을 찾아 순간이동합니다.");
    CHECK(i18n.translate("Animal Controls") == "동물 조작");
    CHECK(i18n.translate("Outdated VISE Watermark") == "새 버전 알림 표시");
    CHECK(i18n.translate("FILTER: Banshee") == "필터: Banshee");
    CHECK(i18n.translate("Recently Spawned Vehicles (3)") == "최근 소환한 차량 (3)");
    CHECK(i18n.translate_builtin("NPC disguise active. Restore your original protagonist before saving.") ==
          "NPC로 변신 중입니다. 저장하기 전에 원래 주인공을 복원하세요.");
    CHECK(i18n.translate_builtin("Story save submitted while disguised. Restore your protagonist before saving again.") ==
          "NPC로 변신한 상태에서 저장을 요청했습니다. 다시 저장하기 전에 주인공을 복원하세요.");

    CHECK(i18n.set_language("vi"));
    CHECK(i18n.translate("MAIN MENU") == "MENU CHÍNH");
    CHECK(i18n.translate("FILTER: Banshee") == "LỌC: Banshee");
    CHECK(i18n.translate("Apply loadout 'Night | Plate: B' | Vehicle: Bravado Banshee (Right/F7/X: Delete)") ==
          "Áp bộ trang bị 'Night | Plate: B' | Xe: Bravado Banshee (Phải/F7/X: Xóa)");
    CHECK(i18n.translate("dog | Enter to spawn 'Dog' as bodyguard [0x01].") ==
          "dog | Enter để tạo làm vệ sĩ: 'Dog' [0x01].");
    CHECK(i18n.translate("Vice City \u2014 (1, 2, 3) [0x1234] via safe ground-sweep teleport.") ==
          "Vice City (1, 2, 3) [0x1234] - dịch chuyển đến mặt đất an toàn.");
    CHECK(i18n.translate_builtin("NPC disguise active. Restore your original protagonist before saving.") ==
          "Đang cải trang thành NPC. Hãy khôi phục nhân vật chính gốc trước khi lưu.");
    CHECK(i18n.translate_builtin("Story save submitted while disguised. Restore your protagonist before saving again.") ==
          "Đã yêu cầu lưu cốt truyện khi đang cải trang. Hãy khôi phục nhân vật chính trước khi lưu lại.");

    // zh-TW ships Traditional forms, so it must not collide with the built-in
    // Simplified catalog even though both are Chinese.
    CHECK(i18n.set_language("zh-TW"));
    CHECK(i18n.translate("MAIN MENU") == "主選單");
    CHECK(i18n.translate("Vehicle Menu") == "載具選單");
    CHECK(i18n.translate_in("zh-CN", "MAIN MENU") == "主菜单");
    CHECK(string_contains_cjk(i18n.collect_active_utf8_corpus()));
    // A key the pack does not carry still falls back to English, not to zh-CN.
    CHECK(i18n.translate("Untranslated Custom Mod Label") == "Untranslated Custom Mod Label");
    // Phrase-level Simplified->Traditional conversion misreads some word boundaries
    // (地图+标记 as 图标 "icon", 呼出 "bring up" as 撥出 "dial"). Pin the corrected forms.
    CHECK(i18n.translate("Tag Spawned Vehicles on Minimap") == "在小地圖標記刷出的載具");
    CHECK(i18n.translate("Teleport to Waypoint") == "傳送到地圖標點");
    CHECK(i18n.translate("TUNING") == "參數微調");
    CHECK(i18n.translate("Toggle Key") == "呼出快捷鍵");
    CHECK(i18n.translate("Gamepad Open Combo") == "手把呼出組合鍵");
    CHECK(i18n.translate("Rainbow Paint Cycle") == "彩虹車漆循環");
}

void test_freecam_photo_math() {
    using namespace vise_menu;

    // Clamping & NaN sanitization.
    CHECK(std::fabs(sanitize_freecam_fov_deg(5.0f) - 20.0f) < 1e-4f);
    CHECK(std::fabs(sanitize_freecam_fov_deg(120.0f) - 120.0f) < 1e-4f);
    CHECK(std::fabs(sanitize_freecam_fov_deg(180.0f) - 120.0f) < 1e-4f);
    CHECK(std::fabs(sanitize_freecam_fov_deg(std::numeric_limits<float>::quiet_NaN()) - 60.0f) < 1e-4f);

    CHECK(std::fabs(sanitize_freecam_roll_deg(-120.0f) - (-80.0f)) < 1e-4f);
    CHECK(std::fabs(sanitize_freecam_roll_deg(120.0f) - 80.0f) < 1e-4f);
    CHECK(std::fabs(sanitize_freecam_roll_deg(std::numeric_limits<float>::quiet_NaN()) - 0.0f) < 1e-4f);

    CHECK(std::fabs(sanitize_freecam_speed_multiplier(0.01f) - 0.25f) < 1e-4f);
    CHECK(std::fabs(sanitize_freecam_speed_multiplier(99.0f) - 5.0f) < 1e-4f);

    // Speed preset mapping (Slow, Normal, Fast, Turbo).
    CHECK(kFreecamSpeedPresets.size() == 4u);
    for (int i = 0; i < 4; ++i) {
        const float mult = freecam_speed_preset_mult(i);
        CHECK(freecam_speed_mult_to_preset_index(mult) == i);
        CHECK(freecam_speed_preset_label(i) != nullptr);
    }

    // Angle wrapping & stick deadzone.
    CHECK(std::fabs(wrap_angle_rad(3.0f * kFreecamPi) - (-kFreecamPi)) < 1e-3f ||
          std::fabs(wrap_angle_rad(3.0f * kFreecamPi) - kFreecamPi) < 1e-3f);
    CHECK(std::fabs(apply_stick_deadzone(0.10f, 0.18f)) < 1e-6f);
    CHECK(apply_stick_deadzone(0.90f, 0.18f) > 0.5f);
    CHECK(apply_stick_deadzone(-0.90f, 0.18f) < -0.5f);

    // Pose integration: forward along yaw=0 (+Y), roll clamp, reset_roll, mouse look, and damping.
    FreecamPose pose{};
    FreecamStepParams params{};
    params.base_speed = 30.0f;
    params.speed_mult = 1.0f;
    params.dt_sec = 0.05f;

    FreecamInputState in{};
    in.move_forward = 1.0f;
    in.roll_input = 1.0f;
    in.mouse_dx = 100.0f;
    for (int i = 0; i < 20; ++i) {
        step_freecam_pose(pose, in, params);
    }
    CHECK(pose.pos.y > 0.0f || pose.pos.x != 0.0f);
    CHECK(pose.rot_rad.y > 0.0f && pose.rot_rad.y <= kFreecamRollLimitRad + 1e-4f);

    // Reset roll snaps back to 0.
    FreecamInputState reset_in{};
    reset_in.reset_roll = true;
    step_freecam_pose(pose, reset_in, params);
    CHECK(std::fabs(pose.rot_rad.y) < 1e-5f);

    // Release input -> velocity smoothly decays to zero.
    FreecamInputState idle{};
    for (int i = 0; i < 60; ++i) {
        step_freecam_pose(pose, idle, params);
    }
    CHECK(std::fabs(pose.velocity.x) < 1e-3f &&
          std::fabs(pose.velocity.y) < 1e-3f &&
          std::fabs(pose.velocity.z) < 1e-3f);
}

void test_perf_profiler_rolling_stats() {
    using namespace vise_menu;

    RollingPerfStats st{};
    st.record(-5.0);
    st.record(std::numeric_limits<double>::quiet_NaN());
    CHECK(st.samples == 2u && st.last_ms == 0.0 && st.max_ms == 0.0);

    st.reset_all();
    // Feed 100 samples (> 64 window) with one spike at sample 10.
    for (int i = 0; i < 100; ++i) {
        st.record(i == 10 ? 12.5 : 1.0);
    }
    CHECK(st.samples == 100u);
    CHECK(std::fabs(st.last_ms - 1.0) < 1e-6);
    CHECK(std::fabs(st.avg_ms - 1.0) < 1e-6); // Spike aged out of 64-sample rolling window
    CHECK(std::fabs(st.max_ms - 12.5) < 1e-6);

    st.reset_peaks();
    CHECK(std::fabs(st.max_ms - 1.0) < 1e-6);

    // Budget classification & bar formatting.
    CHECK(classify_frame_budget(0.8) == FrameBudgetGrade::Healthy);
    CHECK(classify_frame_budget(2.5) == FrameBudgetGrade::Moderate);
    CHECK(classify_frame_budget(7.0) == FrameBudgetGrade::Heavy);
    CHECK(std::string_view(frame_budget_label(FrameBudgetGrade::Healthy)) == "OK");
    CHECK(std::string_view(frame_budget_label(FrameBudgetGrade::Moderate)) == "WARN");
    CHECK(std::string_view(frame_budget_label(FrameBudgetGrade::Heavy)) == "HOT");
    const std::string bar = format_budget_bar(8.3333, 16.6667, 10u);
    CHECK(bar.find("[#####.....]") != std::string::npos);
    CHECK(bar.find("HOT") != std::string::npos);

    // TrainerPerfProfiler snapshot & peak reset.
    TrainerPerfProfiler prof{};
    for (int i = 0; i < 10; ++i) {
        prof.record_tick_interval(1.0 / 60.0);
        prof.record_section(PerfSection::TotalTick, i == 3 ? 6.0 : 0.5);
        prof.record_section(PerfSection::SelfAndCamera, 0.2);
    }
    const auto snap1 = prof.snapshot();
    CHECK(snap1.total_ticks == 10u);
    CHECK(std::fabs(snap1.tick_hz - 60.0) < 0.5);
    CHECK(std::fabs(snap1.total().max_ms - 6.0) < 1e-6);
    CHECK(std::fabs(snap1.sections[static_cast<std::size_t>(PerfSection::SelfAndCamera)].avg_ms - 0.2) < 1e-6);

    prof.reset_peaks();
    const auto snap2 = prof.snapshot();
    CHECK(std::fabs(snap2.total().max_ms - 0.5) < 1e-6);

    // JSON section keys for DevBridge /v1/menu telemetry.
    CHECK(std::string_view(perf_section_json_key(PerfSection::TotalTick)) == "total");
    CHECK(std::string_view(perf_section_json_key(PerfSection::ActionQueue)) == "action_queue");
    CHECK(std::string_view(perf_section_json_key(PerfSection::SelfAndCamera)) == "self_camera");
    CHECK(std::string_view(perf_section_json_key(PerfSection::WorldAndPop)) == "world_pop");
    CHECK(std::string_view(perf_section_json_key(PerfSection::VehicleAndWeapon)) == "vehicle_weapon");
    CHECK(std::string_view(perf_section_json_key(PerfSection::MissionsAnimsHud)) == "missions_anims_hud");
    CHECK(std::string_view(perf_section_json_key(PerfSection::ExtensionsBridge)) == "extensions_bridge");
}

void test_sdl3_gamepad_and_playstation_logic() {
    using namespace vise_menu;

    // 1. classify_sdl3_gamepad_type: DualSense, DualSense Edge, DualShock 4/3, Xbox, Switch, Generic.
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypePs5, 0u, 0u) == GamepadKind::DualSense);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeUnknown, kUsbVidSony, kUsbPidDualSense) == GamepadKind::DualSense);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeStandard, kUsbVidSony, kUsbPidDualSenseEdge) == GamepadKind::DualSense);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypePs4, 0u, 0u) == GamepadKind::DualShock);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypePs3, 0u, 0u) == GamepadKind::DualShock);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeUnknown, kUsbVidSony, kUsbPidDualShock4V1) == GamepadKind::DualShock);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeStandard, kUsbVidSony, kUsbPidDualShock4V2) == GamepadKind::DualShock);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeXbox360, 0u, 0u) == GamepadKind::Xbox);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeXboxOne, 0u, 0u) == GamepadKind::Xbox);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeUnknown, kUsbVidMicrosoft, 0x028Eu) == GamepadKind::Xbox);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeNintendoSwitchPro, 0u, 0u) == GamepadKind::Nintendo);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeNintendoSwitchJoyconPr, 0u, 0u) == GamepadKind::Nintendo);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeUnknown, kUsbVidNintendo, 0x2009u) == GamepadKind::Nintendo);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeStandard, 0x1234u, 0x5678u) == GamepadKind::Generic);
    CHECK(classify_sdl3_gamepad_type(kSdlGamepadTypeUnknown, 0u, 0u) == GamepadKind::Generic);

    CHECK(is_playstation_gamepad(GamepadKind::DualSense));
    CHECK(is_playstation_gamepad(GamepadKind::DualShock));
    CHECK(!is_playstation_gamepad(GamepadKind::Xbox));
    CHECK(!is_playstation_gamepad(GamepadKind::Nintendo));
    CHECK(!is_playstation_gamepad(GamepadKind::Generic));
    CHECK(!is_playstation_gamepad(GamepadKind::None));

    // Diagnostics label formatting.
    CHECK(format_active_controller_diag(GamepadKind::DualSense, GamepadBackend::Sdl3) == "DualSense (SDL3)");
    CHECK(format_active_controller_diag(GamepadKind::DualShock, GamepadBackend::Sdl3) == "DualShock (SDL3)");
    CHECK(format_active_controller_diag(GamepadKind::Xbox, GamepadBackend::XInput) == "Xbox (XInput)");
    CHECK(format_active_controller_diag(GamepadKind::None, GamepadBackend::None) == "None");

    // PlayStation vs Xbox combo labels and short hints.
    CHECK(std::string_view(gamepad_combo_label(static_cast<int>(GamepadCombo::LbDpadRight), GamepadKind::DualSense)) == "L1 + D-Pad Right");
    CHECK(std::string_view(gamepad_combo_label(static_cast<int>(GamepadCombo::RbA), GamepadKind::DualSense)) == "R1 + Cross");
    CHECK(std::string_view(gamepad_combo_short_hint(static_cast<int>(GamepadCombo::LbDpadRight), GamepadKind::DualShock)) == "L1+Right");
    CHECK(std::string_view(gamepad_combo_label(static_cast<int>(GamepadCombo::LbDpadRight), GamepadKind::Xbox)) == "LB + D-Pad Right");
    CHECK(std::string_view(gamepad_combo_short_hint(static_cast<int>(GamepadCombo::LbDpadRight), GamepadKind::Xbox)) == "LB+Right");

    // 2. Axis & trigger normalization + deadzone.
    CHECK(std::fabs(normalize_sdl3_stick_axis(-32768, true) - 1.0f) < 1e-5f);
    CHECK(std::fabs(normalize_sdl3_stick_axis(32767, true) + 1.0f) < 1e-5f);
    CHECK(std::fabs(normalize_sdl3_stick_axis(16384, false) - 0.5f) < 0.001f);
    CHECK(normalize_sdl3_trigger_axis(-50) == 0.0f);
    CHECK(std::fabs(normalize_sdl3_trigger_axis(32767) - 1.0f) < 1e-5f);
    CHECK(apply_trigger_deadzone(0.05f) == 0.0f);
    CHECK(apply_trigger_deadzone(std::numeric_limits<float>::quiet_NaN()) == 0.0f);
    CHECK(std::fabs(apply_trigger_deadzone(1.0f) - 1.0f) < 1e-5f);

    // 3. Merging SDL3 PlayStation and XInput Xbox snapshots.
    GamepadSnapshot ps5{};
    ps5.connected = true;
    ps5.kind = GamepadKind::DualSense;
    ps5.backend = GamepadBackend::Sdl3;
    ps5.device_name = "DualSense Wireless Controller";

    GamepadSnapshot xbox = make_xinput_gamepad_snapshot(0u, 0u, 0u, 0, 0, 0, 0);
    // Both idle with no prior preference -> prefers PlayStation SDL3.
    CHECK(merge_gamepad_snapshots(ps5, xbox, GamepadBackend::None).kind == GamepadKind::DualSense);
    // Active Xbox input seamlessly switches to Xbox.
    xbox.buttons = kPadBtnSouth;
    CHECK(merge_gamepad_snapshots(ps5, xbox, GamepadBackend::Sdl3).kind == GamepadKind::Xbox);
    // Once Xbox was last active and both idle -> retains Xbox until DualSense is touched.
    xbox.buttons = 0u;
    CHECK(merge_gamepad_snapshots(ps5, xbox, GamepadBackend::XInput).kind == GamepadKind::Xbox);
    // Touching DualSense switches immediately back to DualSense.
    ps5.buttons = kPadBtnCross;
    CHECK(merge_gamepad_snapshots(ps5, xbox, GamepadBackend::XInput).kind == GamepadKind::DualSense);
    ps5.buttons = 0u;

    // 4. GamepadSnapshot -> Menu navigation actions (configured combo, Left Stick, Cross/Circle/L1/R1/Square/Triangle).
    GamepadNavPoller nav{};
    // L1 + D-Pad Right must NOT open menu when a different combo is configured (#415).
    ps5.buttons = kPadBtnL1 | kPadBtnDpadRight;
    auto act = nav.poll_snapshot(ps5, /*menu_open=*/false, true, static_cast<int>(GamepadCombo::RbDpadLeft), 90);
    CHECK(!act.toggle);

    // L1 + D-Pad Right opens menu when LbDpadRight is configured, without leaking right or page_up.
    ps5.buttons = 0u;
    (void)nav.poll_snapshot(ps5, false, true, static_cast<int>(GamepadCombo::LbDpadRight), 95);
    ps5.buttons = kPadBtnL1 | kPadBtnDpadRight;
    act = nav.poll_snapshot(ps5, /*menu_open=*/false, true, static_cast<int>(GamepadCombo::LbDpadRight), 100);
    CHECK(act.toggle && !act.right && !act.page_up);

    // Release chord cleanly.
    ps5.buttons = 0u;
    CHECK(!nav.poll_snapshot(ps5, true, true, 0, 150).any());

    // Stick deflection cannot navigate or override the physical D-pad.
    ps5.left_y = 0.85f;
    ps5.left_x = 0.20f;
    act = nav.poll_snapshot(ps5, true, true, 0, 200);
    CHECK(!act.any());
    ps5.left_y = 0.0f;
    ps5.left_x = -0.80f;
    act = nav.poll_snapshot(ps5, true, true, 0, 250);
    CHECK(!act.any());
    ps5.buttons = kPadBtnDpadRight;
    act = nav.poll_snapshot(ps5, true, true, 0, 260);
    CHECK(act.right && !act.left);
    ps5.left_x = 0.0f;

    // Left stick while menu closed must NOT trigger L1+Right toggle chord.
    ps5.buttons = kPadBtnL1;
    ps5.left_x = 0.95f;
    act = nav.poll_snapshot(ps5, /*menu_open=*/false, true, static_cast<int>(GamepadCombo::LbDpadRight), 300);
    CHECK(!act.toggle && !act.any());
    ps5.buttons = 0u;
    ps5.left_x = 0.0f;

    // Cross=Select, Circle=Back, Square & Triangle=Secondary.
    ps5.buttons = kPadBtnCross;
    CHECK(nav.poll_snapshot(ps5, true, true, 0, 400).select);
    ps5.buttons = kPadBtnCircle;
    CHECK(nav.poll_snapshot(ps5, true, true, 0, 450).back);
    ps5.buttons = kPadBtnSquare;
    CHECK(nav.poll_snapshot(ps5, true, true, 0, 500).secondary);
    ps5.buttons = 0u;
    (void)nav.poll_snapshot(ps5, true, true, 0, 520);
    ps5.buttons = kPadBtnTriangle;
    CHECK(nav.poll_snapshot(ps5, true, true, 0, 550).secondary);
    ps5.buttons = 0u;
    (void)nav.poll_snapshot(ps5, true, true, 0, 570);

    // L1 tap-release triggers page_up; R1 tap-release triggers page_down.
    ps5.buttons = kPadBtnL1;
    CHECK(!nav.poll_snapshot(ps5, true, true, 0, 600).page_up);
    ps5.buttons = 0u;
    CHECK(nav.poll_snapshot(ps5, true, true, 0, 640).page_up);

    ps5.buttons = kPadBtnR1;
    CHECK(!nav.poll_snapshot(ps5, true, true, 0, 700).page_down);
    ps5.buttons = 0u;
    CHECK(nav.poll_snapshot(ps5, true, true, 0, 740).page_down);

    // 5. GamepadSnapshot -> Free-Cam axis & trigger mapping.
    FreecamInputState fin{};
    ps5.left_x = 0.10f; // inside deadzone -> 0
    ps5.left_y = 0.85f; // forward > 0
    ps5.right_x = 0.80f; // look right -> look_yaw < 0
    ps5.right_y = 0.70f; // pitch up > 0
    ps5.left_trigger = 0.25f;
    ps5.right_trigger = 0.90f; // R2 > L2 -> move_up > 0
    ps5.buttons = kPadBtnR1 | kPadBtnR3;
    apply_gamepad_to_freecam_input(ps5, fin);
    CHECK(fin.move_right == 0.0f);
    CHECK(fin.move_forward > 0.5f);
    CHECK(fin.look_yaw < -0.4f);
    CHECK(fin.look_pitch > 0.3f);
    CHECK(fin.move_up > 0.5f);
    CHECK(fin.roll_input > 0.5f);
    CHECK(fin.reset_roll);

    // L1 rolls CCW.
    FreecamInputState fin2{};
    ps5.buttons = kPadBtnL1;
    ps5.left_trigger = 1.0f;
    ps5.right_trigger = 0.0f;
    apply_gamepad_to_freecam_input(ps5, fin2);
    CHECK(fin2.roll_input < -0.5f);
    CHECK(fin2.move_up < -0.9f);
    CHECK(!fin2.reset_roll);
}

void test_criminal_record_logic() {
    using namespace vise_menu;

    CHECK(kLawExemptionSecondsChoices.size() == 3u);
    CHECK(kLawExemptionSecondsChoices[0] == 30);
    CHECK(kLawExemptionSecondsChoices[1] == 60);
    CHECK(kLawExemptionSecondsChoices[2] == 300);
    CHECK(law_exemption_seconds_for_index(kDefaultLawExemptionIndex) == 60);
    CHECK(law_exemption_seconds_for_index(0) == 30);
    CHECK(law_exemption_seconds_for_index(2) == 300);
    CHECK(law_exemption_seconds_for_index(-5) == 30);
    CHECK(law_exemption_seconds_for_index(99) == 300);
    CHECK(clamp_law_exemption_index(std::numeric_limits<int>::min()) == 0);
    CHECK(clamp_law_exemption_index(std::numeric_limits<int>::max()) == 2);
    static_assert(law_exemption_seconds_for_index(1) == 60);
    for (const int sec : kLawExemptionSecondsChoices) {
        CHECK(sec > 0);
    }
    CHECK(law_exemption_choice_label(30) == "30 s");
    CHECK(law_exemption_choice_label(60) == "1 min");
    CHECK(law_exemption_choice_label(300) == "5 min");
    CHECK(law_exemption_choice_label(90) == "90 s");

    CHECK(kHeatWipePlan.size() == 4u);
    CHECK(kHeatWipePlan[0] == HeatWipeStep::ClearCrimeRecord);
    CHECK(kHeatWipePlan[1] == HeatWipeStep::AbsolveCrimes);
    CHECK(kHeatWipePlan[2] == HeatWipeStep::AbsolveWitnesses);
    CHECK(kHeatWipePlan[3] == HeatWipeStep::AbsolveRecognition);
    std::unordered_set<std::string> step_names;
    for (const HeatWipeStep step : kHeatWipePlan) {
        step_names.insert(std::string(heat_wipe_step_name(step)));
    }
    CHECK(step_names.size() == kHeatWipePlan.size());
    CHECK(step_names.count("Unknown") == 0u);

    CHECK(law_pursuers_label(0u) == "Law pursuers: 0");
    CHECK(law_pursuers_label(7u) == "Law pursuers: 7");
    CHECK(law_pursuers_label(255u) == "Law pursuers: 255");
    CHECK(law_pursuers_label(0xFFFFFFFFu) == "Law pursuers: 255");
}

void test_criminal_profile() {
    namespace cp = vise_menu::criminal_profile;
    static_assert(cp::kKeyJason == vise_menu::natives::joaat32("jason"));
    static_assert(cp::kKeyLucia == vise_menu::natives::joaat32("lucia"));

    // Character picker: current protagonist follows the PersChar hash, Jason / Lucia are fixed.
    CHECK(cp::key_for_perschar(vise_menu::scarlett::kPersCharJason) == cp::kKeyJason);
    CHECK(cp::key_for_perschar(vise_menu::scarlett::kPersCharLucia) == cp::kKeyLucia);
    CHECK(cp::key_for_perschar(0x12345678u) == 0u);
    CHECK(cp::key_for_choice(0, vise_menu::scarlett::kPersCharLucia) == cp::kKeyLucia);
    CHECK(cp::key_for_choice(0, 0u) == 0u);
    CHECK(cp::key_for_choice(1, vise_menu::scarlett::kPersCharLucia) == cp::kKeyJason);
    CHECK(cp::key_for_choice(2, 0u) == cp::kKeyLucia);
    CHECK(std::string_view(cp::name_for_key(cp::kKeyJason)) == "Jason");
    CHECK(std::string_view(cp::name_for_key(0u)).empty());

    // Tier names and score bands.
    CHECK(std::string_view(cp::tier_name(0)) == "Professional");
    CHECK(std::string_view(cp::tier_name(4)) == "Irredeemable");
    CHECK(std::string_view(cp::tier_name(5)) == "Unknown");
    CHECK(std::string_view(cp::tier_name(-1)) == "Unknown");
    CHECK(cp::tier_from_value(10.0f) == 0);
    CHECK(cp::tier_from_value(-10.9f) == 0);
    CHECK(cp::tier_from_value(-11.0f) == 1);
    CHECK(cp::tier_from_value(-25.0f) == 1);
    CHECK(cp::tier_from_value(-41.0f) == 2);
    CHECK(cp::tier_from_value(-70.9f) == 2);
    CHECK(cp::tier_from_value(-71.0f) == 3);
    CHECK(cp::tier_from_value(-100.0f) == 3);
    CHECK(cp::tier_from_value(std::numeric_limits<float>::quiet_NaN()) == -1);
    for (int t = 0; t < 4; ++t) {
        CHECK(cp::tier_from_value(cp::tier_value(t)) == t);
    }

    // Game read: condition 3 wins, then the level, then the score band.
    CHECK(cp::tier_from_game(7, 3, 0.0f) == 4);
    CHECK(cp::tier_from_game(2, 0, -100.0f) == 3);
    CHECK(cp::tier_from_game(5, 0, -25.0f) == 1);
    CHECK(cp::tier_from_game(4, 0, 0.0f) == 2);
    CHECK(cp::tier_from_game(0, 0, -60.0f) == 2);

    // Delta planning: delta = target - current, whole numbers, bounded by the score range.
    CHECK(cp::value_delta(-100.0f, 0.0f) == 100);
    CHECK(cp::value_delta(-25.0f, -85.0f) == -60);
    CHECK(cp::value_delta(-25.4f, -26.0f) == -1);
    CHECK(cp::value_delta(500.0f, -100.0f) == -110);
    CHECK(cp::value_delta(std::numeric_limits<float>::infinity(), 0.0f) == 0);

    auto plan = cp::plan_apply(-100.0f, 0, 0);
    CHECK(plan.valid && !plan.set_condition && plan.delta == 100 && plan.target_value == 0.0f);
    CHECK(cp::plan_has_work(plan));
    plan = cp::plan_apply(-25.0f, 0, 1);
    CHECK(plan.valid && plan.delta == -1 && plan.target_value == -26.0f);
    plan = cp::plan_apply(-26.0f, 0, 1);
    CHECK(plan.valid && plan.delta == 0 && !cp::plan_has_work(plan));
    // Leaving Irredeemable clears the condition first.
    plan = cp::plan_apply(-56.0f, cp::kConditionIrredeemable, 2);
    CHECK(plan.valid && plan.set_condition && plan.condition == cp::kConditionNone && plan.delta == 0);
    CHECK(cp::plan_has_work(plan));
    // Irredeemable sets the condition and keeps the score.
    plan = cp::plan_apply(-40.0f, 0, 4);
    CHECK(plan.valid && plan.set_condition && plan.condition == cp::kConditionIrredeemable && plan.delta == 0);
    CHECK(plan.target_value == -40.0f);
    plan = cp::plan_apply(-40.0f, cp::kConditionIrredeemable, 4);
    CHECK(plan.valid && !cp::plan_has_work(plan));
    CHECK(!cp::plan_apply(0.0f, 0, 5).valid);
    CHECK(!cp::plan_apply(0.0f, 0, -1).valid);
    CHECK(!cp::plan_apply(std::numeric_limits<float>::quiet_NaN(), 0, 0).valid);

    // Lock: small drift is ignored, real drift and condition changes are put back.
    plan = cp::plan_relock(-0.3f, 0, 0.0f, 0);
    CHECK(plan.valid && !cp::plan_has_work(plan));
    plan = cp::plan_relock(-30.0f, 0, 0.0f, 0);
    CHECK(plan.valid && plan.delta == 30 && !plan.set_condition);
    plan = cp::plan_relock(-30.0f, cp::kConditionIrredeemable, -30.0f, 0);
    CHECK(plan.valid && plan.set_condition && plan.condition == 0 && plan.delta == 0);
    CHECK(!cp::plan_relock(0.0f, 0, std::numeric_limits<float>::quiet_NaN(), 0).valid);

    // Verification after a delta.
    CHECK(cp::delta_had_no_effect(-100.0f, -100.0f, 0.0f));
    CHECK(!cp::delta_had_no_effect(-100.0f, 0.0f, 0.0f));
    CHECK(!cp::delta_had_no_effect(-100.0f, -50.0f, 0.0f));
    CHECK(!cp::delta_had_no_effect(0.0f, 0.2f, 0.0f));

    CHECK(cp::status_text(1, -25.0f) == "Hardened (-25)");
    CHECK(cp::status_text(4, -100.0f) == "Irredeemable (-100)");
    CHECK(cp::status_text(0, std::numeric_limits<float>::quiet_NaN()) == "?");
}

void test_relationship_logic() {
    using namespace vise_menu::relationship;

    // Value clamping and step snapping
    static_assert(clamp_value(-5) == 0 && clamp_value(150) == 100 && clamp_value(42) == 42);
    static_assert(snap_to_step(0) == 0 && snap_to_step(2) == 0 && snap_to_step(3) == 5);
    static_assert(snap_to_step(97) == 95 && snap_to_step(98) == 100 && snap_to_step(1000) == 100);
    CHECK(snap_to_step(-40) == 0);
    CHECK(snap_to_step(52) == 50);

    // Values read back from the game (f32)
    CHECK(value_from_game(62.4f) == 62);
    CHECK(value_from_game(62.5f) == 63);
    CHECK(value_from_game(-3.0f) == 0);
    CHECK(value_from_game(250.0f) == 100);
    CHECK(value_from_game(std::numeric_limits<float>::quiet_NaN()) == 0);
    CHECK(value_from_game(std::numeric_limits<float>::infinity()) == 0);
    CHECK(value_from_game(-std::numeric_limits<float>::infinity()) == 0);

    // Choice index <-> value round trip
    CHECK(kChoiceCount == 21);
    const auto labels = value_choice_labels();
    CHECK(labels.size() == 21u);
    CHECK(labels.front() == "0" && labels[10] == "50" && labels.back() == "100");
    for (int i = 0; i < kChoiceCount; ++i) {
        CHECK(choice_index_for_value(value_for_choice_index(i)) == i);
    }
    CHECK(value_for_choice_index(-1) == 0);
    CHECK(value_for_choice_index(99) == 100);
    CHECK(choice_index_for_value(kDefaultTarget) == 10);
    CHECK(choice_index_for_value(73) == 15);

    // Apply plan: widen bounds, set clamped value, clear bounds
    {
        constexpr ApplyPlan plan = build_apply_plan(70);
        static_assert(plan[0].op == ApplyOp::SetLowerBound && plan[0].arg == kMinValue);
        static_assert(plan[1].op == ApplyOp::SetUpperBound && plan[1].arg == kMaxValue);
        static_assert(plan[2].op == ApplyOp::SetValue && plan[2].arg == 70);
        static_assert(plan[3].op == ApplyOp::ClearLowerBound);
        static_assert(plan[4].op == ApplyOp::ClearUpperBound);
        CHECK(build_apply_plan(-20)[2].arg == 0);
        CHECK(build_apply_plan(400)[2].arg == 100);
        const ApplyPlan p = build_apply_plan(35);
        int set_index = -1;
        int last_widen = -1;
        int first_clear = static_cast<int>(p.size());
        for (int i = 0; i < static_cast<int>(p.size()); ++i) {
            const ApplyOp op = p[static_cast<std::size_t>(i)].op;
            if (op == ApplyOp::SetValue) set_index = i;
            if (op == ApplyOp::SetLowerBound || op == ApplyOp::SetUpperBound) last_widen = i;
            if ((op == ApplyOp::ClearLowerBound || op == ApplyOp::ClearUpperBound) && i < first_clear) first_clear = i;
        }
        CHECK(last_widen < set_index && set_index < first_clear);
    }

    // Summary text
    {
        Snapshot s{};
        CHECK(format_summary(s) == "?");
        s.valid = true;
        s.value = 62;
        s.tier = 3u;
        CHECK(format_summary(s) == "62 | Tier 3");
        s.locked = true;
        s.value = 140;
        CHECK(format_summary(s) == "100 | Tier 3 | Locked");
    }

    // 1.0.2.1 IS_PROTAGONIST_RELATIONSHIP_LEVEL_LOCKED inner accessor decoder (RVA 0x045156F0)
    {
        const uint8_t live_bytes[kLockAccessorCodeBytes] = {
            0x48u, 0x8Bu, 0x05u, 0xB1u, 0x60u, 0x43u, 0x06u,
            0x48u, 0x85u, 0xC0u, 0x74u, 0x07u,
            0x8Au, 0x80u, 0x91u, 0x01u, 0x00u, 0x00u,
            0xC3u, 0x31u, 0xC0u, 0xC3u,
        };
        uintptr_t global_rva = 0u;
        uint32_t lock_offset = 0u;
        CHECK(decode_lock_accessor_bytes(live_bytes, 0x045156F0u, global_rva, lock_offset));
        CHECK(global_rva == 0x0A94B7A8u);
        CHECK(lock_offset == 0x191u);

        uint8_t bad_opcode[kLockAccessorCodeBytes]{};
        std::memcpy(bad_opcode, live_bytes, sizeof(bad_opcode));
        bad_opcode[12] = 0x8Bu;
        CHECK(!decode_lock_accessor_bytes(bad_opcode, 0x045156F0u, global_rva, lock_offset));

        uint8_t bad_offset[kLockAccessorCodeBytes]{};
        std::memcpy(bad_offset, live_bytes, sizeof(bad_offset));
        bad_offset[16] = 0x10u;
        CHECK(!decode_lock_accessor_bytes(bad_offset, 0x045156F0u, global_rva, lock_offset));
    }
}

// Startup toggles (ON by default): persistence, blocked rows, one-time apply, toasts.
void test_startup_toggles_portable() {
    using namespace vise_menu;
    // JSON round trip, with a bad id and a duplicate dropped.
    MenuProfileData prof{};
    prof.startup_toggles = {{"self/super_jump", "Super \"Jump\""}, {"bad id", "x"},
                            {"self/super_jump", "again"}, {"misc/pause_game", "Pause Game"},
                            {"ext_my_mod/radar", "Radar"}};
    MenuSettingsStore store;
    store.set_data(prof);
    MenuProfileData back{};
    CHECK(MenuSettingsStore::parse_json(store.serialize_json(), back));
    CHECK(back.startup_toggles.size() == 2u);
    CHECK(back.startup_toggles[0].row_id == "self/super_jump");
    CHECK(back.startup_toggles[0].label == "Super \"Jump\"");
    CHECK(back.startup_toggles[1].row_id == "ext_my_mod/radar");
    for (const char* id : {"settings/lock_game_input", "luau_scripts/a_luau", "self_training_jason/lock",
                           "veh_extras/emergency_siren", "self/noclip", "camera/freecam", "bad id"}) {
        CHECK(!is_startup_row_allowed(id));
    }
    for (const char* id : {"self/god_mode", "vehicle/seatbelt", "veh_handling/drift_mode", "ext_mod/x"}) {
        CHECK(is_startup_row_allowed(id));
    }
    // A settings file from before this feature, and a wrong type.
    MenuProfileData old{};
    CHECK(MenuSettingsStore::parse_json("{\"ui\": {\"theme\": 1}}", old) && old.startup_toggles.empty());
    CHECK(MenuSettingsStore::parse_json("{\"ui\": {\"theme\": 1}, \"startup_toggles\": 7}", old) &&
          old.startup_toggles.empty());

    // Not ready: nothing. Ready: after the delay, once; a late row is retried.
    StartupToggleRunner run(back.startup_toggles);
    int jump = 0, radar = 0;
    bool radar_exists = false;
    auto apply = [&](const std::string& id) {
        if (id == "self/super_jump") { ++jump; return true; }
        ++radar;
        return radar_exists;
    };
    CHECK(run.poll(false, 0.0, apply).empty() && jump == 0);
    (void)run.poll(true, 10.0, apply);
    (void)run.poll(true, 14.9, apply);
    CHECK(jump == 0);
    (void)run.poll(false, 14.95, apply); // stalled: the delay starts over
    (void)run.poll(true, 15.0, apply);
    (void)run.poll(true, 19.9, apply);
    CHECK(jump == 0);
    (void)run.poll(true, 20.0, apply);
    CHECK(jump == 1 && radar == 1 && !run.done());
    radar_exists = true;
    (void)run.poll(true, 20.5, apply);
    CHECK(radar == 1);
    (void)run.poll(true, 21.0, apply);
    CHECK(jump == 1 && radar == 2 && run.done());
    // A row that never appears is given up on and reported once.
    StartupToggleRunner gone(std::vector<StartupToggle>{StartupToggle{"self/removed", "Removed"}});
    auto never = [](const std::string&) { return false; };
    CHECK(gone.poll(true, 0.0, never).empty());
    CHECK(gone.poll(true, 59.0, never).empty());
    CHECK(gone.poll(true, 60.0, never).size() == 1u && gone.done());

    // Several rows given up on at once share one toast.
    const auto same = [](const std::string& s) { return s; };
    CHECK(describe_missing_startup_toggles({}, same).empty());
    CHECK(describe_missing_startup_toggles({{"ext_a/radar", "Radar"}}, same) == "Radar");
    CHECK(describe_missing_startup_toggles({{"ext_a/radar", ""}, {"ext_a/b", "B"}, {"ext_a/c", "C"}}, same) ==
          "ext_a/radar (+2)");

    // Extension rows share a one-command mailbox: one at a time, built-in rows all at
    // once, and a missing extension row does not use up the turn.
    std::vector<std::string> ran;
    auto record = [&](const std::string& id) {
        if (id == "ext_a/missing") { return false; }
        ran.push_back(id);
        return true;
    };
    StartupToggleRunner mixed(std::vector<StartupToggle>{
        {"ext_a/missing", ""}, {"ext_a/one", ""}, {"self/super_jump", ""},
        {"extensions/two", ""}, {"self/god_mode", ""}});
    (void)mixed.poll(true, 0.0, record);
    (void)mixed.poll(true, 5.0, record);
    CHECK((ran == std::vector<std::string>{"ext_a/one", "self/super_jump", "self/god_mode"}));
    // Two rows queued within the 2 s stall limit could run in one script tick after a hitch.
    (void)mixed.poll(true, 6.0, record);
    (void)mixed.poll(true, 7.4, record);
    CHECK(ran.size() == 3u);
    (void)mixed.poll(true, 8.5, record);
    CHECK(ran.size() == 4u && ran.back() == "extensions/two" && !mixed.done());

    // A full list of extension rows takes longer than the give-up time; none is dropped.
    std::vector<StartupToggle> many;
    for (std::size_t i = 0u; i < kMaxStartupToggles; ++i) {
        many.push_back({"ext_mod/t" + std::to_string(i), ""});
    }
    StartupToggleRunner queue(many);
    ran.clear();
    (void)queue.poll(true, 0.0, record);
    for (std::size_t i = 0u; i < kMaxStartupToggles; ++i) {
        CHECK(!queue.done());
        CHECK(queue.poll(true, 5.0 + static_cast<double>(i) * kStartupToggleExtensionGapSec, record).empty());
        CHECK(ran.size() == i + 1u);
    }
    CHECK(queue.done());

    // Pin toasts are composed with the row's label and still translated.
    const auto& i18n = global_menu_i18n();
    for (const std::string toast : {"Super Jump: ON by default", "Super Jump: no longer ON by default"}) {
        const std::string zh = i18n.translate_in("zh-CN", toast);
        CHECK(zh != toast && zh.find("default") == std::string::npos);
    }
}

// Row key bindings (issue #219): ids, chords, conflicts, firing, capture, persistence.
void test_row_key_bindings_portable() {
    using namespace vise_menu;

    // --- Stable row ids ---------------------------------------------------
    CHECK(make_row_slug("Godmode") == "godmode");
    CHECK(make_row_slug("Heal & Repair") == "heal_repair");
    CHECK(make_row_slug("  Teleport to Waypoint!  ") == "teleport_to_waypoint");
    CHECK(make_row_slug("Recently Spawned Vehicles (3)") == "recently_spawned_vehicles");
    CHECK(make_row_slug("Recently Spawned Vehicles (10)") == "recently_spawned_vehicles");
    CHECK(make_row_slug("Bookmarks (12/64)") == "bookmarks");
    CHECK(make_row_slug("Fast Run (45%)") == "fast_run");
    CHECK(make_row_slug("Godmode (On)") == "godmode_on");     // Not a counter: kept.
    CHECK(make_row_slug("Protagonist (Jason <-> Lucia)") == "protagonist_jason_lucia");
    CHECK(make_row_slug("(5)") == "5");                        // Nothing before it: kept.
    CHECK(make_row_slug("") == "row");
    CHECK(make_row_slug(" -- ") == "row");
    CHECK(make_row_slug("Caf\xC3\xA9") == "cafc3a9");          // Non-ASCII: hex bytes.
    CHECK(make_row_slug(std::string(300, 'a')).size() == kMaxRowSlugLen);
    CHECK(make_row_slug("A_B") == make_row_slug("a b"));       // Documented: same slug.
    CHECK(make_row_slug("Speed x2 (2x)") == "speed_x2");

    CHECK(make_row_id("self", "Godmode") == "self/godmode");
    CHECK(make_row_id("", "Godmode").empty());
    CHECK(make_row_id("bad page", "Godmode").empty());
    CHECK(make_row_id("ext_my.plugin:page", "Do It") == "ext_my.plugin:page/do_it");
    CHECK(is_valid_row_id("self/godmode"));
    CHECK(is_valid_row_id("ext_a/b/c"));
    CHECK(!is_valid_row_id("godmode"));
    CHECK(!is_valid_row_id("/godmode"));
    CHECK(!is_valid_row_id("self/"));
    CHECK(!is_valid_row_id("self/god mode"));
    CHECK(!is_valid_row_id("self/\"x\""));
    CHECK(!is_valid_row_id(std::string(kMaxRowIdLen + 1u, 'a') + "/x"));
    CHECK(row_id_page("self/godmode") == "self");
    CHECK(row_id_page("ext_a/b/c") == "ext_a/b");
    CHECK(row_id_page("nopage").empty());

    {
        struct FakeRow {
            std::string id;
            std::string label;
            bool header = false;
        };
        std::vector<FakeRow> rows = {
            {"", "PLAYER", true},
            {"", "Godmode", false},
            {"", "Godmode", false},
            {"", "godmode!", false},
            {"self/custom_heal", "Heal (live label 42 HP)", false},
            {"", "PLAYER", true},
            {"bad id", "Fix", false},
        };
        assign_row_ids("self", rows, [](const FakeRow& r) { return r.header; });
        CHECK(rows[0].id.empty());
        CHECK(rows[1].id == "self/godmode");
        CHECK(rows[2].id == "self/godmode~2");
        CHECK(rows[3].id == "self/godmode~3");
        CHECK(rows[4].id == "self/custom_heal"); // Explicit id wins.
        CHECK(rows[5].id.empty());
        CHECK(rows[6].id == "self/fix");         // Invalid explicit id: derived instead.
        // Same input, same ids (deterministic), whatever ran before.
        std::vector<FakeRow> again = {{"", "PLAYER", true}, {"", "Godmode", false}, {"", "Godmode", false}};
        assign_row_ids("self", again, [](const FakeRow& r) { return r.header; });
        CHECK(again[1].id == "self/godmode" && again[2].id == "self/godmode~2");

        std::vector<FakeRow> collisions = {
            {"", "Godmode", false},
            {"other/fix", "Godmode", false},
            {"self/godmode~2", "Independent Row", false},
        };
        assign_row_ids("self", collisions, [](const FakeRow& r) { return r.header; });
        CHECK(collisions[0].id == "self/godmode");
        CHECK(collisions[1].id == "self/godmode~3");
        CHECK(collisions[2].id == "self/godmode~2");
    }

    CHECK(sanitize_row_binding_label("Caf\xC3\xA9") == "Caf\xC3\xA9");
    const std::string full_label(kMaxRowBindingLabelLen - 2u, 'a');
    CHECK(sanitize_row_binding_label(full_label + "\xC3\xA9x") == full_label + "\xC3\xA9");
    CHECK(sanitize_row_binding_label(full_label + "a\xC3\xA9") == full_label + "a");

    // --- Chords -----------------------------------------------------------
    {
        int named = 0;
        for (const auto& e : kKeyNames) {
            ++named;
            CHECK(e.name != nullptr && std::string_view(e.name).find('+') == std::string_view::npos);
            CHECK(vk_for_key_name(e.name) == e.vk);
            if (!is_bindable_vk(e.vk)) {
                CHECK(!parse_key_chord(e.name).has_value());
                continue;
            }
            for (int m = 0; m < 8; ++m) {
                KeyChord c{};
                c.vk = e.vk;
                c.ctrl = (m & 1) != 0;
                c.alt = (m & 2) != 0;
                c.shift = (m & 4) != 0;
                const std::string text = format_key_chord(c);
                const auto back = parse_key_chord(text);
                CHECK(back.has_value() && *back == c);
            }
        }
        CHECK(named > 100);
    }
    {
        const auto c = parse_key_chord("  shift + ctrl+f9 ");
        CHECK(c.has_value() && c->vk == 0x78 && c->ctrl && c->shift && !c->alt);
        CHECK(c.has_value() && format_key_chord(*c) == "Ctrl+Shift+F9");
        const auto ck = parse_key_chord("Control+Alt+K");
        CHECK(ck.has_value() && ck->ctrl && ck->alt && ck->vk == 'K');
        CHECK(parse_key_chord("NumAdd").has_value());
        CHECK(parse_key_chord("Mouse5").has_value());
        CHECK(!parse_key_chord("").has_value());
        CHECK(!parse_key_chord("Ctrl+").has_value());
        CHECK(!parse_key_chord("+F9").has_value());
        CHECK(!parse_key_chord("Ctrl+Ctrl+F9").has_value());
        CHECK(!parse_key_chord("F9+F10").has_value());
        CHECK(!parse_key_chord("Shift").has_value());
        CHECK(!parse_key_chord("Esc").has_value());
        CHECK(!parse_key_chord("Escape").has_value());
        CHECK(!parse_key_chord("Enter").has_value());
        CHECK(!parse_key_chord("Delete").has_value());
        CHECK(!parse_key_chord("Hyper+F9").has_value());
        CHECK(!parse_key_chord(std::string(100, 'F')).has_value());
        CHECK(format_key_chord(KeyChord{}).empty());
        CHECK(format_key_chord(KeyChord{0x07, false, false, false}).empty());
        CHECK(is_modifier_vk(0x10) && is_modifier_vk(0xA3) && is_modifier_vk(0x5B) && !is_modifier_vk('K'));
        CHECK(!is_bindable_vk(0x01) && !is_bindable_vk(0x02) && !is_bindable_vk(0x10));
    }

    // --- Conditions -------------------------------------------------------
    CHECK(bind_condition_allows(BindCondition::Always, false) && bind_condition_allows(BindCondition::Always, true));
    CHECK(bind_condition_allows(BindCondition::OnFoot, false) && !bind_condition_allows(BindCondition::OnFoot, true));
    CHECK(!bind_condition_allows(BindCondition::InVehicle, false) && bind_condition_allows(BindCondition::InVehicle, true));
    CHECK(next_bind_condition(BindCondition::Always) == BindCondition::OnFoot);
    CHECK(next_bind_condition(BindCondition::OnFoot) == BindCondition::InVehicle);
    CHECK(next_bind_condition(BindCondition::InVehicle) == BindCondition::Always);
    for (BindCondition c : {BindCondition::Always, BindCondition::OnFoot, BindCondition::InVehicle}) {
        CHECK(parse_bind_condition(bind_condition_token(c)) == c);
    }
    CHECK(parse_bind_condition("whatever") == BindCondition::Always);

    // --- Conflicts --------------------------------------------------------
    {
        RowBindingConflictContext ctx{};
        ctx.menu_toggle_vks = menu_toggle_keys(0x73); // F4 + Insert
        ctx.quick_hotkey_vks = {0x78, 0};             // F9 is a Quick Hotkey
        std::vector<RowKeyBinding> existing;
        RowKeyBinding heal{};
        heal.row_id = "self/heal";
        heal.chord = *parse_key_chord("Ctrl+F10");
        heal.label = "Heal";
        existing.push_back(heal);

        auto verdict = [&](std::string_view key, std::string_view row = "self/godmode") {
            return check_row_binding(*parse_key_chord(key), row, existing, ctx).verdict;
        };
        CHECK(verdict("F4") == RowBindVerdict::Refuse);
        CHECK(verdict("Ctrl+F4") == RowBindVerdict::Refuse);
        CHECK(verdict("Insert") == RowBindVerdict::Refuse);
        CHECK(verdict("Alt+F4") == RowBindVerdict::Refuse);      // Windows closes the game.
        CHECK(verdict("Ctrl+Alt+F4") == RowBindVerdict::Refuse);
        CHECK(check_row_binding(*parse_key_chord("Alt+F4"), "self/godmode", existing, ctx).reason.find("closes") !=
              std::string::npos);
        CHECK(verdict("Alt+Insert") == RowBindVerdict::Warn);      // Menu key without Alt opens the menu.
        CHECK(verdict("Shift+F4") == RowBindVerdict::Refuse);
        CHECK(is_forbidden_row_chord(*parse_key_chord("Alt+F4")));
        CHECK(!is_forbidden_row_chord(*parse_key_chord("Alt+F5")));
        CHECK(verdict("F9") == RowBindVerdict::Refuse);
        CHECK(verdict("Ctrl+F9") == RowBindVerdict::Refuse); // Quick Hotkeys ignore modifiers.
        const RowBindCheck dup = check_row_binding(*parse_key_chord("Ctrl+F10"), "self/godmode", existing, ctx);
        CHECK(dup.verdict == RowBindVerdict::Refuse && dup.conflict_index == 0u &&
              dup.reason.find("Heal") != std::string::npos);
        CHECK(verdict("Ctrl+F10", "self/heal") == RowBindVerdict::Ok); // Same row, same key.
        CHECK(verdict("F10") == RowBindVerdict::Ok);                   // Different modifiers.
        CHECK(verdict("F2") == RowBindVerdict::Warn);
        CHECK(verdict("G") == RowBindVerdict::Warn);
        CHECK(verdict("Ctrl+G") == RowBindVerdict::Ok);
        CHECK(verdict("Space") == RowBindVerdict::Warn);
        CHECK(verdict("Num7") == RowBindVerdict::Ok);
        CHECK(check_row_binding(*parse_key_chord("F11"), "nope", existing, ctx).verdict == RowBindVerdict::Refuse);
        CHECK(check_row_binding(KeyChord{0x0D, false, false, false}, "self/x", existing, ctx).verdict ==
              RowBindVerdict::Refuse);

        RowBindingConflictContext home_ctx{};
        home_ctx.menu_toggle_vks = menu_toggle_keys(0x24); // Home only
        CHECK(check_row_binding(*parse_key_chord("F4"), "self/godmode", {}, home_ctx).verdict == RowBindVerdict::Ok);
        CHECK(check_row_binding(*parse_key_chord("Home"), "self/godmode", {}, home_ctx).verdict == RowBindVerdict::Refuse);
        CHECK(check_row_binding(*parse_key_chord("Alt+Home"), "self/godmode", {}, home_ctx).verdict == RowBindVerdict::Warn);
        CHECK(check_row_binding(*parse_key_chord("Alt+F4"), "self/godmode", {}, home_ctx).verdict == RowBindVerdict::Refuse);

        std::vector<RowKeyBinding> full;
        for (std::size_t i = 0u; i < kMaxRowKeyBindings; ++i) {
            RowKeyBinding b{};
            b.row_id = "page/row" + std::to_string(i);
            b.chord = KeyChord{0x70 + static_cast<int>(i % 24u), (i / 24u) == 1u, (i / 24u) == 2u, false};
            full.push_back(b);
        }
        CHECK(check_row_binding(*parse_key_chord("Ctrl+Alt+Shift+Num1"), "page/new", full, home_ctx).verdict ==
              RowBindVerdict::Refuse);
        CHECK(check_row_binding(*parse_key_chord("Ctrl+Alt+Shift+Num1"), "page/row3", full, home_ctx).verdict ==
              RowBindVerdict::Ok); // Rebinding an existing row is fine at the cap.

        // Addon keys are never shared, and the refusal names the owner.
        ReservedChord wallet{};
        wallet.chord = *parse_key_chord("F6");
        wallet.owner = " Wallet\n";
        ctx.reserved.push_back(wallet);
        const RowBindCheck held = check_row_binding(*parse_key_chord("Ctrl+F6"), "self/godmode", existing, ctx);
        CHECK(held.verdict == RowBindVerdict::Refuse);
        CHECK(held.reason.find("Wallet") != std::string::npos);
        CHECK(held.reason.find("F6") != std::string::npos);
        CHECK(check_addon_hotkey(0x75, "Wallet", existing, ctx).verdict == RowBindVerdict::Ok);
        CHECK(check_addon_hotkey(0x75, "Bounties", existing, ctx).verdict == RowBindVerdict::Refuse);
        CHECK(check_addon_hotkey(0x75, "Bounties", existing, ctx).reason.find("Wallet") != std::string::npos);
        CHECK(check_addon_hotkey(0x73, "Bounties", existing, ctx).reason.find("opens the menu") != std::string::npos);
        CHECK(check_addon_hotkey(0x78, "Bounties", existing, ctx).reason.find("Quick Hotkey") != std::string::npos);
        CHECK(check_addon_hotkey(0x79, "Bounties", existing, ctx).reason.find("Heal") != std::string::npos);
        CHECK(check_addon_hotkey(0x7A, "  \n", existing, ctx).reason.find("needs a name") != std::string::npos);
        CHECK(addon_owner_label("  Speedometer\x01  ") == "Speedometer");
    }

    // --- Firing -----------------------------------------------------------
    {
        std::array<bool, 256> keys{};
        auto down = [&](int vk) { return vk > 0 && vk < 256 && keys[static_cast<std::size_t>(vk)]; };
        std::vector<RowKeyBinding> b(4);
        b[0].row_id = "self/godmode";  b[0].chord = *parse_key_chord("F9");
        b[1].row_id = "self/heal";     b[1].chord = *parse_key_chord("Ctrl+F9");
        b[2].row_id = "veh/fix";       b[2].chord = *parse_key_chord("F10"); b[2].condition = BindCondition::InVehicle;
        b[3].row_id = "self/jump";     b[3].chord = *parse_key_chord("F11"); b[3].condition = BindCondition::OnFoot;

        RowBindingFireContext live{};
        live.enabled = true;
        live.foreground = true;
        live.natives_ready = true;
        RowBindingPoller poller{};

        {
            auto paused = live;
            paused.natives_ready = false;
            paused.allow_resume = true;
            auto bindings = b;
            bindings[0].row_id = make_row_id("misc", "Pause Game");
            keys[0x78] = keys[0x7A] = true; // Resume and an unrelated on-foot action.
            const auto result = poller.poll(bindings, paused, down);
            CHECK(result.fired.size() == 1u && result.fired[0] == 0u);
            keys[0x78] = keys[0x7A] = false;
        }

        CHECK(poller.poll(b, live, down).fired.empty());
        keys[0x78] = true;                                   // F9 down
        auto r = poller.poll(b, live, down);
        CHECK(r.fired.size() == 1u && r.fired[0] == 0u);
        CHECK(poller.poll(b, live, down).fired.empty());     // Held: no repeat.
        CHECK(poller.poll(b, live, down).fired.empty());
        keys[0x78] = false;
        CHECK(poller.poll(b, live, down).fired.empty());     // Release: nothing.
        keys[0x11] = true;                                   // Ctrl held
        keys[0x78] = true;
        r = poller.poll(b, live, down);
        CHECK(r.fired.size() == 1u && r.fired[0] == 1u);     // Only the exact chord.
        keys[0x11] = false;
        keys[0x78] = false;
        (void)poller.poll(b, live, down);

        // Most specific match: a bare-key binding still fires while Shift (sprint)
        // is held; Ctrl+F9 wins over F9 while Ctrl+Shift is held; Alt must match.
        keys[0x10] = true;
        keys[0x78] = true;
        r = poller.poll(b, live, down);
        CHECK(r.fired.size() == 1u && r.fired[0] == 0u);
        keys[0x78] = false;
        (void)poller.poll(b, live, down);
        keys[0x11] = true;                                   // Ctrl+Shift+F9
        keys[0x78] = true;
        r = poller.poll(b, live, down);
        CHECK(r.fired.size() == 1u && r.fired[0] == 1u);
        keys = {};
        (void)poller.poll(b, live, down);
        keys[0x12] = true;                                   // Alt+F9: nothing bound with Alt.
        keys[0x78] = true;
        r = poller.poll(b, live, down);
        CHECK(r.fired.empty() && r.wrong_state.empty());
        keys = {};
        (void)poller.poll(b, live, down);
        {
            std::vector<RowKeyBinding> alt_only(2);
            alt_only[0].row_id = "self/a"; alt_only[0].chord = *parse_key_chord("F8");
            alt_only[1].row_id = "self/b"; alt_only[1].chord = *parse_key_chord("Alt+F8");
            RowBindingPoller p2{};
            keys[0x12] = true;
            keys[0x10] = true;                               // Alt+Shift+F8 -> Alt+F8
            keys[0x77] = true;
            r = p2.poll(alt_only, live, down);
            CHECK(r.fired.size() == 1u && r.fired[0] == 1u);
            keys = {};
            (void)p2.poll(alt_only, live, down);
            keys[0x10] = true;                               // Shift+F8 -> F8
            keys[0x77] = true;
            r = p2.poll(alt_only, live, down);
            CHECK(r.fired.size() == 1u && r.fired[0] == 0u);
            keys = {};
        }

        // F10 in a vehicle only: on foot it reports, but does not fire.
        keys[0x79] = true;
        r = poller.poll(b, live, down);
        CHECK(r.fired.empty() && r.wrong_state.size() == 1u && r.wrong_state[0] == 2u);
        keys[0x79] = false;
        (void)poller.poll(b, live, down);
        live.in_vehicle = true;
        keys[0x79] = true;
        r = poller.poll(b, live, down);
        CHECK(r.fired.size() == 1u && r.fired[0] == 2u);
        keys[0x79] = false;
        keys[0x7A] = true; // F11 on foot only, but in a vehicle
        r = poller.poll(b, live, down);
        CHECK(r.fired.empty() && r.wrong_state.size() == 1u && r.wrong_state[0] == 3u);
        keys[0x7A] = false;
        live.in_vehicle = false;
        (void)poller.poll(b, live, down);

        // Suppressed states latch the key: a key held when the menu closes does not fire.
        for (int which = 0; which < 5; ++which) {
            RowBindingFireContext blocked = live;
            if (which == 0) blocked.menu_open = true;
            if (which == 1) blocked.text_prompt_open = true;
            if (which == 2) blocked.foreground = false;
            if (which == 3) blocked.enabled = false;
            if (which == 4) blocked.natives_ready = false;
            CHECK(row_bindings_suppressed(blocked));
            keys[0x78] = true;
            CHECK(poller.poll(b, blocked, down).fired.empty());
            CHECK(poller.poll(b, live, down).fired.empty()); // Still the same press.
            keys[0x78] = false;
            (void)poller.poll(b, live, down);
            keys[0x78] = true;
            CHECK(poller.poll(b, live, down).fired.size() == 1u); // A new press fires.
            keys[0x78] = false;
            (void)poller.poll(b, live, down);
        }
        CHECK(!row_bindings_suppressed(live));
        CHECK(poller.poll({}, live, down).fired.empty());

        // Keys that are not bound are never even queried.
        int queried = 0;
        auto counting = [&](int vk) { ++queried; return down(vk); };
        RowBindingFireContext off = live;
        off.enabled = false;
        (void)poller.poll(b, off, counting);
        CHECK(queried == 3); // F9, F10, F11 (latching only, no modifiers)
    }

    // --- Capture ----------------------------------------------------------
    {
        std::array<bool, 256> keys{};
        auto down = [&](int vk) { return vk > 0 && vk < 256 && keys[static_cast<std::size_t>(vk)]; };
        KeyCaptureMachine cap{};
        KeyChord got{};

        bool was = false;
        keys[0x11] = true;
        keys['K'] = true;
        CHECK(poll_capture_trigger(was, down(0x11), down('K')));
        CHECK(!poll_capture_trigger(was, down(0x11), down('K'))); // Held: one trigger.

        cap.start();
        CHECK(cap.poll(down, got) == KeyCaptureEvent::None); // Ctrl+K still down: not armed.
        CHECK(!cap.armed());
        keys['K'] = false;                                    // Ctrl still held is fine.
        CHECK(cap.poll(down, got) == KeyCaptureEvent::None);
        CHECK(cap.armed());
        keys[0x0D] = true;                                    // Enter is ignored.
        CHECK(cap.poll(down, got) == KeyCaptureEvent::None);
        keys[0x0D] = false;
        keys[0x10] = true;                                    // Modifiers alone are ignored.
        CHECK(cap.poll(down, got) == KeyCaptureEvent::None);
        keys[0x78] = true;
        CHECK(cap.poll(down, got) == KeyCaptureEvent::Bound);
        CHECK(got.vk == 0x78 && got.ctrl && got.shift && !got.alt);
        CHECK(format_key_chord(got) == "Ctrl+Shift+F9");

        keys = {};
        cap.start();
        (void)cap.poll(down, got);
        keys[0x1B] = true;
        CHECK(cap.poll(down, got) == KeyCaptureEvent::Cancelled);
        keys = {};
        cap.start();
        (void)cap.poll(down, got);
        keys[0x2E] = true;
        CHECK(cap.poll(down, got) == KeyCaptureEvent::Cleared);
        keys = {};
        cap.start();
        (void)cap.poll(down, got);
        keys[0x06] = true; // Mouse5
        CHECK(cap.poll(down, got) == KeyCaptureEvent::Bound && got.vk == 0x06 && !got.has_modifier());

        // After an event the machine drains until every key is released, and
        // reports no second event while the key is held.
        keys = {};
        cap.start();
        CHECK(!cap.draining() && cap.poll_drain(down));
        (void)cap.poll(down, got);
        keys[0x20] = true; // Space
        CHECK(cap.poll(down, got) == KeyCaptureEvent::Bound && got.vk == 0x20);
        CHECK(cap.draining());
        CHECK(!cap.poll_drain(down));
        CHECK(cap.poll(down, got) == KeyCaptureEvent::None); // No second Bound while held.
        keys[0x11] = true;                                   // Modifiers alone do not hold it open.
        keys[0x20] = false;
        CHECK(cap.poll_drain(down));
        CHECK(!cap.draining());
        keys = {};
        cap.start();
        (void)cap.poll(down, got);
        keys[0x1B] = true;
        CHECK(cap.poll(down, got) == KeyCaptureEvent::Cancelled);
        CHECK(!cap.poll_drain(down));
        keys = {};
        CHECK(cap.poll_drain(down));
    }

    // --- Availability refresh planning -----------------------------------
    {
        using clock = std::chrono::steady_clock;
        const clock::time_point t0{};
        const auto age = std::chrono::seconds(3);
        std::vector<RowKeyBinding> items(4);
        items[0].row_id = "veh_cat_super/a";
        items[1].row_id = "veh_cat_super/b";
        items[2].row_id = "self/godmode";
        items[3].row_id = "model_all/x";
        RowAvailabilityCache cache;
        // Nothing checked yet: every page once, in list order.
        auto pages = row_availability_pages_to_check(items, cache, t0, age, 1u);
        CHECK((pages == std::vector<std::string>{"veh_cat_super", "self", "model_all"}));
        for (const auto& b : items) cache[b.row_id] = RowAvailabilityEntry{true, t0};
        CHECK(row_availability_pages_to_check(items, cache, t0 + std::chrono::seconds(1), age, 1u).empty());
        // All stale: one page per call, oldest first.
        cache["model_all/x"].checked = t0 - std::chrono::seconds(1);
        pages = row_availability_pages_to_check(items, cache, t0 + std::chrono::seconds(10), age, 1u);
        CHECK((pages == std::vector<std::string>{"model_all"}));
        cache["model_all/x"].checked = t0 + std::chrono::seconds(10);
        pages = row_availability_pages_to_check(items, cache, t0 + std::chrono::seconds(10), age, 1u);
        CHECK((pages == std::vector<std::string>{"veh_cat_super"}));
        // A new binding is checked at once, besides the one stale page.
        items.push_back(RowKeyBinding{});
        items.back().row_id = "world/new";
        pages = row_availability_pages_to_check(items, cache, t0 + std::chrono::seconds(10), age, 1u);
        CHECK((pages == std::vector<std::string>{"world", "veh_cat_super"}));
    }

    // --- Sanitising and persistence ---------------------------------------
    {
        RowKeyBindingSet raw{};
        raw.enabled = true;
        auto add = [&](std::string id, std::string_view key, std::string label = {}) {
            RowKeyBinding b{};
            b.row_id = std::move(id);
            if (auto c = parse_key_chord(key)) b.chord = *c;
            b.label = std::move(label);
            raw.items.push_back(std::move(b));
        };
        add("self/godmode", "F9", "God\x01mode");
        add("self/godmode", "F10");         // Same row twice: first wins.
        add("self/heal", "F9");             // Same chord twice: first wins.
        add("broken", "F11");               // Bad id: dropped.
        add("self/x", "Esc");               // Bad key: dropped.
        add("gone/row_from_old_version", "Ctrl+F12", "Old Row");
        RowKeyBinding odd{};
        odd.row_id = "self/odd";
        odd.chord = *parse_key_chord("Alt+F12");
        odd.condition = static_cast<BindCondition>(9);
        raw.items.push_back(odd);
        add("self/long", "Alt+F11", std::string(200, 'L'));
        const RowKeyBindingSet clean = sanitize_row_key_bindings(raw);
        CHECK(clean.enabled);
        CHECK(clean.items.size() == 4u);
        CHECK(clean.items[0].row_id == "self/godmode" && clean.items[0].label == "Godmode");
        CHECK(clean.items[1].row_id == "gone/row_from_old_version"); // Unknown ids are kept.
        CHECK(clean.items[2].condition == BindCondition::Always);
        CHECK(clean.items[3].label.size() == kMaxRowBindingLabelLen);

        RowKeyBindingSet many{};
        for (int i = 0; i < 100; ++i) {
            RowKeyBinding b{};
            b.row_id = "p/r" + std::to_string(i);
            b.chord = KeyChord{0x70 + (i % 24), (i / 24) % 2 == 1, (i / 48) == 1, (i / 72) == 1};
            many.items.push_back(b);
        }
        CHECK(sanitize_row_key_bindings(many).items.size() <= kMaxRowKeyBindings);
        RowKeyBindingSet alt_f4{};
        RowKeyBinding af{};
        af.row_id = "self/heal";
        af.chord = KeyChord{0x73, false, true, false};
        alt_f4.items.push_back(af);
        CHECK(sanitize_row_key_bindings(alt_f4).items.empty()); // A saved Alt+F4 is dropped.

        // Defaults: off and empty, written to and read back from the settings file.
        MenuSettingsStore store{std::filesystem::path{}};
        MenuProfileData def{};
        CHECK(!def.row_bindings.enabled && def.row_bindings.items.empty());
        MenuProfileData parsed{};
        CHECK(MenuSettingsStore::parse_json(store.serialize_json(), parsed));
        CHECK(!parsed.row_bindings.enabled && parsed.row_bindings.items.empty());

        MenuProfileData prof{};
        prof.row_bindings = clean;
        prof.row_bindings.items[1].condition = BindCondition::InVehicle;
        prof.row_bindings.items[0].label = "Quote \" and \\ backslash";
        store.set_data(prof);
        const std::string json = store.serialize_json();
        CHECK(json.find("\"row_key_bindings\"") != std::string::npos);
        CHECK(json.find("\"key\": \"Ctrl+F12\"") != std::string::npos);
        CHECK(json.find("\"when\": \"in_vehicle\"") != std::string::npos);
        MenuProfileData back{};
        CHECK(MenuSettingsStore::parse_json(json, back));
        CHECK(back.row_bindings.enabled);
        CHECK(back.row_bindings.items.size() == clean.items.size());
        for (std::size_t i = 0u; i < back.row_bindings.items.size() && i < prof.row_bindings.items.size(); ++i) {
            CHECK(back.row_bindings.items[i].row_id == prof.row_bindings.items[i].row_id);
            CHECK(back.row_bindings.items[i].chord == prof.row_bindings.items[i].chord);
            CHECK(back.row_bindings.items[i].condition == prof.row_bindings.items[i].condition);
            CHECK(back.row_bindings.items[i].label == prof.row_bindings.items[i].label);
        }
        // Other settings and bookmarks still round-trip next to it.
        CHECK(back.ui.toggle_vk == prof.ui.toggle_vk);

        // Hand-edited / older / damaged files never throw and never lose good items.
        MenuProfileData hand{};
        CHECK(MenuSettingsStore::parse_json(
            "{\"ui\": {\"theme\": 1}, \"row_key_bindings\": {\"enabled\": true, \"items\": ["
            "{\"row\": \"self/godmode\", \"key\": \"ctrl + f9\"},"
            "{\"row\": \"self/heal\", \"key\": \"NotAKey\"},"
            "{\"key\": \"F8\"},"
            "{\"row\": \"world/clear_area\", \"key\": \"Num5\", \"when\": \"on_foot\", \"label\": \"Clear Area\"},"
            "42, \"junk\"]}}",
            hand));
        CHECK(hand.row_bindings.enabled && hand.row_bindings.items.size() == 2u);
        CHECK(hand.row_bindings.items.size() == 2u && hand.row_bindings.items[0].chord == *parse_key_chord("Ctrl+F9") &&
              hand.row_bindings.items[1].condition == BindCondition::OnFoot);
        MenuProfileData old_file{};
        CHECK(MenuSettingsStore::parse_json("{\"ui\": {\"theme\": 2}}", old_file));
        CHECK(!old_file.row_bindings.enabled && old_file.row_bindings.items.empty());
        MenuProfileData bad_member{};
        CHECK(MenuSettingsStore::parse_json("{\"ui\": {\"theme\": 2}, \"row_key_bindings\": {\"items\": 7}}", bad_member));
        CHECK(!bad_member.row_bindings.enabled && bad_member.row_bindings.items.empty());
        MenuProfileData truncated{};
        CHECK(MenuSettingsStore::parse_json(
            "{\"row_key_bindings\": {\"enabled\": true, \"items\": [{\"row\": \"self/a\", \"key\": \"F9\"}, {\"row\": ]}}",
            truncated) || true); // Must not crash; result may be either.
        std::string big = "{\"row_key_bindings\": {\"enabled\": true, \"items\": [";
        for (int i = 0; i < 200; ++i) {
            big += (i ? "," : "");
            big += "{\"row\": \"p/r" + std::to_string(i) + "\", \"key\": \"" +
                   format_key_chord(KeyChord{0x70 + (i % 24), (i / 24) % 2 == 1, (i / 48) % 2 == 1, (i / 96) % 2 == 1}) +
                   "\"}";
        }
        big += "]}}";
        MenuProfileData capped{};
        CHECK(MenuSettingsStore::parse_json(big, capped));
        CHECK(capped.row_bindings.items.size() == kMaxRowKeyBindings);
    }
}

void test_vehicle_spawn_timing() {
    vise_menu::VehicleSpawnTiming t{};
    for (int spawn = 0; spawn < 2; ++spawn) {
        t = {};
        CHECK(!t.poll(0.05));
        CHECK(t.poll(0.1));
        CHECK(!t.refresh_model(0.1));
        CHECK(t.refresh_model(1.0));
        CHECK(!t.refresh_model(1.1));
        t.back_off(1.1);
        CHECK(!t.poll(1.2));
        CHECK(t.poll(1.31));
        t.submitted(1.31);
        CHECK(!t.poll(1.41));
        CHECK(t.poll(1.47));
        for (int i = 0; i < 10; ++i) t.back_off(1.47);
        CHECK(!t.poll(1.95));
        CHECK(t.poll(1.98));
        CHECK(!t.poll(1.98));
        t.seating(19.5);
        CHECK(t.seat_deadline == 21.5);
        CHECK(t.poll(19.61));
    }
}

void test_vehicle_spawn_task_arguments() {
    constexpr uint64_t model = 0xEED924E131E0F119ull;
    constexpr uint32_t token = 43842u;
    const auto call = vise_menu::scarlett::make_vehicle_create_task_call(
        model, {1.5f, -2.0f, 3.25f}, -0.5f, token);
    const uint64_t expected[] = {
        model, 0u, 0u, 0xFFFFFFFF00000000ull,
        (uint64_t{std::bit_cast<uint32_t>(-2.0f)} << 32u) | std::bit_cast<uint32_t>(1.5f),
        std::bit_cast<uint32_t>(3.25f), std::bit_cast<uint32_t>(-0.5f), 0x10100u,
        0u, 0u, 0xBF80000000000000ull, 0u, 0u, token,
    };
    CHECK(call.ctx.arg_count == std::size(expected));
    CHECK(std::equal(std::begin(expected), std::end(expected), call.ctx.args));

    constexpr uint64_t preset_hash = 0x2F56BEA2ull;
    const auto preset_call = vise_menu::scarlett::make_vehicle_create_task_call(
        preset_hash, {1.5f, -2.0f, 3.25f}, -0.5f, token, true);
    CHECK(preset_call.ctx.arg_count == std::size(expected));
    CHECK(preset_call.ctx.args[0] == preset_hash);
    CHECK(preset_call.ctx.args[8] == 0x0001000000000000ull);
    CHECK(preset_call.ctx.args[13] == token);
}

void test_kbd_nav_poller_text_input_and_repeat() {
    using namespace vise_menu;

    KbdNavPoller poller{};
    std::array<bool, 256> down{};
    auto is_down = [&](int vk) noexcept -> bool {
        return vk >= 0 && vk < 256 && down[static_cast<std::size_t>(vk)];
    };
    auto map_char = [](int vk, bool shift, bool /*altgr*/) noexcept -> char {
        return fallback_filter_char_us(vk, shift);
    };

    // 1. Unfocused window must suppress all keys and reset latches.
    down[0x0D] = true; // VK_RETURN
    {
        const auto act = poller.poll(false, true, false, true, false, 0x73, 0x2D, true, 100, is_down, map_char);
        CHECK(!act.any());
    }
    down.fill(false);

    // Both toggle aliases remain usable even if one never reports a release.
    // Alt+F4 must not toggle when Alt is released before F4.
    {
        MenuToggleKeys toggle{};
        down[0x2D] = true;
        CHECK(toggle.poll(0x2D, 0x73, false, is_down));
        CHECK(!toggle.poll(0x2D, 0x73, false, is_down));
        down[0x73] = true;
        CHECK(toggle.poll(0x2D, 0x73, false, is_down));
        down[0x73] = false;
        CHECK(!toggle.poll(0x2D, 0x73, false, is_down));
        down[0x73] = true;
        CHECK(!toggle.poll(0x2D, 0x73, true, is_down));
        CHECK(!toggle.poll(0x2D, 0x73, false, is_down));
        down[0x2D] = false;
        CHECK(!toggle.poll(0x2D, 0x73, true, is_down));
        down[0x2D] = true;
        CHECK(toggle.poll(0x2D, 0x73, true, is_down));
        toggle.reset();
        CHECK(toggle.poll(0x2D, 0x73, false, is_down));
        down.fill(false);
    }

    // 2. Pressing Enter on a TextInput row opens text input on Frame 1, and keeping Enter held
    //    on Frame 2 (when filter_active is now true) MUST NOT double-submit!
    down[0x0D] = true; // VK_RETURN
    {
        const auto f1 = poller.poll(true, true, false, true, false, 0x73, 0x2D, true, 200, is_down, map_char);
        CHECK(f1.select);
        const auto f2 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 216, is_down, map_char);
        CHECK(!f2.select);
        const auto f3 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 600, is_down, map_char);
        CHECK(!f3.select);
    }
    down[0x0D] = false;
    (void)poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 620, is_down, map_char);

    // 3. Pressing Space to open a TextInput row MUST NOT inject a leading space on the next frame.
    down[0x20] = true; // VK_SPACE
    {
        const auto f1 = poller.poll(true, true, false, true, false, 0x73, 0x2D, true, 700, is_down, map_char);
        CHECK(f1.select);
        const auto f2 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 716, is_down, map_char);
        CHECK(f2.filter_char_count == 0);
    }
    down[0x20] = false;
    (void)poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 740, is_down, map_char);

    // 4. Holding VK_BACK repeats cleanly after initial delay (350ms) and repeat interval (75ms).
    down[0x08] = true; // VK_BACK
    {
        const auto b1 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1000, is_down, map_char);
        CHECK(b1.filter_backspace);
        const auto b2 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1200, is_down, map_char);
        CHECK(!b2.filter_backspace);
        const auto b3 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1360, is_down, map_char);
        CHECK(b3.filter_backspace);
        const auto b4 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1440, is_down, map_char);
        CHECK(b4.filter_backspace);
    }
    down[0x08] = false;
    (void)poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1460, is_down, map_char);

    // 5. Up/Down/PageUp/PageDown still work while filter_active is true.
    down[0x28] = true; // VK_DOWN
    {
        const auto nav = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1500, is_down, map_char);
        CHECK(nav.down);
    }
    down[0x28] = false;

    // 6. Escape clears active filter and MUST NOT bleed into nav_back on the next frame while held.
    down[0x1B] = true; // VK_ESCAPE
    {
        const auto e1 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1600, is_down, map_char);
        CHECK(e1.clear_filter);
        CHECK(!e1.back);
        const auto e2 = poller.poll(true, true, false, true, false, 0x73, 0x2D, true, 1616, is_down, map_char);
        CHECK(!e2.back);
    }
    down[0x1B] = false;
    (void)poller.poll(true, true, false, true, false, 0x73, 0x2D, true, 1640, is_down, map_char);

    // 7. '/' activates filter without typing '/' into the newly opened filter bar.
    down[0xBF] = true; // VK_OEM_2 ('/')
    {
        const auto s1 = poller.poll(true, true, false, true, false, 0x73, 0x2D, true, 1700, is_down, map_char);
        CHECK(s1.begin_filter);
        const auto s2 = poller.poll(true, true, true, true, false, 0x73, 0x2D, true, 1716, is_down, map_char);
        CHECK(s2.filter_char_count == 0);
    }
    down[0xBF] = false;
}

void test_vehicle_hazard_reassert_timer() {
    using vise_menu::hazard_logic::HazardReassertTimer;

    // Inactive (toggle off or player not in the hazard vehicle): never fires.
    {
        HazardReassertTimer t{};
        for (int i = 0; i < 600; ++i) CHECK(!t.step(false, 1.0 / 60.0));
    }
    // Fires once the interval has passed, then waits a full interval again.
    {
        HazardReassertTimer t{};
        CHECK(!t.step(true, 0.2));
        CHECK(!t.step(true, 0.2));
        CHECK(t.step(true, 0.1));
        CHECK(!t.step(true, 0.2));
        CHECK(!t.step(true, 0.2));
        CHECK(t.step(true, 0.1));
    }
    // At 60 FPS for 10 s it fires at most twice a second.
    {
        HazardReassertTimer t{};
        int fired = 0;
        for (int i = 0; i < 600; ++i) {
            if (t.step(true, 1.0 / 60.0)) ++fired;
        }
        CHECK(fired >= 19 && fired <= 20);
    }
    // A long hitch counts as one capped step: no burst, no instant fire.
    {
        HazardReassertTimer t{};
        CHECK(!t.step(true, 30.0));
        CHECK(!t.step(true, 0.2));
        CHECK(t.step(true, 0.1));
    }
    // Zero, negative and NaN frame times are ignored.
    {
        HazardReassertTimer t{};
        CHECK(!t.step(true, 0.0));
        CHECK(!t.step(true, -5.0));
        CHECK(!t.step(true, std::numeric_limits<double>::quiet_NaN()));
        CHECK(!t.step(true, 0.25));
        CHECK(t.step(true, 0.25));
    }
    // Going inactive (left the vehicle) discards the partial count, as does reset().
    {
        HazardReassertTimer t{};
        CHECK(!t.step(true, 0.25));
        CHECK(!t.step(true, 0.2));
        CHECK(!t.step(false, 0.016));
        CHECK(!t.step(true, 0.25));
        CHECK(t.step(true, 0.25));
        CHECK(!t.step(true, 0.25));
        t.reset();
        CHECK(!t.step(true, 0.25)); // would fire without the reset
        CHECK(t.step(true, 0.25));
    }
}

void test_forge_addon_index() {
    const auto hash_id = [](std::string_view id) noexcept -> std::uint64_t {
        std::uint64_t hash = 14695981039346656037ull;
        for (const char ch : id) {
            hash ^= static_cast<std::uint64_t>(static_cast<unsigned char>(ch));
            hash *= 1099511628211ull;
        }
        return hash == 0u ? 1u : hash;
    };
    const auto hex_of = [&](std::string_view id) {
        std::uint64_t hash = hash_id(id);
        char buf[17]{};
        for (int i = 15; i >= 0; --i) {
            buf[i] = "0123456789abcdef"[hash & 0xFu];
            hash >>= 4u;
        }
        return std::string(buf);
    };
    const auto line_of = [&](std::string_view id, std::string_view name) {
        return std::string(id) + "\t" + hex_of(id) + "\t" + std::string(name);
    };

    // Latest row for a repeated id wins, then names sort case-insensitively.
    {
        std::ostringstream text;
        text << line_of("id_b", "Bravo") << '\n';
        text << "not a row\n";
        text << line_of("id_a", "Alpha") << '\n';
        text << line_of("id_b", "Aaa Latest") << '\n';
        std::istringstream in(text.str());
        const auto rows = forge_index::load_addons(in, hash_id);
        CHECK(rows.size() == 2u);
        CHECK(rows[0].id == "id_b" && rows[0].name == "Aaa Latest");
        CHECK(rows[1].id == "id_a" && rows[1].name == "Alpha");
        CHECK(rows[0].hash == hash_id("id_b"));
    }

    // Equal display names break the tie by id. ASCII case does not change the name order.
    {
        std::ostringstream text;
        text << line_of("id_z", "Amber") << '\n';
        text << line_of("id_m", "Nimbus") << '\n';
        text << line_of("id_b", "nimbus") << '\n';
        text << line_of("id_a", "NIMBUS") << '\n';
        std::istringstream in(text.str());
        const auto rows = forge_index::load_addons(in, hash_id);
        CHECK(rows.size() == 4u);
        CHECK(rows[0].id == "id_z" && rows[0].name == "Amber");
        CHECK(rows[1].id == "id_a" && rows[1].name == "NIMBUS");
        CHECK(rows[2].id == "id_b" && rows[2].name == "nimbus");
        CHECK(rows[3].id == "id_m" && rows[3].name == "Nimbus");
    }

    // The cap counts unique ids. A later copy of a kept id still replaces that row.
    {
        std::ostringstream text;
        text << "bad\n";
        text << line_of("id_a", "First") << '\n';
        text << line_of("id_b", "Second") << '\n';
        text << line_of("id_c", "Third") << '\n';
        text << line_of("id_a", "First Updated") << '\n';
        std::istringstream in(text.str());
        const auto rows = forge_index::load_addons(in, hash_id, 2u);
        CHECK(rows.size() == 2u);
        CHECK(rows[0].id == "id_a" && rows[0].name == "First Updated");
        CHECK(rows[1].id == "id_b" && rows[1].name == "Second");
        std::istringstream blocked(line_of("id_a", "First"));
        CHECK(forge_index::load_addons(blocked, hash_id, 0u).empty());
    }

    {
        const std::vector<forge_index::AddonPackage> packages{
            {"forge_kestrel", "Forge Kestrel", 0xb9b296cd940e3afeull},
            {"marlin_skiff", "Marlin Skiff", 0x0123456789abcdefull},
        };
        const auto ids_of = [](const std::vector<forge_index::AddonPackage>& rows) {
            std::string out;
            for (const auto& row : rows) {
                if (!out.empty()) {
                    out += ',';
                }
                out += row.id;
            }
            return out;
        };
        CHECK(ids_of(forge_index::filter_addons(packages, "")) == "forge_kestrel,marlin_skiff");
        CHECK(ids_of(forge_index::filter_addons(packages, " \t\r\n ")) == "forge_kestrel,marlin_skiff");
        CHECK(ids_of(forge_index::filter_addons(packages, "kEsTr")) == "forge_kestrel");
        CHECK(ids_of(forge_index::filter_addons(packages, "FORGE")) == "forge_kestrel");
        CHECK(ids_of(forge_index::filter_addons(packages, "marlin_")) == "marlin_skiff");
        CHECK(ids_of(forge_index::filter_addons(packages, "SKIFF")) == "marlin_skiff");
        CHECK(ids_of(forge_index::filter_addons(packages, "B9B296CD940E3AFE")) == "forge_kestrel");
        CHECK(ids_of(forge_index::filter_addons(packages, "89ab")) == "marlin_skiff");
        CHECK(forge_index::filter_addons(packages, "zzzz-no-such").empty());
        CHECK(forge_index::filter_addons({}, "kestrel").empty());
        CHECK(forge_index::filter_addons({}, "  ").empty());
    }

    // Reject ASCII control characters (including embedded tabs and DEL) in display names.
    {
        std::ostringstream text;
        text << line_of("id_tab", "Bad\tName") << '\n';
        text << line_of("id_bell", std::string("Bad") + '\x07' + "Name") << '\n';
        text << line_of("id_del", std::string("Bad") + '\x7F' + "Name") << '\n';
        text << line_of("id_ok", "Clean Name") << '\n';
        std::istringstream in(text.str());
        const auto rows = forge_index::load_addons(in, hash_id);
        CHECK(rows.size() == 1u);
        CHECK(rows[0].id == "id_ok" && rows[0].name == "Clean Name");
    }

    // Legacy VehicleSDKStudio/addons.tsv fallback must reject symlinks just like VehicleForge.
    {
        ScopedTempDir fixture("addon_legacy_symlink");
        const auto old_dir = fixture.path / "VehicleSDKStudio";
        std::filesystem::create_directories(old_dir);
        const auto target = fixture.path / "target.tsv";
        std::ofstream(target) << line_of("id_sym", "Symlinked") << '\n';
        std::error_code ec;
        std::filesystem::create_symlink(target, old_dir / "addons.tsv", ec);
        if (!ec) {
            CHECK(forge_index::load_index(fixture.path, hash_id).empty());
        }
    }
}

void test_sony_hid_reports() {
    using namespace vise_menu;
    const auto expect = [](uint16_t pid, std::span<const uint8_t> report, GamepadKind kind) {
        GamepadSnapshot pad{};
        CHECK(decode_sony_hid_report(pid, report, pad));
        CHECK(pad.connected && pad.kind == kind && pad.backend == GamepadBackend::Hid);
        CHECK(pad.left_x == -1.0f && pad.left_y == 1.0f);
        CHECK(pad.right_x == 1.0f && pad.right_y == 0.0f);
        CHECK(pad.left_trigger == 1.0f && std::fabs(pad.right_trigger - 128.0f / 255.0f) < 0.0001f);
        CHECK(pad.buttons == (kPadBtnCross | kPadBtnL1 | kPadBtnOptions | kPadBtnTouchpad |
                              kPadBtnDpadUp | kPadBtnDpadRight));
        CHECK((gamepad_snapshot_to_nav_buttons(pad) & 0x1000u) != 0u);
    };
    constexpr std::array<uint8_t, 9> ds4{0, 0, 255, 128, 0x21, 0x21, 0x02, 255, 128};
    constexpr std::array<uint8_t, 10> ds5{0, 0, 255, 128, 255, 128, 0xFF, 0x21, 0x21, 0x02};
    std::array<uint8_t, 64> usb{};
    std::array<uint8_t, 78> bt{};
    usb[0] = 0x01;
    bt[0] = 0x11;
    bt[1] = 0x80;
    std::copy(ds4.begin(), ds4.end(), usb.begin() + 1);
    std::copy(ds4.begin(), ds4.end(), bt.begin() + 3);
    for (const uint16_t pid : {uint16_t{0x05C4}, uint16_t{0x09CC}, uint16_t{0x0BA0}}) {
        expect(pid, usb, GamepadKind::DualShock);
        expect(pid, bt, GamepadKind::DualShock);
    }
    GamepadSnapshot pad{};
    usb[32] = 4;
    CHECK(!decode_sony_hid_report(0x0BA0u, usb, pad));
    bt[1] = 0;
    CHECK(!decode_sony_hid_report(0x09CCu, bt, pad));
    usb.fill(0);
    bt.fill(0);
    usb[0] = 0x01;
    bt[0] = 0x31;
    std::copy(ds5.begin(), ds5.end(), usb.begin() + 1);
    std::copy(ds5.begin(), ds5.end(), bt.begin() + 2);
    const std::array<uint8_t, 10> basic{0x01, 0, 0, 255, 128, 0x21, 0x21, 0x02, 255, 128};
    for (const uint16_t pid : {uint16_t{0x0CE6}, uint16_t{0x0DF2}}) {
        expect(pid, usb, GamepadKind::DualSense);
        expect(pid, bt, GamepadKind::DualSense);
        expect(pid, basic, GamepadKind::DualSense);
    }
    CHECK(!decode_sony_hid_report(0xFFFFu, usb, pad));
    CHECK(!decode_sony_hid_report(0x09CCu, bt, pad));
    CHECK(!decode_sony_hid_report(0x0CE6u, std::span(bt).first(11), pad));
    CHECK(!decode_sony_hid_report(0x0CE6u, {}, pad));
}

void test_title_tls_decode() {
    using vise_menu::tls_decode::decode_title_tls_load;
    using vise_menu::tls_decode::decode_title_tls_thunk;
    using vise_menu::tls_decode::kPinTaskOwnerTlsLoadOffset;
    using vise_menu::tls_decode::kTitleTlsLoadSize;
    using vise_menu::tls_decode::kTitleTlsThunkSize;

    static_assert(kTitleTlsLoadSize == 9u);
    static_assert(kTitleTlsThunkSize == 17u);
    static_assert(kPinTaskOwnerTlsLoadOffset == 0xDCu);

    uintptr_t thunk = 1u;
    const uint8_t original[kTitleTlsLoadSize]{0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00};
    CHECK(decode_title_tls_load(original, 0x1000u, thunk) == 0);
    CHECK(thunk == 0u);

    // call +0x10; nop4 at 0x1000 -> thunk = 0x1000 + 5 + 0x10.
    const uint8_t forward[kTitleTlsLoadSize]{0xE8, 0x10, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x40, 0x00};
    CHECK(decode_title_tls_load(forward, 0x1000u, thunk) == 1);
    CHECK(thunk == 0x1015u);

    // call -16; nop4 at 0x1000 -> thunk = 0x1005 - 16.
    const uint8_t backward[kTitleTlsLoadSize]{0xE8, 0xF0, 0xFF, 0xFF, 0xFF, 0x0F, 0x1F, 0x40, 0x00};
    CHECK(decode_title_tls_load(backward, 0x1000u, thunk) == 1);
    CHECK(thunk == 0x0FF5u);

    // Bogdy v2.6.0 shape: the thunk sits at base-0x10000, so rel32 is negative
    // and reaches behind the image. call site is `base` itself here.
    // rel32 = (base - 0x10000) - (base + 5) = -0x10005 = FB FF FE FF.
    constexpr uintptr_t base = 0x20000u;
    const uint8_t behind[kTitleTlsLoadSize]{0xE8, 0xFB, 0xFF, 0xFE, 0xFF, 0x0F, 0x1F, 0x40, 0x00};
    CHECK(decode_title_tls_load(behind, base, thunk) == 1);
    CHECK(thunk == base - 0x10000u);

    // Same displacement from the real pin_task+0xDC site, not from `base`.
    constexpr uintptr_t pin_load = base + 0x0381A110u + kPinTaskOwnerTlsLoadOffset;
    const auto pin_rel = static_cast<int32_t>(
        static_cast<intptr_t>(base - 0x10000u) - static_cast<intptr_t>(pin_load) - 5);
    uint8_t pin_call[kTitleTlsLoadSize]{0xE8, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x40, 0x00};
    pin_call[1] = static_cast<uint8_t>(static_cast<uint32_t>(pin_rel) & 0xFFu);
    pin_call[2] = static_cast<uint8_t>((static_cast<uint32_t>(pin_rel) >> 8) & 0xFFu);
    pin_call[3] = static_cast<uint8_t>((static_cast<uint32_t>(pin_rel) >> 16) & 0xFFu);
    pin_call[4] = static_cast<uint8_t>((static_cast<uint32_t>(pin_rel) >> 24) & 0xFFu);
    CHECK(decode_title_tls_load(pin_call, pin_load, thunk) == 1);
    CHECK(thunk == base - 0x10000u);

    uint8_t other[kTitleTlsLoadSize]{0x65, 0x48, 0x8B, 0x14, 0x25, 0x58, 0x00, 0x00, 0x00};
    CHECK(decode_title_tls_load(other, 0x1000u, thunk) == -1);
    CHECK(thunk == 0u);

    uint8_t bad_nop[kTitleTlsLoadSize]{0xE8, 0x10, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x40, 0x00};
    for (std::size_t i = 5u; i < kTitleTlsLoadSize; ++i) {
        const uint8_t saved = bad_nop[i];
        bad_nop[i] = static_cast<uint8_t>(static_cast<unsigned>(saved) ^ 1u);
        CHECK(decode_title_tls_load(bad_nop, 0x1000u, thunk) == -1);
        CHECK(thunk == 0u);
        bad_nop[i] = saved;
    }
    bad_nop[0] = 0xE9; // jmp rel32, not call
    CHECK(decode_title_tls_load(bad_nop, 0x1000u, thunk) == -1);
    CHECK(thunk == 0u);

    thunk = 1u;
    CHECK(decode_title_tls_load(nullptr, 0u, thunk) == -1);
    CHECK(thunk == 0u);

    auto thunk_bytes = [](uint32_t disp, uint8_t tail = 0xC3) {
        std::array<uint8_t, kTitleTlsThunkSize> code{
            0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x80,
            0x00, 0x00, 0x00, 0x00, tail};
        code[12] = static_cast<uint8_t>(disp & 0xFFu);
        code[13] = static_cast<uint8_t>((disp >> 8) & 0xFFu);
        code[14] = static_cast<uint8_t>((disp >> 16) & 0xFFu);
        code[15] = static_cast<uint8_t>((disp >> 24) & 0xFFu);
        return code;
    };

    const auto slot0 = thunk_bytes(0u);
    CHECK(decode_title_tls_thunk(slot0.data()) == 0);
    const auto slot16 = thunk_bytes(0x80u);
    CHECK(decode_title_tls_thunk(slot16.data()) == 16);
    const auto slot127 = thunk_bytes(0x3F8u);
    CHECK(decode_title_tls_thunk(slot127.data()) == 127);
    const auto unaligned = thunk_bytes(0x84u);
    CHECK(decode_title_tls_thunk(unaligned.data()) == -1);
    const auto out_of_range = thunk_bytes(0x400u);
    CHECK(decode_title_tls_thunk(out_of_range.data()) == -1);
    const auto no_ret = thunk_bytes(0x80u, 0x90);
    CHECK(decode_title_tls_thunk(no_ret.data()) == -1);
    auto bad_head = thunk_bytes(0x80u);
    bad_head[0] = 0x90;
    CHECK(decode_title_tls_thunk(bad_head.data()) == -1);
    CHECK(decode_title_tls_thunk(nullptr) == -1);
}

int rgb_dist2(vise_menu::banner::Rgba a, vise_menu::banner::Rgba b) noexcept {
    const int dr = static_cast<int>(a.r) - static_cast<int>(b.r);
    const int dg = static_cast<int>(a.g) - static_cast<int>(b.g);
    const int db = static_cast<int>(a.b) - static_cast<int>(b.b);
    return dr * dr + dg * dg + db * db;
}

float rgb_luma(vise_menu::banner::Rgba c) noexcept {
    return 0.2126f * static_cast<float>(c.r) + 0.7152f * static_cast<float>(c.g) +
           0.0722f * static_cast<float>(c.b);
}

bool banner_point_inside(const vise_menu::banner::BannerGeometry& g, vise_menu::banner::Vec2 p) noexcept {
    return std::isfinite(p.x) && std::isfinite(p.y) && p.x >= g.x - 0.05f && p.x <= g.x + g.w + 0.05f &&
           p.y >= g.y - 0.05f && p.y <= g.y + g.h + 0.05f;
}

void test_menu_banner_geometry_and_theme_colors() {
    using namespace vise_menu::banner;
    constexpr char expected_badge[] = "v" VISE_RELEASE_VERSION;
    const std::string_view badge(vise_menu::kViseVersionText.badge);
    const std::string_view build(vise_menu::kViseVersionText.build);
    CHECK(badge == expected_badge);
    CHECK(badge.size() >= 2u);
    const bool build_has_version = build.find(expected_badge + 1) != std::string_view::npos;
    const bool build_has_game = build.find(vise_menu::kViseTargetGameBuild) != std::string_view::npos;
    CHECK(build.starts_with("vise-menu "));
    CHECK(build_has_version);
    CHECK(build_has_game);

    const ThemeSource classic = theme_palette(0);
    const ThemeSource bogus = theme_palette(99);
    const ThemeSource negative = theme_palette(-4);
    CHECK(classic.accent == bogus.accent);
    CHECK(classic.header_tl == negative.header_tl);
    CHECK(classic.footer_bg == bogus.footer_bg);

    Rgba accents[kMenuThemeCount]{};
    Rgba beams[kMenuThemeCount]{};
    for (int theme = 0; theme < kMenuThemeCount; ++theme) {
        const ThemeSource src = theme_palette(theme);
        const BannerColors colors = derive_banner_colors(src);
        accents[theme] = colors.neon;
        beams[theme] = colors.beam;
        CHECK(colors.neon.r == src.accent.r);
        CHECK(colors.neon.g == src.accent.g);
        CHECK(colors.neon.b == src.accent.b);
        CHECK(colors.footer_line.r == src.accent.r);
        CHECK(colors.footer_line.g == src.accent.g);
        CHECK(colors.badge_line.b == src.accent.b);
        CHECK(colors.footer_bot == src.footer_bg);
        CHECK(colors.beam.a >= 10 && colors.beam.a <= 40);
        CHECK(colors.beam_soft.a >= 8 && colors.beam_soft.a <= 36);
        CHECK(colors.grid.a >= 12 && colors.grid.a <= 64);
        CHECK(colors.skyline.a >= 40 && colors.skyline.a <= 140);
        const bool darker_skyline = rgb_luma(colors.skyline) < rgb_luma(src.header_bl) * 0.75f;
        CHECK(darker_skyline);
        CHECK(rgb_luma(colors.crumb_top) < 42.0f);
        CHECK(rgb_luma(colors.crumb_bot) < 42.0f);
        CHECK(colors.title.r == 255 && colors.title.g == 255 && colors.title.b == 255);
        CHECK(colors.hairline.r > 230 && colors.hairline.g > 230 && colors.hairline.b > 230);
        const bool beam_not_title = rgb_dist2(colors.beam, colors.title_sub) > 40;
        const bool beam_not_fill = rgb_dist2(colors.beam, colors.badge_fill) > 40;
        const bool fill_not_sky = rgb_dist2(colors.badge_fill, colors.sky_l) > 0;
        const bool fill_not_horizon = rgb_dist2(colors.badge_fill, colors.horizon_l) > 0;
        const bool fill_not_skyline = rgb_dist2(colors.badge_fill, colors.skyline) > 0;
        CHECK(beam_not_title);
        CHECK(beam_not_fill);
        CHECK(fill_not_sky);
        CHECK(fill_not_horizon);
        CHECK(fill_not_skyline);
        const bool not_shared_purple = !(colors.beam.r == 114 && colors.beam.g == 38 && colors.beam.b == 126);
        CHECK(not_shared_purple);
        for (int other_id = 0; other_id < kMenuThemeCount; ++other_id) {
            if (other_id == theme) {
                continue;
            }
            const bool closer = rgb_dist2(colors.beam, src.accent) < rgb_dist2(colors.beam, theme_palette(other_id).accent);
            CHECK(closer);
        }
    }
    for (int i = 0; i < kMenuThemeCount; ++i) {
        for (int j = i + 1; j < kMenuThemeCount; ++j) {
            const bool accents_differ = rgb_dist2(accents[i], accents[j]) > 800;
            const bool beams_differ = rgb_dist2(beams[i], beams[j]) > 800;
            CHECK(accents_differ);
            CHECK(beams_differ);
        }
    }

    const float cases[][4] = {
        {30.0f, 40.0f, 280.0f, 72.0f},
        {80.0f, 60.0f, 432.0f, 103.0f},
        {12.0f, 18.0f, 864.0f, 206.0f},
        {0.0f, 0.0f, 160.0f, 48.0f},
    };
    Vec2 points[kBannerMeshPoints]{};
    for (const float* cs : {cases[0], cases[1], cases[2], cases[3]}) {
        const BannerGeometry g = build_banner_geometry(cs[0], cs[1], cs[2], cs[3]);
        CHECK(std::fabs(g.x - cs[0]) < 0.001f);
        CHECK(std::fabs(g.w - cs[2]) < 0.001f);
        CHECK(std::fabs(g.h - cs[3]) < 0.001f);
        const int count = collect_banner_points(g, points, kBannerMeshPoints);
        CHECK(count == kBannerMeshPoints);
        for (int i = 0; i < count; ++i) {
            const bool in = banner_point_inside(g, points[i]);
            CHECK(in);
        }
        const BannerGeometry again = build_banner_geometry(cs[0], cs[1], cs[2], cs[3]);
        CHECK(again.badge.x0 == g.badge.x0);
        CHECK(again.beams[0].p[2].y == g.beams[0].p[2].y);

        if (g.w >= 200.0f && g.h >= 64.0f) {
            CHECK(g.badge.x0 > g.x + g.w * 0.55f);
            CHECK(g.badge.x1 <= g.x + g.w + 0.05f);
            CHECK(g.badge.y1 < g.y + g.h * 0.55f);
            CHECK(g.badge.x1 - g.badge.x0 >= 40.0f);
            CHECK(g.hairline.y0 <= g.y + 0.05f);
            CHECK(g.hairline.y1 < g.y + g.h * 0.20f);
            CHECK(g.neon_core.y1 <= g.y + g.h + 0.05f);
            CHECK(g.neon_core.y0 > g.y + g.h * 0.85f);
            CHECK(g.neon_glow.y1 <= g.neon_core.y0 + 0.05f);
            for (int i = kPtBeam; i < kPtGridFan; ++i) {
                const bool in_header = banner_point_inside(g, points[i]);
                CHECK(in_header);
            }
            for (int i = kPtGridFan; i < kPtTrunk; ++i) {
                const bool low = points[i].y > g.y + g.h * 0.45f;
                CHECK(low);
            }
            for (int i = kPtTrunk; i < kPtTower; ++i) {
                const bool on_left = points[i].x <= g.x + g.w * 0.32f;
                CHECK(on_left);
            }
            for (int i = kPtTower; i < kPtTick; ++i) {
                const bool on_right = points[i].x >= g.x + g.w * 0.60f;
                CHECK(on_right);
            }
            for (int i = 0; i < kBannerBeamCount; ++i) {
                CHECK(quad_area(g.beams[i]) > 40.0f);
            }
            CHECK(quad_area(g.palm_trunk) > 10.0f);
            CHECK(quad_area(g.crown_gem) > 2.0f);
            for (int i = 0; i < kSkylineTowerCount; ++i) {
                CHECK(quad_area(g.towers[i]) > 8.0f);
                const bool below_badge = g.towers[i].p[2].y >= g.badge.y1 - 0.5f;
                CHECK(below_badge);
            }
        }
    }

    const float nan = std::numeric_limits<float>::quiet_NaN();
    const float inf = std::numeric_limits<float>::infinity();
    const BannerGeometry bad = build_banner_geometry(nan, inf, -20.0f, 0.0f);
    CHECK(std::isfinite(bad.x));
    CHECK(std::isfinite(bad.y));
    CHECK(bad.w >= 8.0f);
    CHECK(bad.h >= 8.0f);
    const int bad_count = collect_banner_points(bad, points, kBannerMeshPoints);
    CHECK(bad_count == kBannerMeshPoints);
    for (int i = 0; i < bad_count; ++i) {
        const bool in = banner_point_inside(bad, points[i]);
        CHECK(in);
    }
    CHECK(collect_banner_points(bad, nullptr, kBannerMeshPoints) < 0);
    CHECK(collect_banner_points(bad, points, 4) < 0);
}

void test_menu_chrome_studio() {
    using vise_menu::banner::theme_classic;
    using vise_menu::banner::theme_crimson;
    using vise_menu::banner::theme_emerald;
    using vise_menu::banner::theme_midnight;
    using vise_menu::banner::theme_palette;
    using vise_menu::banner::theme_vice;
    using vise_menu::chrome::ChromeStudio;
    using vise_menu::chrome::derive_menu_chrome;

    const auto channel_sum = [](vise_menu::banner::Rgba c) {
        return static_cast<int>(c.r) + static_cast<int>(c.g) + static_cast<int>(c.b);
    };

    const auto classic = derive_menu_chrome(theme_classic());
    CHECK(classic.row.corner_px == 0.0f);
    CHECK(classic.banner.corner_px == 0.0f);
    CHECK(classic.footer.corner_px == 0.0f);
    CHECK(classic.scrollbar.corner_px == 0.0f);
    CHECK(classic.row_selected.corner_px == 0.0f);
    CHECK(classic.row_selected.border.r == theme_classic().accent.r);
    CHECK(classic.row_selected.border.g == theme_classic().accent.g);
    CHECK(classic.row_selected.border.b == theme_classic().accent.b);
    CHECK(classic.row_selected.glow.a == 88);
    CHECK(classic.row_selected.fill.r != classic.row.fill.r || classic.row_selected.fill.g != classic.row.fill.g ||
          classic.row_selected.fill.b != classic.row.fill.b);

    const vise_menu::banner::ThemeSource palettes[] = {
        theme_classic(), theme_vice(), theme_crimson(), theme_emerald(), theme_midnight(),
    };
    for (const auto& src : palettes) {
        const auto chrome = derive_menu_chrome(src);
        CHECK(chrome.row_selected.border.r == src.accent.r);
        CHECK(chrome.row_selected.border.g == src.accent.g);
        CHECK(chrome.row_selected.border.b == src.accent.b);
        CHECK(chrome.toggle_on.fill.r == src.toggle_on.r);
        CHECK(chrome.slider_fill.fill.b == src.accent.b);
    }
    CHECK(derive_menu_chrome(theme_palette(99)).row_selected.border.r == theme_classic().accent.r);

    vise_menu::chrome::ChromeKnobs lifted{};
    lifted.accent_lift = 1.0f;
    const auto bright = derive_menu_chrome(theme_classic(), lifted);
    CHECK(channel_sum(bright.row_selected.border) > channel_sum(classic.row_selected.border));
    lifted.accent_lift = -1.0f;
    const auto dark = derive_menu_chrome(theme_classic(), lifted);
    CHECK(channel_sum(dark.row_selected.border) < channel_sum(classic.row_selected.border));
    CHECK(bright.banner.fill.r == classic.banner.fill.r);
    CHECK(dark.footer.fill.r == classic.footer.fill.r);

    lifted.corner_px = 40.0f;
    lifted.glow_alpha = 400.0f;
    lifted.accent_lift = 4.0f;
    const auto clamped = derive_menu_chrome(theme_classic(), lifted);
    CHECK(clamped.row.corner_px == 8.0f);
    CHECK(clamped.row_selected.glow.a == 160);
    const auto quiet = derive_menu_chrome(theme_classic(), vise_menu::chrome::ChromeKnobs{0.0f, 0.0f, 0.0f});
    CHECK(quiet.row_selected.glow.a == 0);
    const auto messy = derive_menu_chrome(
        theme_classic(), vise_menu::chrome::ChromeKnobs{std::numeric_limits<float>::quiet_NaN(),
                                                        std::numeric_limits<float>::infinity(),
                                                        std::numeric_limits<float>::quiet_NaN()});
    CHECK(messy.row.corner_px == 0.0f);
    CHECK(messy.row_selected.glow.a == 160);
    CHECK(messy.row_selected.border.r == classic.row_selected.border.r);

    ChromeStudio studio(theme_crimson());
    CHECK(!studio.set_corner(0.0f));
    CHECK(!studio.set_glow(88.0f));
    CHECK(!studio.set_accent_lift(0.0f));
    CHECK(!studio.set_corner(std::numeric_limits<float>::quiet_NaN()));
    CHECK(studio.undo_depth() == 0);
    CHECK(studio.set_corner(3.5f));
    CHECK(studio.set_glow(40.0f));
    CHECK(studio.set_accent_lift(0.5f));
    CHECK(studio.bake().row.corner_px == 3.5f);
    CHECK(studio.bake().row_selected.glow.a == 40);
    CHECK(studio.undo());
    CHECK(studio.knobs().accent_lift == 0.0f);
    CHECK(studio.redo());
    CHECK(studio.knobs().accent_lift == 0.5f);
    CHECK(studio.set_corner(1.0f));
    CHECK(studio.redo_depth() == 0);
    CHECK(!studio.redo());
    CHECK(studio.undo());
    CHECK(studio.knobs().corner_px == 3.5f);

    ChromeStudio history(theme_classic());
    for (int i = 1; i <= 33; ++i) {
        CHECK(history.set_corner(0.125f * static_cast<float>(i)));
    }
    CHECK(history.undo_depth() == vise_menu::chrome::kHistory);
    CHECK(history.knobs().corner_px == 0.125f * 33.0f);
    for (int i = 0; i < vise_menu::chrome::kHistory; ++i) {
        CHECK(history.undo());
    }
    CHECK(!history.undo());
    CHECK(history.knobs().corner_px == 0.125f);
    CHECK(history.set_corner(12.0f));
    CHECK(history.knobs().corner_px == 8.0f);
    CHECK(history.set_accent_lift(-3.0f));
    CHECK(history.knobs().accent_lift == -1.0f);
}

void test_vehicle_tracker_strip_logic() {
    using namespace vise_menu;

    // 1. is_tracker_mod_hash matches all 5 verified tracker tiers and rejects non-tracker hashes.
    CHECK(scarlett::is_tracker_mod_hash(scarlett::kBasicTrackerHash));
    CHECK(scarlett::is_tracker_mod_hash(scarlett::kTrackerTier2Hash));
    CHECK(scarlett::is_tracker_mod_hash(scarlett::kAdvancedTrackerHash));
    CHECK(scarlett::is_tracker_mod_hash(scarlett::kTrackerTier4Hash));
    CHECK(scarlett::is_tracker_mod_hash(scarlett::kMilitaryTrackerHash));
    CHECK(!scarlett::is_tracker_mod_hash(0u));
    CHECK(!scarlett::is_tracker_mod_hash(0xFFFFFFFFu));
    CHECK(!scarlett::is_tracker_mod_hash(scarlett::kTrackerSlotHash));
    CHECK(!scarlett::is_tracker_mod_hash(scarlett::kNitrousPartHash));
    CHECK(!scarlett::is_tracker_mod_hash(scarlett::kNitrousCategoryHash));
    CHECK(!scarlett::is_tracker_mod_hash(scarlett::kSlotPaint1));
    CHECK(!scarlett::is_tracker_mod_hash(0x12345678u));
    for (const auto& part : scarlett::kVerifiedModParts) {
        CHECK(scarlett::is_tracker_mod_hash(part.hash) == (part.slot_hash == scarlett::kTrackerSlotHash));
    }

    auto make_handle = [](uint64_t id) -> vise::NativeHandle {
        return vise::NativeHandle{id, 0x100u + id};
    };

    // 2. Rejects invalid handle and no-op enqueue.
    {
        tracker_logic::TrackerStripQueue q;
        CHECK(!q.enqueue(vise::NativeHandle{0u, 0u}, true, true));
        CHECK(!q.enqueue(make_handle(1u), false, false));
        CHECK(q.empty());
    }

    // 3. Full 4-stage schedule (+0.15s, +0.50s, +1.20s, +4.50s) with strip + unlock.
    {
        tracker_logic::TrackerStripQueue q;
        const auto veh = make_handle(10u);
        CHECK(q.enqueue(veh, true, true));
        CHECK(q.size() == 1u);

        struct Event {
            std::size_t stage;
            double t;
            tracker_logic::TrackerStripStageAction action;
        };
        std::vector<Event> events;
        double now = 0.0;
        const double step = 0.05;
        for (int i = 0; i < 100; ++i) {
            now += step;
            q.tick(step,
                   [](vise::NativeHandle) { return true; },
                   [&](vise::NativeHandle h, std::size_t stage,
                       const tracker_logic::TrackerStripStageAction& act) {
                       CHECK(tracker_logic::handles_same(h, veh));
                       events.push_back({stage, now, act});
                   });
        }
        CHECK(q.empty());
        CHECK(events.size() == 4u);
        if (events.size() == 4u) {
            CHECK(events[0].stage == 0u && events[0].t >= 0.149 && events[0].t <= 0.21);
            CHECK(events[0].action.strip_trackers && events[0].action.clear_theft_alarm && !events[0].action.reassert_unlock);
            CHECK(events[1].stage == 1u && events[1].t >= 0.499 && events[1].t <= 0.56);
            CHECK(events[1].action.strip_trackers && !events[1].action.clear_theft_alarm && !events[1].action.reassert_unlock);
            CHECK(events[2].stage == 2u && events[2].t >= 1.199 && events[2].t <= 1.26);
            CHECK(events[2].action.strip_trackers && events[2].action.clear_theft_alarm && events[2].action.reassert_unlock);
            CHECK(events[3].stage == 3u && events[3].t >= 4.499 && events[3].t <= 4.56);
            CHECK(events[3].action.strip_trackers && events[3].action.clear_theft_alarm && events[3].action.reassert_unlock);
        }
    }

    // 4. Unlock-only mode (remove_trackers=false, unlock=true) fires only at +1.20s and +4.50s.
    {
        tracker_logic::TrackerStripQueue q;
        const auto veh = make_handle(20u);
        CHECK(q.enqueue(veh, false, true));
        std::vector<std::size_t> stages;
        int exists_checks = 0;
        for (int i = 0; i < 100; ++i) {
            q.tick(0.05,
                   [&](vise::NativeHandle) { ++exists_checks; return true; },
                   [&](vise::NativeHandle, std::size_t stage,
                       const tracker_logic::TrackerStripStageAction& act) {
                       CHECK(!act.strip_trackers && !act.clear_theft_alarm && act.reassert_unlock);
                       stages.push_back(stage);
                   });
        }
        CHECK(q.empty());
        CHECK(exists_checks == 2);
        CHECK(stages.size() == 2u && stages[0] == 2u && stages[1] == 3u);
    }

    // 5. Invalidated entity is pruned immediately on due stage without firing callback.
    {
        tracker_logic::TrackerStripQueue q;
        const auto veh = make_handle(30u);
        CHECK(q.enqueue(veh, true, true));
        bool alive = true;
        int fired = 0;
        q.tick(0.15, [&](vise::NativeHandle) { return alive; },
               [&](vise::NativeHandle, std::size_t, const tracker_logic::TrackerStripStageAction&) { ++fired; });
        CHECK(fired == 1 && q.size() == 1u);
        alive = false;
        q.tick(0.20, [&](vise::NativeHandle) { return alive; },
               [&](vise::NativeHandle, std::size_t, const tracker_logic::TrackerStripStageAction&) { ++fired; });
        q.tick(0.20, [&](vise::NativeHandle) { return alive; },
               [&](vise::NativeHandle, std::size_t, const tracker_logic::TrackerStripStageAction&) { ++fired; });
        CHECK(fired == 1 && q.empty());
    }

    // 6. Bounded capacity (16) + deduplication/refresh + oldest-first eviction.
    {
        tracker_logic::TrackerStripQueue q;
        for (uint64_t id = 1u; id <= 16u; ++id) {
            CHECK(q.enqueue(make_handle(id), true, true));
        }
        CHECK(q.size() == tracker_logic::kMaxTrackerStripJobs);
        // Refresh handle 1 so it moves to the newest slot; handle 2 becomes oldest.
        q.tick(0.10, [](vise::NativeHandle) { return true; },
               [](vise::NativeHandle, std::size_t, const tracker_logic::TrackerStripStageAction&) {});
        CHECK(q.enqueue(make_handle(1u), true, false));
        CHECK(q.size() == tracker_logic::kMaxTrackerStripJobs);
        CHECK(q.jobs().back().vehicle.lo == 1u);
        CHECK(q.jobs().back().elapsed_sec == 0.0);
        CHECK(!q.jobs().back().reassert_unlock);

        // Overflow by 2 evicts handles 2 and 3, keeping refreshed handle 1.
        CHECK(q.enqueue(make_handle(17u), true, true));
        CHECK(q.enqueue(make_handle(18u), true, true));
        CHECK(q.size() == tracker_logic::kMaxTrackerStripJobs);
        CHECK(q.jobs().front().vehicle.lo == 4u);
        CHECK(!q.remove(make_handle(2u)));
        CHECK(q.remove(make_handle(1u)));
        CHECK(q.size() == tracker_logic::kMaxTrackerStripJobs - 1u);
        q.clear();
        CHECK(q.empty());
    }

    // 7. Non-finite/negative dt ignored; giant hitch frame clamped to a single stage.
    {
        tracker_logic::TrackerStripQueue q;
        const auto veh = make_handle(40u);
        CHECK(q.enqueue(veh, true, true));
        int fired = 0;
        const double bad_dts[] = {0.0, -0.5, std::numeric_limits<double>::quiet_NaN(),
                                  std::numeric_limits<double>::infinity()};
        for (double bad : bad_dts) {
            q.tick(bad, [](vise::NativeHandle) { return true; },
                   [&](vise::NativeHandle, std::size_t, const tracker_logic::TrackerStripStageAction&) { ++fired; });
        }
        CHECK(fired == 0 && q.size() == 1u && q.jobs()[0].elapsed_sec == 0.0);

        q.tick(10.0, [](vise::NativeHandle) { return true; },
               [&](vise::NativeHandle, std::size_t stage, const tracker_logic::TrackerStripStageAction&) {
                   CHECK(stage == 0u);
                   ++fired;
               });
        CHECK(fired == 1 && q.size() == 1u && q.jobs()[0].next_stage == 1u);
        CHECK(q.jobs()[0].elapsed_sec <= tracker_logic::kMaxTrackerStripTickStepSec + 1e-9);
    }

    // 8. Simplified Chinese translations exist for the new Spawn Options tracker toggle.
    {
        MenuI18n i18n;
        CHECK(i18n.set_language("zh-CN"));
        CHECK(i18n.translate("Remove Trackers on Spawn") == "刷车自动拆除追踪器");
        const auto desc = i18n.translate(
            "Automatically strips anti-theft trackers and clears stolen/alarm state on spawned vehicles.");
        CHECK(desc != "Automatically strips anti-theft trackers and clears stolen/alarm state on spawned vehicles.");
    }
}

void test_tick_poll_guards() {
    using namespace vise_menu;
    // 1. Dev outfit poll stays completely idle when menu is closed, DevBridge is idle,
    //    and no wardrobe/preview activity is running (prevents 2 Hz VirtualQuery stalls).
    CHECK(!should_poll_dev_outfit_state(true, true, false, false, false, "", false, 1.0));
    CHECK(!should_poll_dev_outfit_state(true, true, false, false, false, "", true, 1.0));
    CHECK(!should_poll_dev_outfit_state(true, true, false, false, true, "self", false, 1.0));
    CHECK(!should_poll_dev_outfit_state(false, true, true, true, true, "wardrobe_all", true, 1.0));
    CHECK(!should_poll_dev_outfit_state(true, false, true, true, true, "wardrobe_all", true, 1.0));

    // Active DevBridge demand, wardrobe page, or wardrobe/preview activity enables polling.
    CHECK(!should_poll_dev_outfit_state(true, true, true, false, false, "", false, 0.25));
    CHECK(should_poll_dev_outfit_state(true, true, true, false, false, "", false, kDevOutfitPollIntervalSec));
    CHECK(should_poll_dev_outfit_state(true, true, true, false, false, "", true, 0.0));
    CHECK(should_poll_dev_outfit_state(true, true, false, true, false, "", false, kDevOutfitPollIntervalSec));
    CHECK(should_poll_dev_outfit_state(true, true, false, false, true, "wardrobe_clothing", false, kDevOutfitPollIntervalSec));
    CHECK(should_poll_dev_outfit_state(true, true, false, false, true, "wardrobe_cat_3", false, kDevOutfitPollIntervalSec));
    CHECK(!should_poll_dev_outfit_state(true, true, false, false, false, "wardrobe_clothing", false, 1.0));

    // 2. Mission replay poll runs only on World/Mission pages or during an active mission stream.
    CHECK(!should_poll_mission_replay_page(false, "", false));
    CHECK(!should_poll_mission_replay_page(false, "world_missions", false));
    CHECK(!should_poll_mission_replay_page(true, "self", false));
    CHECK(should_poll_mission_replay_page(true, "world", false));
    CHECK(should_poll_mission_replay_page(true, "world_missions", false));
    CHECK(should_poll_mission_replay_page(true, "mission_detail_0", false));
    CHECK(should_poll_mission_replay_page(false, "", true));

    // 3. Vehicle plate diagnostics refresh is gated on menu_open.
    CHECK(!should_refresh_menu_diagnostics(false));
    CHECK(should_refresh_menu_diagnostics(true));
}

void test_auto_drive_and_movement_logic() {
    using vise_menu::auto_drive::Action;
    using vise_menu::auto_drive::Point;
    using vise_menu::auto_drive::decide;
    using vise_menu::movement::SprintCap;
    using vise_menu::movement::clear_blocking_spheres;
    using vise_menu::movement::sprint_indoors;

    const Point pin{100.0f, 20.0f, 5.0f};
    CHECK(decide(false, true, true, pin, false, {}, true) == Action::None);
    CHECK(decide(true, false, true, pin, false, {}, true) == Action::None);
    CHECK(decide(true, true, false, pin, false, {}, true) == Action::None);
    CHECK(decide(true, true, true, pin, false, {}, true) == Action::Issue);
    CHECK(decide(true, true, true, pin, true, pin, true) == Action::None);
    CHECK(decide(true, true, true, pin, true, pin, false) == Action::Issue);
    const Point moved{pin.x + 20.0f, pin.y, pin.z};
    CHECK(decide(true, true, true, moved, true, pin, true) == Action::Issue);
    const Point nearby{pin.x + 3.0f, pin.y, pin.z};
    CHECK(decide(true, true, true, nearby, true, pin, true) == Action::None);
    CHECK(decide(false, true, true, pin, true, pin, true) == Action::Cancel);
    CHECK(decide(true, false, true, pin, true, pin, true) == Action::Cancel);
    CHECK(decide(true, true, false, pin, true, pin, true) == Action::Cancel);
    const Point bad{std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f};
    CHECK(decide(true, true, true, bad, false, {}, true) == Action::None);
    CHECK(decide(true, true, true, bad, true, pin, true) == Action::Cancel);
    CHECK(vise_menu::auto_drive::kDrivingFlags == 0x00104083);
    CHECK(vise_menu::auto_drive::kDrivingMode == 0);

    CHECK(sprint_indoors(false, true, true, false) == SprintCap::None);
    CHECK(sprint_indoors(true, false, true, false) == SprintCap::None);
    CHECK(sprint_indoors(true, true, false, false) == SprintCap::None);
    CHECK(sprint_indoors(true, true, true, false) == SprintCap::Apply);
    CHECK(sprint_indoors(true, true, true, true) == SprintCap::Apply);
    CHECK(sprint_indoors(true, false, true, true) == SprintCap::Clear);
    CHECK(sprint_indoors(false, true, true, true) == SprintCap::Clear);
    CHECK(sprint_indoors(true, true, false, true) == SprintCap::Clear);
    CHECK(vise_menu::movement::kSprintBlendRatio == 3.0f);

    CHECK(!clear_blocking_spheres(false, 100.0));
    CHECK(clear_blocking_spheres(true, 1.0));
    CHECK(clear_blocking_spheres(true, 5.0));
    CHECK(!clear_blocking_spheres(true, 0.25));
    CHECK(clear_blocking_spheres(true, std::numeric_limits<double>::quiet_NaN()));
}

void test_pause_quit_logic() {
    using namespace vise_menu::pause_quit;

    CHECK(registration_action(false, false, true) == RegistrationAction::None);
    CHECK(registration_action(false, false, false) == RegistrationAction::None);
    CHECK(registration_action(true, false, false) == RegistrationAction::None);
    CHECK(registration_action(true, false, true) == RegistrationAction::Register);
    CHECK(registration_action(true, true, true) == RegistrationAction::None);
    CHECK(registration_action(true, true, false) == RegistrationAction::None);
    CHECK(registration_action(false, true, true) == RegistrationAction::Unregister);
    CHECK(registration_action(false, true, false) == RegistrationAction::Unregister);

    ConfirmGate gate{};
    CHECK(!gate.armed(0.0));
    CHECK(gate.select(10.0) == SelectOutcome::Armed);
    CHECK(gate.armed(10.0));
    CHECK(gate.armed(10.0 + kConfirmWindowSec));
    CHECK(!gate.armed(10.0 + kConfirmWindowSec + 0.01));
    CHECK(gate.select(10.0 + kConfirmWindowSec) == SelectOutcome::Confirmed);
    CHECK(!gate.armed(10.0 + kConfirmWindowSec));

    // Expired window re-arms rather than confirming.
    CHECK(gate.select(20.0) == SelectOutcome::Armed);
    CHECK(gate.select(20.0 + kConfirmWindowSec + 0.5) == SelectOutcome::Armed);
    CHECK(gate.select(20.0 + kConfirmWindowSec + 1.0) == SelectOutcome::Confirmed);

    // Backwards or non-finite clock never confirms.
    CHECK(gate.select(30.0) == SelectOutcome::Armed);
    CHECK(gate.select(29.0) == SelectOutcome::Armed);
    const double nan_val = std::numeric_limits<double>::quiet_NaN();
    CHECK(!gate.armed(nan_val));
    CHECK(gate.select(nan_val) == SelectOutcome::Armed);
    CHECK(!gate.armed(30.0));

    // Reset disarms.
    CHECK(gate.select(40.0) == SelectOutcome::Armed);
    gate.reset();
    CHECK(!gate.armed(40.5));
    CHECK(gate.select(40.5) == SelectOutcome::Armed);

    // MenuSettingsStore JSON round-trip for pause_quit_row (default OFF).
    vise_menu::MenuSettings defaults{};
    CHECK(!defaults.pause_quit_row);

    vise_menu::MenuSettingsStore store{};
    vise_menu::MenuProfileData prof{};
    prof.ui.pause_quit_row = true;
    store.set_data(prof);
    const std::string json_on = store.serialize_json();
    CHECK(json_on.find("\"pause_quit_row\": true") != std::string::npos);

    vise_menu::MenuProfileData reloaded{};
    CHECK(vise_menu::MenuSettingsStore::parse_json(json_on, reloaded));
    CHECK(reloaded.ui.pause_quit_row);

    // Legacy JSON without pause_quit_row keeps default OFF.
    vise_menu::MenuProfileData legacy{};
    CHECK(vise_menu::MenuSettingsStore::parse_json("{\"ui\":{\"theme\":1}}", legacy));
    CHECK(!legacy.ui.pause_quit_row);
}

void test_world_chaos_logic() {
    using namespace vise_menu::chaos_logic;

    const Config defaults{};
    CHECK(is_idle(defaults));
    CHECK(active_feature_count(defaults) == 0);
    CHECK(!wants_drive_scan(defaults));
    CHECK(!wants_weapon_scan(defaults));
    CHECK(!defaults.rage_drivers);
    CHECK(!defaults.random_weapons);
    CHECK(defaults.wanted_floor == 0);
    CHECK(defaults.cop_scale == 0);
    CHECK(!speed_active(defaults.traffic_speed_mult));

    Config rage = defaults;
    rage.rage_drivers = true;
    CHECK(!is_idle(rage));
    CHECK(wants_drive_scan(rage));
    Config armed = defaults;
    armed.random_weapons = true;
    CHECK(wants_weapon_scan(armed));
    CHECK(!wants_drive_scan(armed));
    Config fast = defaults;
    fast.traffic_speed_mult = 2.0f;
    CHECK(speed_active(fast.traffic_speed_mult));
    CHECK(wants_drive_scan(fast));
    CHECK(!speed_active(1.0f));
    CHECK(!speed_active(std::numeric_limits<float>::quiet_NaN()));
    Config floor = defaults;
    floor.wanted_floor = 3;
    CHECK(!is_idle(floor));
    Config cops = defaults;
    cops.cop_scale = 2;
    CHECK(!is_idle(cops));
    CHECK(active_feature_count(cops) == 1);

    SweepTimer timer;
    CHECK(!timer.step(false, 1.0));
    CHECK(!timer.step(true, 0.0));
    CHECK(!timer.step(true, -1.0));
    CHECK(!timer.step(true, std::numeric_limits<double>::quiet_NaN()));
    CHECK(!timer.step(true, 0.25));
    CHECK(!timer.step(true, 0.25));
    CHECK(timer.step(true, 0.25));
    CHECK(!timer.step(true, 10.0));
    CHECK(!timer.step(true, 0.25));
    CHECK(!timer.step(false, 0.5));
    CHECK(!timer.step(true, 0.25));
    CHECK(!timer.step(true, 0.25));
    CHECK(timer.step(true, 0.25));

    WantedMemory mem{};
    auto held = decide_wanted(3, false, true, 1, mem);
    CHECK(held.op == WantedOp::Set);
    CHECK(held.level == 3);
    CHECK(mem.latched);
    CHECK(mem.remembered == 1);
    CHECK(mem.forced == 3);
    auto still = decide_wanted(3, false, true, 3, mem);
    CHECK(still.op == WantedOp::None);
    CHECK(mem.remembered == 1);
    auto earned = decide_wanted(3, false, true, 5, mem);
    CHECK(earned.op == WantedOp::None);
    CHECK(mem.remembered == 1);
    auto drop = decide_wanted(3, false, true, 0, mem);
    CHECK(drop.op == WantedOp::Set);
    CHECK(drop.level == 3);
    CHECK(mem.remembered == 1);
    auto release_high = decide_wanted(0, false, true, 5, mem);
    CHECK(release_high.op == WantedOp::None);
    CHECK(!mem.latched);
    mem = {};
    (void)decide_wanted(4, false, true, 2, mem);
    auto release_floor = decide_wanted(0, false, true, 4, mem);
    CHECK(release_floor.op == WantedOp::Set);
    CHECK(release_floor.level == 2);
    CHECK(!mem.latched);
    mem = {};
    (void)decide_wanted(2, false, true, 0, mem);
    auto blocked = decide_wanted(2, true, true, 0, mem);
    CHECK(blocked.op == WantedOp::None);
    CHECK(!mem.latched);
    mem = {};
    (void)decide_wanted(2, false, true, 0, mem);
    auto dead = decide_wanted(2, false, false, 0, mem);
    CHECK(dead.op == WantedOp::None);
    CHECK(mem.latched);

    const DriverTune hot = tune_driver(true, true, 2.0f);
    CHECK(hot.aggressiveness == kRageRating);
    CHECK(hot.ability == kRageRating);
    CHECK(hot.cruise_mps == kRageCruiseMps);
    CHECK(hot.style == kAggressiveDriveStyle);
    CHECK(hot.surge);
    const DriverTune fast_only = tune_driver(false, true, 2.0f);
    CHECK(fast_only.aggressiveness == 0.5f);
    CHECK(fast_only.cruise_mps == 30.0f);
    CHECK(fast_only.style == kDefaultDriveStyle);
    CHECK(!fast_only.surge);
    const DriverTune calm = calm_driver();
    CHECK(calm.style == kDefaultDriveStyle);
    CHECK(calm.cruise_mps == kCalmCruiseMps);

    CHECK(skip_ambient_driver(false, false, 7u, false));
    CHECK(skip_ambient_driver(true, false, 1u, false));
    CHECK(!skip_ambient_driver(false, false, 1u, false));
    CHECK(skip_ambient_driver(false, false, 1u, true));
    CHECK(skip_ambient_ped(false, false, 1u, true));
    CHECK(!skip_ambient_ped(false, false, 1u, false));
    CHECK(damaged_vehicle(40, 1000));
    CHECK(!damaged_vehicle(1000, 1000));
    CHECK(!damaged_vehicle(10, 0));

    const ChaosWeapon& first = pick_weapon(0u);
    CHECK(first.key == kChaosWeapons[0].key);
    const ChaosWeapon& again = pick_weapon(kChaosWeapons.size());
    CHECK(again.key == first.key);
    CHECK(pick_weapon(11u).key == kChaosWeapons[11].key);
    CHECK(kChaosGiveItemCount == 1);
    CHECK(!chaos_ped_already_armed(0u, 0u));
    CHECK(!chaos_ped_already_armed(0u, kUnarmedWeapon));
    CHECK(!chaos_ped_already_armed(TouchCombat, kUnarmedWeapon));
    CHECK(chaos_ped_already_armed(TouchGranted, 0u));
    CHECK(chaos_ped_already_armed(TouchArmed, kUnarmedWeapon));
    CHECK(chaos_ped_already_armed(0u, kChaosWeapons[0].key));
    for (const ChaosWeapon& weapon : kChaosWeapons) {
        bool found = false;
        for (const auto& entry : vise_menu::kWeaponCatalog) {
            if (entry.key == weapon.key) {
                found = true;
                break;
            }
        }
        CHECK(found);
        CHECK(weapon.ammo > 0);
    }

    const CopScalePlan off = plan_cop_scale(0);
    CHECK(!off.apply);
    const CopScalePlan steady = plan_cop_scale(1);
    CHECK(steady.apply);
    CHECK(steady.difficulty == 0.35f);
    CHECK(!steady.chase);
    CHECK(!steady.force_max);
    const CopScalePlan heavy = plan_cop_scale(2);
    CHECK(heavy.chase);
    CHECK(heavy.difficulty == 0.70f);
    CHECK(!heavy.response_flag);
    const CopScalePlan maxed = plan_cop_scale(3);
    CHECK(maxed.response_flag);
    CHECK(maxed.force_max);
    CHECK(maxed.difficulty == 1.0f);

    CHECK(std::string_view(speed_toast(1.0f)) == "Traffic speed 1.00x");
    CHECK(std::string_view(speed_toast(2.0f)) == "Traffic speed 2.00x");
    CHECK(std::string_view(wanted_toast(0)) == "Wanted floor off");
    CHECK(std::string_view(wanted_toast(3)) == "Wanted floor 3 stars");
    CHECK(std::string_view(cop_toast(2)) == "Cop response heavy");

    Runtime runtime;
    CHECK(!runtime.busy());
    CHECK(runtime.note(0x11u, 0x22u, TouchDriver));
    CHECK(runtime.busy());
    CHECK(!runtime.note(0u, 0u, TouchDriver));
    CHECK(runtime.note(0x11u, 0x22u, TouchCombat));
    CHECK((runtime.find(0x11u, 0x22u)->flags & TouchDriver) != 0u);
    CHECK((runtime.find(0x11u, 0x22u)->flags & TouchCombat) != 0u);
    runtime.clear_mask(TouchDriver);
    CHECK(!runtime.any_touch(TouchDriver));
    CHECK(runtime.any_touch(TouchCombat));
    runtime.reset();
    CHECK(!runtime.busy());

    CHECK(vise_menu::natives::hash::SET_DRIVER_AGGRESSIVENESS == 0x35EFB1C358CE09F7ULL);
    CHECK(vise_menu::natives::hash::SET_DRIVER_ABILITY == 0xFBD03A3C4E6A0057ULL);
    CHECK(vise_menu::natives::hash::SET_DRIVE_TASK_CRUISE_SPEED == 0x82CE26F7A3647B42ULL);
    CHECK(vise_menu::natives::hash::SET_DRIVE_TASK_DRIVING_STYLE == 0x827750982531E41CULL);
    CHECK(vise_menu::natives::hash::GET_WANTED_INCIDENT_FOR_PED == 0xC6083B9EAAA46238ULL);
    CHECK(vise_menu::natives::hash::SET_INCIDENT_DISPATCH_ENABLED == 0x37C62CA51CFFFBFFULL);
    CHECK(vise_menu::natives::hash::SET_USE_DISPATCH_RESPONSE == 0x83959D5574D7F0BEULL);
    CHECK(vise_menu::natives::hash::SET_WANTED_CHASE_ENABLED == 0x21BDB85D84375015ULL);
    CHECK(vise_menu::natives::hash::SET_WANTED_DISPATCH_RESPONSE_FLAG == 0xDE3A98CC00C0AD3DULL);
    CHECK(vise_menu::natives::hash::SET_WANTED_FORCE_MAX_RESPONSE == 0xD83248EA117A958CULL);
    CHECK(vise_menu::natives::hash::SET_WANTED_LEVEL_DIFFICULTY_FOR_PED == 0x6A7ECA88BD1256CEULL);
    CHECK(vise_menu::natives::hash::RESET_WANTED_LEVEL_DIFFICULTY == 0x7174F351F9D2EB0EULL);
    CHECK(vise_menu::natives::hash::SET_CREATE_RANDOM_COPS == 0xFDB2AC92EFD1974DULL);
}

#include "animal_controls_logic.hpp"
#include "menu_i18n.hpp"

#include <cmath>
#include <cstring>

namespace {

using vise_menu::animal_controls::AttackPhase;
using vise_menu::animal_controls::Classification;
using vise_menu::animal_controls::DriftAction;
using vise_menu::animal_controls::FlightPhase;
using vise_menu::animal_controls::Sense;
using vise_menu::animal_controls::Session;
using vise_menu::animal_controls::Size;
using vise_menu::animal_controls::Species;
using vise_menu::animal_controls::Vec3;
using vise_menu::animal_controls::classify_model_name;
using vise_menu::animal_controls::damage_of;
using vise_menu::animal_controls::evaluate;
using vise_menu::animal_controls::pounce_of;
using vise_menu::animal_controls::reach_of;
using vise_menu::MenuI18n;

bool close_to(float a, float b, float eps = 0.02f) {
    return std::fabs(a - b) <= eps;
}

bool same_session(const Session& a, const Session& b) {
    return std::memcmp(&a, &b, sizeof(Session)) == 0;
}

Sense busy_sense() {
    Sense sense{};
    sense.takeoff_edge = true;
    sense.land_edge = true;
    sense.attack_edge = true;
    sense.stick.forward = 1.0f;
    sense.stick.yaw = 1.0f;
    sense.stick.pitch = 1.0f;
    sense.stick.boost = true;
    sense.target_valid = true;
    sense.target_distance = 1.0f;
    sense.target_pos = {2.0f, 0.0f, 0.0f};
    sense.player_moving = true;
    sense.drift_input = true;
    sense.horizontal_speed = 6.0f;
    sense.pose.origin = {10.0f, 20.0f, 5.0f};
    sense.pose.heading = 0.4f;
    sense.pose.in_air = true;
    return sense;
}

void test_animal_controls_logic() {
    const Classification human = classify_model_name("player_story000_00");
    const Classification cop = classify_model_name("s_m_x_vc_policedispatch_00");
    const Classification bird = classify_model_name("crb_mockingbird_northern_m_00");
    const Classification chicken = classify_model_name("crb_chicken_leghorn_m_00");
    const Classification shark = classify_model_name("crf_shark_bull_m_00");
    const Classification whale = classify_model_name("crm_whale_orca_m_00");
    const Classification deer = classify_model_name("crm_deer_agh_m_00");
    const Classification dog = classify_model_name("crm_dog_boxer_m_00");
    const Classification gator = classify_model_name("crr_alligator_american_m_02");
    CHECK(human.species == Species::Human);
    CHECK(cop.species == Species::Human);
    CHECK(bird.species == Species::Bird && bird.can_fly && bird.size == Size::Small);
    CHECK(chicken.species == Species::Bird && !chicken.can_fly);
    CHECK(shark.species == Species::Aquatic && shark.size == Size::Large);
    CHECK(whale.species == Species::Aquatic && whale.size == Size::Large);
    CHECK(deer.species == Species::Quadruped && deer.size == Size::Medium && !deer.dog);
    CHECK(dog.species == Species::Quadruped && dog.dog);
    CHECK(gator.species == Species::Quadruped && gator.size == Size::Large);
    CHECK(reach_of(Size::Large) == 3.2f);
    CHECK(reach_of(Size::Medium) == 2.4f);
    CHECK(reach_of(Size::Small) == 1.4f);
    CHECK(close_to(pounce_of(Size::Medium), 5.9f));
    CHECK(damage_of(Size::Large) == 90);
    CHECK(damage_of(Size::Medium) == 45);
    CHECK(damage_of(Size::Small) == 10);

    // Human and a disabled toggle do no work and do not touch session state.
    {
        Session session{};
        session.flight.phase = FlightPhase::Flying;
        session.flight.phase_start = 4.0;
        session.flight.next_step = 8.0;
        session.attack.phase = AttackPhase::Bite;
        session.attack.until = 9.0;
        session.attack.pounce_frames = 2;
        session.drift.stage = 1;
        session.drift.last_input = 2.0;
        session.drift.stage_at = 3.0;
        const Session saved = session;
        const Sense sense = busy_sense();
        const auto as_human = evaluate(session, true, human, sense, 10.0);
        CHECK(!as_human.ran);
        CHECK(as_human.hint == nullptr);
        CHECK(!as_human.flight.issue);
        CHECK(!as_human.attack.charge);
        CHECK(as_human.drift.action == DriftAction::None);
        CHECK(same_session(session, saved));

        const auto disabled = evaluate(session, false, bird, sense, 10.0);
        CHECK(!disabled.ran);
        CHECK(disabled.hint == nullptr);
        CHECK(same_session(session, saved));

        const auto chicken_flightless = evaluate(session, false, chicken, sense, 10.0);
        CHECK(!chicken_flightless.ran);
        CHECK(same_session(session, saved));
    }

    // Takeoff, glide, boost, pitch, yaw, ground clamp, and a smooth landing.
    {
        Session session{};
        Sense sense{};
        sense.pose.origin = {10.0f, 20.0f, 5.0f};
        sense.pose.heading = 0.0f;
        sense.takeoff_edge = true;
        const auto takeoff = evaluate(session, true, bird, sense, 1.0);
        CHECK(takeoff.ran);
        CHECK(takeoff.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Takeoff);
        CHECK(close_to(takeoff.flight.speed, 2.0f));
        CHECK(close_to(takeoff.flight.target.x, 10.0f));
        CHECK(close_to(takeoff.flight.target.y, 28.0f));
        CHECK(close_to(takeoff.flight.target.z, 17.0f));
        CHECK(std::strcmp(takeoff.hint, "Bird flight: W forward, A/D turn, Space/Ctrl pitch, Shift boost, X land") == 0);

        sense.takeoff_edge = false;
        const auto throttled = evaluate(session, true, bird, sense, 1.1);
        CHECK(throttled.ran);
        CHECK(!throttled.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Takeoff);

        sense.pose.in_air = false;
        const auto still_climbing = evaluate(session, true, bird, sense, 1.5);
        CHECK(still_climbing.flight.issue);
        CHECK(!still_climbing.flight.failed_takeoff);
        CHECK(session.flight.phase == FlightPhase::Takeoff);

        const auto failed = evaluate(session, true, bird, sense, 2.55);
        CHECK(failed.flight.failed_takeoff);
        CHECK(failed.flight.clear_tasks);
        CHECK(!failed.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Grounded);

        sense.takeoff_edge = true;
        const auto again = evaluate(session, true, bird, sense, 3.0);
        CHECK(again.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Takeoff);
        sense.takeoff_edge = false;
        sense.pose.in_air = true;
        sense.stick.forward = 1.0f;
        sense.pose.cam_yaw = 0.0f;
        sense.pose.cam_pitch = 0.0f;
        const auto glide = evaluate(session, true, bird, sense, 3.3);
        CHECK(glide.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Flying);
        CHECK(close_to(glide.flight.speed, 2.0f));
        CHECK(close_to(glide.flight.target.x, 10.0f));
        CHECK(close_to(glide.flight.target.y, 50.0f));
        CHECK(close_to(glide.flight.target.z, 5.0f));

        sense.stick.forward = 4.0f;
        sense.stick.boost = true;
        const auto boost = evaluate(session, true, bird, sense, 3.6);
        CHECK(close_to(boost.flight.speed, 3.0f));
        CHECK(boost.flight.speed <= 3.0f);
        CHECK(close_to(boost.flight.target.y, 20.0f + 37.5f));
        CHECK(boost.flight.target.z >= 5.0f - 0.05f);

        sense.stick.forward = 1.0f;
        sense.stick.boost = false;
        sense.stick.pitch = 1.0f;
        const auto pitched = evaluate(session, true, bird, sense, 3.9);
        const float pitch = 0.45f;
        const float expect_z = 5.0f + std::sin(pitch) * 30.0f + 10.0f;
        CHECK(close_to(pitched.flight.target.z, expect_z, 0.05f));
        CHECK(pitched.flight.target.z <= expect_z + 0.05f);

        sense.stick.pitch = -2.0f;
        sense.pose.ground_known = true;
        sense.pose.ground_z = 40.0f;
        const auto clamped = evaluate(session, true, bird, sense, 4.2);
        CHECK(clamped.flight.target.z >= 42.0f - 0.001f);

        sense.pose.ground_known = false;
        sense.stick.pitch = 0.0f;
        sense.stick.yaw = 1.0f;
        sense.stick.forward = 1.0f;
        const auto yawed = evaluate(session, true, bird, sense, 4.5);
        const float yaw = 0.65f;
        CHECK(close_to(yawed.flight.target.x, 10.0f - std::sin(yaw) * 30.0f, 0.05f));
        CHECK(close_to(yawed.flight.target.y, 20.0f + std::cos(yaw) * 30.0f, 0.05f));

        sense.stick = {};
        sense.land_edge = true;
        sense.pose.in_air = true;
        sense.pose.origin.z = 15.0f;
        sense.pose.cam_yaw = 0.0f;
        sense.pose.ground_known = true;
        sense.pose.ground_z = 4.0f;
        const auto land = evaluate(session, true, bird, sense, 4.5);
        CHECK(session.flight.phase == FlightPhase::Landing);
        CHECK(land.flight.issue);
        CHECK(close_to(land.flight.speed, 1.0f));
        CHECK(land.flight.target.z < 15.0f);
        CHECK(land.flight.target.z >= 4.35f - 0.001f);
        const float sink = std::clamp((15.0f - 4.0f) * 0.45f, 1.2f, 8.0f);
        CHECK(close_to(land.flight.target.z, 15.0f - sink, 0.05f));

        sense.land_edge = false;
        sense.pose.in_air = false;
        const auto landed = evaluate(session, true, bird, sense, 4.8);
        CHECK(landed.flight.clear_tasks);
        CHECK(!landed.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Grounded);
        CHECK(std::strcmp(landed.hint, "Animal controls: R attack, Space jump") == 0);
    }

    // A flightless bird ignores takeoff and stays grounded.
    {
        Session session{};
        Sense sense = busy_sense();
        sense.pose.in_air = false;
        const auto order = evaluate(session, true, chicken, sense, 1.0);
        CHECK(order.ran);
        CHECK(!order.flight.issue);
        CHECK(session.flight.phase == FlightPhase::Grounded);
    }

    // Attack pounce, bite, cooldown, and the lockout that rejects a second press.
    {
        Session session{};
        Sense sense{};
        sense.pose.origin = {0.0f, 0.0f, 0.0f};
        sense.target_valid = true;
        sense.target_pos = {0.0f, 5.0f, 0.0f};
        sense.target_distance = 5.0f;
        sense.attack_edge = true;
        const auto pounce = evaluate(session, true, deer, sense, 10.0);
        CHECK(pounce.attack.velocity);
        CHECK(pounce.attack.face);
        CHECK(!pounce.attack.charge);
        CHECK(session.attack.phase == AttackPhase::Pounce);
        CHECK(session.attack.pounce_frames == 2);
        const float travel = (5.0f - 2.4f * 0.6f) / 0.6f;
        CHECK(close_to(session.attack.pounce_speed, travel, 0.05f));
        CHECK(session.attack.pounce_speed >= 3.0f && session.attack.pounce_speed <= 13.0f);
        CHECK(close_to(pounce.attack.vz, 3.0f));

        sense.attack_edge = true;
        const auto ignored = evaluate(session, true, deer, sense, 10.05);
        CHECK(session.attack.phase == AttackPhase::Pounce);
        CHECK(session.attack.pounce_frames == 1);
        CHECK(!ignored.attack.charge);
        (void)evaluate(session, true, deer, sense, 10.10);
        CHECK(session.attack.pounce_frames == 0);

        sense.target_distance = 2.0f;
        const auto bite = evaluate(session, true, deer, sense, 10.20);
        CHECK(bite.attack.charge);
        CHECK(bite.attack.apply_damage);
        CHECK(bite.attack.damage == 45);
        CHECK(session.attack.phase == AttackPhase::Bite);

        sense.player_moving = false;
        sense.moved_since_bite = 0.2f;
        const auto held = evaluate(session, true, deer, sense, 10.50);
        CHECK(session.attack.phase == AttackPhase::Bite);
        CHECK(!held.attack.clear_tasks);

        sense.moved_since_bite = 1.4f;
        const auto chased = evaluate(session, true, deer, sense, 10.55);
        CHECK(chased.attack.clear_tasks);
        CHECK(session.attack.phase == AttackPhase::Cooldown);

        sense.attack_edge = true;
        sense.moved_since_bite = 0.0f;
        sense.target_distance = 1.0f;
        const auto locked = evaluate(session, true, deer, sense, 10.70);
        CHECK(!locked.attack.charge);
        CHECK(!locked.attack.velocity);
        CHECK(session.attack.phase == AttackPhase::Cooldown);

        const auto idle = evaluate(session, true, deer, sense, 11.10);
        CHECK(session.attack.phase == AttackPhase::Idle);
        CHECK(!idle.attack.charge);

        sense.target_distance = 1.0f;
        const auto close = evaluate(session, true, deer, sense, 11.20);
        CHECK(close.attack.charge);
        CHECK(close.attack.apply_damage);
        CHECK(close.attack.damage == 45);
        CHECK(session.attack.phase == AttackPhase::Bite);

        sense.player_moving = false;
        sense.target_valid = true;
        const auto cooled = evaluate(session, true, deer, sense, 11.20 + 0.70);
        CHECK(session.attack.phase == AttackPhase::Cooldown);
        CHECK(cooled.attack.clear_tasks);

        // No target: a snap, and the attack stays idle so it can be tried again.
        Session snap_session{};
        sense.target_valid = false;
        sense.attack_edge = true;
        const auto snap = evaluate(snap_session, true, gator, sense, 1.0);
        CHECK(snap.attack.snap);
        CHECK(!snap.attack.charge);
        CHECK(snap_session.attack.phase == AttackPhase::Idle);
        CHECK(snap.attack.damage == 0);

        // Large pounce speed is clamped at 13 m/s.
        Session distant{};
        sense.target_valid = true;
        sense.target_distance = 40.0f;
        const auto capped = evaluate(distant, true, gator, sense, 2.0);
        CHECK(capped.attack.velocity);
        CHECK(close_to(distant.attack.pounce_speed, 13.0f));
        CHECK(capped.attack.damage == 0);
    }

    // Drift: tasks clear, then clear immediately. Swimming aquatics skip the hard clear.
    {
        Session session{};
        Sense sense{};
        sense.horizontal_speed = 2.0f;
        sense.in_water = true;
        const auto first = evaluate(session, true, deer, sense, 0.7);
        CHECK(first.drift.action == DriftAction::ClearTasks);
        CHECK(session.drift.stage == 1);
        const auto second = evaluate(session, true, deer, sense, 1.4);
        CHECK(second.drift.action == DriftAction::ClearImmediate);
        CHECK(session.drift.stage == 2);

        sense.drift_input = true;
        const auto held = evaluate(session, true, deer, sense, 2.0);
        CHECK(held.drift.action == DriftAction::None);
        CHECK(session.drift.stage == 0);

        Session swimmer{};
        sense.drift_input = false;
        sense.swimming = true;
        const auto swim_clear = evaluate(swimmer, true, shark, sense, 0.7);
        CHECK(swim_clear.drift.action == DriftAction::ClearTasks);
        const auto swim_hold = evaluate(swimmer, true, shark, sense, 1.4);
        CHECK(swim_hold.drift.action == DriftAction::None);
        CHECK(swimmer.drift.stage == 1);
        CHECK(std::strcmp(swim_hold.hint, "Animal controls: R attack, Space jump") == 0);

        sense.swimming = false;
        sense.in_water = false;
        Session dry{};
        const auto dry_hint = evaluate(dry, true, shark, sense, 0.1);
        CHECK(std::strcmp(dry_hint.hint, "This animal needs water") == 0);
    }

    MenuI18n i18n;
    CHECK(i18n.set_language("zh-CN"));
    CHECK(i18n.translate("Animal Controls") == "动物控制");
    CHECK(i18n.translate("Trigger Animal Attack") == "发动动物攻击");
    CHECK(i18n.translate("ANIMAL CONTROLS") == "动物控制");
    CHECK(i18n.translate("Bird flight: W forward, A/D turn, Space/Ctrl pitch, Shift boost, X land") !=
          "Bird flight: W forward, A/D turn, Space/Ctrl pitch, Shift boost, X land");
    CHECK(i18n.translate("This animal needs water") == "这种动物需要待在水里");
}

void test_npc_spawner_zh_cn_i18n() {
    using namespace vise_menu;
    MenuI18n i18n;
    CHECK(i18n.set_language("zh-CN"));
    CHECK(i18n.translate("NPC Spawner") == "NPC 生成器");
    CHECK(i18n.translate("NPC SPAWNER") == "NPC 生成器");
    CHECK(i18n.translate("Spawn Quick Picks") == "快速生成选项");
    CHECK(i18n.translate("Search All NPCs") == "搜索所有 NPC");
    CHECK(i18n.translate("Browse Categories") == "浏览类别");
    CHECK(i18n.translate("Custom NPC (Name / 0xHash)") == "自定义 NPC（名称 / 0xHash）");
    CHECK(i18n.translate("Spawned NPCs") == "已生成的 NPC");
    CHECK(i18n.translate("SPAWNED NPCS") == "已生成的 NPC");
    CHECK(i18n.translate("TRACKED NPCS (3)") == "已追踪的 NPC (3)");
    CHECK(i18n.translate("NPC SPAWNER QUICK PICKS (12)") == "NPC 生成器快速选择 (12)");
    CHECK(i18n.translate("SPAWN ALL NPCS (2530)") == "生成所有 NPC (2530)");
    CHECK(i18n.translate("Police NPCS (42)  [/ SEARCH]").find("NPC (42)  [/ 搜索]") != std::string::npos);
    CHECK(i18n.translate("Enter to spawn 'Cop' as an NPC [0x123456789ABCDEF0].") ==
          "回车生成 NPC：Cop [0x123456789ABCDEF0]。");
    CHECK(i18n.translate("crr_alligator_american_m_00 | Enter to spawn 'American Alligator 1' as an NPC [0xD824844D21A18524].")
              .find("生成为 NPC [0xD824844D21A18524]。") != std::string::npos);
    CHECK(i18n.translate("Verified model 'a_c_gator_01' [0x1111222233334444] - Enter to spawn NPC.") ==
          "已验证模型 'a_c_gator_01' [0x1111222233334444] - 回车生成 NPC。");
    CHECK(i18n.translate("Animals | Enter to spawn NPC [0x1111222233334444].").find("回车生成 NPC [0x1111222233334444]。") !=
          std::string::npos);
    CHECK(i18n.translate("Browse & search 15 Police models to spawn as NPCs.").find("15 个") != std::string::npos);
    CHECK(i18n.translate("Type to filter Police NPC models.").find("NPC 模型。") != std::string::npos);
}

void test_zh_cn_override_prefix_precedence_and_v101_i18n() {
    using namespace vise_menu;

    ScopedTempDir tmp("i18n_zh_v101");
    {
        std::ofstream zh(tmp.path / "zh-CN.json", std::ios::binary);
        zh << R"json({
            "BODYGUARDS": "护卫",
            "Active": "活跃",
            "Spawned ": "已生成：",
            "Spawning ": "正在生成：",
            "Remove ": "卸载 ",
            "Enter a vehicle model name or 0x... hash64": "旧模型输入提示",
            "Sit in a vehicle first": "自定义坐车提示"
        })json";
        std::ofstream tr(tmp.path / "tr.json", std::ios::binary);
        tr << R"json({"Active":"Etkin"})json";
        std::ofstream zhtw(tmp.path / "zh-TW.json", std::ios::binary);
        zhtw << R"json({"Active":"啟用"})json";
    }

    MenuI18n ov_i18n(tmp.path);
    CHECK(ov_i18n.set_language("zh-CN"));
    // Exact external override still has highest priority.
    CHECK(ov_i18n.translate("Sit in a vehicle first") == "自定义坐车提示");
    // Built-in exact & structured dynamic templates beat external fuzzy prefix splits.
    CHECK(ov_i18n.translate("Spawned NPC changed; select it again") == "已生成的 NPC 列表已变化，请重新选择");
    CHECK(ov_i18n.translate("Spawning NPC: Cop...") == "正在生成 NPC：Cop...");
    CHECK(ov_i18n.translate("Spawned NPC: Cop (tracked: 2)") == "已生成 NPC：Cop（已追踪：2）");
    CHECK(ov_i18n.translate("Enter a vehicle model name or 0x... hash64 (optional :0xPresetHash)") ==
          "请输入载具模型名或以 0x 开头的 64 位哈希（可选 :0x预设哈希）");
    CHECK(ov_i18n.translate("Remove All Key Bindings") == "清除全部按键绑定");
    // Legitimate external zh-CN.json prefix overrides remain intact.
    CHECK(ov_i18n.translate("BODYGUARDS (12)") == "护卫 (12)");
    CHECK(ov_i18n.translate("Active: 3 mods") == "活跃：3 mods");
    // Non-zh-CN languages (en and community packs) keep exact existing behavior.
    CHECK(ov_i18n.translate_in("en", "Spawned NPC changed; select it again") == "Spawned NPC changed; select it again");
    CHECK(ov_i18n.translate_in("tr", "Active: 3 mods") == "Etkin: 3 mods");
    CHECK(ov_i18n.translate_in("zh-TW", "Active: 3 mods") == "啟用：3 mods");

    // Built-in v1.0.1 coverage without external overrides.
    MenuI18n i18n(tmp.path / "empty_locales");
    CHECK(i18n.set_language("zh-CN"));
    const std::string corpus = i18n.collect_active_utf8_corpus();
    const auto check_zh = [&](std::string_view key, std::string_view expected) {
        const std::string got = i18n.translate(key);
        if (got != expected) {
            std::fprintf(stderr, "check_zh mismatch: key='%.*s' got='%s' expected='%.*s'\n",
                         int(key.size()), key.data(), got.c_str(), int(expected.size()), expected.data());
        }
        CHECK(got == expected);
        // Every non-ASCII codepoint emitted by translation must be in the active glyph corpus.
        std::size_t pos = 0u;
        while (pos < got.size()) {
            const std::size_t start = pos;
            std::uint32_t cp = 0u;
            CHECK(decode_utf8_codepoint(got, pos, cp));
            if (cp >= 0x80u) {
                CHECK(corpus.find(got.substr(start, pos - start)) != std::string::npos);
            }
        }
    };

    check_zh("Remove All Key Bindings", "清除全部按键绑定");
    check_zh("Removes every row key binding. Press twice within 3 seconds to confirm.",
             "移除所有菜单项的按键绑定。请在 3 秒内连按两次以确认。");
    check_zh("Press again to remove all key bindings", "再按一次以清除全部按键绑定");
    check_zh("All key bindings removed", "已清除全部按键绑定");
    check_zh("Enter a non-zero 32-bit preset hash (e.g. 0x1AF8E89A)", "请输入非零 32 位预设哈希（例如 0x1AF8E89A）");
    check_zh("Sit in a vehicle first", "请先坐进一辆载具");
    check_zh("Enter a 32-bit 0xPresetHash (e.g. 0x1AF8E89A)", "请输入 32 位 0x 预设哈希（例如 0x1AF8E89A）");
    check_zh("No runtime vehicle presets found (game catalog not loaded yet)", "未找到运行时载具预设（游戏目录尚未加载）");
    check_zh("UNLISTED", "未收录");
    check_zh("Applied preset: 0x1AF8E89A", "已应用预设：0x1AF8E89A");
    check_zh("Preset rejected on this vehicle: 0x1AF8E89A", "当前载具不接受此预设：0x1AF8E89A");
    check_zh("No runtime presets returned for Caracara 4x4", "未找到该载具的运行时预设：Caracara 4x4");
    check_zh("Found 5 preset(s) for Caracara 4x4 (2 unlisted / standout)",
             "为 Caracara 4x4 找到 5 个预设（2 个未收录 / 特色）");
    check_zh("Found 12 live preset(s) (4 unlisted / standout)",
             "找到 12 个实时预设（4 个未收录 / 特色）");
    check_zh("Runtime Preset 0xCAFEBABE", "运行时预设 0xCAFEBABE");
    check_zh("caracara4x4:0xCAFEBABE | Make item 0x13579BDF | Unlisted preset for current vehicle; apply now or use in Spawn by Name / 0xHash.",
             "caracara4x4:0xCAFEBABE · 部件项 0x13579BDF · 当前载具的未收录预设；立即应用或用于“按模型名或哈希生成”。");
    check_zh("0xCAFEBABE | Make item 0x13579BDF | Unlisted runtime preset; apply to your current vehicle.",
             "0xCAFEBABE · 部件项 0x13579BDF · 未收录运行时预设；应用到当前载具。");
    check_zh("Refused: cannot modify player ped", "已拒绝：无法修改玩家角色");
    check_zh("Refused: cannot modify preserved protagonist", "已拒绝：无法修改保留的原主角");
    check_zh("Refused: cannot modify story partner", "已拒绝：无法修改剧情同伴");
    check_zh("Invalid NPC handle", "无效的 NPC 句柄");
    check_zh("Wait for this NPC's outfit request to finish", "请等待此 NPC 的服装请求完成");
    check_zh("NPC no longer exists", "该 NPC 已不存在");
    check_zh("NPC deletion failed; NPC remains tracked", "删除 NPC 失败，该 NPC 仍在追踪列表中");
    check_zh("Wait for the NPC outfit request to finish before deleting all", "请等待 NPC 服装请求完成后再全部删除");
    check_zh("Wait for the NPC spawn to finish before deleting all", "请等待 NPC 生成完成后再全部删除");
    check_zh("Deleted 3 spawned NPC(s)", "已删除 3 个已生成的 NPC");
    check_zh("Deleted 2 spawned NPC(s); failed to delete 1 NPC(s)", "已删除 2 个已生成的 NPC；1 个删除失败");
    check_zh("NPC spawn already in progress", "正在生成 NPC，请稍候");
    check_zh("NPC spawn timed out: Cop", "NPC 生成超时：Cop");
    check_zh("NPC spawner unavailable (unknown)", "NPC 生成器不可用（未知原因）");
    check_zh("Engine refused NPC spawn: Cop", "引擎拒绝生成 NPC：Cop");
    check_zh("NPC spawn failed: Cop", "NPC 生成失败：Cop");
    CHECK(i18n.translate("Remove Scarf") == "移除 Scarf");
    check_zh("NPC outfit removal failed: Hat", "NPC 服装移除失败：帽子");
    check_zh("NPC outfit stripped: Hat", "已移除 NPC 服装：帽子");
    check_zh("NPC outfit removal queued: Hat", "已排队移除 NPC 服装：帽子");
    check_zh("NPC outfit request not armed: Hat", "NPC 服装移除请求未就绪：帽子");
    check_zh("No matching outfit items found: Hat", "未找到匹配的服装物品：帽子");
    check_zh("Stopped NPC animation", "已停止 NPC 动画");
    check_zh("NPC animation canceled: target no longer exists", "NPC 动画已取消：目标已不存在");
    check_zh("NPC Anim: Dance", "NPC 动画：Dance");
    check_zh("Anim dict not found: 0x12345678", "未找到动画字典：0x12345678");
    check_zh("Streaming NPC anim dict 0x12345678...", "正在加载 NPC 动画字典：0x12345678...");
    check_zh("Playing NPC anim: clip_a", "正在播放 NPC 动画：clip_a");
    check_zh("Timed out loading NPC anim dict 0x12345678", "加载 NPC 动画字典超时：0x12345678");
    check_zh("NPC anim did not start: clip_a", "NPC 动画未能播放：clip_a");
    check_zh("1 dict", "1 个字典");
    check_zh("4 dicts", "4 个字典");
    check_zh("Play on this NPC | Key: anim_key", "在此 NPC 上播放 · 动作标识：anim_key");
    check_zh("No parsed clips. Dict hash 0x12345678 strIdx 9", "未解析到动作片段。字典哈希 0x12345678 · 流索引 9");
    check_zh("3 clip(s). Dict hash 0x12345678", "3 个动作片段。字典哈希 0x12345678");
    check_zh("Play on this NPC. Clip hash 0xABCD1234  duration 1.5s", "在此 NPC 上播放。片段哈希 0xABCD1234 · 时长 1.5 秒");
    check_zh("Streamed packs refreshed: 2 clip dictionaries", "已刷新流式动作包：2 个动作片段字典");
    check_zh("Quitting game...", "正在退出游戏...");
    check_zh("Game pause unavailable", "游戏暂停不可用");
    check_zh("Could not resume game yet. Retrying.", "暂无法恢复游戏，正在重试。");

    // v1.1.0+ UI, Safe Guard, Story Flow, garage/prop set, Luau manager, and spawn toasts.
    check_zh("Lock Game Input", "锁定游戏输入");
    check_zh("Block gameplay controls while the trainer is open. Turn off to move while browsing.",
             "打开修改器时屏蔽游戏操作。关闭此项可在浏览菜单时移动。");
    check_zh("Safe Guard: Script entry payload size mismatch. The bytes do not fit the program type.",
             "安全防护：脚本入口参数载荷大小不匹配，字节长度与程序类型不符。");
    check_zh("Safe Guard: Script entry type is not a single plain launch argument.",
             "安全防护：脚本入口参数类型不是单一普通启动参数。");
    check_zh("Blocked: Wait 12s for streaming teardown cooldown (prevents back-to-back mission restart crash).",
             "已拦截：请等待 12 秒流式卸载冷却（防止连续重启任务导致崩溃）。");
    check_zh("RUNNING (3)", "运行中 (3)");
    check_zh("PAUSED (0)", "已暂停 (0)");
    check_zh("ACTIVE NODE 0x12345678", "活跃节点 0x12345678");
    check_zh("No Active Story Nodes", "暂无活跃剧情节点");
    check_zh("ACTIVE | PASS", "活跃 · 跳过");
    check_zh("Press again within 3s to skip/pass Flow node 0x12345678 (code 0)",
             "3 秒内再按一次以跳过剧情节点：Flow node 0x12345678（代码 0）");
    check_zh("Story Flow completed for 0x12345678", "剧情流程已完成：0x12345678");
    check_zh("Story Flow pass failed for 0x12345678", "剧情节点跳过失败：0x12345678");
    check_zh("Skipping missions can skip side-task setup. Skipping Meet the Heders can break Send money to Lorena and the Halifax quest. Advances the story to this node. Use a separate save slot. This node can start on its own.",
             "跳过任务可能会跳过支线前置；跳过“Meet the Heders”可能影响给 Lorena 转账与 Halifax 任务。此操作会将剧情推进到此节点，请使用独立存档位，该节点可自动开始。");
    check_zh("Skipping Meet the Heders can leave Lorena's BuckMe payee missing and block the Halifax quest. If the car is stuck in the moving truck, try pumping LT to reverse out. Advances the story to this node. Use a separate save slot. Follow the game's mission prompt.",
             "跳过“Meet the Heders”可能导致 Lorena 的 BuckMe 收款人缺失并卡住 Halifax 任务。若车辆卡在搬家卡车内，可尝试点按 LT 倒车脱困。此操作会将剧情推进到此节点，请使用独立存档位并按游戏提示继续。");
    check_zh("Skipping Meet the Heders can leave Lorena's BuckMe payee missing and block the Halifax quest. If the car is stuck in the moving truck, try pumping LT to reverse out. Marks this node complete. Press twice within 3 seconds to confirm. Requires free roam. Use a separate save slot.",
             "跳过“Meet the Heders”可能导致 Lorena 的 BuckMe 收款人缺失并卡住 Halifax 任务。若车辆卡在搬家货车内，可尝试点按 LT 倒车脱困。将该节点标记为完成。3 秒内按两次确认，需处于自由探索状态，请使用独立存档位。");
    check_zh("Spawned bodyguard: John", "已生成保镖：John");
    check_zh("Could not save vehicle. Check the name, space, and save file.",
             "无法保存载具。请检查名称、空间与存档文件。");
    check_zh("Could not delete prop set", "无法删除物体方案");
    check_zh("Active script limit reached (64) - disable one first",
             "已达运行脚本数量上限 (64)，请先禁用一个");
    check_zh("Example exceeds 256 KB Luau script limit",
             "示例脚本超过 256 KB 的 Luau 脚本大小限制");
    check_zh("Vehicle spawn timed out (timeout)", "载具生成超时（timeout）");
    check_zh("Vehicle spawn timed out (loading model): Vapid Caracara 4x4",
             "载具生成超时（正在加载模型）：卡拉卡拉四驱车");
    check_zh("Vehicle spawn timed out (waiting for vehicle creation): Progen Emerus",
             "载具生成超时（等待创建载具）：艾梅鲁斯");
    check_zh("Vehicle spawn timed out (waiting for script context): Pegassi Tempesta",
             "载具生成超时（等待脚本上下文）：风暴");
    check_zh("Vehicle spawn cancelled: wrong vehicle model", "载具生成已取消：载具模型不匹配");
    check_zh("When: Always", "生效条件：始终生效");
    check_zh("When: On foot only", "生效条件：仅步行");
    check_zh("When: In a vehicle only", "生效条件：仅在载具中");
    {
        const auto repo_locales = std::filesystem::path(__FILE__).parent_path().parent_path() / "locales";
        if (std::filesystem::exists(repo_locales / "zh-CN.json")) {
            MenuI18n repo_i18n(repo_locales);
            CHECK(repo_i18n.set_language("zh-CN"));
            CHECK(repo_i18n.translate("When: Always") == "生效条件：始终生效");
            CHECK(repo_i18n.translate("wardrobe.label.Ferruccio Tucci Blouse (Black, White & Gold)") ==
                  "费鲁乔·图齐衬衫（黑色、白色&金色）");
            CHECK(repo_i18n.translate("wardrobe.label.Classic Tennis Shoes (Black Gator & White)") ==
                  "经典网球鞋（黑色鳄鱼纹&白色）");
        }
    }
    check_zh("Applied toggles for loadout 'Cruise' (offline)", "已应用配置开关“Cruise”（离线模式）");
    check_zh("FAVORITES (4)", "收藏 (4)");
    check_zh("ALL STORY MISSIONS (35)", "全部主线任务 (35)");

    // v1.2.0 garage factory preset, clone, and restore-verification UI/toasts.
    check_zh("Factory Preset", "出厂预设");
    check_zh("No factory preset", "不使用出厂预设");
    check_zh("Parts only", "仅部件");
    check_zh("Vehicle data not ready. Try again in a moment.", "载具数据尚未就绪，请稍后再试。");
    check_zh("Unverified preset. Restoring saved parts only.", "预设未经验证，仅恢复已保存的部件。");
    check_zh("Could not update garage entry", "无法更新车库条目");
    check_zh("Garage copy cancelled: wrong vehicle model", "车库复制已取消：载具模型不匹配");
    check_zh("Garage copy cancelled: tracker still present", "车库复制已取消：追踪器仍存在");
    check_zh("Garage copy cancelled: could not verify installed parts", "车库复制已取消：无法校验已安装部件");
    check_zh("Read: 0xD6B5257B | Devil's Rope Gauntlet", "读取：0xD6B5257B · 恶魔之绳铁腕");
    check_zh("Preset: 0x12345678", "预设：0x12345678");
    check_zh("Saved vehicle: MyCar | Parts only", "已保存载具：MyCar · 仅部件");
    check_zh("Saved vehicle: MyCar | Read: 0xD6B5257B | Devil's Rope Gauntlet",
             "已保存载具：MyCar · 读取：0xD6B5257B · 恶魔之绳铁腕");
    check_zh("gauntlet4 | Parts only", "gauntlet4 · 仅部件");
    check_zh("gauntlet4 | Preset: 0xD6B5257B | Devil's Rope Gauntlet",
             "gauntlet4 · 预设：0xD6B5257B · 恶魔之绳铁腕");
    check_zh("emerus | Choose stock or factory preset. Left/Right, F7, or Gamepad X stars/unstars.",
             "emerus · 选择基础车型或原厂预设。左右键、F7 或手柄 X 键可切换收藏。");
    check_zh("gauntlet4:0xD6B5257B | Spawn 'gauntlet4' with its preset. Left/Right, F7, or Gamepad X stars/unstars.",
             "gauntlet4:0xD6B5257B · 按预设生成 gauntlet4。左右键、F7 或手柄 X 键可切换收藏。");
    check_zh("BASE MODEL", "基础车型预览");
    check_zh("Devil's Rope Gauntlet", "恶魔之绳铁腕");
    check_zh("Alpha Bison", "头领野牛");
    check_zh("Enforcer Coquette", "执法者科奎特");
    check_zh("Valiant Tempesta", "英勇风暴");
    check_zh("FACTORY PRESET | MyCar", "出厂预设 · MyCar");
    check_zh("[Saved] No factory preset", "[已保存] 不使用出厂预设");
    check_zh("[Saved] Captured 0x12345678", "[已保存] 已捕获 0x12345678");
    check_zh("Captured 0x12345678", "已捕获 0x12345678");
    check_zh("Updated factory preset: MyCar", "已更新出厂预设：MyCar");
    check_zh("Spawned & entered Progen Emerus (missing: 2, extra: 1)",
             "已生成并进入：艾梅鲁斯（缺失：2，多余：1）");
    check_zh("Spawned MyCar (preset or kit not confirmed)", "已生成：MyCar（预设或套件未确认）");
    check_zh("Spawned & entered MyCar (check plate or stance)", "已生成并进入：MyCar（请检查车牌或姿态）");
}

} // namespace

int main() {
    test_scarlett_image_cache();
    test_core_attribute_writes_and_restore();
    {
        ScopedTempDir fixture("addon_profiles");
        const auto old = fixture.path / "VehicleSDKStudio";
        const auto active = fixture.path / "VehicleForge";
        std::filesystem::create_directories(old);
        std::filesystem::create_directories(active);
        std::ofstream(old / "addons.tsv") << "legacy";
        CHECK(forge_index::open(fixture.path).get() == 'l');
        std::ofstream(active / "addons.tsv") << "forge_kestrel";
        CHECK(forge_index::open(fixture.path).get() == 'f');
        std::ofstream(active / "addons.tsv", std::ios::trunc).close();
        CHECK(forge_index::open(fixture.path).get() == EOF);
        CHECK(!forge_index::open(fixture.path / "other").is_open());
    }
    test_forge_addon_index();
    test_vehicle_spawn_timing();
    test_vehicle_spawn_task_arguments();
    test_vehicle_hazard_reassert_timer();
    test_float_step_decimals();
    test_input_nav();
    test_kbd_nav_poller_text_input_and_repeat();
    test_menu_settings();
    test_cash_adjustments();
    test_cash_amount_logic();
    test_fast_run_reset_settings();
    test_vehicle_favorites();
    test_luau_script_manager();
    test_leonida_landmarks();
    test_vehicle_catalog();
    test_explosion_catalog();
    test_clock_pause_route();
    test_ped_lock_key_packing();
    test_first_person_controller();
    test_loadout_presets();
    test_saved_locations();
    test_object_ped_catalog();
    test_wardrobe_and_ped_catalog_data();
    test_wardrobe_logic();
    test_wardrobe_random_planner();
    test_carry_smoothing_and_sanitization();
    test_replaced_ped_action();
    test_script_task_token_cache();
    test_fuzzer_ub_and_control_char_regressions();
    test_world_poi_and_scenario_catalogs_portable();
    test_plugin_menu_registry();
    test_plugin_menu_value_items();
    test_plugin_menu_item_updates();
    test_hardening_regressions();
    test_plugin_menu_json_bridge_hardening();
    test_vehicle_handling_and_stance();
    test_menu_i18n_and_settings_language();
    test_menu_i18n_file_size_limit();
    test_menu_i18n_review_regressions();
    test_menu_i18n_prefix_fallback();
    test_upper_latin();
    test_community_locale_packs();
    test_freecam_photo_math();
    test_perf_profiler_rolling_stats();
    test_sdl3_gamepad_and_playstation_logic();
    test_sony_hid_reports();
    test_title_tls_decode();
    test_criminal_record_logic();
    test_criminal_profile();
    test_relationship_logic();
    test_row_key_bindings_portable();
    test_startup_toggles_portable();
    test_menu_banner_geometry_and_theme_colors();
    test_menu_chrome_studio();
    test_vehicle_tracker_strip_logic();
    test_tick_poll_guards();
    test_pause_quit_logic();
    test_auto_drive_and_movement_logic();
    test_world_chaos_logic();
    test_animal_controls_logic();
    test_npc_spawner_zh_cn_i18n();
    test_zh_cn_override_prefix_precedence_and_v101_i18n();

    if (g_failures != 0) {
        std::fprintf(stderr, "vise_menu_portable_tests: %d failure(s)\n", g_failures);
        return EXIT_FAILURE;
    }
    std::printf("vise_menu_portable_tests: PASS\n");
    return EXIT_SUCCESS;
}
