#include "../src/hover_preview.hpp"
#include "../src/factory_versions.hpp"
#include "../src/menu_settings.hpp"
#include "../src/trainer.hpp"
#include "../src/vehicle_catalog.hpp"
#include "../src/weapon_catalog.hpp"

#include <algorithm>
#include <bit>
#include <cmath>
#include <cstdio>
#include <initializer_list>
#include <limits>
#include <numbers>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace {

using namespace vise_menu;

int failures = 0;

#define CHECK(expr) do { if (!(expr)) { \
    std::fprintf(stderr, "FAIL [%s:%d]: %s\n", __FILE__, __LINE__, #expr); ++failures; \
} } while (false)

constexpr vise::NativeHandle kPed{10u, 20u};
constexpr vise::NativeHandle kOtherPed{11u, 21u};
constexpr vise::NativeHandle kGhost{30u, 40u};
constexpr uint32_t kHair = 0xDEABu;
constexpr uint32_t kClothing = 0x1234u;
constexpr uint32_t kOriginalAppearance = 7u;
constexpr HoverPreviewSelection kVehicle{{HoverPreviewKind::Vehicle, 0x12345678u}, 1u, 3};
constexpr HoverPreviewSelection kWeapon{{HoverPreviewKind::Weapon, kCoilShocker}, 2u, 3};
constexpr HoverPreviewSelection kHairRow{{HoverPreviewKind::Wardrobe, kHair}, 3u, 1};
constexpr HoverPreviewSelection kClothingRow{{HoverPreviewKind::Wardrobe, kClothing, 0x25u}, 3u, 2};

struct Mock {
    vise_host_api_v1 host{};
    bool ped_exists = true;
    bool cutscene = false;
    bool cutscene_query_available = true;
    bool switching = false;
    bool model_loaded = false;
    bool ground_found = true;
    bool result_ready = false;
    bool result_refused = false;
    bool entity_exists = false;
    bool entity_visible = false;
    bool fail_apply_preset = false;
    bool restore_allowed = true;
    bool force_apply = true;
    int transient_failures_left = 0;
    int submissions = 0;
    int appearance_allocations = 0;
    uint32_t next_collection = 0u; // Collection 0 is valid.
    uint32_t appearance = kOriginalAppearance;
    uint64_t last_requested_model = 0u;
    float heading = 0.0f;
    float submitted_heading = 0.0f;
    vise::Vec3 spawn_pos{};
    HoverPreviewTarget submitted{};
    VehiclePreviewCreatePlan last_vehicle_plan{};
    vise::NativeCall last_vehicle_task_call{};
    std::vector<uint32_t> applied_presets;
    std::unordered_map<uint32_t, uint32_t> outfits;
    std::unordered_map<uint64_t, int> calls;

    static inline Mock* current = nullptr;

    Mock() {
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = this;
        host.query_capability = [](void*, vise_str_view_t name, int32_t* present) -> vise_status_t {
            *present = std::string_view(name.data, name.len) == "natives";
            return VISE_OK;
        };
        host.invoke_native = &invoke;
        current = this;
    }

    static vise_status_t VISE_CALL invoke(void* user, uint64_t hash, vise_native_ctx_v1* ctx) {
        auto& m = *static_cast<Mock*>(user);
        ++m.calls[hash];
        ctx->return_count = 1u;
        ctx->returns[0] = 0u;
        const auto first = static_cast<uint32_t>(ctx->args[0]);
        switch (hash) {
        case natives::hash::GET_PLAYER_PED:
        case natives::hash::PLAYER_PED_ID:
            ctx->return_count = 2u;
            ctx->returns[0] = kPed.lo;
            ctx->returns[1] = kPed.hi;
            break;
        case natives::hash::DOES_ENTITY_EXIST:
            ctx->returns[0] = first == kPed.lo ? m.ped_exists : (first == kGhost.lo && m.entity_exists);
            break;
        case vise::natives::ANIMSCENE::_IS_CUTSCENE_PLAYING:
            if (!m.cutscene_query_available) {
                return VISE_ERR_UNAVAILABLE;
            }
            ctx->returns[0] = m.cutscene;
            break;
        case natives::hash::IS_PLAYER_SWITCH_IN_PROGRESS: ctx->returns[0] = m.switching; break;
        case natives::hash::IS_MODEL_VALID:
        case natives::hash::IS_MODEL_A_VEHICLE:
        case natives::hash::IS_WEAPON_VALID:
        case natives::hash::IS_MOD_INSTALLED_ON_VEHICLE: ctx->returns[0] = 1u; break;
        case natives::hash::REQUEST_MODEL: m.last_requested_model = ctx->args[0]; break;
        case natives::hash::HAS_MODEL_LOADED: ctx->returns[0] = m.model_loaded; break;
        case natives::hash::PERSCHAR_GET_INDEX_FROM_PED:
            ctx->return_count = 2u;
            ctx->returns[0] = 50u;
            ctx->returns[1] = 60u;
            break;
        case natives::hash::PERSCHAR_GET_INFO_HASH: ctx->returns[0] = scarlett::kPersCharJason; break;
        case natives::hash::GET_GROUND_Z_AND_NORMAL:
            *reinterpret_cast<float*>(ctx->args[2]) = -0.5f;
            ctx->returns[0] = m.ground_found;
            break;
        case natives::hash::SET_ENTITY_HEADING:
            if (first == kGhost.lo) {
                m.heading = std::bit_cast<float>(static_cast<uint32_t>(ctx->args[2]));
            }
            break;
        case natives::hash::SET_ENTITY_ALPHA:
            CHECK(ctx->arg_count == 4u && ctx->args[2] == 200u);
            break;
        case natives::hash::SET_ENTITY_VISIBLE:
            if (first == kGhost.lo) {
                m.entity_visible = ctx->args[2] != 0u;
            }
            break;
        case natives::hash::APPLY_VEHICLE_PRESET_BY_HASH:
            if (m.fail_apply_preset) {
                return VISE_ERR_UNAVAILABLE;
            }
            CHECK(ctx->arg_count == 3u && first == kGhost.lo);
            m.applied_presets.push_back(static_cast<uint32_t>(ctx->args[2]));
            break;
        case natives::hash::DELETE_ENTITY:
        case natives::hash::DELETE_VEHICLE: {
            CHECK(ctx->arg_count == 1u && (ctx->args[0] & 15u) == 0u);
            auto* handle = reinterpret_cast<natives::AlignedHandle*>(ctx->args[0]);
            CHECK(handle->lo == kGhost.lo && handle->hi == kGhost.hi);
            m.entity_exists = false;
            break;
        }
        case natives::hash::REQUEST_OUTFIT_COLLECTION:
            m.outfits.emplace(m.next_collection, 0u);
            ctx->returns[0] = m.next_collection++;
            ++m.appearance_allocations;
            break;
        case natives::hash::COPY_APPEARANCE_OF_PED_TO_COLL:
        case natives::hash::COPY_PED_OUTFIT_TO_COLLECTION:
            m.outfits.at(static_cast<uint32_t>(ctx->args[2])) = m.appearance;
            ctx->returns[0] = 1u;
            break;
        case natives::hash::INSERT_OUTFIT_COLLECTION_ITEM:
            m.outfits.at(first) = static_cast<uint32_t>(ctx->args[1]);
            ctx->returns[0] = 1u;
            break;
        case natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL:
        case natives::hash::FORCE_APPLY_OUTFIT_FROM_COLL:
            if (m.force_apply && (m.restore_allowed || m.outfits.at(first) != kOriginalAppearance)) {
                m.appearance = m.outfits.at(first);
                ctx->returns[0] = 1u;
            }
            break;
        case natives::hash::RELEASE_OUTFIT_COLLECTION: m.outfits.erase(first); break;
        default: break;
        }
        return VISE_OK;
    }

    static bool submit(const natives::Invoker&, HoverPreviewTarget target, vise::Vec3 pos,
                       float heading, scarlett::AsyncEntityTask& task, bool& transient_retry) noexcept {
        ++current->submissions;
        if (current->transient_failures_left > 0) {
            --current->transient_failures_left;
            transient_retry = true;
            return false;
        }
        transient_retry = false;
        current->submitted = target;
        current->spawn_pos = pos;
        current->submitted_heading = heading;
        if (target.kind == HoverPreviewKind::Vehicle) {
            const auto plan = plan_vehicle_preview_create(target);
            current->last_vehicle_plan = plan;
            current->last_vehicle_task_call = scarlett::make_vehicle_create_task_call(
                plan.create_key, pos, heading, 42u, plan.preset_hash_mode);
        }
        task.active = true;
        return true;
    }

    static int poll(scarlett::AsyncEntityTask& task, vise::NativeHandle& out, bool& refused) noexcept {
        if (!current->result_ready) {
            return 0;
        }
        task.active = false;
        refused = current->result_refused;
        if (refused) {
            return -1;
        }
        current->entity_exists = true;
        out = kGhost;
        return 1;
    }
};

void test_entity_previews() {
    Mock mock;
    natives::Invoker inv;
    inv.bind(&mock.host);
    HoverPreview preview({&Mock::submit, &Mock::poll});
    const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

    // Scrolling can cancel a selection before streaming even starts.
    preview.select(inv, kVehicle);
    tick(0.250);
    tick(0.219);
    CHECK(mock.calls[natives::hash::REQUEST_MODEL] == 0);
    auto other_car = kVehicle;
    ++other_car.row;
    ++other_car.target.hash;
    preview.select(inv, other_car);
    tick(0.008);
    tick(0.221);
    CHECK(mock.calls[natives::hash::REQUEST_MODEL] == 1 && mock.submissions == 0);
    preview.select(inv, kVehicle);
    CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 1);
    tick(0.0);
    tick(0.220);
    mock.model_loaded = true;
    tick(0.010);
    CHECK(mock.submissions == 1 && mock.submitted == kVehicle.target);
    CHECK(std::fabs(mock.spawn_pos.y - 6.5f) < 0.001f);
    CHECK(std::fabs(mock.spawn_pos.z + 0.38f) < 0.001f);
    mock.result_ready = true;
    tick(0.100);
    tick(0.100);
    CHECK(mock.entity_exists && mock.calls[natives::hash::SET_ENTITY_ALPHA] == 1);
    CHECK(mock.calls[natives::hash::FREEZE_ENTITY_POSITION] == 1);
    CHECK(mock.calls[natives::hash::SET_ENTITY_COLLISION] == 1);
    CHECK(mock.calls[natives::hash::SET_ENTITY_INVINCIBLE] == 1);
    CHECK(std::fabs(mock.heading - 5.0f * std::numbers::pi_v<float> / 180.0f) < 0.001f);
    preview.activate(inv, HoverPreviewKind::Vehicle);
    CHECK(!mock.entity_exists && mock.calls[natives::hash::DELETE_VEHICLE] == 1);
    tick(0.250);
    CHECK(mock.submissions == 1);

    preview.select(inv, kWeapon);
    tick(0.0);
    tick(0.179);
    CHECK(mock.submissions == 1);
    tick(0.002);
    CHECK(mock.submissions == 2 && mock.submitted == kWeapon.target);
    CHECK(std::fabs(mock.spawn_pos.y - 1.8f) < 0.001f);
    tick(0.010);
    CHECK(mock.entity_exists && mock.calls[natives::hash::SET_ENTITY_ALPHA] == 1);
    preview.activate(inv, HoverPreviewKind::Weapon);
    CHECK(!mock.entity_exists && mock.calls[natives::hash::DELETE_ENTITY] == 1);
    tick(0.250);
    CHECK(mock.submissions == 2);

    preview.select(inv, kVehicle);
    tick(0.0);
    tick(0.221);
    mock.result_ready = false;
    tick(0.010);
    CHECK(mock.submissions == 3);
    preview.select(inv, kWeapon);
    tick(0.250);
    CHECK(mock.submissions == 3);
    mock.result_ready = true;
    tick(0.010);
    CHECK(!mock.entity_exists && mock.calls[natives::hash::DELETE_VEHICLE] == 2);
    CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 3);

    tick(0.181);
    CHECK(mock.submissions == 4);
    tick(0.010);
    preview.shutdown(inv);
    CHECK(!mock.entity_exists && mock.calls[natives::hash::DELETE_ENTITY] == 2);

    preview.select(inv, kWeapon);
    tick(0.0);
    tick(0.181);
    mock.result_refused = true;
    tick(0.010);
    tick(0.250);
    CHECK(!mock.entity_exists && mock.submissions == 5);

    preview.select(inv, kVehicle);
    mock.ground_found = false;
    tick(0.0);
    tick(0.221);
    tick(0.010);
    CHECK(mock.submissions == 5 && mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 4);

    // Transient script-token misses before the first manual vehicle spawn retry cleanly across ticks.
    mock.ground_found = true;
    mock.result_refused = false;
    mock.result_ready = true;
    mock.transient_failures_left = 2;
    auto retry_car = kVehicle;
    retry_car.row = 9;
    retry_car.target.hash = 0xCAFEBABEu;
    preview.select(inv, retry_car);
    tick(0.0);
    tick(0.221);
    tick(0.016); // attempt 1: transient token miss -> enters Phase::Submitting
    tick(0.016); // attempt 2: transient token miss -> stays in Phase::Submitting
    CHECK(mock.submissions == 7 && !mock.entity_exists);
    tick(0.016); // attempt 3: succeeds -> Creating
    tick(0.016); // poll completes -> Visible
    CHECK(mock.submissions == 8 && mock.entity_exists && mock.submitted == retry_car.target);
    preview.shutdown(inv);

    const auto abi = scarlett::make_weapon_object_task_call(kCoilShocker, {1, 2, 3}, 0.5f, 42u);
    CHECK(abi.ctx.arg_count == 20u && abi.ctx.args[2] == kCoilShocker);
    CHECK(abi.ctx.args[0] == 0u && abi.ctx.args[1] == 0u);
    CHECK(abi.ctx.args[9] == std::bit_cast<uint32_t>(3.0f));
    CHECK(abi.ctx.args[11] == std::bit_cast<uint32_t>(0.5f));
    CHECK(abi.ctx.args[12] == 2u && abi.ctx.args[15] == 1u && abi.ctx.args[19] == 42u);
}

void test_wardrobe_previews() {
    Mock mock;
    natives::Invoker inv;
    inv.bind(&mock.host);
    HoverPreview preview({&Mock::submit, &Mock::poll});
    const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

    preview.select(inv, kHairRow);
    tick(0.0);
    tick(0.149);
    CHECK(mock.appearance == kOriginalAppearance && mock.outfits.empty());
    tick(0.002);
    CHECK(mock.appearance == kHair && mock.outfits.size() == 2u);
    preview.select(inv, kClothingRow);
    CHECK(mock.appearance == kOriginalAppearance && mock.outfits.size() == 2u);
    tick(0.0);
    tick(0.151);
    CHECK(mock.appearance == kClothing && mock.appearance_allocations == 3);
    preview.activate(inv, HoverPreviewKind::Wardrobe, kPed, kClothingRow.target);
    preview.select(inv, {});
    CHECK(mock.appearance == kClothing);
    CHECK(mock.outfits.count(0u) == 0u);

    preview.select(inv, kHairRow);
    tick(0.0);
    tick(0.151);
    const auto removes_before_exit = mock.calls[natives::hash::REMOVE_OUTFIT_KIT_FROM_PED];
    const auto applies_before_exit = mock.calls[natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL];
    preview.select(inv, {});
    CHECK(mock.appearance == kClothing);
    CHECK(mock.calls[natives::hash::REMOVE_OUTFIT_KIT_FROM_PED] == removes_before_exit + 1);
    CHECK(mock.calls[natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL] == applies_before_exit + 1);
    CHECK(preview.debug_state().restore_reapply_pending);
    CHECK(preview.debug_state().strip_count >= 1u);
    CHECK(!mock.outfits.empty());
    tick(0.40);
    CHECK(!preview.debug_state().restore_reapply_pending);
    CHECK(preview.debug_state().reapply_count >= 1u);
    CHECK(mock.calls[natives::hash::REMOVE_OUTFIT_KIT_FROM_PED] == removes_before_exit + 2);
    CHECK(mock.calls[natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL] == applies_before_exit + 2);
    CHECK(!mock.outfits.empty());
    tick(0.60);
    CHECK(!mock.outfits.empty());
    tick(1.0);
    CHECK(mock.outfits.empty());

    preview.select(inv, kHairRow);
    tick(0.0);
    tick(0.151);
    mock.cutscene = true;
    tick(0.250);
    CHECK(mock.appearance == kClothing);
    CHECK(!mock.outfits.empty());
    preview.select(inv, kVehicle);
    tick(0.250);
    tick(0.250);
    CHECK(mock.calls[natives::hash::REQUEST_MODEL] == 0);
    mock.cutscene = false;
    mock.switching = true;
    tick(0.250);
    CHECK(mock.calls[natives::hash::REQUEST_MODEL] == 0);
    mock.switching = false;
    mock.ped_exists = false;
    preview.select(inv, kWeapon);
    tick(0.250);
    tick(0.250);
    CHECK(mock.submissions == 0);

    mock.ped_exists = true;
    mock.appearance = kOriginalAppearance;
    preview.select(inv, kHairRow);
    tick(0.0);
    tick(0.151);
    mock.restore_allowed = false;
    const auto held_during_failed_restore = mock.outfits.size();
    preview.select(inv, kClothingRow);
    tick(0.250);
    CHECK(mock.appearance == kHair && mock.outfits.size() == held_during_failed_restore);
    mock.restore_allowed = true;
    tick(0.0);
    CHECK(mock.appearance == kOriginalAppearance);
    tick(0.151);
    preview.shutdown(inv);
    CHECK(mock.appearance == kOriginalAppearance && mock.outfits.empty());
}

void test_ui_and_hud_guard() {
    Mock mock;
    Trainer trainer;
    trainer.attach_host(&mock.host);

    MenuUi ui;
    ui.set_page_builder([&](const std::string& id) {
        if (id == "main") {
            MenuPage p{};
            p.id = id;
            MenuRow row{};
            row.kind = RowKind::Submenu;
            row.target_menu = "wardrobe_demo";
            p.rows.push_back(row);
            return p;
        }
        MenuPage p{};
        p.id = id;
        p.searchable = true;
        MenuRow hair{};
        hair.hover_preview = kHairRow.target;
        hair.on_activate = [&] { trainer.equip_catalog_wardrobe_item(kHair, "Hair", true); };
        p.rows.push_back(hair);
        p.rows.emplace_back();
        return p;
    });
    const auto publish = [&] {
        trainer.set_menu_input_state(ui.is_open(), ui.is_filter_active());
        trainer.set_hover_preview_selection(ui.hover_preview_selection());
    };
    const auto hover_hair = [&] {
        publish();
        trainer.on_script_tick(0.0);
        trainer.on_script_tick(0.151);
        CHECK(mock.appearance == kHair);
    };
    ui.set_open(true);
    ui.nav_select();
    hover_hair();
    ui.nav_down();
    publish();
    trainer.on_script_tick(0.01);
    CHECK(mock.appearance == kOriginalAppearance);
    ui.nav_up();
    hover_hair();
    ui.nav_back();
    publish();
    trainer.on_script_tick(0.01);
    CHECK(mock.appearance == kOriginalAppearance);
    CHECK(!mock.outfits.empty());
    ui.nav_select();
    hover_hair();
    ui.set_open(false);
    publish();
    trainer.on_script_tick(0.01);
    CHECK(mock.appearance == kOriginalAppearance);
    CHECK(!mock.outfits.empty());
    ui.set_open(true);
    ui.nav_home();
    hover_hair();
    auto settings = trainer.menu_settings();
    settings.live_hover_previews = false;
    trainer.set_menu_settings(settings);
    trainer.on_script_tick(0.01);
    CHECK(mock.appearance == kOriginalAppearance);
    CHECK(!mock.outfits.empty());
    settings.live_hover_previews = true;
    trainer.set_menu_settings(settings);
    hover_hair();
    ui.nav_select();
    publish();
    const auto releases_before_commit = mock.calls[natives::hash::RELEASE_OUTFIT_COLLECTION];
    trainer.on_script_tick(0.01);
    ui.set_open(false);
    publish();
    trainer.on_script_tick(0.01);
    CHECK(mock.appearance == kHair);
    CHECK(mock.calls[natives::hash::RELEASE_OUTFIT_COLLECTION] > releases_before_commit);
    CHECK(!mock.outfits.empty());
    CHECK(trainer.build_page("veh_spawner").show_preview_status);
    CHECK(trainer.build_page("weap_cat_pistols").show_preview_status);
    CHECK(trainer.build_page("wardrobe_cat_31").show_preview_status);
    CHECK(trainer.build_page("wardrobe_cat_0").show_preview_status);
    for (const auto& [id, kind] : {
             std::pair{"veh_cat_super", HoverPreviewKind::Vehicle},
             std::pair{"weap_cat_pistols", HoverPreviewKind::Weapon},
             std::pair{"wardrobe_cat_31", HoverPreviewKind::Wardrobe},
             std::pair{"wardrobe_cat_0", HoverPreviewKind::Wardrobe}}) {
        const auto page = trainer.build_page(id);
        CHECK(std::ranges::any_of(page.rows, [kind](const MenuRow& row) {
            const bool actionable = static_cast<bool>(row.on_activate) ||
                                    (row.kind == RowKind::Submenu && !row.target_menu.empty());
            return row.hover_preview.kind == kind && row.hover_preview.hash != 0u && actionable;
        }));
    }
    const auto emerus_versions = trainer.build_page("veh_versions_emerus");
    CHECK(emerus_versions.show_preview_status);
    CHECK(emerus_versions.rows.size() >= 2u);
    if (emerus_versions.rows.size() >= 2u) {
        CHECK(emerus_versions.rows[0].hover_preview.kind == HoverPreviewKind::Vehicle);
        CHECK(emerus_versions.rows[0].hover_preview.hash != 0u);
        CHECK(emerus_versions.rows[0].hover_preview.variant == 0u);
        CHECK(static_cast<bool>(emerus_versions.rows[0].on_activate));
        for (std::size_t i = 1u; i < emerus_versions.rows.size(); ++i) {
            CHECK(emerus_versions.rows[i].hover_preview.kind == HoverPreviewKind::Vehicle);
            CHECK(emerus_versions.rows[i].hover_preview.hash ==
                  emerus_versions.rows[0].hover_preview.hash);
            CHECK(emerus_versions.rows[i].hover_preview.variant != 0u);
            CHECK(static_cast<bool>(emerus_versions.rows[i].on_activate));
        }
    }

    const auto clear_sample = [&] {
        mock.calls.clear();
        for (int i = 0; i < 40; ++i) {
            trainer.on_script_tick(0.050);
        }
    };
    const auto assert_hashes = [&](bool expected, std::initializer_list<uint64_t> hashes) {
        for (const auto hash : hashes) {
            CHECK((mock.calls[hash] > 0) == expected);
        }
    };
    const auto path_hashes = {natives::hash::PATH_GET_STREET_NAME_AT_COORD,
                              natives::hash::PATH_IS_POINT_ON_ROAD,
                              natives::hash::PATH_GET_NTH_CLOSEST_NODE_ID_HDG};
    const auto gameplay_hashes = {natives::hash::GET_NUM_LAW_PURSUERS,
                                  natives::hash::GET_ATTRIBUTE_RANK};
    const auto assert_slow_samples = [&](bool expected) {
        assert_hashes(expected, path_hashes);
        assert_hashes(expected, gameplay_hashes);
    };
    mock.cutscene = true;
    clear_sample();
    assert_slow_samples(false);
    mock.cutscene = false;
    mock.cutscene_query_available = false;
    clear_sample();
    assert_slow_samples(false);
    mock.cutscene_query_available = true;
    mock.switching = true;
    clear_sample();
    assert_slow_samples(false);
    mock.switching = false;
    mock.ped_exists = false;
    clear_sample();
    assert_slow_samples(false);
    mock.ped_exists = true;
    mock.calls.clear();
    trainer.on_script_tick(0.050);
    // Closed menu with no HUD panels skips road, law-pursuer, and core-stat native polling.
    assert_hashes(false, path_hashes);
    assert_hashes(false, gameplay_hashes);
    ui.set_open(true);
    publish();
    mock.calls.clear();
    trainer.on_script_tick(0.050);
    assert_hashes(true, path_hashes);
    assert_hashes(true, gameplay_hashes);
    trainer.shutdown_restore();
    trainer.detach_host();
}

void test_settings_round_trip() {
    MenuSettingsStore store;
    for (bool enabled : {false, true}) {
        MenuProfileData profile{};
        profile.ui.live_hover_previews = enabled;
        store.set_data(profile);
        MenuProfileData loaded{};
        CHECK(MenuSettingsStore::parse_json(store.serialize_json(), loaded));
        CHECK(loaded.ui.live_hover_previews == enabled);
    }
    MenuProfileData legacy{};
    legacy.ui.live_hover_previews = false;
    CHECK(MenuSettingsStore::parse_json(R"({"ui":{"theme":1}})", legacy));
    CHECK(legacy.ui.live_hover_previews);
}

void test_deferred_outfit_collection_release() {
    const auto release_calls = [](const Mock& mock) {
        const auto it = mock.calls.find(natives::hash::RELEASE_OUTFIT_COLLECTION);
        return it == mock.calls.end() ? 0 : it->second;
    };
    const auto apply_calls = [](const Mock& mock) {
        const auto it = mock.calls.find(natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL);
        return it == mock.calls.end() ? 0 : it->second;
    };

    {
        Mock mock;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt, bool blocked = false, vise::NativeHandle ped = kPed) {
            preview.tick(inv, ped, dt, blocked);
        };
        preview.select(inv, kClothingRow);
        tick(0.0);
        tick(0.151);
        CHECK(mock.appearance != kOriginalAppearance);
        CHECK(apply_calls(mock) >= 1);
        const int releases = release_calls(mock);
        const auto held = mock.outfits.size();
        preview.select(inv, {});
        CHECK(mock.appearance == kOriginalAppearance);
        CHECK(release_calls(mock) == releases);
        CHECK(mock.outfits.size() == held);
        tick(1.0, true);
        CHECK(release_calls(mock) == releases && mock.outfits.size() == held);
        tick(0.0, true);
        tick(-1.0, true);
        tick(std::numeric_limits<double>::quiet_NaN(), true);
        CHECK(release_calls(mock) == releases && !mock.outfits.empty());
        tick(1.0, true, kOtherPed);
        CHECK(release_calls(mock) > releases && mock.outfits.empty());
    }

    {
        Mock mock;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        preview.select(inv, kClothingRow);
        preview.tick(inv, kPed, 0.0, false);
        preview.tick(inv, kPed, 0.151, false);
        CHECK(!mock.outfits.empty());
        preview.select(inv, {});
        CHECK(!mock.outfits.empty());
        preview.shutdown(inv);
        CHECK(mock.outfits.empty());
        CHECK(mock.appearance == kOriginalAppearance);
    }

    {
        Mock mock;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        preview.select(inv, kClothingRow);
        preview.tick(inv, kPed, 0.0, false);
        preview.tick(inv, kPed, 0.151, false);
        CHECK(mock.outfits.count(0u) == 1u);
        const int releases = release_calls(mock);
        preview.activate(inv, HoverPreviewKind::Wardrobe, kPed, kClothingRow.target);
        CHECK(mock.appearance != kOriginalAppearance);
        CHECK(mock.outfits.count(0u) == 0u);
        CHECK(release_calls(mock) == releases + 1);
        CHECK(mock.outfits.count(1u) == 1u);
    }

    {
        Mock mock;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        preview.select(inv, kClothingRow);
        preview.tick(inv, kPed, 0.0, false);
        preview.tick(inv, kPed, 0.151, false);
        CHECK(mock.outfits.size() == 2u);
        CHECK(release_calls(mock) == 0);
        preview.tick(inv, kPed, 1.0, false);
        CHECK(mock.outfits.size() == 2u);
        preview.tick(inv, kPed, 1.0, false);
        CHECK(mock.outfits.size() == 1u && mock.outfits.count(0u) == 1u);
    }

    {
        Mock mock;
        mock.force_apply = false;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        preview.select(inv, kClothingRow);
        preview.tick(inv, kPed, 0.0, false);
        preview.tick(inv, kPed, 0.151, false);
        CHECK(mock.appearance == kOriginalAppearance);
        CHECK(mock.outfits.size() == 1u);
        CHECK(release_calls(mock) == 1);
        CHECK(mock.outfits.count(1u) == 0u);
    }

    {
        Mock mock;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };
        for (int i = 0; i < 20; ++i) {
            auto row = kClothingRow;
            row.row = i;
            preview.select(inv, row);
            tick(0.0);
            tick(0.160);
            preview.select(inv, {});
        }
        CHECK(mock.appearance_allocations > 8);
        CHECK(mock.outfits.size() <= 8u);
        CHECK(!mock.outfits.empty());
        preview.shutdown(inv);
        CHECK(mock.outfits.empty());
    }
}

void test_vehicle_preset_previews() {
    const auto* emerus_model = factory::find_model("emerus");
    const auto* emerus_entry = find_catalog_vehicle_by_model("emerus");
    CHECK(emerus_model != nullptr && emerus_model->count >= 2u && emerus_entry != nullptr);
    if (emerus_model == nullptr || emerus_model->count < 2u || emerus_entry == nullptr) {
        return;
    }
    const uint64_t emerus_hash = emerus_entry->expected_mm3_lo64;
    uint32_t own_preset_a = 0u;
    uint32_t own_preset_b = 0u;
    for (std::size_t i = emerus_model->first; i < emerus_model->first + emerus_model->count; ++i) {
        const uint32_t p = factory::versions[i].preset;
        if (!factory::is_other_kit_preset(p)) {
            if (own_preset_a == 0u) {
                own_preset_a = p;
            } else if (own_preset_b == 0u) {
                own_preset_b = p;
                break;
            }
        }
    }
    CHECK(own_preset_a != 0u && own_preset_b != 0u);

    uint64_t other_kit_model_hash = 0u;
    uint32_t other_kit_preset = 0u;
    for (const auto& m : factory::models) {
        const auto* cat = find_catalog_vehicle_by_model(m.model);
        if (cat == nullptr) {
            continue;
        }
        for (std::size_t i = m.first; i < m.first + m.count; ++i) {
            if (factory::versions[i].is_other_kit()) {
                other_kit_model_hash = cat->expected_mm3_lo64;
                other_kit_preset = factory::versions[i].preset;
                break;
            }
        }
        if (other_kit_preset != 0u) {
            break;
        }
    }
    CHECK(other_kit_preset != 0u && other_kit_model_hash != 0u);
    CHECK(factory::is_other_kit_preset(other_kit_preset));

    // (a) Own-kit preset hover: 4-tick SettlingPreset (hidden) -> APPLY_VEHICLE_PRESET_BY_HASH -> Visible.
    {
        Mock mock;
        mock.model_loaded = true;
        mock.result_ready = true;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

        const HoverPreviewSelection own_sel{
            {HoverPreviewKind::Vehicle, emerus_hash, own_preset_a}, 10u, 1};
        CHECK(own_sel.target.vehicle_preset() == own_preset_a);
        preview.select(inv, own_sel);
        tick(0.0);
        tick(0.221); // Debounce -> LoadingModel
        tick(0.016); // LoadingModel -> Creating
        CHECK(mock.submissions == 1);
        CHECK(!mock.last_vehicle_plan.preset_hash_mode);
        CHECK(mock.last_vehicle_plan.post_spawn_apply_preset);
        CHECK(mock.last_vehicle_task_call.ctx.args[0] == emerus_hash);
        CHECK(mock.last_vehicle_task_call.ctx.args[8] == 0u);

        tick(0.100); // Creation completes -> enters SettlingPreset (hidden)
        CHECK(std::string_view(preview.debug_state().phase) == "settling_preset");
        CHECK(mock.entity_exists && !mock.entity_visible);
        CHECK(mock.applied_presets.empty());
        CHECK(mock.calls[natives::hash::SET_ENTITY_ALPHA] == 0);

        // Ticks 1..3 of the 4-tick modkit settle window keep the entity hidden.
        for (int i = 0; i < 3; ++i) {
            tick(0.100);
            CHECK(std::string_view(preview.debug_state().phase) == "settling_preset");
            CHECK(!mock.entity_visible && mock.applied_presets.empty());
        }

        // Tick 4 applies the own-kit preset, updates turntable heading, sets alpha=200 & visible=true.
        tick(0.100);
        CHECK(std::string_view(preview.debug_state().phase) == "visible");
        CHECK(mock.entity_visible);
        CHECK(mock.applied_presets.size() == 1u && mock.applied_presets[0] == own_preset_a);
        CHECK(mock.calls[natives::hash::SET_ENTITY_ALPHA] == 1);
        // 5 ticks of 0.100s at 25 deg/s = 12.5 deg of continuous rotation during settle.
        CHECK(std::fabs(mock.heading - 12.5f * std::numbers::pi_v<float> / 180.0f) < 0.001f);

        // Verify failed in-place preset switch deletes the preview vehicle cleanly and releases the model.
        mock.fail_apply_preset = true;
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, own_preset_b}, 10u, 2});
        tick(0.0);
        tick(0.121); // in-place debounce elapses -> APPLY_VEHICLE_PRESET_BY_HASH fails
        CHECK(std::string_view(preview.debug_state().phase) == "finished");
        CHECK(!mock.entity_exists);
        CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 1);
    }

    // (a2) Fresh own-kit preset failure during SettlingPreset cleans up entity and releases model.
    {
        Mock mock;
        mock.model_loaded = true;
        mock.result_ready = true;
        mock.fail_apply_preset = true;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, own_preset_b}, 10u, 2});
        tick(0.0);
        tick(0.221); // debounce -> requests model
        tick(0.016); // submits task
        tick(0.016); // creation completes -> enters SettlingPreset
        CHECK(std::string_view(preview.debug_state().phase) == "settling_preset");
        CHECK(mock.entity_exists && !mock.entity_visible);
        for (int i = 0; i < 4; ++i) {
            tick(0.016);
        }
        CHECK(std::string_view(preview.debug_state().phase) == "finished");
        CHECK(!mock.entity_exists);
        CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 1);
    }

    // (a3) After a model-load timeout enters Finished, moving to a changed selection
    // (different page/row) with the same target restarts debouncing instead of staying stuck.
    {
        Mock mock;
        mock.model_loaded = false;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, 0u}, 10u, 0});
        tick(0.0);
        tick(0.221); // LoadingModel
        tick(8.1);   // timeout -> Finished
        CHECK(std::string_view(preview.debug_state().phase) == "finished");

        mock.model_loaded = true;
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, 0u}, 11u, 0});
        CHECK(std::string_view(preview.debug_state().phase) == "debounce");
    }

    // (b) Other-kit preset hover: streams base 64-bit model, submits preset_hash_mode=true
    // (cell 0 = preset hash, cell 8 = 0x0001000000000000ull), direct Creating -> Visible with 0 settle ticks.
    {
        Mock mock;
        mock.model_loaded = true;
        mock.result_ready = true;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

        preview.select(
            inv, {{HoverPreviewKind::Vehicle, other_kit_model_hash, other_kit_preset}, 11u, 1});
        tick(0.0);
        tick(0.221); // requests base 64-bit model hash
        CHECK(mock.calls[natives::hash::REQUEST_MODEL] == 1);
        CHECK(mock.last_requested_model == other_kit_model_hash);
        tick(0.016); // submits native preset-create task
        CHECK(mock.submissions == 1);
        CHECK(mock.last_vehicle_plan.preset_hash_mode);
        CHECK(!mock.last_vehicle_plan.post_spawn_apply_preset);
        CHECK(mock.last_vehicle_task_call.ctx.args[0] == static_cast<uint64_t>(other_kit_preset));
        CHECK(mock.last_vehicle_task_call.ctx.args[8] == 0x0001000000000000ull);

        tick(0.100); // direct Creating -> Visible on the very next tick, zero post-spawn preset native
        CHECK(std::string_view(preview.debug_state().phase) == "visible");
        CHECK(mock.entity_exists && mock.entity_visible);
        CHECK(mock.applied_presets.empty());
        CHECK(mock.calls[natives::hash::APPLY_VEHICLE_PRESET_BY_HASH] == 0);
        CHECK(mock.calls[natives::hash::SET_ENTITY_ALPHA] == 1);
        preview.shutdown(inv);
        CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 1);
    }

    // (c) Same-model preset switch & (d) Submenu-to-stock seamless no-despawn navigation.
    {
        Mock mock;
        mock.model_loaded = true;
        mock.result_ready = true;
        natives::Invoker inv;
        inv.bind(&mock.host);
        HoverPreview preview({&Mock::submit, &Mock::poll});
        const auto tick = [&](double dt) { preview.tick(inv, kPed, dt, false); };

        // Hover Emerus submenu row in veh_cat_super ({Vehicle, emerus_hash, 0u}, page 1, row 4).
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, 0u}, 1u, 4});
        tick(0.0);
        tick(0.221);
        tick(0.016);
        tick(0.200); // Visible + rotates 5 deg
        CHECK(std::string_view(preview.debug_state().phase) == "visible");
        CHECK(mock.submissions == 1 && mock.calls[natives::hash::REQUEST_MODEL] == 1);
        const float heading_on_category_row = mock.heading;
        CHECK(heading_on_category_row > 0.05f);

        // (d) Enter veh_versions_emerus -> Row 0 Stock ({Vehicle, emerus_hash, 0u}, page 2, row 0).
        // Identical HoverPreviewTarget must NOT despawn or re-submit!
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, 0u}, 2u, 0});
        CHECK(mock.entity_exists && mock.calls[natives::hash::DELETE_VEHICLE] == 0);
        CHECK(std::string_view(preview.debug_state().phase) == "visible");
        tick(0.200); // keeps rotating seamlessly (+5 deg)
        CHECK(mock.submissions == 1 && mock.calls[natives::hash::DELETE_VEHICLE] == 0);
        const float preserved_heading = mock.heading;
        CHECK(preserved_heading > heading_on_category_row);

        // (c) Scroll down to Preset A on the same model:
        // - Reuses the live preview vehicle IN-PLACE (0 DELETE_VEHICLE, 0 new submissions, 0 flicker);
        // - Keeps base model pinned and turntable rotating smoothly;
        // - Applies Preset A after kInPlacePresetDebounce (0.050s).
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, own_preset_a}, 2u, 1});
        CHECK(mock.entity_exists && mock.calls[natives::hash::DELETE_VEHICLE] == 0);
        CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 0);
        CHECK(std::string_view(preview.debug_state().phase) == "visible");
        tick(0.030);
        CHECK(mock.applied_presets.empty()); // still within 0.050s in-place debounce
        tick(0.025); // 0.055s >= kInPlacePresetDebounce -> applied in-place
        CHECK(mock.submissions == 1 && mock.calls[natives::hash::DELETE_VEHICLE] == 0);
        CHECK(mock.applied_presets.size() == 1u && mock.applied_presets[0] == own_preset_a);
        CHECK(mock.heading > preserved_heading);

        // Scroll to Preset B on the same model -> still IN-PLACE (resets via default_preset if needed,
        // then applies Preset B), zero DELETE_VEHICLE and zero CREATE_VEHICLE_ASYNC!
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, own_preset_b}, 2u, 2});
        CHECK(mock.entity_exists && mock.calls[natives::hash::DELETE_VEHICLE] == 0);
        tick(0.055);
        CHECK(mock.submissions == 1 && mock.calls[natives::hash::DELETE_VEHICLE] == 0);
        CHECK(!mock.applied_presets.empty() && mock.applied_presets.back() == own_preset_b);
        CHECK(mock.calls[natives::hash::REQUEST_MODEL] == 1);

        // Switching back to Stock (variant == 0u) from a modified preset cleanly respawns Stock
        // with warm-pinned model, short 0.080s debounce, and preserved turntable heading.
        const float heading_before_stock = mock.heading;
        preview.select(inv, {{HoverPreviewKind::Vehicle, emerus_hash, 0u}, 2u, 0});
        CHECK(!mock.entity_exists && mock.calls[natives::hash::DELETE_VEHICLE] == 1);
        CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 0);
        tick(0.0);
        tick(0.085);
        tick(0.016);
        CHECK(mock.submissions == 2 && mock.calls[natives::hash::REQUEST_MODEL] == 1);
        CHECK(std::fabs(mock.submitted_heading - heading_before_stock) < 0.0001f);
        tick(0.016);
        CHECK(std::string_view(preview.debug_state().phase) == "visible");

        // Leaving Vehicle finally releases the pinned model once.
        preview.select(inv, {});
        CHECK(mock.calls[natives::hash::DELETE_VEHICLE] == 2);
        CHECK(mock.calls[natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED] == 1);
    }
}

} // namespace

int run_hover_preview_tests() {
    test_entity_previews();
    test_vehicle_preset_previews();
    test_wardrobe_previews();
    test_ui_and_hud_guard();
    test_settings_round_trip();
    test_deferred_outfit_collection_release();
    return failures;
}
